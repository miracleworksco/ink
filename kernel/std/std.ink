; Implicit Kernel standard library.
;
; Plain IR, math over x y z t: the kernel never sees these names, only
; arithmetic, min and max. The language reads three std layouts (a path's
; and `carried`'s, a loop's closing gap from path-closes, and materials.ink's
; (data ...) records), and its hints name std's functions. Read it, copy it,
; replace it.
;
; Conventions:
;   - A shape is a field < 0 inside, > 0 outside, 0 on the surface.
;   - Lengths are mm. Angles are degrees, except path-arc's sweep and the
;     path tools' angles (radians).
;   - "Exact": the field is the true Euclidean distance. Others bound it or
;     are right only on the surface. Clearance and meshing work on them;
;     (offset-shape f d) grows by distance, exactly where ink reads f as one,
;     else with a warning. Thickness is sampled (measured).
;   - Exact primitives promise a slope of at most 1 (1-Lipschitz) with
;     (lipschitz 1 f), which clearance proofs trust in place of interval
;     arithmetic's looser slope bound. Warps keep the promise
;     (scales rescale it), as do min, max and adding a constant.
;   - The promise holds only for fixed sizes: a size that reads x, y or z
;     (a radius varying along the part, a sweep's section at s) drops it
;     (`ink spec --section "The one promise"`), and so does a size that
;     overflows or is undefined (inf / inf), where it does.

; ---------------------------------------------------------------- scalar helpers

(fn clamp (v lo hi) (min (max v lo) hi))
; n numbers evenly from a to b, both ends included (n a constant >= 2).
(fn linspace (a b n)
  (if (< n 2) (error "linspace takes n >= 2, got " n)
    (map (lambda (i) (+ a (* (- b a) (/ i (- n 1))))) (range n))))
; The gradient of a field, (vec df/dx df/dy df/dz).
(fn grad (f) (vec (diff f x) (diff f y) (diff f z)))
(fn mix (a b k) (+ a (* (- b a) k)))
; mix for k in [0, 1], clamped to the range of a and b. The value is the
; same, but interval bounds see the clamp, so a blend of bounded shapes
; stays bounded far out.
(fn blend (a b k) (min (max (mix a b k) (min a b)) (max a b)))
; Distance at time u of a rest-to-rest trapezoid. Positive acc and top;
; dist >= top^2/acc, so there is room to reach cruising speed. Each says its
; unit, and the distance's is the result's: an angle for a turn,
; (trapezoid-position t 9000deg/s2 1800deg/s 4500deg), a length for a slide,
; (trapezoid-position t 400mm/s2 100mm/s 50mm).
(fn trapezoid-position (u acc top dist)
  (let ((v (real top)) (a (real acc))
        (ta (/ v a)) (tc (/ (- dist (/ (* v v) a)) v)) (tf (+ ta ta tc)))
    (select u 0
      (select (- u ta) (* 0.5 a u u)
        (select (- u (+ ta tc)) (+ (* 0.5 a ta ta) (* v (- u ta)))
          (select (- u tf) (- dist (* 0.5 a (- tf u) (- tf u))) dist))))))
; A DC motor's (effort-limits LO HI) at full voltage and speed `rate`: the
; line from `stall` torque at rest to none at `free` speed, either way,
; capped at current `amps` (stall draws `stall-amps`). Each says its unit:
; rate and free a turning rate (a speed for a linear drive), stall a torque
; (a force): (dc-torque-max 400N*mm 60rpm 1.4 1.4 (+ 0deg/s (diff angle t))).
(fn dc-torque-max (stall free stall-amps amps rate) (min (* stall (- 1 (/ rate free))) (* stall (/ amps stall-amps))))
(fn dc-torque-min (stall free stall-amps amps rate) (max (neg (* stall (+ 1 (/ rate free)))) (neg (* stall (/ amps stall-amps)))))
; Where a support's force acts in its plane: the zero-moment point, (vec x
; y) in mm, about which the moment is only a twist about z. r is the
; support's reaction, (vec fx fy fz mx my mz), in a frame on its plane with
; z into what stands on it. Where fz <= 0 what stands there lifts off and
; the point is at infinity, so a claim that it lies within a footprint fails.
(fn zmp (r)
  (let ((fz (nth r 2)))
    (vec (select (neg fz) (/ (neg (nth r 4)) fz) inf) (select (neg fz) (/ (nth r 3) fz) inf))))
; The piecewise-linear function through `pts` ((x y) ..., x ascending) at
; s, flat past the ends.
(fn curve-at (pts s)
  (fold + (nth (nth pts 0) 1)
    (map (lambda (a b) (* (/ (- (nth b 1) (nth a 1)) (- (nth b 0) (nth a 0)))
                          (- (clamp s (nth a 0) (nth b 0)) (nth a 0))))
         (slice pts 0 -1) (slice pts 1))))
(fn len2 (a b) (sqrt (+ (square a) (square b))))
(fn len3 (a b c) (sqrt (+ (square a) (square b) (square c))))
; How near a support is to sliding, with r as for zmp: |(fx, fy)| / fz,
; the force across its plane over the force into it. What stands there
; slides once this passes the support's friction coefficient, which the
; model states: (value (slip r) < 0.8). Infinite where fz <= 0 (lift-off).
(fn slip (r)
  (let ((fz (nth r 2)))
    (select (neg fz) (/ (len2 (nth r 0) (nth r 1)) fz) inf)))
; Inverse tangent, cosine and sine, in radians; acos and asin take |v| <= 1.
(fn atan (v) (atan2 v 1))
(fn acos (v) (atan2 (sqrt (- 1 (square v))) v))
(fn asin (v) (atan2 v (sqrt (- 1 (square v)))))
(fn mod (a m) (- a (* m (floor (/ a m)))))
(fn sign (a) (select a -1 1))

; Synchronous belt pulleys, with grooves derived from the belt tooth: how
; far they are from a maker's groove is unknown.
; GT: (pitch PLD height back root-radius flank-radius crown-radius offset),
; pitch 2 or 3, where PLD (pitch line differential) is pitch radius less tip
; radius. From Unitta/MISUMI belt drawings, NOT a released pulley
; generating profile.
(fn gt-profile (pitch)
  (nth (vec (vec 2 .254 .75 .63 .15 1 .555 .4)
            (vec 3 .381 1.14 1.26 .25 1.52 .85 .61))
    (if (== pitch 2) 0 (if (== pitch 3) 1 2))))
; A GT tooth's right half as three arcs, (end-x end-y signed-radius
; centre-x centre-y) each, keeping the drawn tooth height.
(fn gt-tooth-half (pitch)
  (let ((p (gt-profile pitch)) (h (nth p 2)) (rr (nth p 4))
        (rf (nth p 5)) (rt (nth p 6)) (b (nth p 7))
        (cv (- h rt)) (d (sqrt (- (square (- rf rt)) (square b))))
        (fv (- cv d)) (ru (+ (neg b) (sqrt (- (square (+ rf rr)) (square (- rr fv)))))))
    (vec (vec (+ (neg b) (/ (* rf b) (- rf rt))) (+ fv (/ (* rf d) (- rf rt))) rt 0 cv)
         (vec (+ (neg b) (/ (* rf (+ ru b)) (+ rf rr))) (+ fv (/ (* rf (- rr fv)) (+ rf rr))) rf (neg b) fv)
         (vec ru 0 (neg rr) ru rr))))
; A tooth's 2D field from exact line and circle distances, not sampled.
; Its overlap into the belt's backing (y >= -back/2) is hidden there.
(fn timing-tooth-2d (segments height back)
  (let ((u (abs x))
        (ends (concat (vec (vec 0 height)) (map (lambda (g) (slice g 0 2)) segments)))
        (side (lambda (k)
          (let ((g (nth segments k)) (r (nth g 2)) (cu (nth g 3)) (d (len2 (- u cu) (- y (nth g 4)))))
            (if (> r 0) (if (> cu 0) (min (- d r) (- u cu)) (- d r))
              (if (< r 0) (max (- (neg r) d) (- u cu))
                (let ((a (nth ends k)) (e (- (nth ends (+ k 1)) a)))
                  (/ (- (* (- y (nth a 1)) (nth e 0)) (* (- u (nth a 0)) (nth e 1))) (norm2-up (nth e 0) (nth e 1)))))))))
        (above (fold (lambda (f k) (let ((h (nth (nth ends k) 1))) (min (max f (- h y)) (max (side k) (- y h)))))
                     (side 0) (range 1 (len segments))))
        (u0 (nth (nth ends -1) 0)))
    (min (max above (neg y)) (max y (- u u0) (- (* -.5 back) y)))))
(fn gt-tooth-2d (pitch)
  (let ((p (gt-profile pitch))) (timing-tooth-2d (gt-tooth-half pitch) (nth p 2) (nth p 3))))
; n `groove`s (x across, y inward from the tip) cut by rigid sector folds
; into radius `tip`, not past `root`, turned by `turn`, with lands (the rim
; between grooves) centred on +x. No slope is promised, and a fractional n
; is not rounded.
(fn timing-teeth-2d (n tip root groove turn)
  (let ((r (len2 x y)) (sector (/ (* 2 pi) n))
        (a (- (atan2 y x) (deg->rad turn)))
        (phase (* n a))
        (fractional (- (mod (+ a pi) sector) (* .5 sector)))
        (g (if (== n (floor n))
             (/ (+ (* .5 pi) (atan2 (cos phase) (abs (sin phase)))) n)
             (abs fractional)))
        (side (if (== n (floor n)) (sin phase) fractional))
        (u (* r (sin g))) (v (- tip (* r (cos g))))
        (cut (select side (warp groove (neg u) v z) (warp groove u v z))))
    (min (max (tag tooth-tips (- r tip)) (neg cut)) (- r root))))
; A groove drawn in the pulley's x, y at `angle`, moved rigidly into ISO/GT
; groove coordinates: x clockwise across, y inward from `tip`.
(fn timing-radial-groove-2d (tip angle groove)
  (let ((a (deg->rad angle)) (c (cos a)) (s (sin a)) (r (- tip y)))
    (warp groove (+ (* r c) (* x s)) (- (* r s) (* x c)) z)))
; GT pulley teeth, pitch 2 or 3. No clearance added: the separately drawn
; belt tooth's outline, placed by its PLD. Deviation from a maker's groove
; is UNKNOWN.
(fn gt-pulley-teeth-2d (n pitch turn)
  (let ((p (gt-profile pitch)) (tip (- (/ (* n pitch) (* 2 pi)) (nth p 1))))
    ; 1-Lipschitz for whole n only: other n do not close the ring.
    (lipschitz (if (> n 0) (if (== n (floor n)) 1 0) 0)
      (timing-teeth-2d n tip (- tip (nth p 2)) (gt-tooth-2d pitch) turn))))

; ISO 13050:2022 H Table 14: (n-min n-max depth X R1 phi rt), pitch 3, 5
; or 8, one row per tooth-count range; (vec) where no row covers n.
(fn htd-profile (pitch n)
  (let ((rows (nth (vec
    (vec (vec 10 13 1.190 .029 .991 15 .181) (vec 14 25 1.179 .112 .889 9 .229)
         (vec 26 80 1.219 .028 .927 8 .191) (vec 81 200 1.234 .074 .925 4 .301))
    (vec (vec 12 16 1.989 .307 1.265 10 .432) (vec 17 25 2.009 .320 1.270 6 .508)
         (vec 26 80 2.052 .081 1.438 2 .488) (vec 81 200 2.056 .028 1.552 5 .569))
    (vec (vec 22 27 3.295 0 2.675 11.3 .874) (vec 28 89 3.604 0 2.629 7 1.024)
         (vec 90 200 3.630 0 2.639 6.6 1.008)))
     (if (== pitch 3) 0 (if (== pitch 5) 1 (if (== pitch 8) 2 3))))))
    (fold (lambda (found row) (if (>= n (nth row 0)) (if (<= n (nth row 1)) row found) found)) (vec) rows)))
; ISO H Table 9 belt pitch-line differentials (not an added running gap).
(fn htd-pld (pitch) (nth (vec .381 .572 .686) (if (== pitch 3) 0 (if (== pitch 5) 1 (if (== pitch 8) 2 3)))))
; polygon's (x y bulge) at p: the minor arc about c to q.
(fn timing-arc (p q c)
  (let ((a (- p c)) (b (- q c)))
    (vec (nth p 0) (nth p 1)
      (tan (/ (atan2 (- (* (nth a 0) (nth b 1)) (* (nth a 1) (nth b 0))) (dot a b)) 4)))))
; Points for polygon: a stand-in, from Table 14, for missing Figure 11.
; X is half the bottom flat, R1's centre is (X, depth - R1), and phi is the
; straight flank's angle to the radial axis. The flank touches R1, and rt
; touches the flank and the actual tip circle. All joins are tangent, the
; bottom flat's too. Not ISO cutter certification.
(fn htd-groove-polygon (pitch n tip)
  (let ((p (htd-profile pitch n)) (h (nth p 2)) (xx (nth p 3))
        (r (nth p 4)) (a (deg->rad (nth p 5))) (rt (nth p 6))
        (ca (cos a)) (sa (sin a)) (cv (- h r))
        (d (- (+ r rt (* ca xx) (* sa cv)) (* sa tip)))
        (q (sqrt (- (square (- tip rt)) (square d))))
        (c (vec (+ (* d ca) (* q sa)) (+ tip (* d sa) (neg (* q ca)))))
        (lip (- c (vec (* rt ca) (* rt sa))))
        (top (+ (vec 0 tip) (* (- c (vec 0 tip)) (/ tip (- tip rt)))))
        (flank (vec (+ xx (* r ca)) (+ cv (* r sa))))
        (bottom (vec xx h)) (mirror (lambda (v) (vec (neg (nth v 0)) (nth v 1)))))
    (concat
      (vec (timing-arc top lip c) lip (timing-arc flank bottom (vec xx cv)))
      (if (> xx 0) (vec bottom) (vec))
      (vec (timing-arc (mirror bottom) (mirror flank) (vec (neg xx) cv))
           (mirror flank) (timing-arc (mirror lip) (mirror top) (mirror c))
           (mirror top) (vec (neg (nth top 0)) (neg pitch)) (vec (nth top 0) (neg pitch))))))
; HTD teeth at an explicit tip radius, for ODs (outside diameters) a
; source gives. The groove is its polygon read at |x|, so mirrored halves
; meet exactly. The slope promise is 1 + 4e-15, for whole n.
(fn htd-pulley-teeth-at-tip-2d (n pitch tip turn)
  (lipschitz (if (> n 0) (if (== n (floor n)) (+ 1 4e-15) 0) 0)
    (timing-teeth-2d n tip (- tip (nth (htd-profile pitch n) 2))
      (warp (polygon (htd-groove-polygon pitch n tip)) (abs x) y z) turn)))
; The tip radius: half the OD in Pfeifer's published 8 mm HTD table, n
; 22..200. It keeps the table's rounding and small-count corrections, not
; OD = PD (pitch diameter) - 2 PLD.
(fn htd8-tip-radius (n)
  (* .5 (nth (vec
    54.65 57.2 59.74 62.29 64.84 67.38 70.08 72.62 75.13 77.65 80.16 82.68 85.21 87.76
    90.3 92.85 95.39 97.94 100.49 103.03 105.58 108.13 110.67 113.22 115.77 118.31 120.86 123.41
    125.95 128.5 131.05 133.59 136.14 138.68 141.23 143.78 146.32 148.87 151.42 153.96 156.51 159.06
    161.6 164.15 166.7 169.24 171.79 174.34 176.88 179.43 181.97 184.52 187.07 189.61 192.16 194.71
    197.25 199.8 202.35 204.89 207.44 209.99 212.53 215.08 217.63 220.17 222.72 225.27 227.81 230.36
    232.9 235.45 238.0 240.54 243.09 245.64 248.18 250.73 253.28 255.82 258.37 260.92 263.46 266.01
    268.56 271.1 273.65 276.19 278.74 281.29 283.83 286.38 288.93 291.47 294.02 296.57 299.11 301.66
    304.21 306.75 309.3 311.85 314.39 316.94 319.48 322.03 324.58 327.12 329.67 332.22 334.76 337.31
    339.86 342.4 344.95 347.5 350.04 352.59 355.14 357.68 360.23 362.77 365.32 367.87 370.41 372.96
    375.51 378.05 380.6 383.15 385.69 388.24 390.79 393.33 395.88 398.43 400.97 403.52 406.07 408.61
    411.16 413.7 416.25 418.8 421.34 423.89 426.44 428.98 431.53 434.08 436.62 439.17 441.72 444.26
    446.81 449.36 451.9 454.45 456.99 459.54 462.09 464.63 467.18 469.73 472.27 474.82 477.37 479.91
    482.46 485.01 487.55 490.1 492.65 495.19 497.74 500.28 502.83 505.38 507.92
  ) (- n 22))))
(fn htd-pulley-teeth-2d (n pitch turn)
  (let ((tip (if (== pitch 8) (htd8-tip-radius n)
                (- (/ (* n pitch) (* 2 pi)) (htd-pld pitch)))))
    (htd-pulley-teeth-at-tip-2d n pitch tip turn)))

; ---------------------------------------------------------------- combination

; Union of any number of shapes: (min a b c ...). Intersection:
; (max a b c ...). f grown by d (shrunk for d < 0): (- f d), an exact
; distance only if f is one. (subtract a b c ...) is a with b, c, ... cut
; away.
(fn subtract (a b more ...) (apply max (concat (vec a (neg b)) (map neg more))))

; Smooth union of a and b, blended over k mm (Quilez's polynomial smooth
; minimum): min(a, b) - k/4 w^2, w = max(0, 1 - |a - b| / k). It lies
; between min(a, b) - k/4 and min(a, b). Where a and b are within k of each
; other the blend is its own construction, named "blend"; elsewhere it is
; min(a, b), whose faces are a's and b's. Note: smooth-union adds up to
; k/4 mm of bulge past flush or coplanar flat faces within k of the seam;
; where a flat mating face must stay crisp, clip with half-spaces
; `(max ... (- face z))` or use `corner-fillet` / `fillet-union`. One
; expression, with no switch that bounds cannot show continuous.
(fn smooth-union (a b k)
  (let ((m (min a b))
        (w (max 0 (- 1 (/ (abs (- a b)) (select (neg k) k 1))))))
    (min m (tag "blend" (- m (* 0.25 k (square w))) opaque))))
(fn smooth-intersect (a b k) (neg (smooth-union (neg a) (neg b) k)))
(fn smooth-subtract (a b k) (neg (smooth-union (neg a) b k)))

; Concave fillet of radius r filling an inside corner; union it with the
; part. u and v are distances from the two walls into the open corner
; (each > 0 away from its wall), e.g. u = (- y 5) for a wall face at
; y = 5. Unlike smooth-union it adds material only in the corner, never on
; coplanar faces.
(fn corner-fillet (u v r)
  (max (- u r) (- v r) (neg u) (neg v) (- r (len2 (- u r) (- v r)))))

; Fillets: a ball of radius r rolled along the edge where two shapes meet.
; - (fillet-union a b r angle) joins a and b and fills their concave edge
;   wherever the ball, rolled outside both, cannot reach (a closing).
; - (fillet-intersect a b r angle) intersects them and rounds their convex
;   edge with the ball rolled inside (an opening).
; - chamfer-union and chamfer-intersect (a b r) cut a flat bevel instead
;   (chamfer-union takes a cap as fillet-union does),
;   meeting each face where the other is r away.
; angle is the corner's opening in degrees: the air between the faces for
; a union, the material for an intersection. It is 180 less the angle
; between the faces' outward normals, 90 for a square corner. It may be a
; field, where the angle varies along the edge.
; Exact, inside and out, where a and b are exact distances to faces whose
; sections square to the edge are straight lines meeting at angle and run
; on past the corner: planes, a boss on a floor, a straight-edged corner
; extruded or revolved where one of the two runs past the other's end. Where
; both end in caps in one plane (two plates of one thickness, a rib flush
; with the top of the wall it meets) each reads distance to its cap's edge
; just above the caps, and the fillet adds a ridge up to r beyond them:
; give the caps' plane as cap, (fillet-union a b r angle cap), to fill only
; where cap is below 0, e.g. (- z 2.5) for caps at z = 2.5 (ink check warns
; where two filleted shapes end at the same height on an axis without one);
; or fillet the 2D section and extrude it.
; A curved section (a rib into a round boss) is off by up to about
; r^2 / (6 R) at a square corner, R the surface's radius across the edge.
; A point is filled only where corner-reach finds no ball of radius r,
; touching one face straight behind the point, that is clear of the other
; shape. So two faces that face the same way (a part buried in another
; near that one's far face, faces coplanar along a seam) are not read as a
; corner. Facing faces of a and b closer than about 0.6 r (at angle 90)
; are bridged, as a closing does.
; The edge is its own construction, named "fillet" or "chamfer", where the
; ball is the nearest thing. Elsewhere the result is min(a, b) (max(a, b)
; for an intersection), whose faces are a's and b's. r = 0 is no edge.
(fn fillet-union (a b r angle more ...)
  (let ((th (deg->rad (- 90 angle))) (c (neg (sin th))) (s (cos th))
        (u (- r a)) (v (- r b)) (w (/ (- v (* c u)) s))
        (g (neg (min (- u (* c v)) w))))
    (select (neg r)
      (select g
        (select (corner-fill (- (* 1e-6 r) (corner-reach a b r g)) more)
          (tag "fillet" (- (max r (min a b)) (len2 (max u (* c v)) (max w 0))) opaque)
          (min a b))
        (min a b))
      (min a b))))
(fn fillet-intersect (a b r angle) (neg (fillet-union (neg a) (neg b) r angle)))
; Where a corner's edge is filled (below 0): where corner-reach finds no
; ball clear of both, and, a cap given (fillet-union's, chamfer-union's last
; argument), below its plane.
(fn corner-fill (reach more) (if (== (len more) 0) reach (max reach (nth more 0))))
(fn chamfer-union (a b r more ...)
  (let ((sharp (min a b)) (cut (* (sqrt 0.5) (- (+ a b) r)))
        (g (neg (min (- r a) (- r b)))))
    (select (neg r)
      (select g
        (select (corner-fill (- (* 1e-6 r) (corner-reach a b r g)) more) (min (tag "chamfer" cut opaque) sharp) sharp)
        sharp)
      sharp)))
(fn chamfer-intersect (a b r) (neg (chamfer-union (neg a) (neg b) r)))
; > 0 where a corner of a and b with radius r may be filled at a point
; (builtin corner-reach: a condition-only predicate whose sign drives select
; in fillet-union / chamfer-union; evaluates a and b at the centres of the
; balls of radius r touching each face straight behind the point without
; copying them into the tape, and carries zero symbolic derivative). On a
; seam where a face of a is flush with a face of b it is exactly 0 just
; outside the flush face, so a corner is filled only where it is over a
; millionth of r, which rounding does not reach.
;
; Morphological opening by radius r: removes features too thin for a ball
; of radius r to fit inside (thin fins, specks) and rounds convex edges to
; radius r. Approximate, as redistance is: f's distance is sampled on cells
; of h, r/8 unless given as (opening f r h), coarser only where 8 million
; samples would not cover f. The ball rolled is a cell smaller than r, so a
; wall a little over 2r thick keeps its core rather than falling between
; samples. A shape with nothing thicker than about 2r opens to nothing,
; which redistance reports as an empty field. f must be bounded; open a 2D
; profile with (opening-2d f r). To check wall thickness use
; (min-thickness f > t): it measures by rays and leaves sharp edges alone.
(fn opening (f r more ...)
  (if (<= r 0) f
    (let ((h (if (> (len more) 0) (nth more 0) (opening-cell f r)))
          (q (- r (min h (* 0.5 r)))))
      (- (redistance (+ (redistance f (res h)) q) (res h)) q))))
; opening's cell for f and r: r/8, or the extent/128 redistance would choose
; if finer, never under 1e-4 of the extent, grown until 8 million samples
; cover f's box.
(fn opening-cell (f r)
  (let ((b (bounds f))
        (d (map (lambda (k) (- (nth (nth b 1) k) (nth (nth b 0) k))) (range 3)))
        (most (reduce max d))
        (samples (lambda (h) (fold (lambda (n x) (* n (+ (/ x h) 7))) 1 d))))
    (fold (lambda (h k) (if (> (samples h) 8e6) (* h 1.25) h))
          (max (min (/ r 8) (/ most 128)) (* most 1e-4)) (range 64))))
; Opening of a 2D profile f(x, y) by radius r (optionally its cell h): f made
; a slab whose faces are over 2r from z = 0, opened, and read at z = 0, where
; no ball reaches a face.
(fn opening-2d (f r more ...)
  (if (<= r 0) f
    (warp (apply opening (concat (vec (max f (- (abs z) (+ (* 2 r) 2))) r) more)) x y 0)))

; Hollow a shape: a wall of the given thickness centred on its surface,
; everything within half of it of the surface: the shape grown by half
; less the shape shrunk by half (offset-shape, which says where it can't build
; that exactly).
(fn shell (f thickness)
  (let ((h (* 0.5 thickness))) (max (offset-shape f h) (neg (offset-shape f (neg h))))))

; ---------------------------------------------------------------- appearance

; A body of pieces, each with its own finish: (component f color metallic
; roughness). For cs, a vec of components, paint-shape is their union and
; (paint cs i) is attribute i (1 color, 2 metallic, 3 roughness) of the
; piece the point is in, or nearest. E.g. (attr color (paint cs 1)).
(fn component (f color metallic roughness) (vec f color metallic roughness))
(fn paint-shape (cs) (reduce min (map (lambda (c) (nth c 0)) cs)))
(fn paint (cs i)
  (nth (fold (lambda (a c) (select (- (nth c 0) (nth a 0)) c a)) (nth cs 0) (slice cs 1)) i))
; A scalar field f (a height, a package's result) as an sRGB colour, from
; lo (dark blue) through cyan, green and yellow to hi (dark red), held
; beyond both. It is Turbo (Google, 2019), the usual simulation contour
; map, by its published degree-5 fit.
; (attr color (color-map z 0 50)) colours a part by height. The colour
; depends on f alone, so a viewer can draw a legend.
(fn color-map (f lo hi)
  (let ((s (clamp (/ (- f lo) (- hi lo)) 0 1)))
    (let ((poly (lambda (cs) (fold (lambda (a c) (+ (* a s) c)) 0 cs))))
      (vec (poly (vec 59.28637943 -152.94239396 132.13108234 -42.66032258 4.61539260 0.13572138))
           (poly (vec 2.82956604 4.27729857 -14.18503333 4.84296658 2.19418839 0.09140261))
           (poly (vec 27.34824973 -89.90310912 110.36276771 -60.58204836 12.64194608 0.10667330))))))

; ---------------------------------------------------------------- transforms of space (warps)

(fn move (f dx dy dz) (warp f (- x dx) (- y dy) (- z dz)))

; Turn a shape by deg about an axis through the origin, right-handed
; (counter-clockwise seen from the axis's + end), as at's rot-x/y/z do.
; 90 about x takes +y to +z, about y +z to +x, about z +x to +y.
(fn rotate-x (f deg)
  (let ((sc (sin-cos-deg deg)) (s (nth sc 0)) (c (nth sc 1)))
    (warp f x (+ (* c y) (* s z)) (- (* c z) (* s y)))))
(fn rotate-y (f deg)
  (let ((sc (sin-cos-deg deg)) (s (nth sc 0)) (c (nth sc 1)))
    (warp f (- (* c x) (* s z)) y (+ (* s x) (* c z)))))
(fn rotate-z (f deg)
  (let ((sc (sin-cos-deg deg)) (s (nth sc 0)) (c (nth sc 1)))
    (warp f (+ (* c x) (* s y)) (- (* c y) (* s x)) z)))

; Uniform scale by s about the origin. A negative s also reflects through
; the origin. s = 0 is degenerate: the field is 0 everywhere.
(fn scale (f s) (* (abs s) (warp f (/ x s) (/ y s) (/ z s))))

; Reflection across a plane through the origin (the shape flipped).
(fn mirror-x (f) (warp f (neg x) y z))
(fn mirror-y (f) (warp f x (neg y) z))
(fn mirror-z (f) (warp f x y (neg z)))
; A shape together with its reflection, the usual "mirror feature".
(fn mirror-union-x (f) (min f (mirror-x f)))
(fn mirror-union-y (f) (min f (mirror-y f)))
(fn mirror-union-z (f) (min f (mirror-z f)))
; Symmetric from the + side: the part at x >= 0 is kept and reflected onto
; x < 0, replacing what the shape had there. Exact and cheap.
; To keep both sides of an asymmetric shape use mirror-union.
(fn symmetric-x (f) (warp f (abs x) y z))
(fn symmetric-y (f) (warp f x (abs y) z))
(fn symmetric-z (f) (warp f x y (abs z)))

; Infinite repetition with period p: copies centred at 0, +-p, +-2p, ...
; The copy at the origin is the shape itself. Clip with a region to bound
; it. For n copies starting at the shape use pattern-linear.
(fn repeat-x (f p) (warp f (- (mod (+ x (* 0.5 p)) p) (* 0.5 p)) y z))
(fn repeat-y (f p) (warp f x (- (mod (+ y (* 0.5 p)) p) (* 0.5 p)) z))
(fn repeat-z (f p) (warp f x y (- (mod (+ z (* 0.5 p)) p) (* 0.5 p))))
; n copies, each (dx dy dz) on from the last, as pattern-linear makes but
; for the cost of one (a row of pins, holes or teeth). Each point is taken
; to its nearest copy along the step, copy 0 centred on the origin. So build
; f about the origin and move the row. An f off the origin along the step
; shows once, or not at all. If each copy is symmetric about its own plane
; square to the step, the field is pattern-linear's. Otherwise a copy
; beyond a point's cell is not seen.
(fn repeat-linear (f n dx dy dz)
  (let ((i (clamp (floor (+ 0.5 (/ (+ (* dx x) (* dy y) (* dz z)) (+ (square dx) (square dy) (square dz)))))
                  0 (- n 1))))
    (warp f (- x (* i dx)) (- y (* i dy)) (- z (* i dz)))))
; The angle (rad) from the nearest of n copies round the axis to a, the first
; copy at 0: -pi / n to pi / n. Counted in copies (s) through degrees, pi
; exact: across atan2's cut s moves by exactly n, so n of them fill the
; circle for every whole n, and a turn by 360 / n degrees is exactly a copy.
; A pitch of 2 pi / n is rounded: what (mod a pitch) draws is no copy of
; itself a tooth on, and its mesh is searched over every tooth in turn.
(fn from-copy (n a)
  (let ((s (/ (* n (rad->deg a)) 360))) (deg->rad (/ (* 360 (- s (floor (+ s 0.5)))) n))))
; n copies about the z axis for the cost of one (a toothed rim from one
; tooth). Each copy is the shape in its wedge, the wedge within 180/n
; degrees of +x, turned by multiples of 360/n. The shape beyond its wedge
; is never drawn but decides distances near the wedge's edges, so a
; feature that reaches into its neighbours' wedges should include them.
; For n copies of any shape at their own places use pattern-polar.
(fn repeat-polar (f n)
  (let ((a (from-copy n (atan2 y x)))
        (r (len2 x y)))
    (warp f (* r (cos a)) (* r (sin a)) z)))

; Twist about z by deg-per-mm degrees per mm of height. Not
; distance-preserving. Height and distance from the z axis are unchanged.
; Where ink cannot prove the result bounded, intersect with a containing
; shape such as a cylinder-z (`ink spec --section "Claims/Where analysis looks"`).
(fn twist-z (f deg-per-mm)
  (let ((a (deg->rad (* deg-per-mm z))))
    (warp f (+ (* (cos a) x) (* (sin a) y)) (- (* (cos a) y) (* (sin a) x)) z)))

; Extrude a 2D field g(x, y) along z between z0 and z1 (exact if g is).
; A cylinder between two heights is (extrude-z (circle-2d r) z0 z1), a ring
; (extrude-z (ring-2d ri ro) z0 z1), a box (extrude-z (rect-2d sx sy) z0 z1).
(fn extrude-z (g z0 z1)
  (emax g (- (abs (- z (* 0.5 (+ z0 z1)))) (* 0.5 (- z1 z0)))))
; The same along x and y (cyclic right-handed permutations of (x, y, z)):
; - extrude-x: 2D x -> world y, 2D y -> world z, extrude -> world x.
; - extrude-y: 2D x -> world z, 2D y -> world x, extrude -> world y.
;   Caution for extrude-y: 2D width (x) becomes vertical height (world z),
;   and 2D height (y) becomes horizontal width (world x). For an XZ cutout
;   with width along world x and height along world z, swap dimensions
;   `(rect-2d height width)` or use `(rotate-x (extrude-z g ...) 90)` (note
;   `rotate-x 90` maps extrusion +z to world -y, so symmetric `[-d, d]`
;   matches directly, or pass `(neg y1) (neg y0)` for `[y0, y1]`).
(fn extrude-x (g x0 x1) (warp (extrude-z g x0 x1) y z x))
(fn extrude-y (g y0 y1) (warp (extrude-z g y0 y1) z x y))
; Top edge (z1 ONLY; bottom z0 stays sharp) bevelled c at 45 degrees, or
; rounded to radius r: raised letters, a plate's top edge. For both ends or
; z0 only, use `extrude-z-chamfer-ends` (or mirror-z for z0 rounding). Exact
; where g is a distance inside (a polygon's, lettering's); a part of g
; thinner than 2c (2r) loses its top.
(fn extrude-z-chamfer (g z0 z1 c)
  (max (extrude-z g z0 z1) (* (sqrt 0.5) (+ g (- z (- z1 c))))))
(fn extrude-z-round (g z0 z1 r)
  (let ((a (+ g r)) (b (- z (- z1 r))))
    (max (- z0 z) (- (+ (len2 (max a 0) (max b 0)) (min (max a b) 0)) r))))
; Each end's edge bevelled its own: c0 at z0, c1 at z1, 0 (or less)
; disabling that end's bevel. A part printed on its
; z1 face bevels only the face you see: (extrude-z-chamfer-ends g z0 z1 1.5 0).
; c0 and c1 may be ranged or move with t. Both bevels trim independently;
; in an overlap, the wider bevel can reach the opposite end. With fixed
; end heights and widths and an exact distance profile g, the field is exact
; inside and may underestimate distance outside. Spatially varying widths
; have no distance guarantee.
(fn extrude-z-chamfer-ends (g z0 z1 c0 c1)
  (let ((h (sqrt 0.5)))
    (max (extrude-z g z0 z1)
         (* h (+ g (- z (- z1 (max c1 0)))))
         (* h (+ g (- (+ z0 (max c0 0)) z))))))

; A flat design wrapped round a cylinder of radius r about z: its x runs
; round the cylinder (the length along its surface at r, counter-clockwise
; from +x, so it reads left to right seen from outside), its y along z,
; and its z out of the surface. Text standing proud of a mug, a ring or a
; tube: (wrap-cylinder-z (extrude-z (lettering-2d L) 0 0.8) r); sunk into
; it: (extrude-z ... -0.8 0.1), subtracted. The design must lie within
; half a turn of x = 0 (|x| < pi r). Lengths across the surface stay true
; at r and stretch r'/r at radius r'; not a distance where r' is not r.
(fn wrap-cylinder-z (f r)
  (warp f (* r (atan2 y x)) z (- (len2 x y) r)))

; (revolve-z g), built in, turns a 2D profile g(x, y) about the z axis:
; profile x is the radius, y the height. A profile may start at x = 0: its
; edge on the axis is no surface, and the axis is inside where it touches.

; ---------------------------------------------------------------- basic fields (primitives)

(fn sphere (r) (lipschitz 1 (- (len3 x y z) r)))                ; exact

; Box of full sizes sx sy sz, centred on the origin. Exact.
(fn box (sx sy sz)
  (let ((qx (- (abs x) (* 0.5 sx)))
        (qy (- (abs y) (* 0.5 sy)))
        (qz (- (abs z) (* 0.5 sz))))
    (lipschitz 1 (emax qx qy qz))))

(fn rounded-box (sx sy sz r)
  (- (box (- sx (* 2 r)) (- sy (* 2 r)) (- sz (* 2 r))) r))

; Cylinder along z, radius r, full height h, centred. Exact.
(fn cylinder-z (r h)
  (let ((dr (- (len2 x y) r)) (dz (- (abs z) (* 0.5 h))))
    (lipschitz 1 (emax dr dz))))
(fn cylinder-x (r h) (warp (cylinder-z r h) y z x))
(fn cylinder-y (r h) (warp (cylinder-z r h) z x y))

; Torus about z. Exact for major >= minor (ring and horn tori). For a
; spindle torus (minor > major), inside near its axis the value only
; bounds the distance (1-Lipschitz: slope at most 1).
(fn torus-z (major minor) (lipschitz 1 (- (len2 (- (len2 x y) major) z) minor)))

; Cone or frustum along z with radius r0 at z0, r1 at z1. Ink check warns
; unless z0 < z1 and the slant length is finite. A radius may be 0. Exact, with
; slope at most 1 even with its constants rounded to floats, however long
; and thin the cone.
; In the radial section a, b are distances past the smaller and larger
; caps, u, v past their radii. Project onto the side's normal and tangent.
; At the large rim either adjacent face's projection past its end gives
; the corner distance. At the small rim both must go past, hence min.
; Inside (a <= 0), cap the tangent at a when u >= a. For u < a
; the other term, emax(a,u), already equals a. There we can relax
; the limit by a-u. Outside (a > 0) it is then at least c*a - s*u,
; so the two axes stay perpendicular even in a rounded tie at the cap.
(fn cone-z (r0 r1 z0 z1)
  (let ((dr (- r1 r0)) (dz (- z1 z0)) (slant-length (norm2-up dr dz))
        (s (/ (abs dr) slant-length)) (c (/ dz slant-length))
        (r (len2 x y)) (u (- r (min r0 r1))) (v (- r (max r0 r1)))
        (a (select dr (- z z1) (- z0 z))) (b (select dr (- z0 z) (- z z1)))
        (side (+ (* c u) (* s a)))
        (past-small (- (* c a) (* s u))) (past-large (+ (* c b) (* s v)))
        (limit (+ a (max 0 (- a u)))))
    (check (value (- z1 z0) > 0) (check (value slant-length < inf)
      (lipschitz 1 (max (slab-z z0 z1) (emax b v) (emax side past-large)
                        (min (emax a u) (emax side (min past-small limit)))))))))

; Capsule from (0 0 0) to (0 0 h) with radius r (h may be negative). Exact.
(fn capsule-z (h r) (lipschitz 1 (- (len3 x y (- z (clamp z (min 0 h) (max 0 h)))) r)))

; Half-space n . p < d. n need not be unit; the field is exact when it is.
; No slope promise: interval arithmetic already gives a linear field's
; slope exactly.
(fn half-space (nx ny nz d) (- (+ (* nx x) (* ny y) (* nz z)) d))
(fn slab-x (x0 x1) (max (- x0 x) (- x x1)))
(fn slab-y (y0 y1) (max (- y0 y) (- y y1)))
(fn slab-z (z0 z1) (max (- z0 z) (- z z1)))
; Axis-aligned box spanning [x0, x1] x [y0, y1] x [z0, z1] (endpoints in either order). Exact.
(fn box-bounds (x0 x1 y0 y1 z0 z1)
  (lipschitz 1 (emax (slab-x (min x0 x1) (max x0 x1))
                     (slab-y (min y0 y1) (max y0 y1))
                     (slab-z (min z0 z1) (max z0 z1)))))
; Axis-aligned cylinders of radius r spanning [a0, a1] at the given cross-axis centre. Exact.
(fn rod-x (r x0 x1 yc zc) (move (cylinder-x r (abs (- x1 x0))) (* 0.5 (+ x0 x1)) yc zc))
(fn rod-y (r y0 y1 xc zc) (move (cylinder-y r (abs (- y1 y0))) xc (* 0.5 (+ y0 y1)) zc))
(fn rod-z (r z0 z1 xc yc) (move (cylinder-z r (abs (- z1 z0))) xc yc (* 0.5 (+ z0 z1))))


; 2D fields in (x, y), for extrude-z and revolve-z.
(fn circle-2d (r) (lipschitz 1 (- (len2 x y) r)))
(fn rect-2d (sx sy)
  (let ((qx (- (abs x) (* 0.5 sx))) (qy (- (abs y) (* 0.5 sy))))
    (lipschitz 1 (emax qx qy))))
(fn rounded-rect-2d (sx sy r) (- (rect-2d (- sx (* 2 r)) (- sy (* 2 r))) r))
; Ring (annulus) between radii ri and ro (0 < ri < ro), centred. Exact.
(fn ring-2d (ri ro) (lipschitz 1 (max (- (len2 x y) ro) (- ri (len2 x y)))))
; Regular hexagon s across flats (a nut, a hex shaft or key), centred, its
; flats facing +-x and its corners on the y axis. Exact.
(fn hexagon-2d (s)
  (let ((h (* 0.5 s)) (a (/ h (sqrt 3))) (k (* 0.5 (sqrt 3)))
        (p (vec (abs x) (abs y))))
    (lipschitz 1 (max (corner-distance-at p (vec h a) (vec 0 -1) (vec (neg k) 0.5))
                      (corner-distance-at p (vec 0 (* 2 a)) (vec k -0.5) (vec (neg k) -0.5))))))

; Signed distance in the plane from point p to the convex wedge at corner
; c between edge directions e1 and e2, at an angle between 0 and 180
; degrees. Exact, with slope at most 1 even with its constants rounded to
; floats. A convex profile's distance is the largest of its corners'
; (hexagon-2d). An obtuse wedge whose cosine is within
; 2e-15 m^2 / (|e1| |e2|) of 0, m the longer edge's length, is taken as
; acute.
(fn corner-distance-at (p c e1 e2)
  (let ((v (- p c))
        (cr (cross2 e1 e2)) (cs (dot e1 e2))
        (s (/ cr (abs cr)))
        (n1 (* (neg s) (vec (neg (nth e1 1)) (nth e1 0))))
        (n2 (* s (vec (neg (nth e2 1)) (nth e2 0))))
        (g1 (neg (dot v e1))) (g2 (neg (dot v e2)))
        (h1 (dot v n1)) (h2 (dot v n2))
        (m (max (norm2-up (nth e1 0) (nth e1 1)) (norm2-up (nth e2 0) (nth e2 1))))
        (err (* 2e-15 m m))
        (k (max 1 (* (/ (+ (abs cr) err) (- (neg cs) err)) (+ 1 2e-15))))
        (acute (max (emax g1 h1) (emax g2 h2)))
        (obtuse (max h1 h2 (min (emax (min g1 (* k h1)) h1) (emax (min g2 (* k h2)) h2)))))
    (/ (select (+ cs err) obtuse acute) m)))

; |(a, b)| of two numbers, rounded up, at every scale: a field divided by
; it has slope at most 1 even with its constants rounded to floats. 0
; gives the smallest float. An infinite a or b, or a length past the
; largest float, gives inf.
(fn norm2-up (a b)
  (let ((m (max (abs a) (abs b))) (n (max m 5e-324))
        (big (select (- m 1e-290) 1.0715086071862673e301 1)))
    (select (- m 1.7976931348623157e308)
      (+ (/ (* (* m big) (len2 (/ a n) (/ b n)) (+ 1 2e-15)) big) 5e-324) inf)))

;; ---------------------------------------------------------------- vectors
;
; A vector is a (vec ...) of fields. Arithmetic is element-wise, so
; (- p a), (* v 2) and (+ a b) work on points.

(def here (vec x y z))          ; the evaluation point
(def here2 (vec x y))           ; the same in the xy plane, for 2D profiles
(fn dot (a b) (reduce + (* a b)))
(fn norm (a) (sqrt (dot a a)))
(fn cross (a b)
  (vec (- (* (nth a 1) (nth b 2)) (* (nth a 2) (nth b 1)))
       (- (* (nth a 2) (nth b 0)) (* (nth a 0) (nth b 2)))
       (- (* (nth a 0) (nth b 1)) (* (nth a 1) (nth b 0)))))
(fn cross2 (a b) (- (* (nth a 0) (nth b 1)) (* (nth a 1) (nth b 0))))
(fn distance (a b) (norm (- a b)))

;; ---------------------------------------------------------------- curves
;
; A curve is a list of points: (vec u v) for profiles, (vec x y z) for paths.

; Exact distance from point p to segment a-b, a point where they are one.
(fn segment-distance-at (p a b)
  (let ((pa (- p a)) (ba (- b a)) (l2 (dot ba ba)))
    (norm (- pa (* ba (clamp (/ (dot pa ba) (select (neg l2) l2 1)) 0 1))))))

; Exact distance to an open polyline, in 3D or in the xy plane (-2d).
(fn polyline-distance-at (p pts) (reduce min (map (lambda (a b) (segment-distance-at p a b)) (slice pts 0 -1) (slice pts 1))))
(fn polyline-distance (pts) (polyline-distance-at here pts))
(fn polyline-distance-2d (pts) (polyline-distance-at here2 pts))

; Close a point list into a loop (repeat the first point at the end).
(fn closed (pts) (concat pts (slice pts 0 1)))

; (polygon pts), built in, is a closed xy profile of lines and arcs
; (ink spec --section curves): exact along its edges and a bound past its
; corners, so offsets mitre them.

; A polygon of corners pts (vec u v), exact distance outside, so an outward
; offset rounds convex corners: (- (polygon-distance pts) r). Its sign, and
; its value inside (a bound), are polygon's. Each edge costs a segment
; distance, not a half-plane. A corner with a bulge or rounding (a third or
; fourth number not 0) is refused.
; It makes no slope promise: where inside meets outside the field may jump
; by rounding error. Proofs bound its slope by interval arithmetic, and cells
; straddling a jump get no bound.
(fn polygon-distance (pts)
  (let ((p (polygon pts))
        (q (map (lambda (a) (vec (nth a 0) (nth a 1))) pts))
        (d (reduce min (map (lambda (a b) (segment-distance-at here2 a b)) q (concat (slice q 1) (slice q 0 1)))))
        (curved (reduce max (map (lambda (a) (max (if (> (len a) 2) (abs (nth a 2)) 0) (if (> (len a) 3) (abs (nth a 3)) 0))) pts))))
    (if (> curved 0)
      (error "polygon-distance takes corners (vec u v), its edges straight: a corner with a bulge or a rounding (a third or fourth number not 0) is not its profile. Round convex corners by an outward offset, (- (polygon-distance pts) r), or use (polygon pts)")
      (select p p d))))

(fn regular-polygon-points (n r) (map (lambda (i) (vec (* r (cos (/ (* 2 pi i) n))) (* r (sin (/ (* 2 pi i) n))))) (range n)))

; Cubic Bezier: the point at parameter s, and n segments' points along it.
(fn bezier3 (p0 p1 p2 p3 s)
  (let ((u (- 1 s)))
    (+ (* p0 (* u u u)) (* p1 (* 3 u u s)) (* p2 (* 3 u s s)) (* p3 (* s s s)))))
(fn bezier3-points (p0 p1 p2 p3 n) (map (lambda (s) (bezier3 p0 p1 p2 p3 s)) (linspace 0 1 (+ n 1))))

; A smooth curve through all the points, 2D or 3D (Catmull-Rom), with
; per-seg segments between consecutive points.
(fn catmull-rom (p0 p1 p2 p3 s)
  (* 0.5 (+ (* 2 p1) (* (- p2 p0) s)
            (* (+ (* 2 p0) (* -5 p1) (* 4 p2) (neg p3)) (* s s))
            (* (+ (neg p0) (* 3 p1) (* -3 p2) p3) (* s s s)))))
(fn spline-points (pts per-seg)
  (let ((last (- (len pts) 1)))
    (concat
      (flatten
        (map (lambda (i)
               (let ((p0 (nth pts (max 0 (- i 1)))) (p1 (nth pts i))
                     (p2 (nth pts (+ i 1))) (p3 (nth pts (min last (+ i 2)))))
                 (map (lambda (s) (catmull-rom p0 p1 p2 p3 s)) (slice (linspace 0 1 (+ per-seg 1)) 0 -1))))
             (range last)))
      (slice pts -1))))

; Helix points about z: radius r, pitch per turn, turns, n segments.
(fn helix-points (r pitch turns n)
  (map (lambda (s) (let ((a (* 2 pi turns s))) (vec (* r (cos a)) (* r (sin a)) (* pitch turns s))))
       (linspace 0 1 (+ n 1))))

;; ---------------------------------------------------------------- sweeps and lofts

;; Every sweep checks that its path is at least as thick as its section
;; reaches (check, path-thickness). A path turning tighter, or running
;; through itself, makes a self-overlapping body; ink check says where.
;; Build path-following bodies on these, or state the same check.

; A solid rod of radius r along a path, round ends. Exact outside; inside
; a bend, where segments' rods overlap, a 1-Lipschitz bound (slope at most
; 1, smaller than the distance in magnitude).
(fn tube (pts r) (check (path-thickness pts >= r) (- (polyline-distance pts) r)))

; A hollow pipe along a path: outer radius, wall thickness. Ends are cut
; flat, square to the path; a loop has none (by-nearest-segment). Exact on
; a straight path; at a bend's round joint, a 1-Lipschitz bound.
(fn pipe (pts outer-r wall)
  (let ((last (- (len pts) 2)) (mid (- outer-r (* 0.5 wall))) (closes (path-closes pts)))
    (check (path-thickness pts >= outer-r) (by-nearest-segment pts
      (lambda (i a b)
        (let ((pa (- here a)) (ba (- b a)) (tn (unit ba))
              (u (/ (dot pa ba) (dot ba ba)))
              (u (select (if (== i 0) closes -1) (max u 0) u))
              (u (select (if (== i last) closes -1) (min u 1) u))
              (wall-d (- (abs (- (norm (- pa (* ba u))) mid)) (* 0.5 wall)))
              (cuts (concat (if (== i 0) (vec (neg (dot pa tn))) (vec)) (if (== i last) (vec (dot (- here b) tn)) (vec)))))
          (if (== (len cuts) 0) wall-d (select closes wall-d (emax wall-d (reduce max cuts))))))))))

; Frames along a 3D polyline that twist as little as possible
; (rotation-minimising), one per segment at its start: z along it, x the
; normal (`up` picks the first), y the binormal. Carried round a loop
; (path-closes) they come back turned about the tangent; that turn is
; spread along the loop by length, so they close. They are (at ...)
; frames: (place f F) puts f there, (get F "z") is the tangent.
(fn path-frames (pts up)
  (map (lambda (r) (axes (origin (nth r 0)) (x (nth r 2)) (z (nth r 1)))) (path-rmf pts up)))
; path-frames as vectors: (vec origin tangent normal binormal turn) per
; segment, turn the radians its frame turns on along it (a loop's share of
; its closing turn; 0 on an open path).
(fn path-rmf (pts up)
  (let ((tans (map (lambda (a b) (unit (- b a))) (slice pts 0 -1) (slice pts 1)))
        (n0 (unit (cross (cross (nth tans 0) up) (nth tans 0))))
        (rmf (fold (lambda (acc t1)
                     (let ((prev (nth acc -1)))
                       (concat acc (vec (vec t1 (rmf-step (nth prev 0) (nth prev 1) t1))))))
                   (vec (vec (nth tans 0) n0))
                   (slice tans 1)))
        (lens (map (lambda (a b) (norm (- b a))) (slice pts 0 -1) (slice pts 1)))
        (total (reduce + lens))
        (starts (fold (lambda (acc l) (concat acc (vec (+ (nth acc -1) l)))) (vec 0) (slice lens 0 -1)))
        ; The last frame carried on to the first tangent, and the turn
        ; about it to the first frame (below 1e-12, rounding: none).
        (back (rmf-step (nth (nth rmf -1) 0) (nth (nth rmf -1) 1) (nth tans 0)))
        (turn (select (path-closes pts) (atan2 (dot (cross back n0) (nth tans 0)) (dot back n0)) 0))
        (turn (select (- (abs turn) 1e-12) 0 turn)))
    (map (lambda (o f s l)
           (let ((a (* turn (/ s total))) (tn (nth f 0)) (n (nth f 1)) (b (cross (nth f 0) (nth f 1))))
             (vec o tn (+ (* n (cos a)) (* b (sin a))) (- (* b (cos a)) (* n (sin a))) (* turn (/ l total)))))
         (slice pts 0 -1) rmf starts lens)))

; Where `here` lies in the section of segment i (a to b) of a path with
; path-rmf's `frames`: its frame's x and y, turned on by the frame's turn as
; here goes from the mitre at a to the mitre at b (the planes bisecting the
; joints), so neighbouring sections meet on their mitre.
(fn path-section-xy (frames i a b)
  (let ((f (nth frames i)) (q (- here a))
        (ta (+ (nth (nth frames (- i 1)) 1) (nth f 1)))
        (tb (+ (nth f 1) (nth (nth frames (if (== i (- (len frames) 1)) 0 (+ i 1))) 1)))
        (da (/ (dot q ta) (max (norm ta) 1e-9)))
        (db (/ (dot (- b here) tb) (max (norm tb) 1e-9)))
        (th (* (nth f 4) (clamp (/ da (max (+ da db) (* 1e-9 (norm (- b a))))) 0 1)))
        (u (dot q (nth f 2))) (v (dot q (nth f 3))))
    (vec (+ (* u (cos th)) (* v (sin th))) (- (* v (cos th)) (* u (sin th))))))

; Parallel transport: normal r0 turned by the rotation taking tangent t0 to
; t1. Parallel tangents leave r0 as it is.
(fn rmf-step (t0 r0 t1)
  (let ((c (cross t0 t1)) (cs (dot t0 t1)))
    (+ (* r0 cs) (cross c r0) (* c (/ (dot c r0) (+ 1 cs))))))

; Negative on a loop: a path whose first and last points are within 1e-9
; mm. A loop has no ends; its last segment joins its first as any two do.
; A number, for select, so a params-shaped path is not fixed at load time.
(fn path-closes (pts) (- (norm (- (nth pts -1) (nth pts 0))) 1e-9))

; The value of the path's nearest segment: (per-seg i a b) is the field
; where segment i, a to b, is nearest. An open path's end segments are cut
; flat; on a loop the last segment precedes the first (path-closes).
; Neighbouring segments meet at the plane bisecting their joint (a mitre),
; outside the joint too. Interval bounds skip segments far from the point,
; so evaluation stays local.
(fn by-nearest-segment (pts per-seg)
  (let ((last (- (len pts) 2))
        (closes (path-closes pts))
        (tans (map (lambda (a b) (unit (- b a))) (slice pts 0 -1) (slice pts 1)))
        (pieces (map (lambda (i a b)
                       (let ((tn (nth tans i))
                             (v (per-seg i a b))
                             (before (max 0 (neg (dot (- here a) (+ (nth tans (- i 1)) tn)))))
                             (after (max 0 (dot (- here b) (+ tn (nth tans (if (== i last) 0 (+ i 1)))))))
                             ; An open path's ends are cut flat, not mitred.
                             (v (if (== i 0) (select closes v (max v (neg (dot (- here a) tn)))) v))
                             (v (if (== i last) (select closes v (max v (dot (- here b) tn))) v))
                             (before (if (== i 0) (select closes before 0) before))
                             (after (if (== i last) (select closes after 0) after)))
                         (vec (+ (segment-distance-at here a b) (+ before after)) v)))
                     (range (+ last 1)) (slice pts 0 -1) (slice pts 1))))
    (nth (reduce (lambda (a b) (select (- (nth a 0) (nth b 0)) a b)) pieces) 1)))

; Sweep a 2D profile (a field in x, y) along a 3D polyline: its x follows
; the rotation-minimising frame's normal, its y the binormal (path-frames:
; on a loop they turn along each segment by its share of the closing turn,
; from mitre to mitre). Joints are mitred, a sharp mitre's outer corner
; rounded at the profile's reach (as in tube and pipe). Ends are flat; a
; loop has none. Along a straight run the field is the profile's (exact if
; it is and its frame does not turn); past the flat ends' rims, a bound.
; Sample curves finely.
; How far a section reaches across a path's bends: for a path in the plane
; square to up, its extent along its second axis (the one in that plane; the
; first follows up), else its reach.
(fn sweep-across (profile pts up reach)
  (let ((h0 (dot (nth pts 0) up))
        (off (reduce max (map (lambda (p) (abs (- (dot p up) h0))) pts)))
        (box (bounds (max profile (- (abs z) 1)))))
    (if (<= off (* 1e-9 (+ 1 (abs h0)))) (max (abs (nth (nth box 0) 1)) (abs (nth (nth box 1) 1))) reach)))
(fn sweep (profile pts up)
  (let ((frames (path-rmf pts up))
        (reach (profile-reach profile)))
    (check (path-thickness pts >= (sweep-across profile pts up reach)) (by-nearest-segment pts
      (lambda (i a b)
        (let ((xy (path-section-xy frames i a b)))
          (max (warp profile (nth xy 0) (nth xy 1) 0)
               (- (segment-distance-at here a b) reach))))))))

; Sweep a section that varies along the path. (section s) is the 2D profile
; at s, the fraction of the path's length (0 start, 1 end): it can scale,
; round, twist or morph. Frames, mitres and ends are as in sweep.
; Any field of s works, but s must not be used at load time (in bounds or
; if). A size that reads s drops primitives' slope promises (std's header):
; proofs bound the sweep's slope by interval arithmetic.
; All sections must be proven bounded at once. If ink cannot establish
; their reach, intersect with a containing shape, (max (circle-2d R) ...).
(fn sweep-varying (section pts up)
  (let ((frames (path-rmf pts up))
        (lens (map (lambda (a b) (norm (- b a))) (slice pts 0 -1) (slice pts 1)))
        (starts (fold (lambda (acc l) (concat acc (vec (+ (nth acc -1) l)))) (vec 0) (slice lens 0 -1)))
        (total (reduce + lens))
        ; The reach of every section: s = (z + 1) / 2 over z in [-1, 1].
        (reach (profile-reach (warp (section z) x y (* 0.5 (+ z 1))))))
    (check (path-thickness pts >= reach) (by-nearest-segment pts
      (lambda (i a b)
        (let ((f (nth frames i)) (q (- here a)) (xy (path-section-xy frames i a b))
              (s (clamp (/ (+ (nth starts i) (dot q (nth f 1))) total) 0 1)))
          (max (warp (section z) (nth xy 0) (nth xy 1) s)
               (- (segment-distance-at here a b) reach))))))))


; Loft from 2D profile g0 at z0 to g1 at z1 (fields in x, y), blending
; the two signed fields linearly in place. Not an exact distance. Because it
; interpolates field values directly without shifting centres, profiles with
; offset centres or disjoint footprints pinch at mid-height; keep profiles
; overlapping or use `sweep` / `sweep-varying` along a path.
(fn loft-z (g0 g1 z0 z1)
  (max (blend g0 g1 (clamp (/ (- z z0) (- z1 z0)) 0 1)) (slab-z z0 z1)))

;; ---------------------------------------------------------------- paths of lines and arcs (belts, chains, cables)
;
; Lines and circular arcs end to end in 3D, each tangent to the next: a path
; a belt, chain or cable moves along. Its pieces may read t (a belt round a
; moving carriage). Station s is mm along it from its start. Belts and
; chains on paths: below (belts and chains).
;   (path-line a b)              from point a to point b
;   (path-arc c u r f sweep)     about centre c and unit axis u, radius r,
;                                from c + r f (f a unit vector square to u),
;                                sweep radians, right-handed about u
;   (path-arc c u r f sweep rho) ... with rho mm of station per radian, not
;                                r: a chain on an n-tooth sprocket advances
;                                n pitch / 2 pi per radian, though its pins
;                                sit on the larger pitch circle
;                                (roller-chain-path)
;   (path-helix c u r f sweep climb)  the same circle, climbing climb mm
;                                along u per radian: a flat ribbon's middle
;                                round a fold (routed cables)
;   (path pieces up)             an open path; (path-loop pieces up) a closed
;                                one, its stations wrapping round its length
;   (path-length P)              mm
;   (path-at P s)                the frame at station s: origin on the path,
;                                x along it, y = z cross x, z up (a planar
;                                path's normal) made square to the path at
;                                its start and turned with it about each
;                                arc's axis
;   (path-point P s)             its origin, as a vec
;   (path-link-at P s len)       a rigid link's frame from station s to
;                                s + len (a chain link, a tread): origin at
;                                the point at s, x along the chord to the
;                                point at s + len, z as at s + len / 2
; Past an open path's ends its first and last pieces run on. up must be
; known when the model loads. ink check reports pieces that do not join end
; to end and tangent; round a corner with an arc. The frame moves without
; jumps as s changes; a loop's wrap jumps in s, not in the frame.
; A piece is (vec kind length ...): 0 line (a b), 1 arc (c u r f sweep rho),
; 2 helix (c u r f sweep climb).
(fn path-line (a b)
  (let ((z0 (* 0 (+ (nth a 0) (nth a 1) (nth a 2) (nth b 0) (nth b 1) (nth b 2))))
        (zv (vec z0 z0 z0)) (pa (+ a zv)) (pb (+ b zv)))
    (vec 0 (norm (- pb pa)) pa pb)))
(fn path-arc (c u r f sweep rest ...)
  (let ((rho (if (== (len rest) 0) r (nth rest 0))))
    (vec 1 (* rho (abs sweep)) c u r f sweep rho)))
(fn path-helix (c u r f sweep climb) (vec 2 (* (len2 r climb) (abs sweep)) c u r f sweep climb))
; Where a piece starts, how far from there it is u mm along it, and its tangent there.
(fn path-piece-start (p) (path-piece "start" p))
(fn path-piece-move (p u) (path-piece "move" p u))
(fn path-piece-tangent (p u) (path-piece "tangent" p u))
; The pieces as a path, each to start where the one before ends and go on its way.
(fn path-of (pieces up closed)
  (let ((j (path-piece "joints" pieces closed)))
    (check (value (nth j 0) < 1e-6)
      (check (value (nth j 1) < 1e-6)
        (vec pieces (unit up) closed (nth j 2) (nth j 3))))))
(fn path (pieces up) (path-of pieces up 0))
(fn path-loop (pieces up) (path-of pieces up 1))
(fn path-length (P) (nth P 4))
; How far station s is along piece i, clamped to the piece, except where
; an open path's first and last pieces run on.
(fn path-along (P i s)
  (let ((pieces (nth P 0)) (u (- s (nth (nth P 3) i))) (open (== (nth P 2) 0)))
    (if (* open (== i 0))
      (if (== (len pieces) 1) u (min u (nth (nth pieces i) 1)))
      (if (* open (== i (- (len pieces) 1))) (max u 0) (clamp u 0 (nth (nth pieces i) 1))))))
(fn path-station (P s) (if (== (nth P 2) 1) (mod s (nth P 4)) s))
(fn path-point (P s)
  (let ((pieces (nth P 0)) (s (path-station P s)))
    (fold (lambda (acc i) (+ acc (path-piece-move (nth pieces i) (path-along P i s))))
          (path-piece-start (nth pieces 0)) (range (len pieces)))))
; A frame with z along up (a unit vector, known when the model loads).
(fn path-up-frame (up)
  (let ((ax (cross (vec 0 0 1) up)) (sn (norm ax)))
    (if (< sn 1e-12)
      (if (> (nth up 2) 0) (at) (at (rot-x 180)))
      (at (rot (nth ax 0) (nth ax 1) (nth ax 2) (* (/ 180 pi) (atan2 sn (nth up 2))))))))
(fn path-at (P s)
  (let ((pieces (nth P 0)) (s (path-station P s)) (up (nth P 1))
        (t0 (path-piece-tangent (nth pieces 0) 0)) (base (path-up-frame up))
        (a (dot t0 (get base "x"))) (b (dot t0 (get base "y"))) (h (dot t0 up))
        (o (path-point P s))
        ; the frame at the start, turned about each arc's axis by the part
        ; of the arc before s
        (turns (fold (lambda (acc i)
                       (let ((p (nth pieces i)))
                         (if (== (nth p 0) 0) acc
                           (let ((u (nth p 3)))
                             (concat acc (vec (at (rot (nth u 0) (nth u 1) (nth u 2) (* (/ 180 pi) (/ (* (path-along P i s) (nth p 6)) (nth p 1)))))))))))
                     (vec) (range (len pieces)))))
    (at (fold (lambda (f g) (at f g))
              (at (rot-y (neg (* (/ 180 pi) (atan2 h (len2 a b))))) (rot-z (* (/ 180 pi) (atan2 b a))) base)
              turns)
        (move (nth o 0) (nth o 1) (nth o 2)))))
(fn path-link-at (P s len)
  (let ((m (path-at P (+ s (* 0.5 len)))) (a (path-point P s)) (ch (- (path-point P (+ s len)) a))
        (d (- a (get m "origin"))))
    (at (rot-z (* (/ 180 pi) (atan2 (dot ch (get m "y")) (dot ch (get m "x"))))) m (move (nth d 0) (nth d 1) (nth d 2)))))

; Fields along a planar path, one in a plane square to its up (a belt, a
; track). Near the path a point has path coordinates: station s, offset n
; across (along the frame's y, up cross the tangent: left of travel) and
; height w along up. Each piece gives them in its region, between the lines
; through its ends square to it; its line or circle runs on past its ends.
; A field made of them is a union of one term per piece, read from its
; piece's coordinates, numbers and start station alone. Each term is cut at
; an open path's ends (its first piece at station 0, its last at its
; length; a line there is cut flat) and bounded by its piece's box (a
; line's ends, an arc's whole circle) grown by the term's reach.
;   (path-sweep SECTION P)     SECTION (a 2D profile: x across, y up) carried
;                              along P, bent with it: a band, a hose
;   (path-repeat F P PITCH SHIFT)  F (a 2D profile in the path's plane: x
;                              along, y across, symmetric about x = 0) placed
;                              whole, upright and unbent, at every station
;                              k PITCH + SHIFT: a belt's teeth, a track's
;                              cleats. F must reach under half a pitch along
;                              the path from its station (round an arc, at
;                              its radius).
;   (path-pieces P PER REACH)  the union of (PER c i), piece i's term at its
;                              coordinates c, cut and bounded so; REACH is
;                              how far a term reaches from its piece
;   (path-sweep-at SECTION c [PIECE]), (path-repeat-at R P i c) with R
;   from (path-features F PITCH SHIFT). Pass the piece to limit the seam
;   near a bend's axis. Without it the overlap stays fixed at 0.2 mm.
;   To make a belt's band and teeth reading each piece once:
;     (path-pieces P (lambda (c i) (min (path-sweep-at S c (nth (nth P 0) i)) (path-repeat-at R P i c))) reach)
; Piece i's (vec s n w out) at here, out <= 0 in its region. An open path's
; first and last lines are not clipped at its ends. Use pad = 1 for a
; region that will be grown past the ends, as in path-pieces.
(fn path-piece-coords (P i pad ...)
  (let ((p (nth (nth P 0) i)) (up (nth P 1)) (s0 (nth (nth P 3) i))
        (open (== (nth P 2) 0)) (n (len (nth P 0))))
    (if (== (nth p 0) 0)
      (let ((a (nth p 2)) (L (nth p 1)) (tn (/ (- (nth p 3) a) L)) (q (- here a)) (along (dot q tn))
            (cuts (concat (if (* open (== i 0)) (vec) (vec (neg along))) (if (* open (== i (- n 1))) (vec) (vec (- along L))))))
        (vec (+ s0 along) (dot q (cross up tn)) (dot q up) (if (== (len cuts) 0) -1 (reduce max cuts))))
      (let ((q (- here (nth p 2))) (u (nth p 3)) (sweep (nth p 6)) (sense (/ sweep (abs sweep)))
            (h (* 0.5 (abs sweep)))
            (mid (+ (* (nth p 5) (cos (* 0.5 sweep))) (* (cross u (nth p 5)) (sin (* 0.5 sweep)))))
            (side (cross u mid))
            ; the angle about u from the arc's middle; atan2's cut is opposite
            (a (atan2 (dot q side) (dot q mid)))
            (h1 (+ (* (neg (sin h)) (dot q mid)) (* (cos h) (dot q side))))
            (h2 (- (* (neg (sin h)) (dot q mid)) (* (cos h) (dot q side))))
            ; A short arc lies ahead of the centre. Growing just the end
            ; planes can reach the far side. Unpadded ribbons need no guard.
            (short (max h1 h2))
            (grow (if (== (len pad) 0) 0 (nth pad 0))))
        (vec (+ s0 (* (nth p 7) (+ h (* sense a))))
             (* sense (dot u up) (- (nth p 4) (len2 (dot q mid) (dot q side))))
             (dot q up)
             (select (- h (* 0.5 pi)) (if grow (max (neg (dot q mid)) short) short) (min h1 h2)))))))
(fn path-pieces (P per reach)
  (let ((pieces (nth P 0)) (n (len pieces)) (open (== (nth P 2) 0)))
    (reduce min (map (lambda (i)
      (let ((p (nth pieces i)) (c (path-piece-coords P i 1))
            (ends (if (== (nth p 0) 0) (vec (nth p 2) (nth p 3)) (vec (- (nth p 2) (nth p 4)) (+ (nth p 2) (nth p 4)))))
            (lo (- (map min (nth ends 0) (nth ends 1)) reach)) (hi (+ (map max (nth ends 0) (nth ends 1)) reach)))
        (max (per c i) (reduce max (concat (- lo here) (- here hi)))
             (if (* open (== i 0)) (neg (nth c 0)) -1e9)
             (if (* open (== i (- n 1))) (- (nth c 0) (nth (nth P 3) i) (nth p 1)) -1e9))))
      (range n)))))
; A section's term, clipped to its piece's region grown 0.2 mm so no crack
; shows where pieces join (a line parts from its tangent arc there by
; 0.2^2 / 2 r: microns).
; On an arc the overlap must stay local even where the section runs
; close to the axis. Limit it to half the distance from the axis, so it
; reaches at most 30 degrees past either end. Divide by the sum of the
; slopes to keep a distance bound. A line needs only the flat cut.
(fn path-sweep-at (S c p ...)
  (let ((out (nth c 3)) (cut (- out 0.2)))
    (max (warp S (nth c 1) (nth c 2) z)
         (if (== (len p) 0) cut
           (let ((piece (nth p 0)))
             (if (== (nth piece 0) 0) cut
               (max cut (/ (- (* 2 out) (norm (cross (nth piece 3) (- here (nth piece 2))))) 3))))))))
(fn path-sweep (S P) (path-pieces P (lambda (c i) (path-sweep-at S c (nth (nth P 0) i))) (profile-reach S)))
; Each piece places the features whose stations lie on it, turned with the
; path, unbent, and owns them out to the midpoints to their neighbours (an
; open path's end pieces to its ends, where features are cut). So a feature
; overhanging its piece's end (a belt tooth across a tangent point) stays
; whole.
(fn path-features (feature pitch shift)
  ; With shift >= 0, integral pitch >= 1 and shift + pitch <= 2^52, floor
  ; picks the right multiple and its product is exact (exact_integer_remainder).
  (let ((box (bounds (max feature (- (abs z) 1))))
        (safe (min (>= pitch 1) (== pitch (floor pitch)) (>= shift 0) (<= shift (- 4503599627370496 pitch))))
        (phase (select (neg safe) (mod shift pitch) shift)))
    (vec feature pitch phase (nth (nth box 0) 1) (nth (nth box 1) 1))))
(fn path-repeat-at (R P i c) (path-repeat-cuts R P i c (vec)))
(fn path-repeat-cuts (R P i c cuts)
  (let ((feature (nth R 0)) (pitch (nth R 1)) (shift (nth R 2)) (lo (nth R 3)) (hi (nth R 4))
        (pieces (nth P 0)) (n (len pieces)) (open (== (nth P 2) 0)) (up (nth P 1))
        (p (nth pieces i)) (s (nth c 0)) (s0 (nth (nth P 3) i))
        ; the midpoint before the first feature at or past station s
        (gap (lambda (s) (- (+ shift (* pitch (neg (floor (/ (- shift s) pitch))))) (* 0.5 pitch))))
        ; how far along the path from the nearest feature: 0 at one, half a
        ; pitch between; continuous, so the kernel bounds its slope
        (from (- (* 0.5 pitch) (abs (- (mod (- s shift) pitch) (* 0.5 pitch)))))
        (local (if (== (nth p 0) 0)
                 (vec from (nth c 1))
                 (let ((d (* (/ (nth p 6) (abs (nth p 6))) (dot (nth p 3) up))) (r (nth p 4))
                       (rho (- r (* d (nth c 1)))) (al (/ from (nth p 7))))
                   (vec (* rho (sin al)) (* d (- r (* rho (cos al)))))))))
    (max (warp feature (nth local 0) (nth local 1) z) (- lo (nth local 1)) (- (nth local 1) hi)
         ; owned features, cut only within a pitch of the piece's ends
         (min (max (if (* open (== i 0)) -1 (- (if (== (len cuts) 0) (gap s0) (nth cuts 0)) s))
                   (if (* open (== i (- n 1))) -1 (- s (if (== (len cuts) 0) (gap (+ s0 (nth p 1))) (nth cuts 1)))))
              (+ (nth c 3) pitch))
         (- (nth c 3) (* 0.5 pitch)))))
(fn path-repeat (feature P pitch shift)
  (let ((R (path-features feature pitch shift)))
    (path-pieces P (lambda (c i) (path-repeat-at R P i c)) (profile-reach feature))))

; A body that is a profile carried along a path (a belt, a cable, a hose):
; (attr carried (carried PROFILE P LENGTH SHIFT)) says its shape is
; PROFILE, a solid in material coordinates (x the station along the
; material, 0 to LENGTH; y and z across, along the frame's y and z), with
; material station m at path station m + SHIFT. SHIFT may read t (a loop
; circulating). The shape stays the body's field; this lets a viewer bend
; one mesh of the profile along the path at every moment (ink mesh --out
; FILE.glb reports how far the two disagree).
(fn carried (profile P length shift) (vec profile P length shift))

;; ---------------------------------------------------------------- belts and chains

; A belt profile b is a record, like the catalog's standards.json
; "belt-profiles": pitch, pitch-line-differential (land to pitch line),
; back (land to back), tooth-height, and its tooth, as "tooth" (its
; drawing's segments, for timing-tooth-2d) or, where those cannot draw it,
; "tooth-polygon". Paths built here lie in z = 0 with up +z; wheels'
; circles are in x and y. Standard profiles, ready for any b below:
;   gt2-2mm gt2-3mm          Gates PowerGrip GT2 (2GT, 3GT)
;   htd-3m htd-5m htd-8m     HTD 3M, 5M, 8M
; e.g. (sync-belt gt2-3mm 16 36 c 9 0). No GT2 5 mm: no sourced drawing.
;   (belt-along b P width side shift)      b along any planar pitch path P
;   (belt-along-pitched b p P width side shift)   ... its teeth p apart
;   (belt-along-pieces b pitches P width side shift)   ... each piece its own
;   (belt-carried b P width side shift)    the same as std's carried profile
; A closed belt on two pulleys, A (ta teeth) at the origin, B (tb) at (c, 0),
; p its pitch:
;   (sync-pitch-r p n) (sync-belt-length p ta tb c)
;   (sync-belt-center-distance p ta tb belt-teeth)  centres that close it
;   (sync-belt-phase-a p ta tb c) (sync-belt-phase-b p ta tb c)  wheel turns, deg
;   (sync-belt-path p ta tb c) (sync-belt b ta tb c width shift) (sync-belt-carried ...)
; A closed belt round any wheels, inside the loop or on its back:
;   (belt-loop-path circles) (sync-belt-around b circles teeth width shift)
;   (belt-loop-wrap circles i)                   circle i's wrap, deg
;   (belt-loop-solve circles i axis length)      circle i's x (axis 0) or y
;                                                (1) that closes it on length
;   (sync-belt-around-pitches b circles teeth)   its teeth's pitch along each piece
;   (sync-belt-around-station b circles teeth u) the station of the belt's
;                                                point u mm of belt on
; An open belt from start to end round circles (vec cx cy r dir face):
;   (belt-route b start circles end width shift)   its shape
;   (belt-route-path b start circles end)          its pitch path
;   (belt-route-length b start circles end)        mm
;   (belt-route-phase b start circles end i shift) circle i's turn, deg
;   (belt-route-wrap b start circles end i)        circle i's wrap, deg
;   (belt-route-span b start circles end k z)      its k-th run at height z
;   (belt-route-carried b start circles end width shift)
; A roller chain of pitch p on sprockets of ta and tb teeth, c apart:
;   (roller-chain-path p ta tb c)
;   (roller-chain-phase-a p ta tb c shift) (roller-chain-phase-b p ta tb c shift)

; The standard profiles. GT2's tooth is the GT pulleys' belt drawing
; (gt-profile). HTD's (htd-tooth-half) is DOLD's belt drawing: tooth height
; h, a tip arc ra centred h - ra above the land, straight flanks 7 deg off
; its axis tangent to it, root rounds rr; pitch-line differentials are
; SDP-SI's Table 4. The catalog's pulley/standards.json and
; belt-source-data.json hold the same profiles.
(fn gt-belt-profile (pitch)
  (let ((p (gt-profile pitch)))
    (data pitch pitch pitch-line-differential (nth p 1) back (nth p 3) tooth-height (nth p 2) tooth (gt-tooth-half pitch))))
(fn htd-tooth-half (h ra rr)
  (let ((s (sin (deg->rad 7))) (c (cos (deg->rad 7))) (cv (- h ra)) (tu (* ra c)) (tv (+ cv (* ra s)))
        (cu (+ tu (/ (* tv s) c) (/ (* rr (- 1 s)) c))))
    (vec (vec tu tv ra 0 cv) (vec (- cu (* rr c)) (- rr (* rr s)) 0 0 0) (vec cu 0 (neg rr) cu rr))))
(fn htd-belt-profile (pitch pld h height ra rr)
  (data pitch pitch pitch-line-differential pld back (- height h) tooth-height h tooth (htd-tooth-half h ra rr)))
(def gt2-2mm (gt-belt-profile 2))
(def gt2-3mm (gt-belt-profile 3))
(def htd-3m (htd-belt-profile 3 .381 1.17 2.4 .87 .26))
(def htd-5m (htd-belt-profile 5 .5715 2.06 3.8 1.49 .42))
(def htd-8m (htd-belt-profile 8 .6858 3.36 6 2.46 .7))

;; ---------------------------------------------------------------- a belt along a path

; One tooth of belt profile b in its plane: x along the belt from the
; tooth's middle, y from the land toward its tip. "tooth" is its right half
; from the tip (0, tooth-height) down to the land, as its drawing's segments
; (u v r cu cv). Each ends at (u, v): an arc of radius |r| about (cu, cv),
; the tooth inside (r > 0) or outside (r < 0, a root round), or a line
; (r = 0), each bounding the tooth over the heights it spans. The tooth is
; exactly as drawn: discs, their outsides and half-planes. Below the land
; it runs back / 2 into the band, as wide as where its last segment meets
; the land. A tooth the segments cannot draw (a concave tip: not one
; boundary from the axis down) is "tooth-polygon", a closed std polygon in
; the same coordinates, with an empty "tooth". It runs as far into the
; band, within its pitch.
(fn belt-tooth (b)
  (if (> (len (get b "tooth")) 0) (belt-tooth-segments b)
    (max (polygon (get b "tooth-polygon")) (- (* -0.5 (get b "back")) y)
         (- (abs x) (* 0.5 (get b "pitch"))))))
(fn belt-tooth-segments (b)
  (timing-tooth-2d (get b "tooth") (get b "tooth-height") (get b "back")))

; A synchronous belt of any tooth profile b along a planar pitch path P,
; width wide about the path's plane. Its teeth face the frame's y if side
; is 1 (the inside of a loop running counter-clockwise about up), -y if -1.
; The band is carried along the path, bent with it (path-sweep-at). Each
; tooth is placed whole and unbent, upright on the pitch line at station
; (k + 1/2) pitch + shift and turned with the path round a wrap
; (path-repeat-at). Lands are at k pitch + shift. On a pulley turned to put
; a groove under each tooth (sync-belt-phase-a and -b, belt-route-phase) it
; sits with the groove form's own backlash, its land on the tip circle.
(fn belt-along (b P width side shift) (belt-along-pitched b (get b "pitch") P width side shift))
; The same with teeth p apart along P, each as drawn (a belt stretched
; round its loop: p is its length over its tooth count).
(fn belt-along-pitched (b p P width side shift)
  (belt-along-pieces b (map (lambda (i) p) (range (len (nth P 0)))) P width side (* (/ (get b "pitch") p) shift)))
; The same with its teeth (nth pitches i) apart along piece i of P, each as
; drawn: a belt stretched or slack along some pieces and not others
; (sync-belt-around). shift circulates it by mm of belt at b's pitch: a
; piece of pitch q moves q / pitch mm a mm, so a tooth passes from piece to
; piece unbroken. Teeth are b's pitch apart in belt, at (k + 1/2) pitch +
; shift from the path's start, each piece's mapped to its stations.
(fn belt-pieces-material (p pitches P)          ; mm of belt before each piece
  (fold (lambda (acc i) (concat acc (vec (+ (nth acc -1) (* p (/ (nth (nth (nth P 0) i) 1) (nth pitches i)))))))
        (vec 0) (range (- (len pitches) 1))))
(fn belt-along-pieces (b pitches P width side shift) (belt-parts b pitches P width side shift (vec)))
(fn belt-parts (b pitches P width side shift end-phase)
  (let ((p (get b "pitch")) (pld (get b "pitch-line-differential"))
        (tooth (warp (belt-tooth b) x (- (* side y) pld) z))
        (band (max (- (* side x) pld) (- (- pld (get b "back")) (* side x)) (- (abs y) (* 0.5 width))))
        (R (path-features tooth p 0)) (u0 (belt-pieces-material p pitches P))
        ; A tangent has one owner. Take the midpoint in belt material once,
        ; then map it to both pieces. Rounding two independent floors in
        ; path coordinates can drop the entire tooth at a change of pitch.
        (joins (concat u0 end-phase))
        (cut (lambda (i) (- (mod (- (+ shift (* 0.5 p)) (nth joins i)) p) (* 0.5 p))))
        (cuts (lambda (i)
                (if (> (len end-phase) 0)
                  (let ((q (/ (nth pitches i) p)) (a (nth (nth P 3) i)))
                    (vec (+ a (* q (cut i)))
                         (+ a (nth (nth (nth P 0) i) 1) (* q (cut (+ i 1))))))
                  (vec))))
        (teeth (map (lambda (i)
                      (let ((q (nth pitches i)))
                        (vec (nth R 0) q (+ (nth (nth P 3) i) (* (/ q p) (- (+ shift (* 0.5 p)) (nth u0 i)))) (nth R 3) (nth R 4))))
                    (range (len pitches)))))
    ; each piece's band and teeth from its coordinates c, read once
    (path-pieces P (lambda (c i) (min (tag belt-back (path-sweep-at band c (nth (nth P 0) i)))
                                      (tag belt-teeth (max (path-repeat-cuts (nth teeth i) P i c (cuts i)) (- (abs (nth c 2)) (* 0.5 width))))))
                 (max (profile-reach band) (profile-reach tooth)))))
; The same belt as a std carried profile, for (attr carried ...) beside its
; shape: laid straight along x, teeth as on a run, unbounded (the carried
; length cuts it). shift circulates a loop's material and phases an open
; belt's teeth. A viewer bending it bends the teeth round a wrap, unlike
; the belt; the GLB export reports by how much.
(fn belt-carried (b P width side shift)
  (let ((p (get b "pitch")) (pld (get b "pitch-line-differential")) (n (* side y))
        (phase (if (== (nth P 2) 1) 0 shift))
        (straight (max (min (max (- n pld) (- (- pld (get b "back")) n))
                            (warp (belt-tooth b) (- (mod (- x phase) p) (* 0.5 p)) (- n pld) z))
                       (- (abs z) (* 0.5 width)))))
    (carried straight P (path-length P) (- shift phase))))

; What a belt or a chain is made of along its path, for (attr rigid-pieces
; ...) beside its shape: the same solid, said as pieces a viewer draws once
; and places. Every number may read t but each piece's shape.
;   P        its path; pitches the stations a pitch p of it takes along each
;            piece of P (belt-along-pieces); shift how far it is moved along
;            itself, mm
;   SECTION  what is the same all along it (a belt's band), a field of y
;            across the path, left of travel, and z along up; or (vec)
;   REPEATS  (vec SHAPE EVERY OFF CHORD) each: SHAPE a rigid solid, its
;            origin on the path, x along it, y left of travel and z up, at
;            every OFF + k EVERY mm of material. CHORD 1: a link p long
;            about its middle, which a wrap takes as a chord between its ends.
; An open path cuts what stands past its ends, as a belt is cut; with no
; SECTION it is whole links, each whole.
(fn rigid-pieces (P pitches p shift section repeats) (vec "rigid-pieces" P pitches p shift section repeats))
(fn belt-rigid-pieces (b pitches P width side shift)
  (let ((p (get b "pitch")) (pld (get b "pitch-line-differential")) (n (* side y)) (wide (- (abs z) (* 0.5 width))))
    (rigid-pieces P pitches p shift (max (- n pld) (- (- pld (get b "back")) n) wide)
                  (vec (vec (max (warp (belt-tooth b) x (- n pld) z) wide) p (* 0.5 p) 0)))))
; ... of belt-along's belt, whose teeth are its pitch apart.
(fn belt-along-rigid-pieces (b P width side shift)
  (belt-rigid-pieces b (map (lambda (i) (get b "pitch")) (range (len (nth P 0)))) P width side shift))

;; ---------------------------------------------------------------- a closed belt on two pulleys

; A closed belt on two pulleys, p its pitch: A (ta teeth) centred at the
; origin, B (tb) at (c, 0). Its pitch path runs counter-clockwise from A's
; upper tangent point, a land there at shift 0: round A, the lower run to
; B, round B and back. shift circulates the belt, mm along its pitch path
; (a pulley's turn times its pitch radius).
(fn sync-pitch-r (p n) (* 0.5 (/ (* p n) pi)))
(fn sync-belt-theta (p ta tb c)                  ; angle of A's upper tangent point, radians
  (acos (/ (- (sync-pitch-r p ta) (sync-pitch-r p tb)) c)))
(fn sync-belt-length (p ta tb c)
  (let ((ra (sync-pitch-r p ta)) (rb (sync-pitch-r p tb)) (th (sync-belt-theta p ta tb c)))
    (+ (* ra (- (* 2 pi) (* 2 th))) (* rb 2 th) (* 2 c (sin th)))))
; The c that closes a belt of belt-teeth teeth: Newton's method on
; L(c) = p belt-teeth from c = (L - pi (ra + rb)) / 2.
(fn sync-belt-center-distance (p ta tb belt-teeth)
  (let ((L (* p belt-teeth))
        (c0 (* 0.5 (- L (* pi (+ (sync-pitch-r p ta) (sync-pitch-r p tb)))))))
    (fold (lambda (c i) (- c (/ (- (sync-belt-length p ta tb c) L) (* 2 (sin (sync-belt-theta p ta tb c))))))
          c0 (range 8))))
; Pulley turns (degrees) that put a groove under each tooth at shift 0.
(fn sync-belt-phase-a (p ta tb c) (* (/ 180 pi) (sync-belt-theta p ta tb c)))
(fn sync-belt-phase-b (p ta tb c)
  (let ((ra (sync-pitch-r p ta)) (rb (sync-pitch-r p tb)) (th (sync-belt-theta p ta tb c))
        (s-b0 (+ (* ra (- (* 2 pi) (* 2 th))) (* c (sin th)))))   ; station at B's lower tangent point
    (* (/ 180 pi) (- (neg th) (/ s-b0 rb)))))
; Its pitch path: belt-loop-path round A and B.
(fn sync-belt-path (p ta tb c)
  (belt-loop-path (vec (vec 0 0 (sync-pitch-r p ta) 1) (vec c 0 (sync-pitch-r p tb) 1))))
; ink check reports a pulley too small to wrap, one whose pitch radius is
; under the belt's reach from its pitch line (pitch-line differential plus
; tooth height).
(fn sync-belt (b ta tb c width shift)
  (let ((p (get b "pitch")))
    (check (value (min (sync-pitch-r p ta) (sync-pitch-r p tb)) >= (+ (get b "pitch-line-differential") (get b "tooth-height")))
      (belt-along b (sync-belt-path p ta tb c) width 1 shift))))
(fn sync-belt-carried (b ta tb c width shift)
  (belt-carried b (sync-belt-path (get b "pitch") ta tb c) width 1 shift))

;; ---------------------------------------------------------------- a closed belt round any wheels

; A closed belt's pitch path round any number of wheels (z = 0, up +z),
; starting round the first circle. circles are (vec cx cy r dir), in the order a
; counter-clockwise belt meets them, r the pitch path's radius there.
; dir 1 is a pulley inside the loop, r its teeth times the pitch over 2 pi.
; dir -1 is an idler outside, on the belt's back, r its radius plus the
; back less the pitch-line differential. A fifth number is the stations a
; radian round it where they are not r (path-arc's rho: a chain's sprocket).
(fn belt-loop-path (circles)
  (let ((n (len circles))
        (segs (map (lambda (i) (belt-route-tangent (nth circles i) (nth circles (mod (+ i 1) n)))) (range n)))
        (arc (lambda (i)
               (let ((node (nth circles i)) (prev (nth segs (mod (+ i (- n 1)) n))) (next (nth segs i)) (r (nth node 2)) (z0 (* 0 r)))
                 (path-arc (vec (+ z0 (nth node 0)) (+ z0 (nth node 1)) z0) (vec 0 0 (nth node 3)) r
                           (vec (/ (+ z0 (- (nth prev 2) (nth node 0))) r) (/ (+ z0 (- (nth prev 3) (nth node 1))) r) 0)
                           (belt-route-sweep node prev next) (if (> (len node) 4) (nth node 4) r)))))
        (line (lambda (sg) (let ((z0 (* 0 (nth sg 6)))) (path-line (vec (+ z0 (nth sg 0)) (+ z0 (nth sg 1)) z0) (vec (+ z0 (nth sg 2)) (+ z0 (nth sg 3)) z0))))))
    (path-loop (fold (lambda (acc i) (concat acc (vec (arc i) (line (nth segs i))))) (vec) (range n))
               (vec 0 0 1))))
; Belt b of teeth teeth round circles (belt-loop-path's). Round each wheel
; it wraps with its teeth (direction 1) its teeth are b's pitch apart, in
; the wheel's grooves; where the loop is longer or shorter than teeth
; pitches, the difference is taken up evenly along its runs and round the
; idlers on its back (direction -1), as a belt slack or stretched on fixed
; centres takes it: its teeth there (sync-belt-around-pitches) the runs'
; and back wraps' length over the belt they hold apart. shift circulates it,
; mm of belt (a wheel's turn times its pitch radius). ink check reports a
; wheel too small to wrap (a pulley under the teeth's reach, an idler under
; the back's) and wheels wrapping more belt than it has.
(fn sync-belt-around-pitches (b circles teeth)
  (let ((p (get b "pitch")) (P (belt-loop-path circles)) (pieces (nth P 0))
        ; piece 2k wraps circle k, piece 2k + 1 runs to the next
        (held (map (lambda (i) (if (== (mod i 2) 0) (> (nth (nth circles (floor (/ i 2))) 3) 0) 0)) (range (len pieces))))
        (wraps (reduce + (map (lambda (i) (if (nth held i) (nth (nth pieces i) 1) 0)) (range (len pieces)))))
        (q (* p (/ (- (path-length P) wraps) (- (* p teeth) wraps)))))
    (check (value (- (* p teeth) wraps) > 0)
      (map (lambda (i) (if (nth held i) p q)) (range (len pieces))))))
(fn sync-belt-around (b circles teeth width shift)
  (let ((pld (get b "pitch-line-differential"))
        (room (fold (lambda (m c) (min m (- (nth c 2) (if (> (nth c 3) 0) (+ pld (get b "tooth-height")) (- (get b "back") pld)))))
                    1e9 circles)))
    (check (value room >= 0)
      ; A whole number of teeth gives the same cut at the end as at zero.
      (belt-parts b (sync-belt-around-pitches b circles teeth) (belt-loop-path circles) width 1
                  (mod shift (get b "pitch")) (vec (* (get b "pitch") (mod teeth 1)))))))
(fn sync-belt-around-rigid-pieces (b circles teeth width shift)
  (belt-rigid-pieces b (sync-belt-around-pitches b circles teeth) (belt-loop-path circles) width 1 shift))
; The station along its path (belt-loop-path circles) of the point u mm of
; belt from where sync-belt-around's belt starts at shift 0 (u + shift at
; shift): a tooth's land at k pitch + shift, for its frame.
(fn sync-belt-around-station (b circles teeth u)
  (let ((p (get b "pitch")) (P (belt-loop-path circles)) (pitches (sync-belt-around-pitches b circles teeth))
        (u0 (belt-pieces-material p pitches P)) (u (- u (* p teeth (floor (/ u (* p teeth)))))))
    (fold (lambda (s i) (select (- u (nth u0 i)) s (+ (nth (nth P 3) i) (* (/ (nth pitches i) p) (- u (nth u0 i))))))
          0 (range (len pitches)))))

;; ---------------------------------------------------------------- drives
;
; (drive NAME MEMBER STATION ... OPTION ...) in an assembly is one whole
; belt drive: its belt's body (its shape, and the profile carried along its
; path) placed as the instance NAME, a coupling for each run at its
; tension, each free wheel's turn, and the claims that it closes and
; meshes. Its stations are instances already placed, in the order the belt
; meets them; their frames give its path, so nothing is typed twice.
;   (drive belt (timing-belt gt2-2mm 6)
;     (pulley motor-pulley 20) (pulley driven 60) (idler tensioner 8)
;     (teeth 140) (tension installed-tension 0.95))
; Define installed-tension from the belt and drive requirements. Check the
; combined pull of both runs against the motor's radial load limit at the
; pulley's position on the shaft.
; MEMBER   (timing-belt PROFILE WIDTH), PROFILE a belt profile (gt2-2mm,
;          gt2-3mm, htd-3m, htd-5m, htd-8m, or the catalog's).
;          (chain STANDARD), a roller chain on sprockets, and (cable
;          DIAMETER ROPE), a cable or tendon on sheaves and capstans in
;          space, are below the belt's stations and options. (cable-chain
;          LINK COUNT), a drag chain between two clamps, is in the
;          reference (ink spec --section Drives).
; STATION  (pulley PATH TEETH)   a toothed wheel, its teeth in the belt's
;          (idler PATH RADIUS)   a smooth wheel of that radius on its back
;          (clamp PATH POINT)    the belt held on PATH at POINT, one of its
;                                frames or (vec x y z) in its coordinates
;          Which way round is worked out, the way the belt does not cross
;          itself, its teeth into its loop or out of it (a CoreXY's). Where
;          both ways run, cw or ccw last at one wheel, (pulley motor 20 cw),
;          says how the belt runs round it about its z.
;          A wheel turns about its frame's z through its origin. The
;          belt's plane is where a clamp holds it, else through its first
;          pulley's origin; each pulley's origin is within half the belt's
;          width of it (a catalog pulley's is on it). An open belt runs
;          from a clamp to a clamp; any other is a loop, which one clamp
;          may hold (a carriage on a strand).
; OPTION   (teeth N)             a loop's teeth: it must close on them
;          (length MM)           an open belt's cut length, clamp to clamp
;          (fit MM)              how near that it must come, 0.01 unless given
;          (tension T0 MORE ...) each run a (belt-span ...) at T0, MORE its
;                                efficiency, (tensile-stiffness EA), (held T0)
;          (advance MM)          a free loop's circulation, toward its second
;                                station (may read t)
;          (phase MM)            where its teeth start; else they mesh the
;                                first pulley the design turns itself
;          (attr KEY VALUE)      the belt body's: density, color, sku ...
; A pulley's rim is read where the belt runs: its teeth must be there, TEETH
; of them at the belt's pitch, clocked as its part draws them.
; A wheel the design leaves still is turned by the drive (place what rides
; it after the drive). One the design turns (a motor's pulley, on its
; shaft) keeps its motion, which is claimed to mesh: drive:.../mesh-PATH.
; The belt's material follows a clamp where one holds it. Its claims are
; named drive:ASSEMBLY/NAME/...: closure, mesh-PATH, in-plane-PATH,
; seats-PATH, support-PATH, clamp-PATH. seats-PATH is the belt drawn round
; each wheel, where the drive puts it (belt-ring), over the arc it wraps on
; the wheel at some moment of the motion (all the way round where the wheel
; turns far enough, or the arc is not bounded), against the wheel's shape:
; it touches, no overlap and no gap (its lands on a pulley's tips and its
; teeth in the grooves, its back on an idler's drum), so a groove too
; shallow or narrow, or a wheel larger or smaller than its numbers, fails.
; support-PATH is the wheel's rim, in that contact band along the belt's
; two edges, over the same arc, the same every tooth (an idler's every 360/13
; degrees, less on a short arc), both ways: a pulley with teeth ground off,
; or a drum touching the belt at one land and short of it elsewhere, fails
; it (a set screw tapped through the middle of the teeth is not read). The
; contact band, where interfere lets belt and wheel overlap, then leaves
; only the teeth entering and leaving the wheel unchecked.
; (attr drive ...) on its body is the solved drive, as data.
;
; A roller chain: (drive chain (chain ANSI-25) (sprocket motor 16)
;   (sprocket driven 32) (links 48) (tension 0N 0.98))
; STANDARD a chain standard (ANSI-25 ... ISO-10B below, the catalog's).
; STATION  (sprocket PATH TEETH)        a sprocket inside the loop
;          (sprocket PATH TEETH idler)  one that passes no power
;          (sprocket PATH TEETH back)   an idler on the chain's back
;          (idler PATH RADIUS)          a smooth roller on its plates' edges
;          Which way round, as a belt's: worked out, or cw or ccw last.
;          (clamp PATH POINT)           what the chain moves, held at one of
;                                       its pins; (clamp PATH POINT link) at
;                                       a link's middle. One holds a loop; a
;                                       clamp first and last, an open chain
;                                       of N whole links from pin to pin
;          (sprocket PATH TEETH FRAME)  its teeth at that frame of its part
; OPTION   (links N)                    the loop's links, a whole even number
;          (slack MM)                   how much shorter than them it may be
;          (connecting-link PART)       the link that closes it, placed on it
;          (fit MM) (tension T0 MORE ...) (advance MM) (phase MM) (attr K V)
; Its body is every link drawn (roller-chain-around). Each run is a
; (chain-span ...) on its mean line, T0 0N for a chain hung slack. Its
; claims: closure, mesh-PATH, in-plane-PATH, seats-PATH, and wrap-PATH,
; 120 degrees or more on a sprocket that passes power. seats-PATH is the
; chain drawn all the way round each wheel (roller-chain-ring) clear of
; it: a roller seats with clearance by standard (ASME B29.1), so a fat or
; misplaced tooth, or a rim in its links' way, fails. A rim without TEETH gaps on its
; pitch circle, or gaps narrower than the chain's rollers, is refused, as
; are fewer than 7 teeth and an odd or fractional count of links.
;
; A cable or tendon: (drive tendon (cable 0.6 wire-rope-7x19)
;   (anchor drum (vec 0 9 0)) (capstan drum 9) (sheave idler -8)
;   (anchor link tip) (tension 20N 0.97))
; ROPE     a rope's record (wire-rope-7x19 ... braided-rope below).
; STATION  (anchor PATH POINT)          an end, fixed on PATH
;          (sheave PATH RADIUS)         a wheel free on its mount
;          (capstan PATH RADIUS)        a wheel that grips the cable
;          (fairlead PATH POINT RADIUS) a fixed guide it turns round
;          A wheel turns about its frame's z, in any plane; RADIUS is its
;          groove's tread radius, above 0 wrapped counter-clockwise about
;          z, below 0 clockwise; (sheave PATH RADIUS FRAME) is a groove at
;          that frame of its part. An anchor beside a wheel of its own PATH
;          ends the cable on that wheel. Two anchors: an open cable. None:
;          a loop.
; OPTION   (length MM)                  its length; else as routed at load
;          (fleet DEG)                  the fleet angle allowed; else the rope's
;          (fit MM) (tension T0 MORE ...) (advance MM) (attr K V)
; Its body is a round section along its path in space (cable-along). Each
; run is a (cable-span ...). Its claims: closure (it keeps its length over
; the motion), bend-PATH (D/d the rope's least or more), fleet-PATH,
; grip-PATH (a capstan the design holds does not slip), seats-PATH and
; support-PATH. seats-PATH: the rope drawn round a wheel's groove where the
; drive puts it (a torus at RADIUS plus half the rope, at FRAME where
; given), over the arc it wraps on the wheel at some moment of the motion,
; touches the wheel's shape, no overlap and no gap, so a wheel larger or
; smaller than its RADIUS fails. support-PATH: the wheel within half the
; rope's diameter of it, over that arc, is the same every 360/13 degrees
; (less on a short arc), both ways, so a drum touching the rope at one land
; and short of it elsewhere fails. bend-PATH is true given the radius;
; seats-PATH and support-PATH are what prove it. A fairlead's radius is
; taken as written: the corner it rounds lies in a plane its runs set.
(fn timing-belt (profile width) (vec "timing-belt" profile width))
(fn drive-belt-pitch (b) (get b "pitch"))
(fn drive-belt-pld (b) (get b "pitch-line-differential"))
; From a belt's back to its tooth tips.
(fn drive-belt-thickness (b) (+ (get b "back") (get b "tooth-height")))
; The pitch path's radius round a smooth drum the belt's back runs on.
(fn belt-back-pitch-r (b drum) (+ drum (- (get b "back") (get b "pitch-line-differential"))))
; A drive's member drawn all the way round one of its wheels, where the
; drive's numbers put it, in the wheel's own coordinates: what its
; seats-PATH claim holds to the wheel's shape. Inside a wrap the member and
; its wheel move as one (mesh-PATH proves it does not slip), so whether its
; teeth seat is a question with no time in it. r is the pitch path's
; radius round the wheel and rho its stations a radian (r, but on a
; sprocket); shift is how far round from the wheel's +x a belt's land or a
; chain's pin is, mm along it; z is the member's plane. Two half turns:
; one arc of 2 pi has no chord.
(fn drive-ring-path (r rho)
  (path-loop (vec (path-arc (vec 0 0 0) (vec 0 0 1) r (vec 1 0 0) pi rho) (path-arc (vec 0 0 0) (vec 0 0 1) r (vec -1 0 0) pi rho))
             (vec 0 0 1)))
; A belt b width wide round a wheel: side 1 teeth in (a pulley's), -1 out
; (on an idler, its back on the drum).
(fn belt-ring (b r width side shift z) (move (belt-along b (drive-ring-path r r) width side shift) 0 0 z))
; A roller chain of standard c round a wheel, a pin every pitch.
(fn roller-chain-ring (c r rho shift z)
  (move (roller-chain-along c (vec (get c "pitch") (get c "pitch")) (drive-ring-path r rho) shift) 0 0 z))
; The angle (degrees) belt-loop-path's loop wraps circle i.
(fn belt-loop-wrap (circles i) (* (/ 180 pi) (abs (nth (nth (nth (belt-loop-path circles) 0) (* 2 i)) 6))))
; Coordinate axis (0 x, 1 y) of circle i of belt-loop-path's circles where
; the loop is length mm long: an idler's place that closes a bought belt.
; Newton's method from where circle i is given, 6 steps. A circle moved by d
; makes the loop longer by d . (in - out), in and out the unit directions
; of the runs into and out of it, so each step's slope is read off the runs.
; Use four-entry circles (x y r dir). Start near a solution with nonzero
; slope and valid tangents. The result is an estimate: check the drive's
; closure, since six steps need not converge and bounds can widen.
(fn belt-loop-solve (circles i axis length)
  (let ((n (len circles))
        (moved (lambda (v) (map (lambda (j) (if (== j i)
                                               (map (lambda (k) (if (== k axis) v (nth (nth circles j) k))) (range (len (nth circles j))))
                                               (nth circles j)))
                             (range n))))
        (step (lambda (v k)
                (let ((cs (moved v))
                      (in (belt-route-tangent (nth cs (mod (+ i (- n 1)) n)) (nth cs i)))
                      (out (belt-route-tangent (nth cs i) (nth cs (mod (+ i 1) n))))
                      (slope (- (nth in (+ 4 axis)) (nth out (+ 4 axis)))))
                  ; Where the length does not change with v, no step closes it: v stays.
                  (select (neg (abs slope)) (- v (/ (- (path-length (belt-loop-path cs)) length) slope)) v)))))
    (fold step (nth (nth circles i) axis) (range 6))))
; Run k of belt-loop-path's loop, (vec p q): p where it leaves circle k, q
; where it meets the next (z = 0).
(fn belt-loop-span (circles k)
  (let ((sg (belt-route-tangent (nth circles k) (nth circles (mod (+ k 1) (len circles))))))
    (vec (vec (nth sg 0) (nth sg 1) 0) (vec (nth sg 2) (nth sg 3) 0))))
; A point c (vec x y) against run k: (vec u v L s), u mm along the run from
; where it leaves circle k, v off it, L the run's length, s the path
; station of the run's start.
(fn belt-loop-run-at (circles k c)
  (let ((sg (belt-route-tangent (nth circles k) (nth circles (mod (+ k 1) (len circles)))))
        (dx (- (nth c 0) (nth sg 0))) (dy (- (nth c 1) (nth sg 1))))
    (vec (+ (* dx (nth sg 4)) (* dy (nth sg 5))) (- (* dy (nth sg 4)) (* dx (nth sg 5))) (nth sg 6)
         (nth (nth (belt-loop-path circles) 3) (+ (* 2 k) 1)))))
; The turn (degrees, counter-clockwise) of the wheel at circle i under
; sync-belt-around's belt: a pulley's (direction 1) puts a groove under
; each tooth of its wrap, a land (a tooth tip) on its +x at 0, as
; belt-route-phase's does; an idler on the back rolls with it.
(fn belt-loop-phase (b circles teeth i shift)
  (let ((p (get b "pitch")) (P (belt-loop-path circles)) (piece (nth (nth P 0) (* 2 i))) (f (nth piece 5)) (r (nth piece 4)))
    (if (> (nth (nth circles i) 3) 0)
      (* (/ 180 pi) (+ (atan2 (nth f 1) (nth f 0))
                       (/ (- shift (nth (belt-pieces-material p (sync-belt-around-pitches b circles teeth) P) (* 2 i))) r)))
      (* (/ -180 pi) (/ shift r)))))
; How far a wheel of n teeth, its +x along (xe, ye), is from meshing at the
; turn phi (degrees): mm of belt at pitch p, 0 at every groove.
(fn drive-slip (xe ye phi n p)
  (* (/ p pi) (sin (* pi (/ (- (* (/ 180 pi) (atan2 ye xe)) phi) (/ 360 n))))))

;; ---------------------------------------------------------------- an open belt

; An open belt from start to end, (vec x y) each, round circles (vec cx cy
; radius direction face) in path order. direction is 1 where the belt runs
; round it counter-clockwise, -1 clockwise. face 1: its teeth on the circle,
; radius the pitch radius. face 0: its back on a smooth drum, radius the
; drum's (the pitch path adds the back less the pitch-line differential).
; Adjacent circles need a nondegenerate common tangent, and direction *
; (2 face - 1) must be the same on every circle: a belt in one plane keeps
; its teeth on one edge. Ends and centres may read t, but direction and
; face must be fixed when the model loads. A sixth number is the stations a
; radian round it where they are not its radius (a chain's sprocket).
(fn belt-route-node (b c)
  (vec (nth c 0) (nth c 1)
       (+ (nth c 2) (if (== (nth c 4) 0) (- (get b "back") (get b "pitch-line-differential")) 0))
       (nth c 3) (nth c 4) (nth c 2) (if (> (len c) 5) (nth c 5) 0)))
(fn belt-route-end-node (p) (vec (nth p 0) (nth p 1) 0 0 0 0 0))
; The stations a radian round a node: its radius, or what its circle says.
(fn belt-route-rho (node) (if (> (nth node 6) 0) (nth node 6) (nth node 2)))
(fn belt-route-nodes (b start circles end)
  (concat (vec (belt-route-end-node start)) (map (lambda (c) (belt-route-node b c)) circles)
          (vec (belt-route-end-node end))))

; The tangent run from circle a to b, direct or crossed by the signs of
; their directions, (vec ax ay bx by tx ty L): where it leaves a and meets
; b, its unit direction and length.
(fn belt-route-tangent (a b)
  (let ((z0 (* 0 (+ (nth a 0) (nth a 1) (nth b 0) (nth b 1) (nth a 2) (nth b 2))))
        (dx (+ z0 (- (nth b 0) (nth a 0)))) (dy (+ z0 (- (nth b 1) (nth a 1))))
        (q (+ z0 (- (* (nth b 2) (nth b 3)) (* (nth a 2) (nth a 3)))))
        (d2 (+ (square dx) (square dy))) (L (sqrt (- d2 (square q))))
        (tx (/ (+ (* L dx) (* q dy)) d2))
        (ty (/ (- (* L dy) (* q dx)) d2))
        (ax (+ (nth a 0) (* (nth a 2) (nth a 3) ty)))
        (ay (- (nth a 1) (* (nth a 2) (nth a 3) tx)))
        (bx (+ (nth b 0) (* (nth b 2) (nth b 3) ty)))
        (by (- (nth b 1) (* (nth b 2) (nth b 3) tx))))
    (vec ax ay bx by tx ty L)))
(fn belt-route-segments (nodes)
  (map (lambda (i) (belt-route-tangent (nth nodes i) (nth nodes (+ i 1))))
       (range (- (len nodes) 1))))
; Run k at height z (run 0 from start to the first circle), (vec p q) for
; std's belt-span: p where it leaves its earlier end, q where it meets its
; later.
(fn belt-route-span (b start circles end k z)
  (let ((sg (nth (belt-route-segments (belt-route-nodes b start circles end)) k)))
    (vec (vec (nth sg 0) (nth sg 1) z) (vec (nth sg 2) (nth sg 3) z))))
(fn belt-route-entry-angle (node prev)
  (atan2 (- (nth prev 3) (nth node 1)) (- (nth prev 2) (nth node 0))))
; The angle a node turns from entry to exit in its direction, in (0, 2 pi),
; with tight interval bounds while the circles move with t.
(fn belt-route-sweep (node prev next)
  (let ((z0 (* 0 (nth node 2)))
        (ex (+ z0 (- (nth prev 2) (nth node 0)))) (ey (+ z0 (- (nth prev 3) (nth node 1))))
        (xx (+ z0 (- (nth next 0) (nth node 0)))) (xy (+ z0 (- (nth next 1) (nth node 1)))))
    (+ pi (atan2 (neg (* (nth node 3) (- (* ex xy) (* ey xx)))) (neg (+ (* ex xx) (* ey xy)))))))
; The angle (degrees) the open belt wraps circle i.
(fn belt-route-wrap (b start circles end i)
  (let ((nodes (belt-route-nodes b start circles end)) (segs (belt-route-segments nodes)))
    (* (/ 180 pi) (belt-route-sweep (nth nodes (+ i 1)) (nth segs i) (nth segs (+ i 1))))))
(fn belt-route-arc-length (node prev next)
  (* (belt-route-rho node) (belt-route-sweep node prev next)))
(fn belt-route-station (nodes segs i)
  (fold (lambda (acc j)
          (+ acc (nth (nth segs j) 6)
             (belt-route-arc-length (nth nodes (+ j 1)) (nth segs j) (nth segs (+ j 1)))))
        0 (range i)))
(fn belt-route-length (b start circles end)
  (let ((nodes (belt-route-nodes b start circles end))
        (segs (belt-route-segments nodes))
        (last (- (len segs) 1)))
    (+ (belt-route-station nodes segs last) (nth (nth segs last) 6))))

; The turn (degrees) of the wheel at circle i that puts a groove under each
; tooth. A positive shift turns it in the circle's direction.
(fn belt-route-phase (b start circles end i shift)
  (let ((nodes (belt-route-nodes b start circles end)) (segs (belt-route-segments nodes))
        (node (nth nodes (+ i 1))) (prev (nth segs i))
        (station (+ (belt-route-station nodes segs i) (nth prev 6))))
    (* (/ 180 pi) (+ (belt-route-entry-angle node prev)
                     (/ (* (nth node 3) (- shift station)) (belt-route-rho node))))))

; The pitch path as points: the ends, and each wrap in k segments from
; entry to exit tangent point, within rp (1 - cos (a / 2 k)) of an arc of
; radius rp turning a (0.03 mm for k = 16 on a half turn of a 20T GT2
; pulley).
(fn belt-route-points (b start circles end k)
  (let ((nodes (belt-route-nodes b start circles end)) (segs (belt-route-segments nodes))
        (arc (lambda (i)
               (let ((node (nth nodes (+ i 1))) (prev (nth segs i)) (next (nth segs (+ i 1)))
                     (a0 (belt-route-entry-angle node prev))
                     (da (* (nth node 3) (/ (belt-route-sweep node prev next) k))))
                 (map (lambda (j) (vec (+ (nth node 0) (* (nth node 2) (cos (+ a0 (* da j)))))
                                       (+ (nth node 1) (* (nth node 2) (sin (+ a0 (* da j)))))))
                      (range (+ k 1)))))))
    (concat (vec start) (flatten (map arc (range (len circles)))) (vec end))))

; The pitch path as a std path (z = 0, up +z): each run a line, each wrap
; an arc.
(fn belt-route-path (b start circles end)
  (let ((nodes (belt-route-nodes b start circles end)) (segs (belt-route-segments nodes))
        (line (lambda (sg) (path-line (vec (nth sg 0) (nth sg 1) 0) (vec (nth sg 2) (nth sg 3) 0))))
        (arc (lambda (i)
               (let ((node (nth nodes (+ i 1))) (prev (nth segs i)) (next (nth segs (+ i 1))) (r (nth node 2)))
                 (path-arc (vec (nth node 0) (nth node 1) 0) (vec 0 0 (nth node 3)) r
                           (vec (/ (- (nth prev 2) (nth node 0)) r) (/ (- (nth prev 3) (nth node 1)) r) 0)
                           (belt-route-sweep node prev next) (belt-route-rho node))))))
    (path (concat (fold (lambda (acc i) (concat acc (vec (line (nth segs i)) (arc i)))) (vec) (range (len circles)))
                  (vec (line (nth segs -1))))
          (vec 0 0 1))))

; The open belt, centred on z = 0: belt-along on its pitch path, teeth from
; start to end, free ends cut flat, square to the path. shift moves its
; teeth along it, not the path's length or envelope. ink check reports
; where the pitch path runs through itself or bends tighter than the belt
; reaches on its tooth side (pitch-line differential plus tooth height).
(fn belt-route-side (start circles end)
  (let ((c (nth circles 0))) (* (nth c 3) (if (> (nth c 4) 0) 1 -1))))
(fn belt-route (b start circles end width shift)
  (check (path-thickness (belt-route-points b start circles end 16) >= (+ (get b "pitch-line-differential") (get b "tooth-height")))
    (belt-along b (belt-route-path b start circles end) width (belt-route-side start circles end) shift)))
; The same as a std carried profile, for (attr carried ...) beside its shape.
(fn belt-route-carried (b start circles end width shift)
  (belt-carried b (belt-route-path b start circles end) width (belt-route-side start circles end) shift))
(fn belt-route-rigid-pieces (b start circles end width shift)
  (belt-along-rigid-pieces b (belt-route-path b start circles end) width (belt-route-side start circles end) shift))

;; ---------------------------------------------------------------- a roller chain on two sprockets

; A roller chain of pitch p on two sprockets, A (ta teeth) at the origin
; and B (tb) at (c, 0). roller-chain-path is its pins' path, a std
; path-loop (z = 0, up +z) counter-clockwise from A's upper tangent point:
; round A, the lower run to B, round B and back. Round a sprocket of N
; teeth it follows the pitch circle, radius p / (2 sin (180 / N)),
; advancing N p / 2 pi mm along the path per radian, so pins p apart sit on
; the pitch polygon's corners. On the runs they stay on the tangent line,
; without chordal rise and fall. Link i of the chain, moved shift along
; it, is (path-link-at P (+ (* i p) shift) p). roller-chain-phase-a and
; -b turn the sprockets (degrees) to keep their gaps, on +y unturned, under
; the pins. Equal sprockets at c = m p close a chain of 2 m + N links
; exactly. Check others with path-length.
(fn roller-chain-r (p n) (/ (/ p (sin (/ pi n))) 2))
(fn roller-chain-theta (p ta tb c)                ; angle of A's upper tangent point, radians
  (acos (/ (- (roller-chain-r p ta) (roller-chain-r p tb)) c)))
(fn roller-chain-path (p ta tb c)
  (let ((ra (roller-chain-r p ta)) (rb (roller-chain-r p tb))
        (th (roller-chain-theta p ta tb c)) (ct (cos th)) (st (sin th)))
    (path-loop (vec (path-arc (vec 0 0 0) (vec 0 0 1) ra (vec ct st 0) (- (* 2 pi) (* 2 th)) (/ (* ta p) (* 2 pi)))
                    (path-line (vec (* ra ct) (* ra (neg st)) 0) (vec (+ c (* rb ct)) (* rb (neg st)) 0))
                    (path-arc (vec c 0 0) (vec 0 0 1) rb (vec ct (neg st) 0) (* 2 th) (/ (* tb p) (* 2 pi)))
                    (path-line (vec (+ c (* rb ct)) (* rb st) 0) (vec (* ra ct) (* ra st) 0)))
               (vec 0 0 1))))
(fn roller-chain-phase-a (p ta tb c shift)
  (* (/ 180 pi) (+ (- (roller-chain-theta p ta tb c) (* 0.5 pi)) (/ (* 2 pi shift) (* ta p)))))
(fn roller-chain-phase-b (p ta tb c shift)
  (let ((th (roller-chain-theta p ta tb c))
        (s-b0 (+ (* (/ (* ta p) (* 2 pi)) (- (* 2 pi) (* 2 th))) (* c (sin th)))))   ; station at B's lower tangent point
    (* (/ 180 pi) (- (/ (* 2 pi (- shift s-b0)) (* tb p)) th (* 0.5 pi)))))

;; ---------------------------------------------------------------- a roller chain round any wheels

; A chain standard such as (chain-size "25") is a record with pitch,
; roller-diameter (the bush's where the chain has no rollers, rollerless
; 1), inner-width (between the inner plates), plate-height and
; outer-plate-height, inner- and outer-plate-thickness, pin-diameter,
; pin-length, tooth-width (its sprockets'), mass-kg-per-m and
; tensile-strength-min-N. std's are those rows, for a (drive ...):
;   ANSI-25 ANSI-35 ANSI-40 ANSI-50 ANSI-60     ASME B29.1 (ISO 606 A series)
;   ISO-04B ISO-05B ISO-06B ISO-08B ISO-10B     ISO 606 B series
; Renold's and Martin's tables, as the catalog's standards.json cites them
; row by row. 25 and 35 have bushes and no rollers.
;   (roller-chain-around r circles links shift)   the chain, a loop of links
;                                                 links round circles
;   (roller-chain-along r pitches P shift)        ... along any planar path P
;   (roller-chain-phase r circles links i shift)  circle i's turn, degrees
;   (roller-sprocket-2d r n)                      an n-tooth sprocket's teeth
; circles are belt-loop-path's, each (vec cx cy R dir rho toothed): a
; sprocket of n teeth has R (roller-chain-r p n), rho n p / 2 pi and
; toothed 1, on either side of the chain (dir 1 inside the loop, -1
; outside); a smooth roller on the plates' edges R its radius plus half
; the plate height, rho R, toothed 0.
(fn roller-chain-standard (name pitch roller width height inner-plate outer-plate pin pin-length tooth-width rollerless straight mass strength)
  (data name name pitch pitch roller-diameter roller inner-width width plate-height height outer-plate-height height
        inner-plate-thickness inner-plate outer-plate-thickness outer-plate pin-diameter pin pin-length pin-length
        tooth-width tooth-width rollerless rollerless straight-plates straight plate-waist-radius 0 plate-gap 0.08
        mass-kg-per-m mass tensile-strength-min-N strength))
(def ANSI-25 (roller-chain-standard "ANSI 25" 6.35 3.3 3.1 5.9 0.76 0.76 2.3 7.9 2.794 1 0 0.12 3500))
(def ANSI-35 (roller-chain-standard "ANSI 35" 9.525 5.08 4.68 8.6 1.29 1.29 3.59 12 4.2672 1 0 0.35 7900))
(def ANSI-40 (roller-chain-standard "ANSI 40" 12.7 7.92 7.85 11.2 1.55 1.55 3.97 16.4 7.2136 0 0 0.6 13900))
(def ANSI-50 (roller-chain-standard "ANSI 50" 15.875 10.16 9.4 14.6 2.04 2.04 5.08 20.4 8.7122 0 0 1 21800))
(def ANSI-60 (roller-chain-standard "ANSI 60" 19.05 11.91 12.57 17.5 2.45 2.45 5.94 25.3 11.6586 0 0 1.47 31300))
(def ISO-04B (roller-chain-standard "ISO 04B" 6 4 2.8 5 0.6 0.6 1.85 7.4 2.604 0 0 0.12 3000))
(def ISO-05B (roller-chain-standard "ISO 05B" 8 5 3 7.11 0.76 0.76 2.31 8.6 2.79 0 0 0.18 4400))
(def ISO-06B (roller-chain-standard "ISO 06B" 9.525 6.35 5.72 8.2 1.29 1.04 3.28 12.5 5.3196 0 1 0.39 8900))
(def ISO-08B (roller-chain-standard "ISO 08B" 12.7 8.51 7.75 11.7 1.55 1.55 4.45 16.5 7.2075 0 0 0.7 17800))
(def ISO-10B (roller-chain-standard "ISO 10B" 15.875 10.16 9.65 14.6 1.55 1.55 5.08 18.8 9.1675 0 0 0.96 22200))

; A link's pair of plates about its middle, pins at x = -p/2 and p/2 along
; z, the chain's plane z = 0: inner (outer 0) or pin-link (outer 1) plates,
; the pin link's outside the inner's by plate-gap. Each a lobe of the plate
; height round each pin joined by a web 0.55 of it high (the catalog's
; drawing), or as the record's plate-waist-radius or straight-plates says.
(fn roller-chain-plate-2d (r outer)
  (let ((p (get r "pitch")) (h (if outer (get r "outer-plate-height") (get r "plate-height")))
        (waist (get r "plate-waist-radius"))
        (lobes (min (move (circle-2d (* 0.5 h)) (* -0.5 p) 0 0) (move (circle-2d (* 0.5 h)) (* 0.5 p) 0 0))))
    (if (> waist 0)
      (let ((yc (sqrt (- (square (+ waist (* 0.5 h))) (square (* 0.5 p))))) (tx (/ (* p h) (* 4 (+ waist (* 0.5 h))))))
        (subtract (min lobes (rect-2d (- p (* 2 tx)) h))
                  (min (move (circle-2d waist) 0 yc 0) (move (circle-2d waist) 0 (neg yc) 0))))
      (min lobes (rect-2d p (if (get r "straight-plates") h (* 0.55 h)))))))
(fn roller-chain-plates (r outer)
  (let ((ti (get r "inner-plate-thickness"))
        (z0 (+ (* 0.5 (get r "inner-width")) (if outer (+ ti (get r "plate-gap")) 0)))
        (th (if outer (get r "outer-plate-thickness") ti)))
    (tag plates (warp (extrude-z (roller-chain-plate-2d r outer) z0 (+ z0 th)) x y (abs z)))))
; A joint about its pin's axis: the pin, the bush through the inner plates
; and, where the chain has them, the roller.
(fn roller-chain-joint (r)
  (let ((w (get r "inner-width")) (dr (get r "roller-diameter")) (dp (get r "pin-diameter"))
        (pin (tag pins (cylinder-z (* 0.5 dp) (get r "pin-length"))))
        (bush (tag bushes (cylinder-z (if (get r "rollerless") (* 0.5 dr) (* 0.25 (+ dr dp))) (+ w (* 2 (get r "inner-plate-thickness")))))))
    (if (get r "rollerless") (min pin bush) (min pin bush (tag rollers (cylinder-z (* 0.5 dr) w))))))
; The chain along a planar pitch path P (roller-chain-path, belt-loop-path
; with rho), its pins (nth pitches i) of stations apart along piece i,
; moved shift mm of chain: a pin at every k pitch + shift, an inner link
; from each even one to the next, a pin link from each odd. Every link is
; rigid and whole: on a line along it; round a wrap a chord of the pitch
; polygon, pin to pin. A link across a tangent point is drawn as the piece
; holding its middle has it, its far pin's hole up to the wrap's sagitta
; (r (1 - cos (pitch / 2 rho)), 0.31 mm for ANSI 25 on 16 teeth) from the
; pin drawn there. end is the chain's length less whole links (0).
(fn roller-chain-along (r pitches P shift) (roller-chain-parts r pitches P shift 0))
(fn roller-chain-parts (r pitches P shift end)
  (let ((p (get r "pitch")) (pieces (nth P 0)) (up (nth P 1)) (u0 (belt-pieces-material p pitches P))
        (joins (concat u0 (vec end)))
        (hi (get r "plate-height")) (ho (get r "outer-plate-height"))
        (rj (* 0.5 (max (get r "roller-diameter") (get r "pin-diameter"))))
        (inner (roller-chain-plates r 0)) (outer (roller-chain-plates r 1)) (joint (roller-chain-joint r))
        ; f every `every` mm of chain, the first `off` on from the first
        ; pin, reaching half across, as piece i has it at its coordinates c.
        ; chord 1: a link's plates, on a wrap the chord between its pins.
        (rep (lambda (f every off half chord i c)
               (let ((piece (nth pieces i)) (q (/ (nth pitches i) p)) (a (nth (nth P 3) i))
                     (dy (if (* chord (== (nth piece 0) 1))
                           (* (/ (nth piece 6) (abs (nth piece 6))) (dot (nth piece 3) up) (nth piece 4)
                              (- 1 (cos (/ (* 0.5 (nth pitches i)) (nth piece 7)))))
                           0))
                     (cut (lambda (j) (- (mod (- (+ shift off) (nth joins j)) every) (* 0.5 every)))))
                 (path-repeat-cuts (vec (move f 0 dy 0) (* q every) (+ a (* q (- (+ shift off) (nth u0 i)))) (- dy half) (+ dy half))
                                   P i c (vec (+ a (* q (cut i))) (+ a (nth piece 1) (* q (cut (+ i 1))))))))))
    (path-pieces P (lambda (c i) (min (rep inner (* 2 p) (* 0.5 p) (* 0.5 hi) 1 i c)
                                      (rep outer (* 2 p) (* 1.5 p) (* 0.5 ho) 1 i c)
                                      (rep joint p 0 rj 0 i c)))
                 (+ (max (* 0.5 (+ p (max hi ho))) (* 0.5 (get r "pin-length"))) 0.5))))
; The stations a link takes along each piece of the loop round circles:
; the pitch round a sprocket; along the runs and round smooth rollers the
; rest of the loop over the links it holds there, as a chain a little
; slack or tight on fixed centres lies. ink check reports sprockets
; wrapping more chain than the loop has.
(fn roller-chain-pitches (r circles links)
  (let ((p (get r "pitch")) (P (belt-loop-path circles)) (pieces (nth P 0))
        (held (map (lambda (i) (if (== (mod i 2) 0) (nth (nth circles (floor (/ i 2))) 5) 0)) (range (len pieces))))
        (wraps (reduce + (map (lambda (i) (if (nth held i) (nth (nth pieces i) 1) 0)) (range (len pieces)))))
        (q (* p (/ (- (path-length P) wraps) (- (* p links) wraps)))))
    (check (value (- (* p links) wraps) > 0)
      (map (lambda (i) (if (nth held i) p q)) (range (len pieces))))))
; The centre distance that closes a chain of links links on sprockets of ta
; and tb teeth: Newton's method on the loop's length, from the centres
; that would close it on equal sprockets.
(fn roller-chain-length (r ta tb c)
  (path-length (roller-chain-path (get r "pitch") ta tb c)))
(fn roller-chain-center-distance (r ta tb links)
  (let ((p (get r "pitch")) (c0 (* 0.5 p (- links (* 0.5 (+ ta tb))))))
    (fold (lambda (c i) (- c (/ (- (roller-chain-length r ta tb c) (* p links)) (* 2 (sin (roller-chain-theta p ta tb c))))))
          c0 (range 8))))
(fn roller-chain-around (r circles links shift)
  (roller-chain-parts r (roller-chain-pitches r circles links) (belt-loop-path circles) (mod shift (* 2 (get r "pitch"))) 0))
; What it is made of (rigid-pieces): its links' plates, and a joint a pin.
(fn roller-chain-around-rigid-pieces (r circles links shift)
  (roller-chain-rigid-pieces r (belt-loop-path circles) (roller-chain-pitches r circles links) shift))
(fn roller-chain-rigid-pieces (r P pitches shift)
  (let ((p (get r "pitch")))
    (rigid-pieces P pitches p shift (vec)
                  (vec (vec (roller-chain-plates r 0) (* 2 p) (* 0.5 p) 1) (vec (roller-chain-plates r 1) (* 2 p) (* 1.5 p) 1)
                       (vec (roller-chain-joint r) p 0 0)))))
; A loop of chain held at a point along mm into its run k (from circle k):
; the mm of chain from its first pin, at shift 0, that is there.
(fn roller-chain-run-material (r circles links k along)
  (let ((p (get r "pitch")) (P (belt-loop-path circles)) (pitches (roller-chain-pitches r circles links)) (i (+ (* 2 k) 1)))
    (+ (nth (belt-pieces-material p pitches P) i) (* along (/ p (nth pitches i))))))
; An open chain of links whole links, its first pin at start and its last at
; end, round circles (belt-route's, face 1, with their stations a radian). An
; inner link is first. Each end is drawn as the link it is, whole; the chain
; along the path between the middles of those two.
(fn roller-chain-link (r outer)                  ; about its middle, both its joints
  (let ((h (* 0.5 (get r "pitch"))) (j (roller-chain-joint r)))
    (min (roller-chain-plates r outer) (move j h 0 0) (move j (neg h) 0 0))))
(fn roller-chain-route (r start circles end links)
  (let ((p (get r "pitch")) (h (* 0.5 p)) (P (belt-route-path r start circles end))
        (segs (belt-route-segments (belt-route-nodes r start circles end))) (a (nth segs 0)) (b (nth segs -1))
        (Q (belt-route-path r (vec (+ (nth start 0) (* h (nth a 4))) (+ (nth start 1) (* h (nth a 5)))) circles
                              (vec (- (nth end 0) (* h (nth b 4))) (- (nth end 1) (* h (nth b 5))))))
        (link (lambda (k) (place (move (roller-chain-link r (mod k 2)) h 0 0) (path-link-at P (* k p) p)))))
    (min (roller-chain-along r (map (lambda (i) p) (range (len (nth Q 0)))) Q (neg h)) (link 0) (link (- links 1)))))
(fn roller-chain-route-rigid-pieces (r start circles end)
  (let ((P (belt-route-path r start circles end)))
    (roller-chain-rigid-pieces r P (map (lambda (i) (get r "pitch")) (range (len (nth P 0)))) 0)))
; The station along the loop of the chain's point u mm of chain from its
; first pin at shift 0, and link j's frame (path-link-at's: its first pin
; at the origin, x to its second) on a chain moved shift: pin j to pin
; j + 1, a pin link where j is odd.
(fn roller-chain-station (r circles links u)
  (let ((p (get r "pitch")) (P (belt-loop-path circles)) (pitches (roller-chain-pitches r circles links))
        (u0 (belt-pieces-material p pitches P)) (u (- u (* p links (floor (/ u (* p links)))))))
    (fold (lambda (s i) (select (- u (nth u0 i)) s (+ (nth (nth P 3) i) (* (/ (nth pitches i) p) (- u (nth u0 i))))))
          0 (range (len pitches)))))
(fn roller-chain-link-at (r circles links j shift)
  (let ((p (get r "pitch")) (P (belt-loop-path circles))
        (a (roller-chain-station r circles links (+ (* j p) shift)))
        (b (roller-chain-station r circles links (+ (* (+ j 1) p) shift))))
    (path-link-at P a (mod (- b a) (path-length P)))))
; The same chain as a std carried profile, for (attr carried ...) beside
; its shape: laid straight along x, a pin at every pitch from 0. P is the
; chain's mean line, the loop round circles of each sprocket's teeth times
; the pitch over 2 pi (rho, not the pitch circle a little outside it):
; along it the chain's material moves a station a mm, as its runs'
; couplings have it. It says where the chain's mass is as it moves; the
; chain's links, each rigid, are its shape's.
(fn roller-chain-carried (r P shift)
  (let ((p (get r "pitch"))
        (every (lambda (f at period) (warp f (- (mod (+ (- x at) (* 0.5 period)) period) (* 0.5 period)) y z))))
    (carried (min (every (roller-chain-plates r 0) (* 0.5 p) (* 2 p)) (every (roller-chain-plates r 1) (* 1.5 p) (* 2 p))
                  (every (roller-chain-joint r) 0 p))
             P (path-length P) shift)))
; The turn (degrees, counter-clockwise) of the wheel at circle i under
; roller-chain-around's chain: a sprocket's puts a gap under each pin of
; its wrap, a gap on its +x at 0; a smooth roller rolls with the plates.
(fn roller-chain-phase (r circles links i shift)
  (let ((p (get r "pitch")) (P (belt-loop-path circles)) (piece (nth (nth P 0) (* 2 i))) (f (nth piece 5))
        (c (nth circles i)) (dir (nth c 3)))
    (if (nth c 5)
      (* (/ 180 pi) (+ (atan2 (nth f 1) (nth f 0))
                       (* dir (/ (- shift (nth (belt-pieces-material p (roller-chain-pitches r circles links) P) (* 2 i))) (nth piece 7)))))
      (* (/ 180 pi) dir (/ shift (nth c 2))))))
; An n-tooth sprocket's teeth for chain standard r, in x and y about its
; axis, a gap on +x: each gap a seat 1.005 d + 0.076 across on the pitch
; circle (ASME B29.1's seating curve, d the roller's diameter), its flanks
; the arc a roller swings on about the next pin (radius the pitch less the
; seat's), its tips on a circle p (0.6 + cot (180 / n)) across. The
; catalog's sprockets are the makers' own tooth forms.
(fn roller-sprocket-2d (r n)
  (let ((p (get r "pitch")) (step (/ (* 2 pi) n)) (rp (roller-chain-r p n))
        (rs (* 0.5 (+ (* 1.005 (get r "roller-diameter")) .076)))
        ; the angle from the nearest gap; atan2's cut at a tooth's middle,
        ; which is on -x where n is odd and half a tooth round where even
        (s (if (== (mod n 2) 0) (* 0.5 step) 0))
        (ax (+ (* (cos s) x) (* (sin s) y))) (ay (- (* (cos s) y) (* (sin s) x)))
        (a (from-copy n (+ (atan2 ay ax) s)))
        (u (abs (* (len2 x y) (sin a)))) (v (* (len2 x y) (cos a)))
        (gap (min (- (len2 u (- v rp)) rs)
                  (max (- (- p rs) (len2 (- u (* rp (sin step))) (- v (* rp (cos step))))) (- rp v)))))
    (max (circle-2d (* 0.5 p (+ 0.6 (/ 1 (tan (* 0.5 step)))))) (neg gap))))

;; ---------------------------------------------------------------- a cable chain between two clamps

; A cable chain (drag chain, energy chain) of links links, hinged p apart,
; its two ends leaving their clamps the same way, g apart, one m further
; along than the other. In the chain's plane: x the way both ends leave,
; from the first clamp's hinge; y from its run to the other's. The chain
; goes straight, half a turn round and straight back. Its links are rigid,
; so round a bend their hinges stand on its circle p apart in a straight
; line: a radian of it takes (cable-chain-rho p r) mm of chain, a little
; under r, and the bend stands where the links left over put it.
;   (cable-chain-course p links back g m half more over)  the solved chain,
;                               for the rest; back the least radius it bends
;                               to, half how far it reaches out from its
;                               hinges, more what its smooth line is longer
;                               by than its links, over pi
;   (cable-chain-at C s)        (vec x y) on the line of its hinges, s mm of
;                               chain from the first
;   (cable-chain-link C k)      link k's frame, k from 0: its origin midway
;                               between its hinges, x along it, y inside the
;                               bend. On its way from a straight into a
;                               bend it is p^2 / 250 r off its hinges
;   (cable-chain-path C h w)    the path of what lies in it, h inside the
;                               line of its hinges and w up (z). A wire
;                               bends round, not from link to link: the path
;                               is lines and arcs, p links + pi (more - h)
;                               mm of them at every m. The links are straight,
;                               so in the bend it stands out of each by up to
;                               its chord's sagitta, r - sqrt(r^2 - p^2 / 4)
;   (cable-chain-runs C)        its straights: from the first clamp to the
;                               bend, from the bend to the last, and from the
;                               first to where it starts to climb; then what
;                               is known of its reach on any course
; over is (vec), or (vec x y from) where the first run is lifted over
; something: the edge at (x, y) it has to clear, and how far along (above 0)
; it leaves what it lies on. It lies flat until the bend comes to the edge.
; Then the bend is the largest circle under the other run that clears it by
; 0.5 mm, its radius a parabola in the distance left, so that where it
; stands is a square root and nothing is solved for in turns; past the edge
; the run climbs straight, 0.5 mm over it.
(fn cable-chain-rho (p r) (/ p (* 2 (asin (/ p (* 2 r))))))
(fn cable-chain-course (p links back g m half more over)
  (let ((T (+ (* links p) m)) (short (lambda (r) (- r (cable-chain-rho p r)))) (d0 (short (* 0.5 g)))
        (climbs (len over)) (from (if climbs (nth over 2) 0))
        ; how far its first run is tilted: by the bend, then by the edge
        (a (if climbs
             (let ((ex (nth over 0)) (ey (nth over 1)) (H (+ half 0.5)) (e (* 2 (+ H (- g ey))))
                   (full (+ (atan2 ey (- ex from)) (asin (/ H (len2 ey (- ex from))))))
                   (r1 (/ (- g ey (* H (cos full))) (+ 1 (cos full))))
                   (first (sqrt (* 0.5 e (+ ey H))))        ; the bend's middle this far short of the edge as it meets it
                   (q (- 1 (* (/ pi e) (- (+ (* 2 ex) (* 0.5 pi (- g ey H (* 2 d0)))) T))))
                   (left (max (* (/ e pi) (- 1 (sqrt (max q (square (- 1 (* (/ pi e) first))))))) (* (+ H r1) (sin full))))
                   (w (max 0 (- (+ ey H) (/ (* 2 left left) e)))) (r (* 0.5 (- g w))) (c (max p (- ex left from))))
               (max 1e-9 (- (atan2 (- g r) c) (atan2 r (sqrt (+ (square c) (* g w)))))))
             0))
        ; with that tilt the length left says how long the run is, exactly
        (ca (cos a)) (sa (sin a)) (tk (* back (tan (* 0.5 a)))) (q (/ (- pi a sa) (+ 1 ca)))
        (knee (- (* a (cable-chain-rho p back)) (* 2 tk)))
        (run (lambda (d) (/ (- (+ T (* d (- pi a))) (* 2 from) knee (* g q)) (- (+ 1 ca) (* sa q)))))
        (bend (lambda (d) (/ (- g (* sa (run d))) (+ 1 ca))))
        (d (if climbs (short (bend d0)) d0)))
    (vec p links back g m from a (run d) (bend d) d (* links p) more)))
; The stations where its knee starts and ends, and its bend. (Flat, the bend
; may stand before the knee: its two straights are one.)
(fn cable-chain-stations (C)
  (let ((from (nth C 5)) (a (nth C 6)) (end (+ from (nth C 7))) (k (min from (- end 0.001))) (tk (* (nth C 2) (tan (* 0.5 a))))
        (s1 (+ (- k tk) (* a (cable-chain-rho (nth C 0) (nth C 2))))))
    (vec (- k tk) s1 (- (+ s1 (- end k)) tk))))
(fn cable-chain-at (C s)
  (let ((back (nth C 2)) (a (nth C 6)) (r (nth C 8)) (rho (- r (nth C 9))) (S (cable-chain-stations C)) (s1 (nth S 1)) (s2 (nth S 2))
        (ca (cos a)) (sa (sin a)) (up (clamp (- s s1) 0 (- s2 s1))) (th (clamp (/ (- s (nth S 0)) (cable-chain-rho (nth C 0) back)) 0 a))
        (be (+ a (clamp (/ (- s s2) rho) 0 (- pi a)))) (home (max 0 (- s s2 (* rho (- pi a))))))
    (vec (- (+ (min s (nth S 0)) (* back (sin th)) (* up ca) (* r (- (sin be) sa))) home)
         (+ (* back (- 1 (cos th))) (* up sa) (* r (- ca (cos be)))))))
; The way link k points, radians from x: the mean of the line's own over it,
; which is its chord's to a thousandth and turns at a rate that has a bound.
(fn cable-chain-turned (u rho by) (let ((th (clamp (/ u rho) 0 by))) (+ (* 0.5 rho th th) (* by (max 0 (- u (* rho by)))))))
(fn cable-chain-link (C k)
  (let ((p (nth C 0)) (a (nth C 6)) (S (cable-chain-stations C)) (s (* k p)) (A (cable-chain-at C s)) (B (cable-chain-at C (+ s p)))
        (over (lambda (at rho by) (/ (- (cable-chain-turned (- (+ s p) at) rho by) (cable-chain-turned (- s at) rho by)) p)))
        (way (+ (over (nth S 0) (cable-chain-rho p (nth C 2)) a) (over (nth S 2) (- (nth C 8) (nth C 9)) (- pi a)))))
    (at (rot-z (rad->deg way)) (move (* 0.5 (+ (nth A 0) (nth B 0))) (* 0.5 (+ (nth A 1) (nth B 1))) 0))))
(fn cable-chain-path (C h w)
  (let ((back (nth C 2)) (g (nth C 3)) (m (nth C 4)) (from (nth C 5)) (a (nth C 6)) (ca (cos a)) (sa (sin a)) (tk (* back (tan (* 0.5 a))))
        ; as the course above, but of arcs as long as they are
        (q (/ (- pi a sa) (+ 1 ca))) (length (+ (nth C 10) (* pi (nth C 11))))
        (L (/ (- (+ length m) (* 2 from) (- (* a back) (* 2 tk)) (* g q)) (- (+ 1 ca) (* sa q)))) (r (/ (- g (* sa L)) (+ 1 ca)))
        (in (vec (neg sa) ca 0)) (up (vec 0 0 1)) (S (vec (+ from (* L ca)) (* L sa) w)) (cx (- (nth S 0) (* r sa)))
        (round (vec (path-arc (+ S (* r in)) up (- r h) (neg in) (- pi a))
                    (path-line (vec cx (- g h) w) (vec m (- g h) w)))))
    (path (if (> from 0)
            (let ((k (min from (- (+ from L) 0.001))))
              (concat (vec (path-line (vec 0 h w) (vec (- k tk) h w))
                           (path-arc (vec (- k tk) back w) up (- back h) (vec 0 -1 0) a)
                           (path-line (+ (vec (+ k (* tk ca)) (* tk sa) w) (* h in)) (+ S (* h in))))
                      round))
            (concat (vec (path-line (vec 0 h w) (+ S (* h in)))) round))
          up)))
; Its last two are what a mount wider than its least bend can say of its
; reach: the most any course could leave over at each clamp with its two end
; links straight, and whether that or the drawn course settles it. A link is
; rigid and turns on the next by d at most, so link k of n is k d round from
; the first clamp's way at most, and (n + 1 - k) d from the last's. Seen
; along any one way f, no link takes the chain further than it does turned
; that near to f: a limit on every course, bent either way. The f taken here
; is the straight's between two turns as tight as they go. A run said to
; leave what it lies on so near its clamp that its knee starts within a link
; is short whatever the course.
(fn cable-chain-runs (C)
  (let ((p (nth C 0)) (back (nth C 2)) (g (nth C 3)) (m (nth C 4)) (from (nth C 5)) (a (nth C 6)) (L (nth C 7))
        (first (+ from L)) (last (- (+ from (* L (cos a))) (* (nth C 8) (sin a)) m)) (knee (if (> from 0) (nth (cable-chain-stations C) 0) first))
        (n (- (nth C 1) 2)) (d (* 2 (asin (/ p (* 2 back))))) (f (atan2 (- g (* 2 back (cos (* 0.5 d)))) m))
        (along (fold (lambda (sum i) (+ sum (cos (max 0 (- f (* (+ i 1) d)) (- pi f (* (- n i) d)))))) 0 (range n)))
        (limit (* 0.5 (- (* p along) (* m (cos f)) (* g (sin f)))))
        (best (if (> from 0) (min limit (- from (* back (tan (* 0.5 a))) p)) limit)))
    (vec first last knee best (+ (>= (min first last knee) p) (< best 0) (<= g (* 2 back))))))
; A path the other way along, its left still its left.
(fn path-reversed (P)
  (path-of (map (lambda (i)
             (let ((q (nth (nth P 0) i)))
               (if (== (nth q 0) 0) (path-line (nth q 3) (nth q 2))
                 (let ((u (nth q 3)) (f (nth q 5)) (sw (nth q 6)))
                   (path-arc (nth q 2) (neg u) (nth q 4) (+ (* (cos sw) f) (* (sin sw) (cross u f))) sw (nth q 7))))))
             (range (- (len (nth P 0)) 1) -1 -1))
           (neg (nth P 1)) (nth P 2)))

;; ---------------------------------------------------------------- a cable from wheel to wheel in space

; A cable, wire rope or tendon runs from wheel to wheel in space: each
; wheel turns about its own axis, in its own plane. Its path's nodes are
;   (cable-point p)             a point it starts from, ends at or turns at
;   (cable-wheel c u r dir)     a wheel about centre c and unit axis u, r to
;                               the cable's centreline (the groove's tread
;                               radius plus half the cable), wrapped
;                               counter-clockwise about u (dir 1) or
;                               clockwise (-1)
; and between two nodes it runs straight, tangent to each wheel's circle
; where it leaves and meets it:
;   (cable-run a b k)           (vec p q): p where it leaves a, q where it
;                               meets b
; From a point the tangent is exact. Between two wheels whose axes are not
; parallel no formula gives it: each end is the tangent from the other end,
; taken in turn k times from the centres, which closes on it by the two
; radii over the distance between them, squared, a turn (k 12 is exact to
; rounding for wheels four radii apart). A wheel the cable meets out of its
; plane it meets at a fleet angle, (cable-fleet u p q) its sine.
;   (cable-wrap w entry exit)   the arc round wheel w from where it meets
;                               it to where it leaves, a std path piece
;   (cable-bend-arc e a b r)    a fairlead: the corner at e of a path from
;                               a to e to b, rounded to radius r: (vec
;                               start end arc)
;   (cable-path pieces up closed)  the pieces as a std path. Unlike (path
;                               ...) it takes pieces that meet at a fleet
;                               angle; the drive claims the angle instead.
;   (cable-along d P)           the cable, d across, swept along P
;   (cable-carried d P length shift)  the same as std's carried profile
; A rope is a record of what it may be bent round: min-sheave-ratio, the
; least sheave tread diameter over the rope's; max-fleet-angle, degrees;
; where it has one, min-surface-ratio, the least diameter of a fixed
; surface it turns more than 10 degrees on. std's:
;   wire-rope-7x19 wire-rope-7x7 wire-rope-7x49   25, 40 and 15 rope
;       diameters (Sava Industries' recommended minimum pulley diameters);
;       4 degrees (ISO 16625's limit for ropes that are not rotation
;       resistant, as Casar's guidelines give it)
;   braided-rope   8 rope diameters on a sheave, 3 on a fixed surface
;       (Samson's rope manual, braided ropes: 12-strand Dyneema among
;       them); it gives no fleet angle: state (fleet DEG)
(fn rope (name sheave-ratio fleet) (data name name min-sheave-ratio sheave-ratio max-fleet-angle fleet))
(def wire-rope-7x19 (rope "7x19 wire rope" 25 4))
(def wire-rope-7x7 (rope "7x7 wire rope" 40 4))
(def wire-rope-7x49 (rope "7x49 wire rope" 15 4))
(def braided-rope (data name "braided rope" min-sheave-ratio 8 min-surface-ratio 3))
(fn cable-point (p) (vec 0 p))
(fn cable-wheel (c u r dir) (vec 1 c u r dir))
; Where the cable is tangent to wheel w on its way to point x (side 1) or
; from it (side -1).
(fn cable-tangent-point (w x side)
  (let ((c (nth w 1)) (u (nth w 2)) (r (nth w 3)) (q (- x c)) (qp (- q (* (dot q u) u))) (rho (norm qp))
        (e (/ qp rho)) (k (/ r rho)))
    (+ c (* r (+ (* k e) (* (neg side) (nth w 4) (sqrt (- 1 (square k))) (cross u e)))))))
(fn cable-run (a b k)
  (let ((pa (nth a 1)) (pb (nth b 1)))
    (if (== (nth a 0) 1)
      (if (== (nth b 0) 1)
        (fold (lambda (pq i) (let ((p (cable-tangent-point a (nth pq 1) 1))) (vec p (cable-tangent-point b p -1))))
              (vec pa pb) (range k))
        (vec (cable-tangent-point a pb 1) pb))
      (if (== (nth b 0) 1) (vec pa (cable-tangent-point b pa -1)) (vec pa pb)))))
; Signed component of the departure radius along the run, zero at tangency.
(fn cable-tangent-miss (w p q) (dot (- p (nth w 1)) (unit (- q p))))
; Signed length left from a to b after bends trim the run to p and q.
(fn cable-run-room (a b p q) (dot (- q p) (unit (- b a))))
; The sine of the angle a run from p to q makes with the plane square to u.
(fn cable-fleet (u p q) (abs (dot u (unit (- q p)))))
; Where a cable ending on wheel w at point x sits on its circle: x, brought
; onto it along its radius.
(fn cable-seat (w x)
  (let ((c (nth w 1)) (u (nth w 2)) (q (- x c)))
    (+ c (* (nth w 3) (unit (- q (* (dot q u) u)))))))
(fn cable-wrap (w entry exit)
  (let ((c (nth w 1)) (u (nth w 2)) (r (nth w 3)) (dir (nth w 4)) (ex (- entry c)) (xx (- exit c)))
    (path-arc c (* dir u) r (/ ex r) (+ pi (atan2 (neg (* dir (dot (cross ex xx) u))) (neg (dot ex xx)))))))
(fn cable-bend-arc (e a b r)
  (let ((d1 (unit (- e a))) (d2 (unit (- b e))) (cs (dot d1 d2)) (n (cross d1 d2)) (sn (norm n))
        (tl (* r (sqrt (/ (- 1 cs) (+ 1 cs))))) (start (- e (* tl d1))) (c (+ e (* (/ r sn) (- d2 d1)))))
    (vec start (+ e (* tl d2)) (path-arc c (/ n sn) r (/ (- start c) r) (atan2 sn cs)))))
; The angle (radians) a path from a to e to b turns at e.
(fn cable-turn (e a b)
  (let ((d1 (unit (- e a))) (d2 (unit (- b e)))) (atan2 (norm (cross d1 d2)) (dot d1 d2))))
(fn cable-path (pieces up closed)
  (let ((j (path-piece "joints" pieces closed))) (vec pieces (unit up) closed (nth j 2) (nth j 3))))
; One piece's cable: a line's a capsule, an arc's a torus between the
; radial planes through its ends (the lines either side round them off).
(fn cable-piece (p rc) (path-piece "solid" p rc))
(fn cable-along (d P)
  (lipschitz 1 (reduce min (map (lambda (p) (cable-piece p (* 0.5 d))) (nth P 0)))))
(fn cable-carried (d P length shift) (carried (- (len2 y z) (* 0.5 d)) P length shift))
; What it is made of (rigid-pieces): the same round all along it.
(fn cable-rigid-pieces (d P)
  (rigid-pieces P (map (lambda (i) 1) (range (len (nth P 0)))) 1 0 (- (len2 y z) (* 0.5 d)) (vec)))

; The station at which piece i of a cable's path starts, and the angle
; (radians) an arc there turns.
(fn cable-station (P i) (nth (nth P 3) i))
(fn cable-sweep (P i) (abs (nth (nth (nth P 0) i) 6)))
; The angle (radians) about its axis, from fx toward fy, at which a cable
; meets wheel w at entry: read in a frame the wheel is mounted on it is the
; wheel's turn that keeps the cable from slipping, less the cable passed
; over its radius; read in the wheel's own it stays put where the wheel
; grips.
(fn cable-wheel-angle (w fx fy entry)
  (let ((e (- entry (nth w 1)))) (atan2 (dot e fy) (dot e fx))))
; How far (mm of cable) a wheel of radius r has slipped: a and a0 its
; cable's angle on it now and where the model loads, radians.
(fn cable-slip (r a a0) (* r (len2 (- (cos (- a a0)) 1) (sin (- a a0)))))

;; ---------------------------------------------------------------- routed cables

; A connector's centre, outward direction, minimum straight lead (mm)
; and direction across the pins, from first to last (or across the FFC).
; The port is at the wire centre. Leave mating housings out of obstacles.
(fn cable-port (point exit lead row) (vec point (unit exit) lead (unit row)))
; A placed connector frame has local +z out and +x along the pin row.
(fn port-at (frame lead) (cable-port (get frame "origin") (get frame "z") lead (get frame "x")))
; A port with a name, where a loose wire ends: "J2 pin 3". The bill says it.
; Take FRAME from the part that carries it, so that it is where the pin is.
(fn terminal (name frame lead) (concat (port-at frame lead) (vec name)))

; Load-time, like bounds. Change the pose and reload to reroute. A path is
; tangent lines and arcs of radius at least bend. Try straight, then detours
; towards bias (default +z) and around the span. Clear is first where the
; obstacles' value exceeds the wire's reach; where nothing is, where their
; solid lies out of reach (a cut's value in its mouth is its overshoot, so
; a cable leaves an open box by its solid). A bundle whose one corridor
; crosses its wires (pin rows turned or facing) routes each wire on its own,
; bridging those before it. Failure to find a clear corridor is an error
; naming where the straight run meets material, or the wire that finds no
; way. Use inf for empty space, min to add earlier cables. Where a port
; reads t after a (t-span A B), the cable follows it (moving-path below).
; A port that reads t but stays, or with no motion stated, is read where the
; model loads and claimed to stay put (cable:FILE:LINE/from or /to, then
; /to-2 .. for more cables from one line).
; Given a length (mm, pin centre to pin centre), every wire is cut to it:
; too short is an error naming the least length that lays out, and the
; slack bows toward bias, then around the span, clear and within bend.
; Each conductor's path, and its row at b.
(fn routed-paths (a b obstacles radius gap bend count pitch bias more ...)
  (map (lambda (ps) (vec (routed-path ps a) (if (== (len ps) 3) (nth ps 1) (nth b 3))))
       (if (== (len more) 0) (route-pieces a b obstacles radius gap bend count pitch bias)
         (if (== (len more) 1) (route-pieces a b obstacles radius gap bend count pitch bias (nth more 0))
           (error "expected one optional cable length")))))
; The path of a cable as the router gives it, from port a. One laid out once
; is (vec NEAR FAR PIECES), NEAR and FAR its rows at its ends as it was laid
; out: a port that turns after does not turn it. For one that moves see
; moving-path.
(fn routed-path (ps a)
  (if (== (len ps) 3) (cable-path (nth ps 2) (nth ps 0) 0) (moving-path ps (nth a 3))))
; Options, in any order: a routing direction (vec x y z), a bought cable's
; (length MM), which is a list of one, and a ribbon's (folded RADIUS), a
; list of two.
(fn length (mm) (vec mm))
(fn folded (radius) (vec "folded" radius))
(fn routing-options (opts n) (fold (lambda (acc o) (if (== (len o) n) (concat acc (vec o)) acc)) (vec) opts))
(fn routing-bias (opts)
  (let ((dirs (routing-options opts 3)))
    (if (== (len dirs) 0) (vec 0 0 1)
      (if (== (len dirs) 1) (nth dirs 0) (error "expected one optional routing direction")))))
(fn routing-length (opts)
  (let ((ls (routing-options opts 1)))
    (if (== (len ls) 0) ls (if (== (len ls) 1) (nth ls 0) (error "expected one cable length")))))
; The options that are none of these, or a fold where nothing folds.
(fn routing-known (opts folds)
  (if (< (+ (len (routing-options opts 1)) (len (routing-options opts 3)) (* folds (len (routing-options opts 2)))) (len opts))
    (error (if folds "a ribbon's options are a routing direction (vec x y z), (length MM) and (folded RADIUS)"
                     "a wire's options are a routing direction (vec x y z) and (length MM): only a ribbon-cable takes (folded RADIUS)"))
    opts))
(fn routing (a b obstacles radius gap bend count pitch opts)
  (let ((opts (routing-known opts 0)) (l (routing-length opts)))
    (if (== (len l) 0) (routed-paths a b obstacles radius gap bend count pitch (routing-bias opts))
      (routed-paths a b obstacles radius gap bend count pitch (routing-bias opts) (nth l 0)))))
(fn route-path (a b obstacles radius gap bend opts ...)
  (nth (nth (routing a b obstacles radius gap bend 1 0 opts) 0) 0))

; A cable between ports that move is one cable of one length (that given,
; else 3% or more over its longest route), bowing one way throughout. The
; router gives each conductor as (vec (vec LENGTH ROLL) PIECES BOWS FACTS), all
; formulas of t: PIECES lines and arcs as in any path, and BOWS the arcs
; again as (vec a t k b u [w0 w1]), from a along the unit t, curving by k
; (1 / radius long, toward the centre), to b along u, a ribbon's row turning
; from w0 to w1. A bow is drawn from k, never a centre, as an arc passes
; through straight on its way from one side to the other. ROLL is how far
; its row turns in all (radians), FACTS its tightest bend and the most its
; row turns per mm, both proven over the motion. Its moving path keeps BOWS,
; ROLL and FACTS after a path's own entries.
(fn moving-path (ps up)
  (concat (slice (cable-path (nth ps 1) up 0) 0 4) (nth ps 0) (vec (nth ps 2) (nth ps 3))))
(fn moving? (P) (> (len P) 5))
; Where here is by a bow: from its start, (vec on c w) with on along t, c how
; far toward its centre is left (1 at the arc, 0 at the centre), w its
; distance from the axis, both by the radius; off, square to the arc from
; the point of its circle beside here; past, positive beyond its ends; and
; how far here is from it at least: from its chord, less its bulge, which is
; under 0.14 k chord^2, and 0.17 chord, for a turn up to 1.3 radians. That
; one says so plainly near the axis, where the circle's distance is lost to
; 0 / 0, and where a span of t leaves k loose.
(fn bow-near (b)
  (let ((q (- here (nth b 0))) (tn (nth b 1)) (k (nth b 2)) (on (dot q tn)) (turn (dot q k)) (chord (- (nth b 3) (nth b 0)))
        (c (max (- 1 turn) 1e-6)) (w (sqrt (+ (* (dot k k) on on) (* c c)))))
    (vec on c w (- q (+ (* (/ on w) tn) (* (/ (* on on) (* w (+ w c))) k)))
         (max (neg on) (dot (- here (nth b 3)) (nth b 4))) (- turn 1)
         (- (segment-distance-at here (nth b 0) (nth b 3)) (min (* 0.14 (norm k) (dot chord chord)) (* 0.17 (norm chord)))))))
; Runs overlap this much, mm, where they meet: one there leaves the arc it
; runs into by a hundredth of a micron.
(def bow-lap 0.02)
; 0 or less wherever a section round a bow is, and cap or more once past the
; plane through its axis: there the circle's distance says nothing.
(fn bow-axis (n bend cap) (+ (* bend (nth n 5)) cap))
; A round wire. Beside a bow it is the distance to the bow's circle, no more
; than cap out from it, and past that the planes' through the bow's ends and
; axis and the chord's: it falls no faster than space. (No select: a proof
; over t asks where its sides meet, at every bow.) The whole's promise bounds
; a wide box at once; a bow's own, kept by the 1e-12 as a viewer prunes the
; union's faces, bounds what is left.
(fn moving-wire (P radius) (tag routed-cable
  (let ((head (nth (nth P 0) 0)) (tail (nth (nth P 0) -1)) (bend (nth (nth P 7) 0)) (cap (* 0.25 (- bend radius))))
    (lipschitz 1 (reduce min (concat
      (vec (max (cable-piece head radius) (dot (- (nth head 2) here) (path-piece-tangent head 0)))
           (max (cable-piece tail radius) (dot (- here (nth tail 3)) (path-piece-tangent tail 0))))
      (map (lambda (b)
        (let ((n (bow-near b)))
          (lipschitz 1 (- (max (min cap (- (norm (nth n 3)) radius)) (- (nth n 4) bow-lap) (bow-axis n bend cap)
                                (- (nth n 6) radius bow-lap)) 1e-12))))
        (nth P 6))))))))
; A ribbon. Its row and the direction off its face turn evenly along each
; bow, square to it at its ends and within a part in a thousand between. Its
; field is bounded as a wire's, its slope by what the section's is within
; cap: there the row turning by TURN per mm moves a point out at reach by
; reach TURN, and the bend brings it closer to the axis by 1 - reach / BEND.
; (A row blended between its ends leans off square a little: 0.2 / BEND per
; mm more.)
(fn moving-ribbon (P end-row width thickness) (tag routed-cable
  (let ((hw (* 0.5 width)) (ht (* 0.5 thickness)) (lap bow-lap) (bend (nth (nth P 7) 0)) (turn (nth (nth P 7) 1))
        (cap (min 0.5 (* 0.25 (- bend (len2 hw ht))))) (reach (len2 (+ hw cap) (+ ht cap)))
        (steep (len2 1 (/ (* reach (+ (/ 0.2 bend) (* 1.2 turn))) (max (- 1 (/ (+ reach cap) bend)) 0.05))))
        (flat (lambda (s row in out)
          (let ((tn (path-piece-tangent s 0)) (q (- here (nth s 2))))
            (max (- (abs (dot q row)) hw) (- (abs (dot q (cross tn row))) ht)
                 (- (neg (dot q tn)) in) (- (dot q tn) (nth s 1) out))))))
    (lipschitz steep (reduce min (concat
      (vec (flat (nth (nth P 0) 0) (nth P 1) 0 lap) (flat (nth (nth P 0) -1) end-row lap 0))
      (map (lambda (b)
        (let ((n (bow-near b)) (off (nth n 3)) (w0 (nth b 5)) (w1 (nth b 6))
              (f0 (cross (nth b 1) w0)) (f1 (cross (nth b 4) w1))
              (part (clamp (/ (nth n 0) (* (nth n 2) (dot (- (nth b 3) (nth b 0)) (nth b 1)))) 0 1))
              (across (lambda (from to half)
                (let ((v (+ from (* part (- to from))))) (- (/ (abs (dot off v)) (max (norm v) 0.5)) half)))))
          (lipschitz steep (- (max (min cap (max (across w0 w1 hw) (across f0 f1 ht)))
                                   (- (nth n 4) lap) (bow-axis n bend cap)
                                   (- (nth n 6) (len2 hw ht) lap)) 1e-12))))
        (nth P 6))))))))

; Keep the section with the paths so exporters can replay the same sweep.
; Only the free ends of each wire are cut, square at the two pin centres.
(fn routed-wire (p radius) (tag routed-cable (lipschitz 1 (path-piece "wire" (nth p 0) radius))))

; What each word below gives is a cable: (vec PATHS SHAPES COLORS SECTION), in
; pin order, SECTION a wire's radius, one for all or one each, or a ribbon's
; width, thickness and twist. Loose wires add their ties; what is known of
; each, (vec NAME STOCK FROM TO ALSO-MM ALSO-WHERE STRETCH-OF K N), "" or 0
; where it is not said; and their holds. `ink bom` cuts wire for whatever has this
; form. Whatever these sweep is tagged routed-cable, by which the bill, STEP
; and the cable checks know it.
(fn cable-paths (cable) (nth cable 0))
(fn cable-shapes (cable) (nth cable 1))
(fn cable-colors (cable) (nth cable 2))
(fn cable-shape (cable) (reduce min (cable-shapes cable)))
(fn cut-lengths (cable)
  (let ((also (if (> (len cable) 5) (map (lambda (w) (if (> (len w) 4) (nth w 4) 0)) (nth cable 5)) (map (lambda (p) 0) (cable-paths cable)))))
    (map (lambda (p more) (+ (path-length p) more)) (cable-paths cable) also)))
; One colour per pin, pitch centre-to-centre. Gap also applies between wires.
(fn wire-bundle (a b obstacles pitch radius gap bend colors opts ...)
  (let ((paths (map (lambda (p) (nth p 0)) (routing a b obstacles radius gap bend (len colors) pitch opts))))
    (vec paths (map (lambda (p) (if (moving? p) (moving-wire p radius) (routed-wire p radius))) paths) colors (vec radius))))

; ---- loose wires, let go and settled together ----
; What a wire is made of: outside radius, the tightest its middle may bend
; (mm), its weight (g/m), and its bending stiffness (N mm^2) at least and at
; most. Measured one? Give the number twice. STOCK, last and if you like, is
; what it is cut from, for the bill: a text ("H07V-K 1.5 mm2"), or its AWG and
; one (24 "FEP").
(fn wire-make (radius bend weight least most stock ...) (concat (vec radius bend weight least most) stock))
; The last four worked out, not measured, for N strands of D mm copper in a
; jacket OD across of a plastic of MODULUS MPa and DENSITY g/cm^3. The strands
; fill a circle 1.155 sqrt(N) D across; copper is 8.89 g/cm^3 and 110 GPa. At
; least, they slide on each other and each bends about its own middle; at
; most, they are stuck and bend as one: 3 to 50 times stiffer, hundreds for the
; fine strands of silicone wire, which slide and lie near the least. The
; jacket bends as a tube. A wire lies between, nearer the least the more it
; bends. BENDS is the tightest bend by its size: 3 lying still is a rule of
; thumb; ask the maker where it flexes. STOCK as above.
(fn stranded-wire (n d od modulus density bends stock ...)
  (let ((area (* n 0.25 pi d d)) (dc (* 1.155 (sqrt n) d)) (own (* n (/ pi 64) (pow d 4)))
        (jacket (* modulus (/ pi 64) (- (pow od 4) (pow dc 4)))))
    (concat (wire-make (* 0.5 od) (* bends od) (+ (* 8.89 area) (* density 0.25 pi (- (* od od) (* dc dc))))
      (+ (* 110000 own) jacket) (+ (* 110000 (+ own (* area dc dc 0.0625))) jacket)) stock)))
; What a wire SHAPE in colour A with a stripe of B is painted: B where the surface
; faces D or away from it, D as far off as the stripe is narrow.
(fn wire-stripe (shape d a b)
  (select (min (move shape (nth d 0) (nth d 1) (nth d 2)) (move shape (neg (nth d 0)) (neg (nth d 1)) (neg (nth d 2)))) b a))
; After the stock a make may say more, each as (vec WORD VALUE ...): "coloured",
; and again for a stripe, "volts" and "insulation", the degC it stands, as UL
; has them for the style. (vec "volts" 300V 500V): to earth, and between two cores.
; The tables below are of a kind of wire and no one's in particular. Which you
; buy, for the bill: (made-by (pvc-wire 18 "red") MAKER NUMBER).
(fn made-by (make maker number) (concat make (vec (vec "part" maker number))))
; Hook-up wire by AWG: (vec AWG STRANDS STRAND OD) from makers' sheets, CNC
; Tech's for FEP (UL1332; Qifurui's for 30), Foshan Lesun's for PVC (UL1007, whose weights these
; come within 8% of), an "ultra soft" 0.08-strand wire's for silicone. FEP is
; 586 MPa in bending and 2.15 g/cm^3 (Teflon FEP 100); soft PVC is taken as
; 30 MPa and 1.4, silicone rubber as 3 MPa and 1.2, typical and no maker's.
(def FEP-WIRE (vec (vec 14 19 0.373 2.51) (vec 16 19 0.3 2.17) (vec 18 19 0.24 1.86) (vec 20 19 0.2 1.66) (vec 22 19 0.16 1.46) (vec 24 19 0.12 1.26) (vec 26 7 0.16 1.16) (vec 28 7 0.12 1.03) (vec 30 7 0.1 0.96)))
(def PVC-WIRE (vec (vec 16 26 0.254 2.35) (vec 18 41 0.16 2.05) (vec 20 26 0.16 1.8) (vec 22 17 0.16 1.6) (vec 24 11 0.16 1.4) (vec 26 7 0.16 1.3) (vec 28 7 0.127 1.2)))
(def SILICONE-WIRE (vec (vec 12 680 0.08 4.5) (vec 14 400 0.08 3.5) (vec 16 252 0.08 3) (vec 18 150 0.08 2.3) (vec 20 100 0.08 1.8) (vec 22 60 0.08 1.7) (vec 24 40 0.08 1.6) (vec 26 30 0.08 1.5) (vec 28 16 0.08 1.2) (vec 30 11 0.08 0.8)))
(fn wire-of (table awg modulus density plastic more)
  (let ((rows (fold (lambda (acc r) (if (== (nth r 0) awg) (concat acc (vec r)) acc)) (vec) table)))
    (if (== (len rows) 1) (let ((r (nth rows 0))) (concat (stranded-wire (nth r 1) (nth r 2) (nth r 3) modulus density 3 awg plastic) more))
      (error "no such AWG here: give the wire with stranded-wire. These are " (map (lambda (r) (nth r 0)) table)))))
; UL 1332: 300 V, 200 degC (cnctech.us/pdfs/1332-XX-1-0500-0XX-1-TS.pdf). UL 1007: 300 V, 80 degC (farnell.com/datasheets/2719477.pdf).
(fn fep-wire (awg color ...) (wire-of FEP-WIRE awg 586 2.15 "FEP" (concat (vec (vec "volts" 300V) (vec "insulation" 200degC)) (map coloured color))))
(fn pvc-wire (awg color ...) (wire-of PVC-WIRE awg 30 1.4 "PVC" (concat (vec (vec "volts" 300V) (vec "insulation" 80degC)) (map coloured color))))
(fn silicone-wire (awg color ...) (wire-of SILICONE-WIRE awg 3 1.2 "silicone" (map coloured color)))
; Mains and cabinet wire by its section, (h07v-k 2.5 "black"): one core of fine strands in PVC, 450 V to earth and 750 between two, its
; conductor to 70 degC. (vec MM2 STOCK STRANDS STRAND OD BEND), OD and the least bend from NKT's sheet (Datasheet_H07V_K_EN_60001),
; whose weights and conductors these come within 6% of; LAPP's 4 x the widest it may be (DB4520001EN) is under each.
; Strands as Tim Kabel and Anixter list them, class 5 of IEC 60228; the PVC is pvc-wire's.
(def H07V-K (vec (vec 1.5 "H07V-K 1.5 mm2" 30 0.25 2.9 14) (vec 2.5 "H07V-K 2.5 mm2" 50 0.25 3.5 18) (vec 4 "H07V-K 4 mm2" 56 0.3 4.1 20) (vec 6 "H07V-K 6 mm2" 84 0.3 4.6 23)))
(fn h07v-k (mm2 color ...)
  (let ((rows (fold (lambda (acc r) (if (== (nth r 0) mm2) (concat acc (vec r)) acc)) (vec) H07V-K)))
    (if (== (len rows) 1)
      (let ((r (nth rows 0)))
        (concat (stranded-wire (nth r 2) (nth r 3) (nth r 4) 30 1.4 (/ (nth r 5) (nth r 4)) (nth r 1))
          (concat (vec (vec "mm2" mm2) (vec "volts" 450V 750V) (vec "insulation" 70degC)) (map coloured color))))
      (error "no such H07V-K here: give the wire with stranded-wire. These are, in mm2, " (map (lambda (r) (nth r 0)) H07V-K)))))
; A flat cable for a (wiring ...): N cores side by side, 1 to N, WIDTH by THICK mm, bent about its width no tighter than
; BEND, of GRAMS a metre. How stiff it is, is not said: one is laid, folded flat, and not let hang.
(fn flat-cable (n width thick bend grams stock ...)
  (concat (wire-make (* 0.5 (len2 width thick)) bend grams 0 0) stock (vec (vec "cores" n) (vec "flat" width thick))))
; Grey ribbon of N wires, 28 AWG (7 x 36) at 1.27 mm, 0.89 mm thick, PVC, UL 2651: 300 V, 105 degC: 3M 3365
; (datasheet.octopart.com/3365-16-INCHES-3M-datasheet-155274.pdf). It gives no tightest bend, so say the one you lay it
; at. Its weight is worked out as a PVC wire's is. Its first wire is red, as they are sold, or COLOR is its colour and that of its first wire.
(fn ribbon (n bend color ...)
  (concat (flat-cable n (* 1.27 n) 0.89 bend (* n (nth (stranded-wire 7 0.127 0.89 30 1.4 3) 2)) 28 "PVC ribbon"
      (vec "volts" 300V) (vec "insulation" 105degC))
    (map coloured (if (== (len color) 0) (vec "grey" "red") color))))
; One wire from port a to port b, of a make: it hangs free between the ends of
; its leads. Options, any of them in lists so that a model can work them out:
;   (length MM), or (spare MM): that much over the way it is laid, to a whole mm
;   (called NAME), (coloured COLOR)
;   (via X Y Z)     laid through here, then let go: which side of a thing it
;                   goes, or where its spare length lies. Without it the
;                   straight way, or where parts stop that the shortest round them
;   (clipped FRAME) held at the frame's origin along its z, free to slide.
;                   Vias and clips go in the order given, from a
;   (out-of SHAPE MM), (into SHAPE MM)   it may be inside that part of the
;                   obstacles for its first, or last, MM: its socket. What its
;                   very end touches it may touch along its lead, unsaid
;   (stiffness SHARE)   0 its make's least, 1 its most, else midway, as ratios go
;   (also MM WHERE)  MM more of it lie elsewhere, drawn or not by something
;                   else: "through the x chain". cut-lengths and the bill add it
;   (stretch-of NAME K N)   it is the K-th of N stretches of wire NAME, the
;                   others in other cables, on parts that move apart: where all
;                   are placed, the bill makes them one
(fn loose-wire (a b make opts ...) (vec "loose-wire" a b make opts))
; One for each colour between two rows of pins PITCH apart, as wire-bundle.
(fn loose-wires (a b pitch make colors opts ...)
  (let ((n (len colors)) (pin (lambda (p i) (cable-port (+ (nth p 0) (* (* pitch (- i (* 0.5 (- n 1)))) (nth p 3))) (nth p 1) (nth p 2) (nth p 3)))))
    (map (lambda (c i) (vec "loose-wire" (pin a i) (pin b i) make (concat (vec (coloured c)) opts))) colors (range n))))
(fn spare (mm) (vec "spare" mm))
(fn called (name) (vec "called" name))
(fn coloured (color) (vec "coloured" color))
(fn via (x y z) (vec "via" (vec x y z)))
(fn clipped (frame) (vec "clipped" (get frame "origin") (get frame "z")))
(fn stiffness (share) (vec "stiffness" share))
(fn also (mm where) (vec "also" mm where))
(fn stretch-of (name k n) (vec "stretch-of" name k n))
; A hold clamps wires where they meet it: write it among a wire's options, in
; its order from a. It is not `clipped`, an eyelet a wire slides through, nor
; `tied`, which only draws wires together. FRAME's z runs along the wires, x
; across them and y off the face it is on; GRIP mm of each are held straight.
; It parts a wire: each stretch is settled by itself, on those laid before, and
; the wire is its stretches end to end. So options go by where they stand:
;   (spare MM), (via X Y Z)   for that stretch. Between two holds a stretch
;                   without a spare is drawn tight, as a builder pulls it
;                   through: the least it comes to rest in, from 0.02 mm;
;                   at either end of a wire say it
;   (length MM)     the whole wire's: its stretch takes what the others leave
; Every wire through a hold has a place in it, clear of the rest. Options:
;   (rows ROW ...)  from the face out, each a list of wires' names across; a
;                   list in a row is a round bundle of up to 7, a number room
;                   kept that wide. Else on a face they lie side by side as
;                   they come and go, a new row when full, the first written
;                   next to the face; and about a point, as one round bundle
;   (seat NAME X Y) this one's place, by hand
;   (on-face MM)    the wires stand on a face MM off the origin, else about it
;   (wide MM)       how wide a row may be, else no limit
;   (called NAME)
; Wires between the same two holds settle together, as a loom is laid in one
; pull; where that finds no rest, row by row from the first, each on those
; before it.
(fn hold (frame grip opts ...)
  (vec "hold" (vec (get frame "origin") (get frame "x") (get frame "y") (get frame "z")) grip opts))
; Bought holds, which a harness draws round the wires in them, y off the face:
;   (tie-mount FRAME option ...)   the common 19 mm adhesive mount, 4.6 high
;                   (Panduit ABMM-AT-C is one), and the 2.5 mm tie through it
;   (tie FRAME option ...)         a tie by itself. One that goes round a bar
;                   of the model too keeps room for it: a number in its rows
; They are parts: one that would stand in a part, a wire or another is refused,
; and two holds in one place are too. Where two cables share a mount, settle
; them together, or give one the mount, with room for the other's wires, and the
; other a (hold ...) there.
(fn tie-mount (frame opts ...) (hold frame 9.2 (on-face 4.6) (wide 9.2) (drawn "tie-mount") opts))
(fn tie (frame opts ...) (hold frame 4 (drawn "tie") opts))
(fn drawn (kind) (vec "drawn" kind))
(fn rows (row ...) (concat (vec "rows") row))
(fn seat (name x y) (vec "seat" name x y))
(fn on-face (mm) (vec "on-face" mm))
(fn wide (mm) (vec "wide" mm))
(fn out-of (shape mm) (vec "out-of" shape mm))
(fn into (shape mm) (vec "into" shape mm))
; Load-time. Let wires go among the obstacles and find where they come to rest
; together: at their lengths exactly, where bending, weight and contact
; balance, none through a part or another wire, which is proven of the arcs
; they are drawn in. No twist, and no set from earlier bending; friction only
; stops what it would hold. A wire alone moves as much as what moves it. A
; crowded bundle has several rests, as a real one does, and the least change of
; the model can tip it to another, some mm over: tie it, or lay its wires by
; vias, where which one matters. Options:
;   (tied WIRES MM)      wires, by name or place in the list, drawn into a
;                        bundle MM along the first, from its first end and past
;                        its holds, wherever that comes to rest
;   (tied-at WIRES FRAME)   the same at a frame's origin
;   (hangs X Y Z)        the way weight pulls, else -z
;   (clearance MM)       kept from parts and between wires, else 0: resting
; Gives a cable, as wire-bundle does: cable-paths, cable-shapes, cable-colors
; and cut-lengths read it, and (cable-ties cable) gives each tie's middle, the
; way the wires run through it, the radius it closes on and where its lock is. `ink bom` lists the
; wires by name, stock and colour.
(fn tied (wires mm) (vec "tied" wires mm))
(fn tied-at (wires frame) (tied wires (get frame "origin")))
(fn hangs (x y z) (vec "hangs" (vec x y z)))
(fn clearance (mm) (vec "clearance" mm))
(fn settle-wires (wires obstacles opts ...)
  (let ((laid (route-loose wires obstacles opts)) (runs (nth laid 0))
        (paths (map (lambda (r) (cable-path (nth (nth r 0) 2) (nth (nth r 0) 0) 0)) runs)))
    (vec paths (nth laid 3) (map (lambda (r) (nth r 2)) runs) (map (lambda (r) (nth r 1)) runs) (nth laid 1)
      (map (lambda (r) (slice r 3)) runs) (nth laid 2))))
(fn cable-ties (cable) (nth cable 4))
; Loose wires' names, in order.
(fn cable-names (cable) (map (lambda (w) (nth w 0)) (nth cable 5)))
; Each hold as it is: its frame, then (vec X Y RADIUS NAME) for each wire in it, and each room kept, named "".
(fn cable-holds (cable)
  (map (lambda (h) (let ((f (nth h 0)) (o (nth f 0)) (a (nth f 1)) (c (nth f 3)))
         (vec (axes (origin (nth o 0) (nth o 1) (nth o 2)) (x (nth a 0) (nth a 1) (nth a 2)) (z (nth c 0) (nth c 1) (nth c 2))) (nth h 1) (nth h 2))))
       (nth cable 6)))

; ---- harness: cables as parts ----
; In an assembly, (harness NAME CABLE ... [(attr KEY VALUE)]) makes an instance
; NAME of cables: a body for each wire, NAME/WIRE, with its colour, its stock
; and its cut length, and one for each tie and mount, drawn round the wires that
; lie in it. A CABLE is what settle-wires, wire-bundle or ribbon-cable gives. An
; attr is on every wire. `ink bom` reads it.
; Ties are nylon, 2.5 wide and 1.1 thick, their outline tight on circles (vec X
; Y RADIUS ...): the furthest of 24 sides from any. The lock is on the +x side.
(def TIE-T 1.1) (def TIE-W 2.5)
(fn tie-wide () TIE-W)
(fn tie-round (circles)
  (reduce max (map (lambda (k) (let ((g (deg->rad (* 15 k))) (c (cos g)) (s (sin g)))
    (- (+ (* c x) (* s y)) (reduce max (map (lambda (q) (+ (* c (nth q 0)) (* s (nth q 1)) (nth q 2) 0.06)) circles))))) (range 24))))
(fn tie-shape (circles)
  (let ((o (tie-round circles)) (w (reduce max (map (lambda (q) (+ (nth q 0) (nth q 2))) circles))) (m (nth (nth circles 0) 1)))
    (min (max (- o TIE-T) (neg o) (- (abs z) (/ TIE-W 2))) (box-bounds (+ w 0.2) (+ w 2.6) (- m 2.1) (+ m 2.1) -2.1 2.1))))
; A 19 mm pad with a bridge over it, 9.2 square. The tie goes through under the
; bridge's deck and round it, so the deck's corners are in what it is tight on.
(def tie-mount-shape
  (min (box-bounds -9.55 9.55 0 1.7 -9.55 9.55) (subtract (box-bounds -4.6 4.6 1 4.6 -4.6 4.6) (box-bounds -5 5 1.7 3.4 -1.6 1.6))))
; As a part it says (hold NAME (at) (grip 9.2) (face 4.6) (wide 9.2) (tie 1.2)).
(def TIE-DECK (vec (vec -4.6 3.4 0) (vec 4.6 3.4 0) (vec -4.6 4.6 0) (vec 4.6 4.6 0)))
(fn vecs-frame (f)
  (let ((o (nth f 0)) (a (nth f 1)) (c (nth f 3)))
    (axes (origin (nth o 0) (nth o 1) (nth o 2)) (x (nth a 0) (nth a 1) (nth a 2)) (z (nth c 0) (nth c 1) (nth c 2)))))
; What a hold (vec FRAME PACK NAME KIND) and a loose tie (vec AT ALONG RADIUS
; ACROSS) are made of, each in its own frame: (vec KIND FRAME SHAPE). This is
; what a harness draws, and what the wires go round.
(fn hold-solids (h)
  (if (== (nth h 3) "tie-mount")
    (vec (vec "mount" (nth h 0) tie-mount-shape) (vec "tie" (nth h 0) (tie-shape (concat (nth h 1) TIE-DECK))))
    (if (== (nth h 3) "tie") (vec (vec "tie" (nth h 0) (tie-shape (nth h 1)))) (vec))))
(fn loose-tie-solids (t)
  (vec (vec "tie" (vec (nth t 0) (nth t 3) (cross (nth t 1) (nth t 3)) (nth t 1)) (tie-shape (vec (vec 0 0 (nth t 2)))))))
(fn stand-solids (solids) (map (lambda (s) (vec (nth s 0) (place (nth s 2) (vecs-frame (nth s 1))))) solids))
; The parts of a cable, for a harness: (vec KIND NAME FRAME SHAPE COLOR ROUGHNESS WHAT) and, for a wire, whose FRAME is
; none, LENGTH, its SECTION and what is known of it.
(fn harness-parts (cable)
  (let ((list (lambda (k) (if (> (len cable) k) (nth cable k) (vec)))) (section (nth cable 3))
        (part (lambda (s) (if (== (nth s 0) "mount")
          (vec "mount" "" (nth s 1) (nth s 2) (vec 0.62 0.62 0.59) 0.5 "adhesive cable tie mount, 19 x 19 mm")
          (vec "tie" "" (nth s 1) (nth s 2) (vec 0.032 0.032 0.036) 0.45 "cable tie, 2.5 mm, nylon")))))
    (concat
      (map (lambda (p s c i cut)
          (let ((facts (if (> (len cable) 5) (nth (nth cable 5) i) (vec "" "" "" "" 0 "" "" 0 0))))
            (vec "wire" (nth facts 0) 0 s c 0.45 (nth facts 1) cut
              (if (== (len section) (len (nth cable 0))) (vec (nth section i)) section) facts)))
        (nth cable 0) (nth cable 1) (nth cable 2) (range (len (nth cable 0))) (cut-lengths cable))
      (reduce concat (concat (vec (vec)) (map (lambda (h) (map part (hold-solids h))) (list 6))))
      (reduce concat (concat (vec (vec)) (map (lambda (t) (map part (loose-tie-solids t))) (list 4)))))))

; A connector holds its lead flat. Give each lead its own first and last
; piece, a port's lead long, so the twist can run only between them.
(fn line-split (p ds)
  (let ((a (nth p 2)) (b (nth p 3))
        (pts (concat (vec a) (map (lambda (d) (+ a (* (/ d (nth p 1)) (- b a)))) ds) (vec b))))
    (map (lambda (i) (path-line (nth pts i) (nth pts (+ i 1)))) (range (- (len pts) 1)))))
(fn ribbon-leads (P la lb)
  (let ((pieces (nth P 0)) (one (== (len pieces) 1)) (head (nth pieces 0)) (tail (nth pieces -1))
        (cut (lambda (p d other) (* (== (nth p 0) 0) (> d 1e-9) (< (+ d 1e-9 (* one other)) (nth p 1)))))
        (from (if (cut head la lb) (vec la) (vec)))
        (to (if (cut tail lb la) (vec (- (nth tail 1) lb)) (vec))))
    (cable-path (if one (line-split head (concat from to))
                  (concat (line-split head from) (slice pieces 1 -1) (line-split tail to)))
                (nth P 1) 0)))
; Carry the width direction through each bend by rotation about its axis.
; Spread the residual roll needed at the far socket by length over the
; straights between the leads; the leads, in their connectors, stay flat.
; Each bend is an exact annular sector in its own plane, with the section
; at a constant angle to the axis. No faceting or sampled lengths.
(fn ribbon-sweep (P end-row width thickness)
  (let ((pieces (nth P 0)) (last (- (len pieces) 1))
        (free (lambda (i) (* (== (nth (nth pieces i) 0) 0) (> i 0) (< i last))))
        (frames (fold (lambda (acc i)
                        (let ((p (nth pieces i)) (prev (nth acc -1)) (w (nth prev 0)) (s (nth prev 1)))
                          (concat acc (vec (if (== (nth p 0) 0)
                            (vec w (+ s (* (free i) (nth p 1))))
                            (vec (rmf-step (path-piece-tangent p 0) w (path-piece-tangent p (nth p 1))) s))))))
                      (vec (vec (nth P 1) 0)) (range (len pieces))))
        (back (nth (nth frames -1) 0)) (tn (path-piece-tangent (nth pieces -1) (nth (nth pieces -1) 1)))
        (twist (atan2 (dot (cross back end-row) tn) (dot back end-row)))
        (run (nth (nth frames -1) 1))
        (rate (if (> run 0) (/ twist run)
                (if (< (abs twist) 1e-9) 0
                  (error "a ribbon turned between its sockets needs a straight between its leads to twist along: give it a (length MM), whose slack has straights")))))
    (vec twist (tag routed-cable (reduce min (map (lambda (p i)
      (let ((f (nth frames i)) (w (nth f 0)) (line (== (nth p 0) 0))
            (u (if line w (nth p 3))) (t0 (path-piece-tangent p 0))
            (c (path-piece-coords (vec pieces u 1 (nth P 3)) i))
            (s (- (nth c 0) (nth (nth P 3) i)))
            (roll (* rate (+ (nth f 1) (if (free i) (clamp s 0 (nth p 1)) 0))))
            (angle (+ roll (atan2 (dot (cross u w) t0) (dot u w))))
            (across (- (* (cos angle) (nth c 2)) (* (sin angle) (nth c 1))))
            (high (+ (* (sin angle) (nth c 2)) (* (cos angle) (nth c 1)))))
        (max (- (abs across) (* 0.5 width)) (- (abs high) (* 0.5 thickness)) (nth c 3))))
      pieces (range (len pieces))))))))
; Given (folded R) a ribbon never twists. It bends only about its width, at
; bend or gentler, and turns in its own plane by folding flat over a crease
; at 45 degrees, rolled at radius R: a quarter turn to the side, 2 R up, its
; other face out. Rows in one plane take no fold, square rows one, parallel
; rows set apart across the ribbon two. The pieces are lines, arcs and, for
; a fold, helices: half a turn along the crease, climbing R per radian.
(fn folded-path (a b obstacles width thickness gap bend crease bias more ...)
  (routed-path (if (== (len more) 0) (route-folds a b obstacles width thickness gap bend crease bias)
                 (route-folds a b obstacles width thickness gap bend crease bias (nth more 0)))
               a))
; A fold's crease: a point on it and the direction square to it, in the
; ribbon's plane, that the fold lies beyond. The flats either side end on it.
(fn fold-crease (p) (vec (path-piece-start p) (cross (nth p 3) (nth p 5))))
; The pin row past a piece: a bend turns about it, a fold half round its crease.
(fn fold-row (p w) (if (== (nth p 0) 2) (- (* (* 2 (dot w (nth p 3))) (nth p 3)) w) w))
; The strip round a fold, hw and ht half its width and thickness: a wall
; about the crease, cut where the ribbon's edges wind along it. Unrolled at
; its middle that cut is straight and its distance true; nearer the crease
; it is steeper by at most hypot(1, R / rho) / sqrt 2, so it is divided by
; its slope at rho = rin and, inside that, held under the wall's own
; distance: the whole falls no faster than space, and so is never more than
; the distance to the ribbon. And how far across the ribbon that is, W its row
; before the fold.
(fn fold-strip (p w hw ht)
  (let ((c (nth p 2)) (u (nth p 3)) (r (nth p 4)) (f (nth p 5)) (climb (nth p 7))
        (q (- here c)) (s (dot q u)) (beyond (dot q (cross u f))) (up (dot q f)) (rho (len2 beyond up))
        (rin (* 0.75 (- r ht))) (slope (* (sqrt 0.5) (len2 1 (/ r rin))))
        (wound (- s (* climb (atan2 (max beyond 0) up)))) (edge (* (sqrt 0.5) (- (abs wound) (* (sqrt 2) hw))))
        (mid (* 0.5 pi climb)))
    (vec (max (- (abs (- rho r)) ht)
              (min (/ edge slope) (+ rho (- r ht (* 2 rin))))
              (- (abs (- s mid)) (abs mid) (* (sqrt 2) hw))
              (- (neg beyond) fold-lap))
         (* wound (dot w u)))))
; Runs overlap this much where they meet, so no zero shows inside the ribbon:
; a flat leaves the bend or fold it runs into by its square over 2 R.
(def fold-lap 1e-6)
; Every piece's strip, and how far across the ribbon here is by that piece, from
; its middle toward the end of its row.
(fn folded-strips (P width thickness)
  (let ((pieces (nth P 0)) (last (- (len pieces) 1)) (hw (* 0.5 width)) (ht (* 0.5 thickness))
        (rows (fold (lambda (acc p) (concat acc (vec (fold-row p (nth acc -1))))) (vec (nth P 1)) pieces))
        (fold? (lambda (i) (if (< i 0) 0 (if (> i last) 0 (== (nth (nth pieces i) 0) 2))))))
    (map (lambda (p i)
      (let ((w (nth rows i)) (across (dot (- here (nth p 2)) w)))
        (if (== (nth p 0) 2) (fold-strip p w hw ht)
          (if (== (nth p 0) 1)
            (let ((c (path-piece-coords (vec pieces (nth p 3) 1 (nth P 3)) i)))
              (vec (path-piece "within" p (len2 hw ht)
                     (max (- (abs across) hw) (- (abs (nth c 1)) ht) (- (nth c 3) fold-lap))) across))
            (let ((along (path-piece-tangent p 0)) (q (- here (nth p 2)))
                  (end (lambda (j k at out)
                         (if (fold? j) (let ((e (fold-crease (nth pieces j)))) (- (dot (- here (nth e 0)) (nth e 1)) fold-lap))
                           (- (dot (- here at) out) (if (== i k) 0 fold-lap))))))
              (vec (max (- (abs across) hw) (- (abs (dot q (cross along w))) ht)
                        (end (- i 1) 0 (nth p 2) (neg along)) (end (+ i 1) last (nth p 3) along)) across))))))
      pieces (range (len pieces)))))
(fn folded-sweep (P width thickness)
  (tag routed-cable (lipschitz 1 (reduce min (map (lambda (s) (nth s 0)) (folded-strips P width thickness))))))
; What such a ribbon of N wires is painted, A, and B over its first, which is
; how one sees which way round it goes: with a darker line between two wires.
(fn folded-paint (P width thickness n a b)
  (let ((near (fold (lambda (acc s) (vec (min (nth acc 0) (nth s 0)) (select (- (nth s 0) (nth acc 0)) (nth s 1) (nth acc 1))))
                    (vec 1e9 0) (folded-strips P width thickness)))
        (k (* n (+ 0.5 (/ (nth near 1) width))))
        (wire (select (- k 1) b a)))
    (select (- 0.33 (abs (- (mod k 1) 0.5))) (* 0.55 wire) wire)))
; The half diagonal bounds all orientations, including during a twist.
(fn ribbon-cable (a b obstacles width thickness gap bend color opts ...)
  (if (<= (min width thickness) 0) (error "ribbon width and thickness must be positive")
    (let ((opts (routing-known opts 1)) (creases (routing-options opts 2)))
      (if (> (len creases) 1) (error "expected one optional (folded RADIUS)")
        (if (== (len creases) 1)
          (let ((l (routing-length opts)) (bias (routing-bias opts)) (r (fold-radius (nth creases 0)))
                (p (if (== (len l) 0) (folded-path a b obstacles width thickness gap bend r bias)
                     (folded-path a b obstacles width thickness gap bend r bias (nth l 0)))))
            (vec (vec p) (vec (folded-sweep p width thickness)) (vec color) (vec width thickness 0)))
          (let ((run (nth (routing a b obstacles (* 0.5 (len2 width thickness)) gap bend 1 0 opts) 0)) (r (nth run 0)) (end (nth run 1))
                (p (if (moving? r) r (ribbon-leads r (nth a 2) (nth b 2))))
                (sweep (if (moving? r) (vec (nth r 5) (moving-ribbon r end width thickness))
                         (ribbon-sweep p end width thickness))))
            (vec (vec p) (vec (nth sweep 1)) (vec color) (vec width thickness (nth sweep 0)))))))))

;; ---------------------------------------------------------------- patterns

; n copies of f, turned evenly about z or stepped by (dx dy dz).
(fn pattern-polar (f n) (reduce min (map (lambda (i) (rotate-z f (/ (* 360 i) n))) (range n))))
(fn pattern-linear (f n dx dy dz) (reduce min (map (lambda (i) (move f (* i dx) (* i dy) (* i dz))) (range n))))
; n points evenly on a circle of radius r about z, the first deg from +x.
(fn polar-points (n r deg)
  (map (lambda (i) (let ((a (deg->rad (+ deg (/ (* 360 i) n))))) (vec (* r (cos a)) (* r (sin a)) 0))) (range n)))
; The four corners (+-hx, +-hy, 0) of a rectangle.
(fn rect-points (hx hy) (vec (vec hx hy 0) (vec (neg hx) hy 0) (vec (neg hx) (neg hy) 0) (vec hx (neg hy) 0)))

;; ---------------------------------------------------------------- thread frames
;
; A thread frame is one in which a thread is thread-iso's right-hand helix
; about z, in its phase. Turned half over about x it is still one. Tapped
; holes' frames (tap-0 ...) and nuts' and screws' seats are thread frames,
; so a screw seated face to face on a tap's frame, or a nut on a screw's,
; is in phase however the tapped part was turned. Seated h further out
; (past a washer or a plate), place it at (at (along-thread h p) F): moved
; h along z and turned with the helix. A part places its taps at its
; frames, (at-frames tap frames), and declares the same frames. Turned
; copies of a tap (a bolt circle) keep phase, which follows the frame. A
; mirror is not a frame: a mirrored tap is left-hand.
(fn along-thread (h p) (at (rot-z (* 360 (/ h p))) (move 0 0 h)))
; The ring about z where an ISO thread of size d and pitch p meets its
; mate: from just inside the external thread's root (d/2 - 0.613p) to past
; the internal one's (d/2). It is what turns into the mate, not what is
; pushed.
(fn thread-band (d p) (max (- (len2 x y) (+ (* 0.5 d) (* 0.5 p))) (- (- (* 0.5 d) (* 0.65 p)) (len2 x y))))
(fn at-frames (f frames) (reduce min (map (lambda (F) (place f F)) frames)))
; Unturned frames at each point (vec x y z): copies of f at points are
; (at-frames f (point-frames points)).
(fn point-frames (points) (map (lambda (q) (at (move (nth q 0) (nth q 1) (nth q 2)))) points))

;; ---------------------------------------------------------------- assembly & CAD helpers
;
; Cardinal face orientations: each frame's local +z points outward along
; that world axis, so (face-at +x px py pz) or (at +x (move px py pz))
; seats a part or fastener facing +x at (px, py, pz).
(def +x (at (rot-y 90)))
(def -x (at (rot-y -90)))
(def +y (at (rot-x -90)))
(def -y (at (rot-x 90)))
(def +z (at))
(def -z (at (rot-x 180)))
(fn face-at (dir px py pz) (at dir (move px py pz)))
; Offset any frame f in its own local coordinates.
(fn offset-frame (f dx dy dz) (at (move dx dy dz) f))
; Offset every frame in a list in its own local coordinates, or transform every
; local frame into a placed target frame `base` (preserving dependency tracking).
(fn offset-frames (frames dx dy dz) (map (lambda (f) (offset-frame f dx dy dz)) frames))
(fn frames-at (frames base) (map (lambda (f) (at f base)) frames))
; 180-degree right-handed half-turns of a frame (or standalone steps with no arg):
;   flip-z: rot-x 180 (+x, -y, -z) — opposes normal z while keeping x aligned
;   flip-x: rot-y 180 (-x, +y, -z) — opposes normal z and flips x, keeping y
;   flip-y: rot-z 180 (-x, -y, +z) — spins 180 deg in-plane, keeping normal z
(fn flip-z (more ...)
  (if (== (len more) 0) (at (rot-x 180)) (at (rot-x 180) (nth more 0))))
(fn flip-x (more ...)
  (if (== (len more) 0) (at (rot-y 180)) (at (rot-y 180) (nth more 0))))
(fn flip-y (more ...)
  (if (== (len more) 0) (at (rot-z 180)) (at (rot-z 180) (nth more 0))))
; Mating anchor on parent face frame `f` with optional axial twist `deg` about
; f's outward +z and outward gap/clearance `dz` along f's +z.
; Pair with a child's outward face frame CFRAME:
;   (instance child part (mate-face (frame-of parent front) 90 0.2mm) back)
; (`instance` with CFRAME opposes child-face +z against WHERE +z natively).
; For a child placed WITHOUT CFRAME whose +z must oppose `f`, wrap with flip-z:
;   (instance child part (flip-z (mate-face (frame-of parent front) 90 0.2mm)))
(fn mate-face (f more ...)
  (let ((deg (if (> (len more) 0) (nth more 0) 0))
        (dz (if (> (len more) 1) (nth more 1) 0)))
    (at (rot-z deg) (move 0 0 dz) f)))
; Convert a reflected (left-handed) frame into a right-handed frame with the
; same origin, x and z (useful when mounting un-mirrored catalog hardware onto
; a frame exported by a mirrored subassembly).
(fn right-handed (f) (axes (origin (get f "origin")) (x (get f "x")) (z (get f "z"))))

; Heel-based angle stock and natural-order extruded gussets.
; (angle-frame heel d1 d2): frame at outer heel corner `heel` (3-vec), legs
; along unit vectors `d1` (+x) and `d2` (+y), extrusion along d1 x d2 (+z).
(fn angle-frame (heel d1 d2) (axes (origin heel) (x d1) (z (cross d1 d2))))
; Centred frame for catalog angle stock whose origin sits half a leg width
; inside the outer heel corner.
(fn angle-stock-frame (heel d1 d2 w1 w2)
  (let ((o (+ heel (* (* 0.5 w1) d1) (* (* 0.5 w2) d2))))
    (axes (origin o) (x d1) (z (cross d1 d2)))))
; L-angle solid with outer heel along z in [0, length], legs w1 along +x and
; w2 along +y, wall thickness th.
(fn angle-bar (w1 w2 th length)
  (min (box-bounds 0 w1 0 th 0 length)
       (box-bounds 0 th 0 w2 0 length)))
(fn angle-at (heel d1 d2 w1 w2 th length)
  (place (angle-bar w1 w2 th length) (angle-frame heel d1 d2)))
; Extruded polygon gussets in natural coordinate order:
;   gusset-x: pts are (vec y z [bulge r]), extruded along x from x0 to x1
;   gusset-y: pts are (vec x z [bulge r]), extruded along y from y0 to y1
;   gusset-z: pts are (vec x y [bulge r]), extruded along z from z0 to z1
(fn gusset-x (pts x0 x1) (extrude-x (polygon pts) (min x0 x1) (max x0 x1)))
(fn gusset-y-pt (p)
  (if (== (len p) 2) (vec (nth p 1) (nth p 0))
    (if (== (len p) 3) (vec (nth p 1) (nth p 0) (neg (nth p 2)))
      (vec (nth p 1) (nth p 0) (neg (nth p 2)) (nth p 3)))))
(fn gusset-y (pts y0 y1) (extrude-y (polygon (map gusset-y-pt pts)) (min y0 y1) (max y0 y1)))
(fn gusset-z (pts z0 z1) (extrude-z (polygon pts) (min z0 z1) (max z0 z1)))

;; ---------------------------------------------------------------- FRC box tubing
;
; Cut-to-length perforated 6061-T6 aluminum box tubing (WCP / REV / VersaFrame
; conventions): section centred in xy (width along x, height along y), cut ends
; at z = 0 and z = length. Standard 0.5 in (12.7 mm) FRC hole grid with #10
; clearance (0.196 in = 4.9784 mm; pass 0.201in for #7 free-fit or 5mm for REV).
; Pattern modes: "grid" (default: 0.5 in grid on wide & narrow faces), "center"
; (single centre row on all 4 faces), "wide" (grid on +-y faces only), "narrow"
; (grid on +-x faces only), "none" (unperforated).
(fn tube-hole-row (offset length pitch diameter phase)
  (let ((z0 (* 0 length))
        (span (- length (* 2 phase)))
        (r (* 0.5 diameter)))
    (if (< span (* -1e-6 pitch))
      1e9
      (let ((last-c (+ phase (* pitch (floor (+ (/ span pitch) 1e-6))))))
        (max (move (repeat-z (lipschitz 1 (- (len2 (- x (+ offset z0)) z) r)) pitch) 0 0 phase)
             (slab-z (- phase r) (+ last-c r)))))))
(fn tube-face-holes (span length pitch diameter phase grid)
  (let ((z0 (* 0 span)))
    (if grid
      (let ((n (max 1 (- (floor (+ (/ span pitch) 1e-6)) 1))))
        (reduce min (map (lambda (i)
                           (tube-hole-row (+ (* -0.5 span) (* pitch (+ i 1))) length pitch diameter phase))
                         (range n))))
      (tube-hole-row z0 length pitch diameter phase))))
(fn frc-tube (w h wall length more ...)
  (let ((n (len more))
        (pattern (if (> n 0) (nth more 0) "grid"))
        (pitch (if (> n 1) (nth more 1) 12.7))
        (hole-d (if (> n 2) (nth more 2) 4.9784))
        (phase (if (> n 3) (nth more 3) pitch))
        (outer-r (if (> n 4) (nth more 4) (* 0 wall)))
        (inner-r (if (> n 5) (nth more 5) (max (* 0 wall) (- outer-r wall))))
        (iw (- w (* 2 wall)))
        (ih (- h (* 2 wall)))
        (outer (if (> outer-r 0) (rounded-rect-2d w h outer-r) (rect-2d w h)))
        (inner (if (> inner-r 0) (rounded-rect-2d iw ih inner-r) (rect-2d iw ih)))
        (shell (check (value iw > 0)
                 (check (value ih > 0)
                   (check (value length > 0)
                     (max (tag outside outer)
                          (tag inside (neg inner))
                          (tag cut-ends (slab-z (* 0 length) length))))))))
    (if (== pattern "none") shell
      (if (== pattern "center")
        (subtract shell (tag mounting-holes
          (min (tube-face-holes w length pitch hole-d phase 0)
               (rotate-z (tube-face-holes h length pitch hole-d phase 0) 90))))
        (if (== pattern "grid")
          (subtract shell (tag mounting-holes
            (min (tube-face-holes w length pitch hole-d phase 1)
                 (rotate-z (tube-face-holes h length pitch hole-d phase 1) 90))))
          (if (== pattern "wide")
            (subtract shell (tag mounting-holes (tube-face-holes w length pitch hole-d phase 1)))
            (if (== pattern "narrow")
              (subtract shell (tag mounting-holes (rotate-z (tube-face-holes h length pitch hole-d phase 1) 90)))
              (error "frc-tube: pattern must be \"grid\", \"center\", \"wide\", \"narrow\" or \"none\", got" pattern))))))))
(fn box-tube-2x1 (length more ...)
  (let ((n (len more))
        (wall (if (> n 0) (nth more 0) 3.175))
        (pattern (if (> n 1) (nth more 1) "grid"))
        (hole-d (if (> n 2) (nth more 2) 4.9784))
        (phase (if (> n 3) (nth more 3) 12.7))
        (outer-r (if (> n 4) (nth more 4) (* 0 wall))))
    (frc-tube 50.8 25.4 wall length pattern 12.7 hole-d phase outer-r)))
(fn box-tube-1x1 (length more ...)
  (let ((n (len more))
        (wall (if (> n 0) (nth more 0) 3.175))
        (pattern (if (> n 1) (nth more 1) "grid"))
        (hole-d (if (> n 2) (nth more 2) 4.9784))
        (phase (if (> n 3) (nth more 3) 12.7))
        (outer-r (if (> n 4) (nth more 4) (* 0 wall))))
    (frc-tube 25.4 25.4 wall length pattern 12.7 hole-d phase outer-r)))
; Named face frames on a box tube of width w (x), height h (y), length L (z in [0, L]).
; Origin sits on the centre of the named face with local +z pointing outward:
;   "base" / "end-0" : z = 0, outward -z
;   "end-1"          : z = L, outward +z
;   "+x" / "right"   : x = +w/2, z = L/2, outward +x
;   "-x" / "left"    : x = -w/2, z = L/2, outward -x
;   "+y" / "front"   : y = +h/2, z = L/2, outward +y
;   "-y" / "back"    : y = -h/2, z = L/2, outward -y
(fn tube-face-frame (w h length face)
  (let ((hx (* 0.5 w)) (hy (* 0.5 h)) (hz (* 0.5 length)))
    (if (== face "base") (at (rot-x 180))
      (if (== face "end-0") (at (rot-x 180))
        (if (== face "end-1") (at (move 0 0 length))
          (if (== face "+x") (face-at +x hx 0 hz)
            (if (== face "right") (face-at +x hx 0 hz)
              (if (== face "-x") (face-at -x (neg hx) 0 hz)
                (if (== face "left") (face-at -x (neg hx) 0 hz)
                  (if (== face "+y") (face-at +y 0 hy hz)
                    (if (== face "front") (face-at +y 0 hy hz)
                      (if (== face "-y") (face-at -y 0 (neg hy) hz)
                        (if (== face "back") (face-at -y 0 (neg hy) hz)
                          (error "tube-face-frame: face must be \"base\", \"end-0\", \"end-1\", \"+x\"/\"right\", \"-x\"/\"left\", \"+y\"/\"front\" or \"-y\"/\"back\", got" face))))))))))))))
; Outer-surface frame centred on hole `idx` (0, 1, ...) of a box tube (w x h)
; placed at `tube-frame` (pass `(at)` in tube-local coordinates, or `(frame-of upright)`
; in an assembly). Outward +z points out of `face` ("+y"/"front", "-y"/"back",
; "+x"/"right", "-x"/"left"). Optional: `row` (integer row offset from centre,
; default 0; e.g. -1, 0, +1 for a 2x1 tube's three wide-face rows), `pitch`
; (default 0.5in = 12.7mm), `phase` (default pitch = 0.5in from z = 0).
(fn tube-hole-frame (tube-frame w h face idx more ...)
  (let ((n (len more))
        (row (if (> n 0) (nth more 0) 0))
        (pitch (if (> n 1) (nth more 1) 12.7))
        (phase (if (> n 2) (nth more 2) pitch))
        (zc (+ phase (* idx pitch)))
        (rc (* row pitch))
        (hx (* 0.5 w)) (hy (* 0.5 h))
        (local (if (== face "+y") (face-at +y rc hy zc)
                 (if (== face "front") (face-at +y rc hy zc)
                   (if (== face "-y") (face-at -y rc (neg hy) zc)
                     (if (== face "back") (face-at -y rc (neg hy) zc)
                       (if (== face "+x") (face-at +x hx rc zc)
                         (if (== face "right") (face-at +x hx rc zc)
                           (if (== face "-x") (face-at -x (neg hx) rc zc)
                             (if (== face "left") (face-at -x (neg hx) rc zc)
                               (error "tube-hole-frame: face must be \"+y\"/\"front\", \"-y\"/\"back\", \"+x\"/\"right\" or \"-x\"/\"left\", got" face)))))))))))
    (at local tube-frame)))
; List of hole frames on a tube face from `specs`: each item is either an
; integer hole index `idx` (centre row 0) or `(vec idx row)` (e.g. `(vec 0 -1)`
; for hole 0 on row -1). Preserves dependency tracking on `tube-frame`.
(fn tube-hole-frames (tube-frame w h face specs more ...)
  (map (lambda (s)
         (let ((k (len (flatten (vec s))))
               (idx (if (== k 1) s (nth s 0)))
               (row (if (== k 1) 0 (nth s 1))))
           (apply tube-hole-frame (concat (vec tube-frame w h face idx row) more))))
       specs))

;; ---------------------------------------------------------------- bolted joints
;
; Single-source-of-truth pattern for bolted stacks: define ONE list of hole
; frames with (hole-frame dir px py pz), cut every plate with
; (drill-holes plate holes r depth), and place bolts, nuts and nylock contact
; zones from the exact same list using (nut-frame ...) and (nylock-zone ...).
(fn hole-frame (dir px py pz) (face-at dir px py pz))
(fn hole-cutter (r depth) (cylinder-z r (* 2 depth)))
(fn drill-holes (shape frames r depth)
  (if (== (len frames) 0) shape
    (subtract shape (at-frames (hole-cutter r depth) frames))))
; In-phase nut seat frame `grip` mm along the thread from a bolt's `seat` frame
; (if pitch <= 0, advances `grip` without helical twist for unthreaded nuts).
(fn nut-frame (bolt-seat grip pitch)
  (if (> pitch 0) (at (along-thread grip pitch) bolt-seat) (at (move 0 0 grip) bolt-seat)))
; Contact zone around a nylock nut's nylon insert (default 0.1 mm margin).
(fn nylock-zone (insert more ...)
  (let ((margin (if (> (len more) 0) (nth more 0) 0.1)))
    (- insert margin)))
; Single-source-of-truth fastener stack spec:
;   (fastener-stack frames grip hole-r [pitch [depth]])
; One definition drives hole cutting (stack-drill / stack-cutter), bolt placement,
; in-phase flipped nut placement (stack-nut-frames), and declarative (bolt-pattern ...).
; Defaults: pitch = 25.4/32 mm (#10-32), depth = grip + 4 mm.
(fn fastener-stack (frames grip hole-r more ...)
  (let ((n (len more))
        (pitch (if (> n 0) (nth more 0) (/ 25.4 32)))
        (depth (if (> n 1) (nth more 1) (+ grip 4))))
    (vec frames grip hole-r pitch depth)))
(fn stack-frames (s) (nth s 0))
(fn stack-grip (s) (nth s 1))
(fn stack-hole-r (s) (nth s 2))
(fn stack-pitch (s) (nth s 3))
(fn stack-depth (s) (nth s 4))
(fn stack-cutter (s)
  (let ((fs (stack-frames s)))
    (if (== (len fs) 0) 1e9
      (at-frames (hole-cutter (stack-hole-r s) (stack-depth s)) fs))))
(fn stack-drill (shape s)
  (drill-holes shape (stack-frames s) (stack-hole-r s) (stack-depth s)))
(fn stack-nut-frames (s)
  (let ((g (stack-grip s)) (p (stack-pitch s)))
    (map (lambda (f) (nut-frame (flip-z f) g p)) (stack-frames s))))
(fn stack-at (s base)
  (vec (frames-at (stack-frames s) base) (stack-grip s) (stack-hole-r s) (stack-pitch s) (stack-depth s)))
(fn stack-offset (s dx dy dz)
  (vec (offset-frames (stack-frames s) dx dy dz) (stack-grip s) (stack-hole-r s) (stack-pitch s) (stack-depth s)))
; Minimum fastener length for a given grip and nut height (default 2 mm thread
; protrusion past the nut), and shortest standard length from `lengths` that
; satisfies it.
(fn fastener-min-length (grip nut-h more ...)
  (+ grip nut-h (if (> (len more) 0) (nth more 0) 2)))
(fn fastener-pick-length (grip nut-h lengths more ...)
  (let ((need (apply fastener-min-length (concat (vec grip nut-h) more)))
        (best (fold (lambda (acc l) (if (>= l need) (if (< acc 0) l (min acc l)) acc)) -1 lengths)))
    (if (< best 0) (error "fastener-pick-length: no length in list reaches minimum length" need) best)))
; Lightweight parametric schematic bolt and nut (seat frame at z = 0, shank
; along -z, matching catalog fastener conventions) for concept/skeleton models.
(fn schematic-bolt (dia length head-r head-h)
  (min (move (cylinder-z head-r head-h) 0 0 (* 0.5 head-h))
       (tag shank (move (cylinder-z (* 0.5 dia) length) 0 0 (* -0.5 length)))))
(fn schematic-nut (flats height bore-r)
  (subtract (extrude-z (hexagon-2d flats) (* 0 height) height)
            (cylinder-z bore-r (* 3 height))))

;; ---------------------------------------------------------------- schematic mechanisms (507 movements)
;
; Concept/skeleton-fidelity mechanism primitives (gears, pulleys, belt/chain
; runs and moving cable/rope paths) for layout and kinematics before real
; catalog hardware is selected.
; Pitch-radius gear blank centred on z = 0 with a shallow reference notch on +x
; so spin is visible in renders; optional bore radius.
(fn schematic-gear (pitch-r face more ...)
  (let ((bore (if (> (len more) 0) (nth more 0) 0))
        (notch (move (box (* 0.35 pitch-r) (* 0.12 pitch-r) (+ face 2)) (* 0.85 pitch-r) 0 0))
        (blank (subtract (cylinder-z pitch-r face) notch)))
    (if (> bore 0) (subtract blank (cylinder-z bore (+ face 2))) blank)))
; Centre distance and driven angle for a schematic gear pair (negative r2 for
; an internal ring gear).
(fn gear-pair-distance (r1 r2) (+ r1 r2))
(fn gear-pair-turn (r1 r2 angle) (neg (* (/ r1 r2) angle)))
; Flanged schematic pulley/sheave blank centred on z = 0 with an off-centre
; indicator hole so rotation is visible; optional bore-r and flange-r.
(fn schematic-pulley (pitch-r width more ...)
  (let ((bore (if (> (len more) 0) (nth more 0) 0))
        (flange-r (if (> (len more) 1) (nth more 1) (+ pitch-r (* 0.25 width))))
        (ft (max (* 0.15 width) 0.5))
        (hub (cylinder-z pitch-r width))
        (flanges (min (move (cylinder-z flange-r ft) 0 0 (* 0.5 (- width ft)))
                      (move (cylinder-z flange-r ft) 0 0 (* -0.5 (- width ft)))))
        (marker (move (cylinder-z (* 0.12 pitch-r) (+ width 2)) (* 0.55 pitch-r) 0 0))
        (body (subtract (min hub flanges) marker)))
    (if (> bore 0) (subtract body (cylinder-z bore (+ width 2))) body)))
; Closed schematic belt/chain pitch path in XY around circles (p1, r1) and
; (p2, r2), and its swept rectangular band of radial thickness and axial width.
(fn schematic-belt-path (p1 r1 p2 r2)
  (belt-loop-path (vec (vec (nth p1 0) (nth p1 1) r1 1)
                       (vec (nth p2 0) (nth p2 1) r2 1))))
(fn schematic-belt-run (p1 r1 p2 r2 thickness width)
  (path-sweep (rect-2d thickness width) (schematic-belt-path p1 r1 p2 r2)))
; Moving 3D cable/rope visuals: exact 3D capsule span from p1 to p2, multi-point
; rope path, and cascade sheave wrap (anchor -> tangent -> wrap -> tangent -> tie)
; that follows live frame positions over time t.
(fn rope-span (p1 p2 r)
  (lipschitz 1 (- (segment-distance-at here p1 p2) r)))
(fn rope-path (pts r)
  (lipschitz 1 (- (polyline-distance pts) r)))
(fn cascade-rope-visual (anchor-p sheave-p sheave-axis sheave-r tie-p rope-r)
  (let ((z0 (* 0 (+ sheave-r (nth anchor-p 0) (nth anchor-p 1) (nth anchor-p 2)
                    (nth sheave-p 0) (nth sheave-p 1) (nth sheave-p 2)
                    (nth tie-p 0) (nth tie-p 1) (nth tie-p 2))))
        (zv (vec z0 z0 z0))
        (ap (+ anchor-p zv)) (sp (+ sheave-p zv)) (tp (+ tie-p zv))
        (ax (unit sheave-axis))
        (da (- ap sp))
        (da-p (- da (* (dot da ax) ax)))
        (ua (unit da-p)) (na (cross ax ua)) (ka (/ sheave-r (norm da-p)))
        (ta (+ sp (* sheave-r (- (* ka ua) (* (sqrt (- 1 (square ka))) na)))))
        (dt (- tp sp))
        (dt-p (- dt (* (dot dt ax) ax)))
        (ut (unit dt-p)) (nt (cross ax ut)) (kt (/ sheave-r (norm dt-p)))
        (tt (+ sp (* sheave-r (+ (* kt ut) (* (sqrt (- 1 (square kt))) nt)))))
        (down (unit (+ ua ut)))
        (d-cut (max (dot down ta) (dot down tt)))
        (wrap-frame (axes (origin sp) (x (unit (- ta sp))) (z ax)))
        (wrap (max (place (torus-z sheave-r rope-r) wrap-frame)
                   (half-space (nth down 0) (nth down 1) (nth down 2) d-cut))))
    (min (rope-span ap ta rope-r)
         (rope-span tt tp rope-r)
         wrap)))

;; ---------------------------------------------------------------- build order
;
; A build order is a vec of steps, the parts in the order they go in.
; (build-step part from into ...): the part (a path under the assembly, as
; text), the unit vec it comes in from, and the parts its thread turns into
; (a T-nut, a tapped part). (build-laid part): a part laid in place by hand
; (a belt), with no straight path. A step's path starts (build-length s
; part box) mm out along from, where the part's box is past that of the
; parts placed before it: as if from infinity. box is their (bounds ...),
; found once as the model loads: it is refused for parts that move with t
; and reads ranged params at their set value, so a build order is for an
; assembly at rest. Step k is buildable if its part, moved by every u in
; 0..1 of that path ((build-along f s length u), u a ranged param), is
; disjoint from the parts placed before it but those it turns into (the
; assembly except (build-left-out order k)), and from each of those but
; the thread's band about its axis (thread-band on its drive frame).
; Outside the band its core and head meet that part as any other part
; would, so a screw longer than its blind tap, or coming in off its
; thread's axis, fails.
(fn build-step (part from into ...) (vec part from into))
(fn build-laid (part) (vec part (vec 0 0 0) (vec)))
(fn build-later (order k) (map (lambda (s) (nth s 0)) (slice order k)))
(fn build-into (order k) (nth (nth order k) 2))
(fn build-left-out (order k) (concat (build-later order k) (build-into order k)))
(fn build-length (s part box)
  (let ((v (nth s 1)) (p (bounds part))
        (along (lambda (b f) (reduce + (map (lambda (i) (f (* (nth v i) (nth (nth b 0) i)) (* (nth v i) (nth (nth b 1) i)))) (range 3))))))
    (max 0 (- (along box max) (along p min)))))
(fn build-along (f s length u)
  (let ((d (* u length)) (v (nth s 1))) (move f (* d (nth v 0)) (* d (nth v 1)) (* d (nth v 2)))))

;; ---------------------------------------------------------------- lettering
;
; Solid letters from outline fonts: names, signs and labels to print, cut,
; emboss or engrave. A font is (font NAME [(AXIS v) ...]), built in: one std
; vendors, or a .ttf or .otf file (a path relative to the file naming it),
; at a point of its variation axes (wght: 400 regular, 700 bold):
;   "sans"     Lexend: a plain sans; wght 100..900
;   "rounded"  Fredoka: rounded ends, kind to printing; wght 300..700, wdth 75..125
;   "serif"    Bitter: a slab serif; wght 100..900
;   "script"   Pacifico: a joined script, a word one piece
; Licences: std/fonts. (get F "cap-height") and its other metrics
; ("ascender", "descender", "line-gap", "x-height") are in ems;
; "axis-ranges" says what each axis takes. A character the font lacks is an
; error naming it.
;
; Lettering is laid out, then made a shape:
;   (lettering text F h)        cap height h (mm), centred on the origin
;   (lettering-styled text F h tracking leading align)
;       tracking: added between letters (mm; a joined script stays joined
;       only at 0 or less). leading: baseline to baseline, a multiple of the
;       font's line height. align: 0 left, 0.5 centred, 1 right, each line;
;       where x = 0 falls on a line. A "\n" starts a line. y = 0 is
;       halfway up from the last line's baseline to the first's caps.
;   (lettering-2d L)            its letters, a 2D profile (as polygon's:
;                               1-Lipschitz, never above the distance)
;   (lettering-box L)           the letters' box, (vec x0 y0 x1 y1)
;   (lettering-along-2d L P s)  along a path in the xy plane (std's paths),
;                               the layout's x = 0 at s mm along it and its
;                               y = 0 (halfway up the caps, one line) on
;                               it: each letter turned to the path, its
;                               up the path's y (z cross its direction)
;   (lettering-around-2d L r a out)
;                               round a circle of radius r about the
;                               origin, its x = 0 at a degrees
;                               (counter-clockwise from +x), its y = 0 on
;                               the circle: out 1 runs clockwise, the
;                               letters' tops outward (a coin's top), out
;                               0 counter-clockwise, tops inward (its foot)
;   (lettering-max chars n F h tracking)
;       (vec width y0 y1): a sound bound on the box of any line of up to n
;       characters from the text `chars`: its width, and how low and high
;       its letters reach from the baseline. What a claim about every text
;       a customer may type reads (examples/name-ornament.ink). It holds
;       whatever glyphs the font substitutes: every glyph's box and
;       advance count, and every adjustment the font's positioning can
;       make. An error, saying why, where the shaping is not counted
;       simply (a combining mark, a script with its own shaping rules,
;       mark, cursive or contextual positioning, a table or format it
;       does not read): ask such texts as cases.
;
; The text is shaped as the font sets it (HarfBuzz's rules): its
; ligatures (office's ffi), the forms a script font joins by, accents
; composed or marks placed on their letters, kerning. Each glyph is its
; outline (lines and arcs within 4e-4 em of the font's curves, the regions
; a font's overlapping contours fill joined). Tracking is added between
; characters, not inside a ligature. A line is ordered as the Unicode
; bidirectional algorithm orders it, bracket pairs as one: the letters of
; a right-to-left script (Hebrew, Arabic) right to left, a number or a
; Latin word among them left to right, each run shaped in its own script
; (Arabic after Hebrew joined) and a bracket in a right-to-left run
; mirrored. Marks of direction (LRM, RLM, ALM) and explicit embeddings,
; overrides and isolates (U+202A..U+202E, U+2066..U+2069) are followed and
; draw nothing, not even tracking; a line holding a paragraph's end is an
; error: set each part as a lettering of its own. No vertical text.
;
; Styles compose as fields. With g = (lettering-2d L):
;   raised        (min plate (extrude-z g t (+ t 1)))
;   engraved      (subtract plate (extrude-z g (- t 0.6) (+ t 1)))
;   bevelled or rounded tops   extrude-z-chamfer, extrude-z-round
;                 (either end: extrude-z-chamfer-ends)
;   outlined      (shell g 0.8): a line 0.8 wide on the letters' edge;
;                 (max g (neg (+ g 0.8))): hollow letters, walls 0.8
;   bolder, a backing plate the letters share
;                 (- g d): grown by d (d large joins letters into one plate)
;   on a cylinder wrap-cylinder-z
; Claims of g, a 2D profile, are asked in the plane (`ink spec --section
; "Where analysis looks"`): (subset g face) that the text fits, (clearance
; g other 0.8) its gaps, (min-thickness g > 0.8) every stroke at least 0.8
; thick (`ink spec --section "Manufacturing checks"`).

; A line of (glyph-run F text): its glyphs, each (vec outline x y metrics),
; x and y its place from the line's start (mm), and the line's advance width.
(fn lettering-line (ln k tracking)
  (vec (map (lambda (g) (let ((m (nth g 1)))
                          (vec (nth g 0) (+ (* k (get m "x")) (* tracking (get m "cluster"))) (* k (get m "y")) m)))
            (nth ln 0))
       (+ (* k (nth ln 1)) (* tracking (max 0 (- (nth ln 2) 1))))))

(fn lettering-styled (s F h tracking leading align)
  (let ((k (/ h (get F "cap-height")))
        (lines (map (lambda (ln) (lettering-line ln k tracking)) (glyph-run F s)))
        (nl (len lines))
        (step (* leading k (+ (- (get F "ascender") (get F "descender")) (get F "line-gap"))))
        (y0 (* 0.5 (- (* (- nl 1) step) h))))
    (vec F k (flatten (map (lambda (ln j)
                             (map (lambda (g) (vec (nth g 0) (- (nth g 1) (* align (nth ln 1))) (+ (- y0 (* j step)) (nth g 2)) (nth g 3)))
                                  (nth ln 0)))
                           lines (range nl))))))
(fn lettering (s F h) (lettering-styled s F h 0 1 0.5))

; A layout's letters that have ink (not spaces).
(fn lettering-inked (L)
  (fold (lambda (acc g) (if (get (nth g 3) "ink") (concat acc (vec g)) acc)) (vec) (nth L 2)))

; A letter's glyph, at the layout's size, its pen at the origin.
(fn lettering-glyph (L g) (scale (nth g 0) (nth L 1)))

(fn lettering-2d (L)
  (let ((gs (lettering-inked L)))
    (if (== (len gs) 0) inf
      (reduce min (map (lambda (g) (move (lettering-glyph L g) (nth g 1) (nth g 2) 0)) gs)))))

(fn lettering-box (L)
  (let ((k (nth L 1)) (gs (lettering-inked L)))
    (if (== (len gs) 0) (vec 0 0 0 0)
      (let ((bs (map (lambda (g) (let ((b (get (nth g 3) "box")))
                                   (vec (+ (nth g 1) (* k (nth b 0))) (+ (nth g 2) (* k (nth b 1)))
                                        (+ (nth g 1) (* k (nth b 2))) (+ (nth g 2) (* k (nth b 3))))))
                     gs))
            (side (lambda (i f) (reduce f (map (lambda (b) (nth b i)) bs)))))
        (vec (side 0 min) (side 1 min) (side 2 max) (side 3 max))))))

(fn lettering-along-2d (L P s)
  (let ((gs (lettering-inked L)))
    (if (== (len gs) 0) inf
      (reduce min
        (map (lambda (g)
               (let ((half (* 0.5 (nth L 1) (get (nth g 3) "advance"))))
                 (place (move (lettering-glyph L g) (neg half) (nth g 2) 0) (path-at P (+ s (nth g 1) half)))))
             gs)))))

(fn lettering-around-2d (L r a out)
  (let ((th (deg->rad (+ a 180))))
    (lettering-along-2d L (path (vec (path-arc (vec 0 0 0) (vec 0 0 (if out -1 1)) r (vec (cos th) (sin th) 0) (* 2 pi))) (vec 0 0 1))
                        (* pi r))))

; Over every glyph of the font (glyph-reach): a line of n characters holds
; at most e n glyphs, each advancing the pen by k lo to k hi, and tracking
; t between its n characters at most; each glyph's ink lies in the box from
; its pen.
(fn lettering-max (chars n F h tracking)
  (let ((k (/ h (get F "cap-height")))
        (r (glyph-reach F chars))
        (e (get r "glyphs-per-char"))
        (step (get r "step"))
        (b (get r "box"))
        (has-glyphs (neg n)))
    (vec (select has-glyphs (+ (* (- (* e n) 1) k (- (nth step 1) (nth step 0))) (* (- n 1) (abs tracking)) (* k (- (nth b 2) (nth b 0)))) 0)
         (select has-glyphs (* k (nth b 1)) 0) (select has-glyphs (* k (nth b 3)) 0))))

; ---------------------------------------------------------------- lattices (TPMS)
;
; Fields zero on a triply periodic surface of the given cell period,
; divided by their greatest gradient, sqrt(3) k (k = 2 pi / period), so
; their slope is at most 1. A band about one, (- (abs f) (* 0.5 th)), is
; at least th thick (thicker where the gradient is less).

; It promises slope 1 + 1e-15, allowing for float rounding.
(fn gyroid (period)
  (let ((k (/ (* 2 pi) period)))
    (lipschitz (+ 1 1e-15)
      (/ (+ (* (sin (* k x)) (cos (* k y)))
            (* (sin (* k y)) (cos (* k z)))
            (* (sin (* k z)) (cos (* k x))))
         (* k (sqrt 3))))))

; A sheet lattice with walls at least th thick, filling region.
(fn lattice-fill (region lattice th) (max region (- (abs lattice) (* 0.5 th))))

; ---------------------------------------------------------------- manufacturing
;
; Claims that a part can be made. Each process's published minimums, the
; numbers to claim, are in `ink spec --section "Manufacturing checks"`.
;
; The air around f, out to margin past its bounding box.
; (min-thickness (air-around part 2) > 0.5) holds where no gap, slot or
; hole is narrower than 0.5 mm. Only gaps read thinner than margin, so
; choose a margin above the gap claimed. An estimate, by rays like
; min-thickness.
(fn air-around (f margin)
  (let ((b (bounds f)) (lo (nth b 0)) (hi (nth b 1)))
    (subtract (emax (slab-x (- (nth lo 0) margin) (+ (nth hi 0) margin))
                    (slab-y (- (nth lo 1) margin) (+ (nth hi 1) margin))
                    (slab-z (- (nth lo 2) margin) (+ (nth hi 2) margin)))
              f)))
; Stock air where f and its six axial probes at distance lo all read
; outside. A hidden pocket containing a ball of radius lo includes its
; centre in this band. Zero, including a whole plateau of zeros, is air.
(fn clear-air (f region lo)
  (let ((near (min f (move f lo 0 0) (move f (neg lo) 0 0) (move f 0 lo 0) (move f 0 (neg lo) 0)
                     (move f 0 0 lo) (move f 0 0 (neg lo)))))
    (max region (select near 1 -1))))
; f read s ahead along the unit direction (dx dy dz): inside where the
; point s along it from here is material.
(fn ahead (f dx dy dz s) (move f (* -1 s dx) (* -1 s dy) (* -1 s dz)))
; Line of sight: the points of band with material of f ahead along every
; view, a direction (vec dx dy dz). stock holds the part (a mill's block, a
; mould's box). A view looks s times the stock across (its size dotted
; with |dx dy dz|), so at s = 1 it passes the part's far side from
; anywhere in band. Material of f outside the stock blocks too, within
; reach. Each view's s is a param the claim searches over 0 to 1, named
; after it: t-slot-reaches 0, t-slot-reaches 1, ...
; (empty (hidden part stock (clear-air part stock 0.5) views)) holds where
; every point of the stock's air sees out along some view, for every s.
; Then nothing is undercut from those directions (a mill's setups, a
; mould's pull, a spray, a probe). A failure's witness is a hidden point
; and each s where its view is blocked. Only signs are read, so it holds
; for any field of the shape, toleranced too. Sight lines have no width:
; whether a cutter fits is not checked.
(fn hidden (f stock band views)
  (let ((b (bounds stock))
        (size (map (lambda (k) (- (nth (nth b 1) k) (nth (nth b 0) k))) (range 3)))
        (reaches (map (lambda (v) (if (== (len v) 3) (ranged 0 1)
                                      (error "a view of hidden is a direction (vec dx dy dz): hidden ranges how far it looks itself; drop its 4th element")))
                      views)))
    (apply max (concat (vec band)
      (map (lambda (v s) (let ((d (unit v)))
                           (ahead f (nth d 0) (nth d 1) (nth d 2) (* (dot (map abs d) size) s))))
           views reaches)))))

; Graded lattices: the wall thickness th giving a sheet lattice relative
; density rho (material over cell volume, 0 to 1; may be a field), for
; (lattice-fill region (gyroid period) (gyroid-thickness rho period)).
; The shell is |F| <= c, F the surface's function (sin a cos b + ... for
; the gyroid), c = pi sqrt(3) th / period. c is a cubic in rho through 0
; (tpms-thickness's a1 a2 a3), fit to the share of a cell where |F| <= c on
; a 240^3 grid, up to rho = most (0.95); rho is clamped to 0..most. The fit
; is within 0.0011 of rho at 0.95, 0.0003 elsewhere.
; Li, Liao, Dai and Xie (Materials 12, 2183, 2019) fit the gyroid sheet as
; rho = 0.675 c + 0.012 from meshed samples, 0.015 to 0.03 above this.
; Stiffness goes as about rho^n at low density: sheet gyroid 0.596
; rho^1.467 to rho 0.45, steeper above (Nguyen-Xuan, Tran, Thai and Lee,
; arXiv 2303.13838, 2023, homogenized cells).
(fn tpms-thickness (rho period most a1 a2 a3)
  (let ((r (clamp rho 0 most)))
    (/ (* period r (+ a1 (* r (+ a2 (* r a3))))) (* pi (sqrt 3)))))
(fn gyroid-thickness (rho period) (tpms-thickness rho period 0.95 1.5469 0.0361 -0.1249))

; ---------------------------------------------------------------- printing
;
; Printability on a +z build within the claim's physical accuracy tolerance.
; (overhangs f z0 a h): unsupported material above bed z0 whose lookdown
; segment of height h within angle a of vertical cannot stay within the
; claim's accuracy of solid material or the bed.
(fn overhangs (f z0 a h)
  (print-overhang f z0 a h))
; (empty (unbridged part z0 a h l w)) checks whether every overhanging ceiling
; bridges at most clear span l between bearings at least w wide (and solid
; down height h) along x or y, within the claim's physical accuracy tolerance.
; (unbridged-along part z0 a h l w dx dy) checks along direction (dx, dy)
; alone, and fails where a ceiling cannot bridge along it.
(fn unbridged (source z0 a h l w)
  (print-bridge source z0 a h l w (vec (vec 1 0) (vec 0 1)) 0))
(fn unbridged-along (source z0 a h l w dx dy)
  (print-bridge source z0 a h l w (vec (vec dx dy)) 1))

; ---------------------------------------------------------------- sheet metal
;
; A sheet-metal part designed flat, as cut, and folded from that one source.
; (sheet outline holes th k bends): outline a 2D field (std's polygon),
; holes a vec of 2D fields cut through ((vec) for none), thickness th > 0,
; and K-factor k: where the neutral surface (the layer a bend does not
; stretch) lies, a fraction 0..1 of th from the inside face. Geomiq
; tabulates 0.33 to 0.5 by radius, process and material.
; (sheet-bend a b angle r) folds what lies left of its line a -> b by angle
; degrees to inside radius r > 0: positive toward +z (the top face, z =
; th), at most 180 either way. a and b are (vec u v) points on the flat
; where the bent material ends, at the outline or a relief; a bend at an
; angle to an edge has them past it, so its zone spans the material.
; Its zone, the strip that bends, is a -> b long and BA wide about the line.
; BA, the bend allowance, is the neutral surface's arc: angle (r + k th),
; angle in radians (SOLIDWORKS Help, K-Factor). A flange, all of the flat
; beyond its bend's zone, may be wider than the bend. A bend whose line
; lies beyond another's zone is on its flange and folds with it.
; (sheet-tab a b angle r) is a bend whose flange is only the flat abreast
; of a -> b: one of two tabs along an edge folds, the material beside it
; past its line stays. Put a and b at the tab's sides, cut free beside it.
; (sheet-lance a b angle r l) is a tab bent out of a plate's interior: its
; flange also ends l past its line, where the holes cut it from the plate
; (a U-shaped slot round it).
; (sheet-hem a b angle r) folds 180 degrees or more, to under 360: an open
; hem at 180 and r > 0, a closed hem at r 0 (its flat pressed onto the
; sheet; inside diameter th is Protolabs' least open hem), a teardrop or
; curl past 180. A jog is two opposite bends (a Z).
; (sheet-k B k) gives bend B (any of these) its own K-factor, for a hem or
; a bend formed otherwise than the rest; BA is then its own.
; sheet refuses a = b, crossing bends (a bend's line through another's
; zone, the two zones sharing material), two bends each beyond the other, and a bend's line beyond two
; bends neither beyond the other; sheet-frame refuses such a point.
; Closed corners are not built; sheet-unrelieved fails where a design
; needs them.
;   (sheet-folded S)  the folded part: the flat at z 0..th where no bend
;     moved it, flanges turned rigidly about their bends' axes, zones rolled
;     round theirs, r inside to r + th outside. A point keeps its place
;     along the neutral surface; plane sections stay plane. Flanges reach
;     1/100 th (at most BA/4) into their zones, sticking out of the
;     bend's outside face there by under (th/100)^2 / 2(r + th).
;   (sheet-flat S)  the flat pattern, z 0..th. `ink slice --out FILE.dxf`
;     writes its cut file: outline and holes, and the bend lines its body
;     marks, `(mark bend (sheet-bend-lines S))`.
;   (sheet-bend-lines S)  each bend's centre line, a to b within the
;     outline: marks (vec g r) for a body's (mark NAME ...).
;   (sheet-frame S u v side)  the frame at the flat's point (u v) on its top
;     (side 1) or bottom face (-1), carried to the folded part: z out of
;     that face, x the flat's x.
;   Rules: regions a design leaves empty, `(empty RULE)`. A failing
;   claim's witness point shows where.
;   (sheet-short-flanges S 4)  flanges under 4 th + r from the bend's mold
;     line (where the outside faces meet, extended) anywhere along it that
;     its zone has material across, either side (Protolabs tabulates 2.5 to
;     4 th + r; a larger radius takes a wider die; mold line: American
;     Steel & Aluminum), past 90 degrees as at 90. It is air outside the
;     outline, another bend's zone, or past a lance's tab, within
;     4 th + r - (r + th) tan(min(angle, 90) / 2) of each zone: at 90
;     degrees 3 th of straight flange at any radius.
;   (sheet-holes-near-bends S 2.5)  holes within 2.5 th of a bend's zone,
;     abreast of its material (American Steel & Aluminum, Geomiq: 2.5 th +
;     r from the adjacent flange's inside face, at 90 degrees 2.5 th past
;     the zone). In these two a witness's z says where across the zone the
;     material is.
;   (sheet-unrelieved S)  material:
;     - within th beside each end of a bend, from th + r behind its zone to
;       its far edge. A relief must be at least th wide and th + r deep
;       past the bend (American Steel & Aluminum, Geomiq), judged as that
;       slot with a round end (an obround relief; a rectangular one clears
;       it too);
;     - within th beside a tab or lance past its zone, and within th past a
;       lance's tip: it is cut free by slots at least th wide (Protolabs'
;       least cutout);
;     - past a bend's line beside the bend, on the flange it is on, which
;       would fold with it;
;     - two bends both bend: a corner's zones meeting, a flange beyond
;       another bend's line, bends closer than their zones (a zone off its
;       flange), a lip's flat joining its parent's zone (a tear).
;   (sheet-collisions S)  where folded pieces no bend joins meet (walls
;     through each other, a curl's end on its start). The folded body joins
;     them.
;   (sheet-min-radius S)  the least inside radius, against the material's:
;     `(value (sheet-min-radius S) >= th)` (Geomiq; tighter for soft alloys).
(fn sheet-bend (a b angle r) (vec a b angle r))
(fn sheet-tab (a b angle r) (vec a b angle r -1 1 0 0))
(fn sheet-lance (a b angle r l)
  (if (<= l 0) (error "sheet-lance: its length l must be above 0")
    (vec a b angle r -1 1 l 0)))
(fn sheet-hem (a b angle r) (vec a b angle r -1 0 0 1))
(fn sheet-k (bd k)
  (if (+ (< k 0) (> k 1)) (error "sheet-k: a bend's K-factor is a fraction of th from its inside face: 0 to 1")
    (vec (nth bd 0) (nth bd 1) (nth bd 2) (nth bd 3) k (sheet-opt bd 5 0) (sheet-opt bd 6 0) (sheet-opt bd 7 0))))
(fn sheet-opt (bd i d) (if (> (len bd) i) (nth bd i) d))
(fn sheet-bend-allowance (angle r th k) (* (deg->rad (abs angle)) (+ r (* k th))))
(fn sheet (outline holes th k bends)
  (if (<= th 0) (error "sheet: the thickness th must be above 0")
    (if (+ (< k 0) (> k 1))
      (error "sheet: the K-factor k is where the neutral surface lies, a fraction of th from the bend's inside face: 0 to 1 (Geomiq tabulates 0.33 to 0.5)")
      (let ((gs (map (lambda (bd) (sheet-geom bd th k)) bends))
            (n (len gs))
            ; row i, column j: 1 where bend j's line lies on bend i's actual flange
            ; (clipped to each bend's parent in one O(n^2) top-down pass so a child bend
            ; on one tab does not claim a neighbor)
            (beyond (sheet-beyond-all gs))
            (crossing (fold + 0 (map (lambda (i) (fold + 0 (map (lambda (j)
              (if (== i j) 0 (if (sheet-crosses (nth gs i) (nth gs j)) (sheet-zones-share outline (nth gs i) (nth gs j)) 0))) (range n)))) (range n))))
            (mutual (fold + 0 (map (lambda (i) (fold + 0 (map (lambda (j)
              (if (< i j) (* (nth (nth beyond i) j) (nth (nth beyond j) i)) 0)) (range n)))) (range n))))
            (depths (map (lambda (j) (fold + 0 (map (lambda (row) (nth row j)) beyond))) (range n))))
        (if (> crossing 0)
          (error "sheet: a bend's line crosses another bend's zone: crossing bends are not built (end the one at a relief beside the other, or make it two bends)")
          (if (> mutual 0)
            (error "sheet: two bends each lie beyond the other: a bend folds what lies left of a -> b, so swap a and b of the one that should fold away from the other")
            (vec outline holes th k gs
                 (let ((order (sheet-by-depth depths)))
                   (map (lambda (j) (sheet-order (map (lambda (row) (nth row j)) beyond) depths order "sheet: a bend's line")) (range n)))
                 (if (> (len holes) 0) (apply subtract (concat (vec outline) holes)) outline)
                 depths)))))))
(fn sheet-flat (S) (extrude-z (nth S 6) 0 (nth S 2)))
(fn sheet-bend-lines (S)
  (map (lambda (g) (vec (sheet-across g here2) (max (sheet-lat g here2) (nth S 0)))) (nth S 4)))
(fn sheet-folded (S) (let ((ps (sheet-pieces S))) (reduce min (concat (vec (nth ps 0)) (nth ps 1) (nth ps 2) (nth ps 3)))))
; Tests only pairs of pieces no bend joins (a zone joins its flange and the
; one it is on) whose proven boxes overlap, boxes taken without the holes.
; For hems past 180 degrees, also checks the zone's far half against its
; parent and its near half against its own flange, away from their tangent joins.
(fn sheet-collisions (S)
  (let ((ps (sheet-pieces S))
        (ws (sheet-pieces (vec (nth S 0) (vec) (nth S 2) (nth S 3) (nth S 4) (nth S 5) (nth S 0) (nth S 7))))
        (gs (nth S 4)) (chains (nth S 5)) (n (len chains))
        (box (lambda (f) (bounds f (vec (vec 1 1 1) (vec -1 -1 -1)))))
        ; (vec field node-or-bend is-zone box); node -1 is the base
        (pieces (concat
          (map (lambda (a) (vec (if (< a 0) (nth ps 0) (nth (nth ps 1) a)) a 0
                                (box (if (< a 0) (nth ws 0) (nth (nth ws 1) a))))) (concat (vec -1) (range n)))
          (map (lambda (i) (vec (nth (nth ps 2) i) i 1 (box (nth (nth ws 2) i)))) (range n))))
        (m (len pieces))
        (joined (lambda (p q) (* (== (nth p 2) 0) (== (nth q 2) 1)
                                 (+ (== (nth p 1) (nth q 1)) (== (nth p 1) (sheet-parent chains (nth q 1)))))))
        (meet (lambda (p q) (let ((a (nth p 3)) (b (nth q 3)))
                (fold * 1 (map (lambda (k) (* (< (nth (nth a 0) k) (nth (nth b 1) k)) (< (nth (nth b 0) k) (nth (nth a 1) k))))
                               (range 3))))))
        (curls (flatten (map (lambda (i)
          (let ((g (nth gs i)))
            (if (> (abs (nth g 2)) 180)
              (let ((par (sheet-parent chains i))
                    (pf (if (< par 0) (nth ps 0) (nth (nth ps 1) par)))
                    (ff (nth (nth ps 1) i))
                    (xf (sheet-xf gs (nth chains i))))
                (vec (max pf (sheet-xform (sheet-bend-zone-half S i -1) xf))
                     (max ff (sheet-xform (sheet-bend-zone-half S i 1) xf))))
              (vec)))) (range n)))))
    (reduce min (concat (vec 1) curls (flatten (map (lambda (i) (map (lambda (j)
      (let ((p (nth pieces i)) (q (nth pieces j)))
        (if (* (< i j) (- 1 (joined p q)) (meet p q)) (max (nth p 0) (nth q 0)) 1)))
      (range m))) (range m)))))))
; The folded pieces: (vec base flanges zones welds), each placed.
; A closed hem (r = 0, |angle| = 180) adds a weld slab across the shared
; footprint of its parent and return so the contact plane is interior solid,
; not a zero-valued seam.
(fn sheet-pieces (S)
  (let ((th (nth S 2)) (gs (nth S 4)) (chains (nth S 5))
        (body (extrude-z (nth S 6) 0 th))
        (cut (lambda (node) (map (lambda (c) (neg (sheet-takes (nth gs c) here2 (nth (nth gs c) 11))))
                                 (sheet-children chains node))))
        (flange-flat (lambda (i)
          (let ((chain (concat (nth chains i) (vec i))))
            (reduce max (concat (vec body)
                          (map (lambda (a) (sheet-beyond (nth gs a) here2 (nth (nth gs a) 11))) chain)
                          (cut i))))))
        (base-local (reduce max (concat (vec body) (cut -1))))
        (flange (lambda (i) (sheet-xform (flange-flat i) (sheet-xf gs (concat (nth chains i) (vec i))))))
        (zone (lambda (i) (sheet-xform (sheet-bend-zone S i) (sheet-xf gs (nth chains i)))))
        (welds (flatten (map (lambda (i)
          (let ((g (nth gs i)))
            (if (* (== (nth g 3) 0) (== (abs (nth g 2)) 180))
              (let ((par (sheet-parent chains i))
                    (ploc (if (< par 0) base-local (flange-flat par)))
                    (qloc (sheet-xform (flange-flat i) (nth g 10)))
                    (sg (nth g 8)) (zc (if (> sg 0) th 0)) (eps (* 0.25 th)))
                (vec (tag flange (sheet-xform
                  (max (warp ploc x y (- zc (* sg eps)))
                       (warp qloc x y (+ zc (* sg eps)))
                       (- (abs (- z zc)) eps))
                  (sheet-xf gs (nth chains i))))))
              (vec)))) (range (len gs))))))
    (vec (tag flange base-local)
         (map (lambda (i) (tag flange (flange i))) (range (len gs)))
         (map (lambda (i) (tag bend (zone i))) (range (len gs)))
         welds)))
(fn sheet-frame (S u v side)
  (let ((gs (nth S 4)) (chains (nth S 5)) (p (vec u v))
        (in-chain (lambda (ch) (fold * 1 (map (lambda (a) (sheet-is-beyond (nth gs a) p)) ch))))
        (beyond (map (lambda (i) (* (in-chain (nth chains i)) (sheet-is-beyond (nth gs i) p))) (range (len gs))))
        (xf (sheet-xf gs (sheet-order beyond (nth S 7) (sheet-by-depth (nth S 7)) "sheet-frame: the point"))) (m (nth xf 0))
        (o (+ (sheet-mul m (vec u v (if (> side 0) (nth S 2) 0))) (nth xf 1)))
        (ex (nth m 0)) (ez (* (nth m 2) (if (> side 0) 1 -1))))
    (if (> (fold + 0 (map (lambda (i) (* (in-chain (nth chains i)) (sheet-in-zone (nth gs i) p))) (range (len gs)))) 0)
      (error "sheet-frame: the point is in a bend's zone: put a frame on a flange")
      (axes (origin (nth o 0) (nth o 1) (nth o 2)) (x (nth ex 0) (nth ex 1) (nth ex 2))
            (z (nth ez 0) (nth ez 1) (nth ez 2))))))
(fn sheet-min-radius (S) (reduce min (map (lambda (g) (nth g 3)) (nth S 4))))
(fn sheet-short-flanges (S kf)
  (let ((th (nth S 2)) (gs (nth S 4)) (n (len gs)))
    (max (slab-z 0 th)
      (reduce min (concat (vec 1) (map (lambda (i)
        (let ((g (nth gs i))
              (w (- (+ (* kf th) (nth g 3)) (* (+ (nth g 3) th) (tan (deg->rad (* 0.5 (min 90 (abs (nth g 2)))))))))
              (s (abs (sheet-across g here2))) (h (* 0.5 (nth g 7))))
          (max (sheet-abreast S g) (- h s) (- s h w)
               (reduce min (concat (vec (neg (nth S 0)))
                 (if (> (nth g 14) 0) (vec (- (nth g 14) (sheet-across g here2))) (vec))
                 (map (lambda (j) (if (== i j) 1 (sheet-bend-strip (nth gs j) here2))) (range n)))))))
        (range n)))))))
(fn sheet-holes-near-bends (S kh)
  (let ((th (nth S 2)) (holes (nth S 1)))
    (if (== (len holes) 0) 1
      (max (reduce min holes) (slab-z 0 th)
        (reduce min (concat (vec 1) (map (lambda (g)
          (reduce max (concat (vec (sheet-abreast S g) (- (abs (sheet-across g here2)) (* 0.5 (nth g 7)) (* kh th)))
                              (if (> (nth g 14) 0) (vec (- (sheet-across g here2) (nth g 14))) (vec))))) (nth S 4))))))))
(fn sheet-unrelieved (S)
  (let ((th (nth S 2)) (gs (nth S 4)) (chains (nth S 5)) (n (len gs))
        (ends (map (lambda (g)
          (let ((l (sheet-along g here2)) (s (sheet-across g here2)) (bl (nth g 6)) (h (* 0.5 (nth g 7)))
                (w (* 0.5 th)) (d (min 0 (+ s h th (nth g 3) (neg w)))) (tip (nth g 14)))
            (reduce max (concat (vec (- (min (len2 (+ l w) d) (len2 (- l bl w) d)) w))
                                (if (nth g 13) (if (> tip 0) (vec (- s tip)) (vec)) (vec (- s h)))))))
          gs))
        (tips (flatten (map (lambda (g)
          (let ((s (sheet-across g here2)) (tip (nth g 14)))
            (if (> tip 0) (vec (max (sheet-lat g here2) (- tip s) (- s tip th))) (vec))))
          gs)))
        (beside (flatten (map (lambda (i)
          (let ((g (nth gs i)) (s (sheet-across g here2)))
            (if (nth g 13) (vec)
              (vec (reduce max (concat (vec (neg (sheet-lat g here2)) (neg s) (- s (* 0.5 (nth g 7))))
                                       (sheet-on-flange gs (nth chains i) here2)))))))
          (range n))))
        (pairs (flatten (map (lambda (i) (map (lambda (j)
          (if (sheet-member i (nth chains j))
            ; j's zone off i's flange, and what j takes in i's zone
            (min (max (sheet-bend-strip (nth gs j) here2) (- (sheet-across (nth gs i) here2) (* 0.5 (nth (nth gs i) 7))))
                 (max (sheet-takes (nth gs j) here2 0) (sheet-bend-strip (nth gs i) here2)))
            (if (* (< i j) (- 1 (sheet-member j (nth chains i))))
              (reduce max (concat (vec (sheet-takes (nth gs i) here2 0) (sheet-takes (nth gs j) here2 0))
                                  (sheet-on-flange gs (nth chains i) here2) (sheet-on-flange gs (nth chains j) here2)))
              1)))
          (range n))) (range n)))))
    (max (nth S 6) (slab-z 0 th) (reduce min (concat (vec 1) ends tips beside pairs)))))

; A bend's numbers (sheet-geom) by index: 0 a, 1 b, 2 angle, 3 r, 4 u
; (unit a -> b), 5 n (left of u, toward what folds), 6 length, 7 BA, 8 the
; angle's sign, 9 a point on its axis (on the zone's start line, r beyond
; the inside face), 10 its fold (the transform of the flat beyond its zone:
; back BA, turned about the axis), 11 how far flanges reach into its zone,
; 12 its K-factor, 13 1 for a tab or lance, 14 a lance's l (0 for none).
; As written, a bend is (vec a b angle r) and may go on: k (-1 for the
; sheet's), tab, l, and 1 for a hem.
; A transform (vec m t), m its columns, takes p to m p + t. A lineage is
; the bends a point lies beyond, from the base out. A node is a flange, -1
; the unmoved flat. S is (vec outline holes th k bends lineages flat
; depths).
(fn sheet-cs (deg)
  (let ((a (abs deg)) (sg (if (< deg 0) -1 1)))
    (if (== a 90) (vec 0 sg) (if (== a 180) (vec -1 0) (if (== a 270) (vec 0 (neg sg))
      (vec (cos (deg->rad a)) (* sg (sin (deg->rad a)))))))))
(fn sheet-rodrigues (u deg)
  (let ((cs (sheet-cs deg)) (c (nth cs 0)) (s (nth cs 1)))
    (map (lambda (e) (+ (* e c) (* (cross u e) s) (* u (* (dot u e) (- 1 c)))))
         (vec (vec 1 0 0) (vec 0 1 0) (vec 0 0 1)))))
(fn sheet-mul (m v) (+ (* (nth m 0) (nth v 0)) (* (nth m 1) (nth v 1)) (* (nth m 2) (nth v 2))))
(fn sheet-after (x1 x2)
  (vec (map (lambda (col) (sheet-mul (nth x1 0) col)) (nth x2 0))
       (+ (sheet-mul (nth x1 0) (nth x2 1)) (nth x1 1))))
(fn sheet-xf (gs chain)
  (fold (lambda (acc i) (sheet-after acc (nth (nth gs i) 10)))
        (vec (vec (vec 1 0 0) (vec 0 1 0) (vec 0 0 1)) (vec 0 0 0)) chain))
(fn sheet-xform (f xf)
  (let ((m (nth xf 0)) (d (- here (nth xf 1))))
    (warp f (dot (nth m 0) d) (dot (nth m 1) d) (dot (nth m 2) d))))
(fn sheet-geom (bd th k0)
  (if (== (norm (- (nth bd 1) (nth bd 0))) 0) (error "sheet-bend: a bend's a and b must differ: its line runs from a to b")
  (let ((a (nth bd 0)) (b (nth bd 1)) (ang (nth bd 2)) (r (nth bd 3))
        (kb (sheet-opt bd 4 -1)) (k (if (< kb 0) k0 kb))
        (tab (sheet-opt bd 5 0)) (reach (sheet-opt bd 6 0)) (hem (sheet-opt bd 7 0))
        (u (unit (- b a))) (n (vec (neg (nth u 1)) (nth u 0)))
        (ba (sheet-bend-allowance ang r th k))
        (foot (- a (* n (* 0.5 ba))))
        (sg (if (< ang 0) -1 1))
        (p (vec (nth foot 0) (nth foot 1) (+ (if (< ang 0) 0 th) (* sg r))))
        (q (sheet-rodrigues (vec (nth u 0) (nth u 1) 0) ang)))
    (sheet-refuse
      (if hem
        (vec (vec (< r 0) "sheet-hem: the inside radius must be 0 (a closed hem) or above")
             (vec (+ (< (abs ang) 180) (>= (abs ang) 360)) "sheet-hem: a hem folds 180 degrees (open, or closed at r 0) to under 360 (a teardrop or curl)")
             (vec (<= ba 0) "sheet-hem: a closed hem at K-factor 0 has no bend allowance: give it a K-factor above 0"))
        (vec (vec (<= r 0) "sheet-bend: the inside radius must be above 0 (sheet-hem folds a closed hem at 0)")
             (vec (> (abs ang) 180) "sheet-bend: a bend folds at most 180 degrees either way (sheet-hem folds past it)")
             (vec (== ang 0) "sheet-bend: a bend of 0 degrees folds nothing")))
      (sheet-refuse (vec (vec (* (> reach 0) (<= reach (* 0.5 ba))) "sheet-lance: its tab must reach past its zone: l above BA / 2"))
        (vec a b ang r u n (norm (- b a)) ba sg p
             (vec q (- p (sheet-mul q (+ p (* (vec (nth n 0) (nth n 1) 0) ba)))))
             (min (* 0.01 th) (* 0.25 ba)) k tab reach))))))
; v, or the first check's error that holds
(fn sheet-refuse (checks v) (fold (lambda (acc c) (if (nth c 0) (error (nth c 1)) acc)) v checks))
(fn sheet-mid (g) (* 0.5 (+ (nth g 0) (nth g 1))))
(fn sheet-across (g p) (dot (nth g 5) (- p (nth g 0))))
(fn sheet-along (g p) (dot (nth g 4) (- p (nth g 0))))
(fn sheet-lat (g p) (let ((l (sheet-along g p))) (max (neg l) (- l (nth g 6)))))
; Negative abreast of the bend where it bends: the outline across its
; zone, a to b, level with the point. z (0..th, as in the rules) is the
; place across, -BA/2 at 0 to BA/2 at th, so a rule's emptiness ranges over
; the zone's whole width.
(fn sheet-abreast (S g)
  (let ((th (nth S 2)) (n (nth g 5))
        (d (- (* 0.5 (nth g 7) (- (/ (* 2 z) th) 1)) (sheet-across g here2))))
    (max (sheet-lat g here2) (warp (nth S 0) (+ x (* (nth n 0) d)) (+ y (* (nth n 1) d)) z))))
(fn sheet-bend-strip (g p) (max (sheet-lat g p) (- (abs (sheet-across g p)) (* 0.5 (nth g 7)))))
(fn sheet-is-beyond (g p)
  (* (> (sheet-across g p) (* 0.5 (nth g 7)))
     (if (nth g 13) (* (<= (sheet-lat g p) 0) (if (> (nth g 14) 0) (<= (sheet-across g p) (nth g 14)) 1)) 1)))
; f where the bend's flange reaches: everywhere for a bend, abreast for a
; tab, and short of l past its line for a lance.
(fn sheet-reach (g p f)
  (if (nth g 13)
    (if (> (nth g 14) 0) (max f (sheet-lat g p) (- (sheet-across g p) (nth g 14))) (max f (sheet-lat g p)))
    f))
; Negative on the flange a lineage ends at: beyond each of its bends' zones.
(fn sheet-on-flange (gs chain p)
  (map (lambda (a) (let ((g (nth gs a))) (sheet-reach g p (- (* 0.5 (nth g 7)) (sheet-across g p))))) chain))
; 1 where bend j's line a -> b passes through bend i's zone (touching is
; not crossing).
(fn sheet-crosses (gi gj)
  (let ((a (nth gj 0)) (d (- (nth gj 1) (nth gj 0))) (h (* 0.5 (nth gi 7)))
        (s (sheet-t-range (sheet-across gi a) (dot (nth gi 5) d) (neg h) h))
        (l (sheet-t-range (sheet-along gi a) (dot (nth gi 4) d) 0 (nth gi 6))))
    (> (- (min 1 (nth s 1) (nth l 1)) (max 0 (nth s 0) (nth l 0))) 1e-9)))
; 1 where two bends' zones share material (a search, at load).
(fn sheet-zones-share (outline gi gj)
  (let ((b (bounds (max outline (sheet-bend-strip gi here2) (sheet-bend-strip gj here2) (- (abs z) 1))
                   (vec (vec 1 1 1) (vec -1 -1 -1)))))
    (< (nth (nth b 0) 0) (nth (nth b 1) 0))))
; The t range where f0 + t df lies strictly between lo and hi.
(fn sheet-t-range (f0 df lo hi)
  (if (< (abs df) 1e-12)
    (if (* (> f0 lo) (< f0 hi)) (vec -1 2) (vec 1 0))
    (let ((t0 (/ (- lo f0) df)) (t1 (/ (- hi f0) df))) (vec (min t0 t1) (max t0 t1)))))
(fn sheet-in-zone (g p) (<= (sheet-bend-strip g p) 0))
(fn sheet-member (i l) (fold (lambda (acc a) (max acc (== a i))) 0 l))
; Negative beyond the bend's zone less e, and on what the bend takes from
; the flange it is on: its zone from e past its start, and all beyond.
(fn sheet-beyond (g p e) (sheet-reach g p (- (- (* 0.5 (nth g 7)) e) (sheet-across g p))))
(fn sheet-takes (g p e)
  (let ((s (sheet-across g p)) (h (* 0.5 (nth g 7))))
    (sheet-reach g p (min (max (sheet-lat g p) (- (+ (neg h) e) s)) (- h s)))))
; Computes ancestor-clipped beyond[i][j] in O(n^2) (plus O(n^2 * |tabs|) tab
; containment filtering) by dropping non-mutual edges from a bend inside a tab
; to a bend outside that same tab, then Kahn peeling and intersecting each
; peeled bend's row with its deepest already-peeled non-mutual parent's row.
(fn sheet-beyond-all (gs)
  (let ((n (len gs))
        (raw (map (lambda (gi) (map (lambda (gj) (sheet-is-beyond gi (sheet-mid gj))) gs)) gs))
        (tabs (flatten (map (lambda (k) (if (nth (nth gs k) 13) (vec k) (vec))) (range n))))
        (t-in (map (lambda (j) (fold + 0 (map (lambda (k) (nth (nth raw k) j)) tabs))) (range n)))
        (same-tabs (lambda (i j)
          (fold * 1 (map (lambda (k) (if (* (- 1 (== k i)) (- 1 (== k j)) (nth (nth raw k) i)) (nth (nth raw k) j) 1)) tabs))))
        (raw0 (map (lambda (i) (map (lambda (j)
          (if (* (nth (nth raw i) j) (+ (same-tabs i j) (nth (nth raw j) i))) 1 0)) (range n))) (range n)))
        (rem0 (map (lambda (j) (fold + 0 (map (lambda (row) (nth row j)) raw0))) (range n)))
        (used0 (map (lambda (_) 0) (range n)))
        (big (* (+ n 1) (+ n 1)))
        (state (fold (lambda (st _)
          (let ((used (nth st 0)) (rem (nth st 1)) (done (nth st 2))
                (pick (fold (lambda (b k)
                  (if (nth used k) b
                    (let ((sc (+ (* (nth rem k) (+ n 1)) (nth t-in k))))
                      (if (< sc (nth b 0)) (vec sc k) b)))) (vec big 0) (range n)))
                (i (nth pick 1)) (ri (nth raw0 i))
                (best (fold (lambda (b e)
                  (if (* (nth (nth e 2) i) (- 1 (nth ri (nth e 0))) (> (nth e 1) (nth b 0)))
                    (vec (nth e 1) (nth e 2)) b)) (vec -1 (vec)) done))
                (d (+ (nth best 0) 1))
                (row (if (< (nth best 0) 0) ri
                       (map (lambda (j) (* (nth ri j) (nth (nth best 1) j))) (range n)))))
            (vec (map (lambda (k) (if (== k i) 1 (nth used k))) (range n))
                 (map (lambda (j) (- (nth rem j) (nth ri j))) (range n))
                 (concat done (vec (vec i d row))))))
          (vec used0 rem0 (vec)) (range n)))
        (done (nth state 2)))
    (map (lambda (i)
      (fold (lambda (found e) (if (== (nth e 0) i) (nth e 2) found)) (vec) done)) (range n))))
; The bends by depth (how many bends each one's line lies beyond).
(fn sheet-by-depth (depths)
  (flatten (map (lambda (d) (flatten (map (lambda (i) (if (== (nth depths i) d) (vec i) (vec))) (range (len depths)))))
                (range (len depths)))))
; A point's lineage: the bends it lies beyond (beyond, 1 by each bend that
; it does), by depth, one at each depth from 0.
(fn sheet-order (beyond depths order what)
  (let ((as (flatten (map (lambda (i) (if (nth beyond i) (vec i) (vec))) order))))
    (if (fold * 1 (map (lambda (k) (== (nth depths (nth as k)) k)) (range (len as)))) as
      (error (concat what " lies beyond two bends neither of which lies beyond the other: their flanges would overlap on the flat; end one flange before the other's line (a notch), or make one bend fold the other's flange")))))
(fn sheet-parent (chains i) (let ((c (nth chains i))) (if (== (len c) 0) -1 (nth c -1))))
(fn sheet-children (chains node)
  (fold (lambda (acc j) (if (== (sheet-parent chains j) node) (concat acc (vec j)) acc)) (vec) (range (len chains))))
; Bend i's zone in the coordinates of the flange it is on: the point at
; angle psi round the axis from the zone's start, radius rho, reads the
; outline at psi (r + k th) across the zone, rho - r under the inside face.
; Past 180 degrees (a hem's teardrop or curl) psi is read about the zone's
; bisector, and the zone is either side of its start or end plane.
(fn sheet-bend-zone (S i) (sheet-bend-zone-half S i 0))
(fn sheet-bend-zone-half (S i half)
  (let ((th (nth S 2)) (gs (nth S 4)) (g (nth gs i)) (k (nth g 12))
        (r (nth g 3)) (u (nth g 4)) (n (nth g 5)) (ba (nth g 7)) (p (nth g 9))
        (deg (abs (nth g 2)))
        (cs (sheet-cs deg))
        (v (- here p))
        (vn (+ (* (nth n 0) (nth v 0)) (* (nth n 1) (nth v 1))))
        (ve (* (nth g 8) (nth v 2)))
        (va (+ (* (nth u 0) (nth v 0)) (* (nth u 1) (nth v 1))))
        (rho (len2 vn ve))
        (hc (sheet-cs (* 0.5 deg)))
        (bis (+ (* vn (nth hc 0)) (* ve (nth hc 1))))
        (psi (if (> deg 180)
               (+ (deg->rad (* 0.5 deg))
                  (atan2 bis (- (* vn (nth hc 1)) (* ve (nth hc 0)))))
               (atan2 vn (neg ve))))
        (s (- (* psi (+ r (* k th))) (* 0.5 ba)))
        (m (+ (nth g 0) (* u va) (* n s)))
        (start (neg vn)) (end (+ (* vn (nth cs 0)) (* ve (nth cs 1)))))
    (reduce max (concat
      (vec (warp (nth S 6) (nth m 0) (nth m 1) z)
           (- r rho) (- rho r th) (if (> deg 180) (min start end) (max start end))
           (max (neg va) (- va (nth g 6))))
      (if (== half 0) (vec) (vec (if (> half 0) bis (neg bis))))
      (sheet-on-flange gs (nth (nth S 5) i) m)))))

; ---------------------------------------------------------------- holes
;
; Hole cutters along -z from a face at z = 0, to subtract from a part
; whose face is there. Each runs on above the face at its widest, through
; whatever is there, so place it by its face:
; (subtract plate (move (counterbore-hole 5.5 inf 10 5.4) 20 10 6)).
; A through hole is depth inf. The round and slot cutters — and `pocket` /
; `counterbored` when given profiles with exact exterior distances — are
; unions of exact pieces: exact outside, so the part's material reads its
; exact distance to the hole's walls and growing the cutter (shrinking the
; part at the hole wall) is exact; inside the hole, the field is a distance
; bound short of the true distance near a step's re-entrant edge, so eroding
; the cutter (growing the part into the hole) can over-fill there. Their
; sizes may be params (but a drill point's angle, read at load time).

; A 2D profile g sunk depth below z = 0, flat-bottomed. Exact if g is.
(fn pocket (g depth) (emax g (- (neg depth) z)))
; An obround (stadium) slot l long overall along x, w wide, centred (l >= w;
; equality gives a circle). Exact.
(fn slot-2d (w l)
  (check (value (- l w) >= 0)
    (lipschitz 1 (- (len2 (max 0 (- (abs x) (* 0.5 (- l w)))) y) (* 0.5 w)))))
(fn slot-hole (w l depth) (pocket (slot-2d w l) depth))
; A drilled hole of diameter d, its full diameter depth deep, its tip the
; cone of the drill's point angle tip (118 for a twist drill, DIN 1414-1;
; 0 for a flat bottom, which a through hole, depth inf, takes). Exact,
; inside too.
(fn drill-hole (d depth tip)
  (let ((a (* 0.5 d)))
    (if (> tip 0)
      (let ((h (/ a (tan (deg->rad (* 0.5 tip))))) (p (vec (len2 x y) z)))
        (lipschitz 1 (max (corner-distance-at p (vec a (neg depth)) (vec 0 1) (unit (vec (neg a) (neg h))))
                          (corner-distance-at p (vec 0 (- (neg depth) h)) (unit (vec a h)) (unit (vec (neg a) h))))))
      (pocket (circle-2d a) depth))))
; Profile g sunk depth under a wider profile gb, holding it, sunk
; cb-depth: a counterbore of any section. (counterbored (slot-2d 5.5 20)
; 10 (slot-2d 10 24.5) 5.4) is a counterbored slot.
(fn counterbored (g depth gb cb-depth)
  (check (value (- depth cb-depth) > 0) (min (pocket g depth) (pocket gb cb-depth))))
; A counterbored hole: diameter d depth deep, under a counterbore cb-d
; across, cb-depth deep, for a socket head (ISO 4762) sunk flush.
(fn counterbore-hole (d depth cb-d cb-depth)
  (check (value (- cb-d d) > 0)
    (counterbored (circle-2d (* 0.5 d)) depth (circle-2d (* 0.5 cb-d)) cb-depth)))
; A countersunk hole: diameter d depth deep, under a cone cs-d across at
; the face with an included angle (90 for ISO 10642 flat heads, ISO
; 15065; 82 for ASME B18.6.3). The cone meets the bore
; (cs-d - d) / (2 tan(angle / 2)) below the face, which must be above the
; bottom.
(fn countersink-hole (d depth cs-d angle)
  (let ((a (* 0.5 d)) (R (* 0.5 cs-d)) (sc (sin-cos-deg (* 0.5 angle))) (s (nth sc 0)) (c (nth sc 1))
        (zm (/ (* (- a R) c) s)) (p (vec (len2 x y) z)) (up (vec s c)))
    (check (value (- cs-d d) > 0) (check (value (+ depth zm) > 0)
      (min (pocket (circle-2d a) depth)
           (lipschitz 1 (max (corner-distance-at p (vec a zm) (vec -1 0) up) (corner-distance-at p (vec R 0) (neg up) (vec 0 1)))))))))
; ISO 273 clearance hole diameter for an M d screw, series "fine",
; "medium" or "coarse" (M1.6 to M36).
(fn iso273-clearance (d series)
  (let ((row (fold (lambda (a r) (if (== (nth r 0) d) r a)) (vec)
               (vec (vec 1.6 1.7 1.8 2) (vec 1.8 1.9 2 2.2) (vec 2 2.2 2.4 2.6) (vec 2.5 2.7 2.9 3.1)
                    (vec 3 3.2 3.4 3.6) (vec 3.5 3.7 3.9 4.2) (vec 4 4.3 4.5 4.8) (vec 4.5 4.8 5 5.3)
                    (vec 5 5.3 5.5 5.8) (vec 6 6.4 6.6 7) (vec 7 7.4 7.6 8) (vec 8 8.4 9 10)
                    (vec 10 10.5 11 12) (vec 12 13 13.5 14.5) (vec 14 15 15.5 16.5) (vec 16 17 17.5 18.5)
                    (vec 18 19 20 21) (vec 20 21 22 24) (vec 22 23 24 26) (vec 24 25 26 28)
                    (vec 27 28 30 32) (vec 30 31 33 35) (vec 33 34 36 38) (vec 36 37 39 42)))))
    (if (== (len row) 0) (error "iso273-clearance: ISO 273 has no M size" d)
      (nth row (if (== series "fine") 1 (if (== series "medium") 2 (if (== series "coarse") 3
        (error "iso273-clearance: the series is \"fine\", \"medium\" or \"coarse\", not" series))))))))

; ---------------------------------------------------------------- moulded features
;
; Features of a moulded or printed part standing on a floor whose top
; face is at z = 0, pulled along +z: each wall drafts in by draft degrees
; as it rises. A feature runs on below z = 0, into the floor: join them
; with on-floor, which fillets their roots and keeps them out of the
; floor's underside. Place each with move and rotate-z first:
; (on-floor base (min (move (boss 8 3 12 1) 10 10 0) (move (rib 26 10 2 1) 14 10 0)) 0.8 1).
;
; A drafted column, 2D: |x| < w/2 at y = 0, narrowing by draft each side
; as y rises to its top at h, running on below y = 0. Exact.
(fn drafted-column-2d (w h draft)
  (let ((sc (sin-cos-deg draft)) (s (nth sc 0)) (c (nth sc 1)) (top (- (* 0.5 w) (/ (* h s) c))))
    (check (value top > 0)
      (lipschitz 1 (corner-distance-at (vec (abs x) y) (vec top h) (vec -1 0) (vec s (neg c)))))))
; Features f joined to floor, every edge where their walls meet its top
; filleted to fillet-r (fillet-union at the opening 90 + draft, exact
; where it says: a boss's root, a rib's sides) and f kept only above z = 0
; where floor is not.
(fn on-floor (floor f fillet-r draft)
  (max (fillet-union floor f fillet-r (+ 90 draft)) (min floor (neg z))))
; A screw boss: od across at its root, height tall, its bore id across at
; z = 0 widening up with the draft (blind there; on-floor fillets its foot
; too). Exact inside, a bound outside off the bore's mouth.
(fn boss (od id height draft)
  (let ((sc (sin-cos-deg draft)) (r (len2 x y)))
    (subtract (warp (drafted-column-2d od height draft) r z 0)
              (lipschitz 1 (corner-distance-at (vec r z) (vec (* 0.5 id) 0) (vec -1 0) (vec (nth sc 0) (nth sc 1)))))))
; A stiffening rib along x from 0 to len, centred on y = 0, thickness at
; its root and height tall; its ends are square. Exact. Start one that
; meets a boss inside the boss's wall, clear of its bore.
(fn rib (len height thickness draft) (extrude-x (drafted-column-2d thickness height draft) 0 len))

; A cantilever snap-fit hook (Bayer, Snap-Fit Joints for Plastics): a beam
; along x from its root at x = 0 to its tip at length, base-th thick at
; the root tapering to tip-th, its back on z = 0, width across y
; (centred). The hook stands hook-h proud of the beam at its square
; retention face, hook-len from the tip, and its entry ramp runs from
; there down to the top of the tip. The beam runs on base-th behind x = 0
; into the wall it springs from: fillet its root there with fillet-union.
; A distance bound (a polygon extruded, its numbers read at load time).
(fn cantilever-snap (length base-th tip-th width hook-h hook-len)
  (let ((xr (- length hook-len)) (top (+ base-th (* (- tip-th base-th) (/ xr length)))))
    (warp (extrude-z (polygon (vec (vec (neg base-th) 0) (vec length 0) (vec length tip-th) (vec xr (+ top hook-h))
                                   (vec xr top) (vec 0 base-th) (vec (neg base-th) base-th)))
                     (* -0.5 width) (* 0.5 width))
          x z y)))

; The mating rims of a two-part enclosure meeting at z = 0, its wall the
; band wall thick inside the outline g (a 2D exact distance, < 0 inside).
; (enclosure-lip g wall lip-w lip-h): the lower part's lip, the wall's
; inner lip-w standing lip-h above z = 0 (and lip-w below it, inside
; the wall). (enclosure-groove g wall lip-w lip-h clearance): the cutter for
; the upper part's rebate that takes it, clearance wider and higher,
; running on below z = 0; subtract it from the upper part's wall. Exact
; where g's offsets are (a band thinner than the outline's inner radius).
(fn band-2d (g lo hi) (max (- lo g) (- g hi)))
(fn enclosure-lip (g wall lip-w lip-h) (extrude-z (band-2d g (neg wall) (- lip-w wall)) (neg lip-w) lip-h))
(fn enclosure-groove (g wall lip-w lip-h clearance)
  (emax (band-2d g (- (neg wall) clearance) (+ (- lip-w wall) clearance)) (- z lip-h clearance)))

; ---------------------------------------------------------------- frame members
;
; Straight members of a welded or bolted frame: a 2D profile g (a tube's
; ring-2d, a rect-2d, an angle's polygon) along z. Exact inside, a bound
; outside near their cut edges, as any intersection.
;
; Cut at its ends by planes through its axis at z = 0 and z = len, each
; turned about y by its angle (degrees): the start is z = x tan a, the end
; z = len - x tan b, so the +x side is short for positive angles. Two
; members mitred 45 at a and meeting at the origin, one the other mirrored
; in the plane z = x ((warp m z y x)), close a square corner flush.
(fn miter-cut (g len a b)
  (let ((sa (sin-cos-deg a)) (sb (sin-cos-deg b)))
    (max g (- (* (nth sa 0) x) (* (nth sa 1) z)) (+ (* (nth sb 0) x) (* (nth sb 1) (- z len))))))
; Coped (fish-mouthed) at z = 0 to sit on a cylinder of radius target-r
; whose axis runs through the origin in the y z plane at angle degrees to
; its own (0 < angle < 180; 90: a tee), running to z = len. Its profile must
; lie within target-r of its axis across x, so the cylinder holds its whole end.
(fn cope-tube (g len target-r angle)
  (let ((sc (sin-cos-deg angle)) (s (nth sc 0)) (c (nth sc 1)) (u (vec 0 s c)) (proj (dot here u)))
    (check (value angle > 0)
      (check (value (- 180 angle) > 0)
        (max g (- z len) (- (* c y) (* s z)) (lipschitz 1 (- target-r (norm (- here (* proj u))))))))))

; ---------------------------------------------------------------- shafts
;
; A turned shaft along z from z = 0: sections (vec (vec d len) ...) from
; the bottom up, each optionally (vec d len c0 c1), its bottom and top
; edges chamfered c0 and c1 at 45 degrees. A distance bound (a polygon
; turned, its numbers read at load time).
(fn stepped-shaft (sections)
  (let ((zs (fold (lambda (a s) (concat a (vec (+ (nth a -1) (nth s 1))))) (vec 0) sections))
        (opt (lambda (s i) (if (> (len s) i) (nth s i) 0)))
        (side (apply concat (map (lambda (s z0 z1)
                (let ((r (* 0.5 (nth s 0))) (c0 (opt s 2)) (c1 (opt s 3)))
                  (concat (if (> c0 0) (vec (vec (- r c0) z0) (vec r (+ z0 c0))) (vec (vec r z0)))
                          (if (> c1 0) (vec (vec r (- z1 c1)) (vec (- r c1) z1)) (vec (vec r z1))))))
              sections (slice zs 0 -1) (slice zs 1))))
        (pts (concat (vec (vec 0 0)) side (vec (vec 0 (nth zs -1))))))
    (revolve-z (polygon (fold (lambda (a p) (if (* (== (nth (nth a -1) 0) (nth p 0)) (== (nth (nth a -1) 1) (nth p 1))) a (concat a (vec p))))
                              (slice pts 0 1) (slice pts 1))))))
; A shaft's keyseat for a parallel key (DIN 6885-1 form A): w wide, t1
; deep from the top of a shaft d across, len long overall (len >= w; equality
; gives a circular cut) with the end mill's round ends, from z = 0 up on the
; shaft's +y side. A cutter, open beyond the shaft. Exact.
(fn keyway (d w t1 len)
  (check (value (- len w) >= 0)
    (emax (lipschitz 1 (- (len2 x (- z (clamp z (* 0.5 w) (- len (* 0.5 w))))) (* 0.5 w)))
          (- (- (* 0.5 d) t1) y))))
; The hub's keyway for it, broached through along z: w wide, t2 beyond
; the bore d across, on +y. Exact.
(fn hub-keyway (d w t2) (emax (- (abs x) (* 0.5 w)) (slab-y 0 (+ (* 0.5 d) t2))))
; DIN 6885-1's key for a shaft over 6 up to 110 across: (vec b h t1 t2),
; its width and height, the shaft's keyseat depth and the hub's.
(fn din6885-key (d)
  (let ((row (fold (lambda (a r) (if (* (> d (nth r 0)) (<= d (nth r 1))) r a)) (vec)
               (vec (vec 6 8 2 2 1.2 1) (vec 8 10 3 3 1.8 1.4) (vec 10 12 4 4 2.5 1.8) (vec 12 17 5 5 3 2.3)
                    (vec 17 22 6 6 3.5 2.8) (vec 22 30 8 7 4 3.3) (vec 30 38 10 8 5 3.3) (vec 38 44 12 8 5 3.3)
                    (vec 44 50 14 9 5.5 3.8) (vec 50 58 16 10 6 4.3) (vec 58 65 18 11 7 4.4) (vec 65 75 20 12 7.5 4.9)
                    (vec 75 85 22 14 9 5.4) (vec 85 95 25 14 9 5.4) (vec 95 110 28 16 10 6.4)))))
    (if (== (len row) 0) (error "din6885-key: DIN 6885-1 covers shafts over 6 up to 110 mm, not" d) (slice row 2))))
; A retaining ring's groove (DIN 471, a circlip on a shaft) round z = 0:
; groove-d across its bottom, width wide. A cutter, open beyond the shaft.
; A bore's (DIN 472) is (cylinder-z (* 0.5 groove-d) width). Exact.
(fn retaining-ring-groove (groove-d width)
  (lipschitz 1 (emax (- (* 0.5 groove-d) (len2 x y)) (- (abs z) (* 0.5 width)))))
; A straight-sided spline shaft (ISO 14), 2D: n teeth b wide with parallel
; flanks between the minor diameter d and the major D, one centred on +x.
; A distance bound (a polygon of lines and arcs): growing it by
; (- (spline-2d n d D b) clearance) for a hub opening mitres the tooth
; corners and can exceed `clearance` there.
(fn spline-2d (n d D b)
  (let ((hb (* 0.5 b)) (xr (sqrt (- (square (* 0.5 d)) (square hb)))) (xt (sqrt (- (square (* 0.5 D)) (square hb))))
        (tip (* 2 (asin (/ b D)))) (root (- (/ (* 2 pi) n) (* 2 (asin (/ b d)))))
        (tooth (vec (vec xr (neg hb) 0) (vec xt (neg hb) (tan (* 0.25 tip))) (vec xt hb 0) (vec xr hb (tan (* 0.25 root))))))
    (polygon (apply concat (map (lambda (k)
        (let ((sc (sin-cos-deg (/ (* 360 k) n))) (s (nth sc 0)) (c (nth sc 1)))
          (map (lambda (p) (vec (- (* c (nth p 0)) (* s (nth p 1))) (+ (* s (nth p 0)) (* c (nth p 1))) (nth p 2))) tooth)))
      (range n))))))

; ---------------------------------------------------------------- load ratings

; A part's load over its record's "load-ratings": 1 at the rating, so a
; static safety factor s holds at a ratio of at most (/ 1 s). w is a
; support's share of the load, (vec fx fy fz mx my mz) in N and N mm in the
; part's own frame, as ext's dynamics gives it: a guide carriage's across its
; x (its travel) and its moments. spec is the part's record (a catalog
; part's b.spec, imported as b). A missing rating is an error naming it.
(fn load-rating (spec key) (get (get spec "load-ratings") key))
; A guide carriage's load over its static ratings: the largest of each
; force across its travel over C0 and its moments about x, y and z over
; MR, MP and MY, each on its own (HIWIN Eq. 1.1).
(fn carriage-static-ratio (w spec)
  (let ((c0 (* 1N (load-rating spec "C0-N"))) (m (load-rating spec "moment-rating-Nm")))
    (max (/ (+ 0N (abs (nth w 1))) c0) (/ (+ 0N (abs (nth w 2))) c0) (/ (+ 0N*mm (abs (nth w 3))) (* 1N*m (get m "MR")))
         (/ (+ 0N*mm (abs (nth w 4))) (* 1N*m (get m "MP"))) (/ (+ 0N*mm (abs (nth w 5))) (* 1N*m (get m "MY"))))))
; A belt's tight-side tension, installed at t0 and locked (Gates
; Formulas 5 and 6): t0 + |f| / 2, its two equal spans sharing the force f
; it passes, and |f| once the slack span goes slack. f is the torque on a
; pulley it turns over the pitch radius, or its pull on what it moves. A
; constant-force tensioner holding the slack span at t0 gives |f| + t0.
(fn belt-tension (f t0) (max (+ t0 (* 0.5 (abs f))) (abs f)))
; A belt's tension over its working tension, from its record's belt
; section: working-tension-N, else working-tension-N-per-mm times width.
(fn belt-tension-ratio (tension spec)
  (let ((b (get spec "belt")))
    (/ tension (* 1N (get b "working-tension-N" (* (get b "working-tension-N-per-mm") (get (get spec "geometry") "width")))))))

; ---------------------------------------------------------------- power transmission
;
; (involute-gear-2d z mo pa backlash): an involute spur gear, 2D (extrude
; it), of z teeth, module mo (mm) and pressure angle pa, one tooth centred
; on +x. backlash is its share of the play along the pitch circle (mm).
; Pitch radius mo z / 2. Mating gears sit mo (z1 + z2) / 2 apart, the
; second turned so a gap faces the first's tooth: 180 + 180/z2 deg when
; it sits on the first's +x (mesh-turn gives it in general).
;
; A negative z is an internal gear's (a ring's) -z teeth, pointing in, a
; tooth centred on +x: the material outside its tip circle, mo -z / 2 - mo,
; but its tooth spaces, each an external tooth's form (the involute, with
; the backlash widening it) reaching its root circle 1.25 mo beyond the
; pitch circle. It fills all beyond its roots: intersect it with a circle.
; A planet sits mo (-z - zp) / 2 from its centre (mesh-distance with -z).
;
; The flank is the true involute, radial below the base circle, and the
; root is a plain circle. The field is the arc length to the flank at each
; radius: exact on the flank, distance-like (gradient near 1) near it.

; inv(a) = tan a - a, the involute function, of tn = tan a. It is a
; series of positive terms in u = tan^2(a/2), which reads tn once, so its
; interval bounds stay tight where tn - atan(tn)'s would not. Its twelve
; terms are within 1e-10 rad for tn <= 1 (a tooth's tip, at 6 teeth or
; more and 20 degrees) and 1.3e-7 at tn = 1.5, one expression for every tn.
; (involute-of-tan-squared q) is the same of q = tn^2 (tn >= 0): a flank
; reads the tangent squared, (r^2 - rb^2) / rb^2 at radius r, whose slope
; is bounded at the base circle rb, where its square root's is not.
(fn involute-of-tan (tn)
  (let ((s (sqrt (+ 1 (square tn)))) (u (- 1 (/ 2 (+ 1 s)))) (w (/ tn (+ 1 s))))
    (* 2 w u (fold (lambda (acc j) (+ (* acc u) 1 (/ (if (== (mod j 2) 0) 1 -1) (+ (* 2 j) 3))))
                   0 (range 11 -1 -1)))))
(fn involute-of-tan-squared (q)
  (let ((s (sqrt (+ 1 q))) (d (+ 1 s)) (u (/ q (square d))))
    (* 2 (/ (pow q 1.5) (* d d d)) (fold (lambda (acc j) (+ (* acc u) 1 (/ (if (== (mod j 2) 0) 1 -1) (+ (* 2 j) 3))))
                                          0 (range 11 -1 -1)))))

; (involute-gear-shifted-2d z mo pa backlash shift): the same gear cut
; with its rack moved out shift modules (profile shift, or addendum
; modification). A small pinion with shift > 0 loses its undercut and
; runs at a wider centre distance. Tip and root circles move out shift
; mo. The tooth thickens 2 shift mo tan(pa) at the pitch circle. Where
; the vendor tops the tip, clip it with a circle.
(fn involute-gear-shifted-2d (z mo pa backlash shift)
  (if (< z 0) (involute-ring-2d (neg z) mo pa backlash shift) (involute-external-2d z mo pa backlash shift)))
(fn involute-external-2d (z mo pa backlash shift)
  (let ((rp (* 0.5 mo z))
        (rb (* rp (cos (deg->rad pa))))
        (ra (+ rp (* mo (+ 1 shift))))
        (rf (- rp (* mo (- 1.25 shift))))
        (r (len2 x y))
        (th (abs (from-copy z (atan2 y x))))              ; from the nearest tooth's centre line
        (q (/ (max 0 (- (square r) (square rb))) (square rb)))
        (psi (- (+ (/ pi (* 2 z)) (involute-of-tan (tan (deg->rad pa)))
                   (/ (* 2 shift (tan (deg->rad pa))) z))
                (+ (involute-of-tan-squared q) (/ (* 0.5 backlash) rp))))
        (tooth (max (* r (- th psi)) (- r ra))))
    (min tooth (- r rf))))
(fn involute-ring-2d (n mo pa backlash shift)
  (let ((unshifted (if (== shift 0) 0 (error "an internal gear (a negative count) is cut unshifted: give shift 0")))
        (rp (* 0.5 mo n))
        (rb (* rp (cos (deg->rad pa))))
        (r (len2 x y))
        (pitch (/ (* 2 pi) n))
        (th (- (* 0.5 pitch) (abs (from-copy n (atan2 y x)))))   ; from the nearest tooth space's centre line
        (q (/ (max 0 (- (square r) (square rb))) (square rb)))
        (psi (- (+ (/ pi (* 2 n)) (involute-of-tan (tan (deg->rad pa))) (/ (* 0.5 backlash) rp)) (involute-of-tan-squared q)))
        (space (max (* r (- th psi)) (- r (+ rp (* 1.25 mo))))))
    (max (- (- rp mo) r) (neg space))))
(fn involute-gear-2d (z mo pa backlash) (involute-gear-shifted-2d z mo pa backlash 0))
; The rack these gears run on, 2D (extrude it): along x, teeth facing +y,
; pitch line y = 0, a tooth centred on x = 0. It is ISO 53's basic rack:
; straight flanks at pa, pitch pi mo, addendum mo, dedendum 1.25 mo.
; backlash is its share (mm at the pitch line). The body fills all below
; the roots; intersect it with a slab for length and depth. The field is
; the distance to a flank near it.
(fn involute-rack-2d (mo pa backlash)
  (let ((p (* pi mo))
        (u (- (* 0.5 p) (abs (- (mod x p) (* 0.5 p)))))
        (flank (* (- u (- (* 0.25 p) (* 0.5 backlash) (* y (tan (deg->rad pa))))) (cos (deg->rad pa)))))
    (min (max flank (- y mo)) (+ y (* 1.25 mo)))))

; A straight bevel gear's toothed cone, 3D: n teeth, module mo and
; backlash (mm at the pitch circle) at the heel, pressure angle pa, pitch
; angle delta. A pair at 90 degrees has atan(z1 / z2) and its complement.
; The teeth run between cone distances toe and heel from the apex, along
; the pitch cone. The apex is at the origin, the axis z. The gear lies
; below the apex, teeth facing +z, a tooth centred on +x. The pitch radius
; at cone distance a is a sin(delta). Mating gears share the apex, their
; axes delta1 + delta2 apart.
;
; The teeth are Tredgold's form, the one bevel gear generators draw: std's
; involute gear of n / cos(delta) teeth, module mo, on the heel's back
; cone, scaled toward the apex so every cone of the tooth (tip, root,
; flanks) runs to it. The field is distance-like near the teeth. Clip it
; with the gear's blank (a revolve of its section) and cut its bore.
(fn straight-bevel-gear (n mo pa backlash delta toe heel)
  (let ((d (deg->rad delta)) (a (/ (* mo n) (* 2 (sin d))))
        (r (len2 x y)) (rho (len3 x y z))
        (phi (atan2 r (neg z))) (th (* (atan2 y x) (cos d)))
        (rv (* a (+ (tan d) (- phi d))))
        (tooth (warp (involute-gear-2d (/ n (cos d)) mo pa backlash) (* rv (cos th)) (* rv (sin th)) 0))
        (s (- (* r (sin d)) (* z (cos d)))))
    (max (* tooth (/ rho a)) (- s heel) (- toe s))))

; A gear in a mesh: its teeth, or (vec teeth centre-teeth) if
; profile-shifted to run at another count's centre distance. WCP-1008, 10
; teeth at a 12-tooth gear's centres, is (vec 10 12). Its teeth set the
; ratio and phase, its centre teeth where it sits.
(fn gear-teeth (g) (nth (flatten (vec g)) 0))
(fn gear-centre-teeth (g) (let ((v (flatten (vec g)))) (nth v (- (len v) 1))))
; Spur gears in mesh, module mo, za and zb teeth, sit mo |za + zb| / 2
; apart, by their centre teeth: a ring's negative count makes it the
; difference.
(fn mesh-distance (za zb mo) (abs (* 0.5 mo (+ (gear-centre-teeth za) (gear-centre-teeth zb)))))
; The second gear's turn when the first turns a, the second's centre at
; bearing from the first's, all from one x direction. It turns -za / zb
; as fast (the other way, or with a ring the same way), a gap facing the
; first's tooth at their pitch point (each gear has a tooth on its +x).
; That point is beyond the inner gear of a ring's pair.
(fn mesh-turn (za zb bearing a)
  (let ((na (gear-teeth za)) (nb (gear-teeth zb))
        (ba (+ bearing (if (< nb 0) 180 0))) (bb (+ bearing (if (< na 0) 0 180))))
    (+ bb (/ 180 nb) (/ (* na (- ba a)) nb))))

; Gears in mesh are relations (relate A B KIND), A the input: gear-mesh
; (spur, a ring's pair included: its negative count), bevel-mesh
; (straight bevel at right angles) and rack-mesh (a pinion on a rack). Each reads its gears' axes and places from A's and
; B's frames. An end (PATH FRAME) reads a gear whose axis is not its z at
; FRAME. After teeth and module each optionally takes
; pa [backlash [efficiency]], involute-gear-2d's order:
; - pa: pressure angle, default 20, a number known when the model loads.
;   Under 10, no gear's, is an error: a backlash written where pa goes.
; - backlash: the pair's, both gears' shares (mm at the pitch circle).
; - efficiency: the share of A's power that B receives, the same either
;   way. Not given, unknown.
;
; `ink check` counts a mesh's gears as connected, whatever their backlash.
; A mesh has no zone (a region where overlap is meant), so interfere
; checks the teeth with the rest of the pair: over the pinion's angle,
; where the wheel turns by mesh-turn of its drive (one input, its whole
; span). A wrong ratio or phase is a clash at some angle.
;
; A gear's numbers are its body's to declare, as std's generators build
; it from them: (attr gear (vec Z MODULE PRESSURE-ANGLE)), Z its teeth as
; a mesh writes them ((vec teeth centre-teeth) if shifted); a rack (attr
; rack (vec MODULE PRESSURE-ANGLE)). An end is the gear's body, declaring
; its own kind's numbers only; a cluster (gears on one body) declares none. A mesh
; claims each number is its own, exactly: a-teeth, a-module,
; a-pressure-angle, a-centre-teeth (where it or the mesh is shifted) and
; B's, the declared value against the mesh's in the answer's terms. A
; body declaring none is held to the mesh's numbers by nothing but
; interfere.
; The claims: at the pitch point the pitch surfaces (circles, cones, the
; rack's pitch line) part by at most the room. They close by at most the
; room or a quarter module, whichever is less. A quarter module is std's
; gears' bottom clearance (ISO 53's basic rack, dedendum 1.25 module);
; past it, tips reach roots. Given a backlash, the room is
; backlash / (2 tan pa). Not given, the backlash is unknown and the room
; is a quarter module both ways: closing, std's clearance; opening, this
; relation's own bound, no standard's. The teeth still mesh there, with
; less contact: 15:45 at 20 degrees has a contact ratio of 1.61 in place,
; 1.37 opened a quarter module. Gears cut to another system get the same
; room (AGMA fine pitch, 20 DP and finer: clearance 0.2 module + 0.05 mm).
; The axes lie as the mesh needs, within an angle set by the room and
; the faces' overlap (mesh-tilt). In gear-mesh, faces-meet needs strictly
; positive overlap of the two axial spans. Bracket the ends of material
; in the working ring between air and a point inside. If even the outer
; ends just touch the overlap is zero. A positive overlap says nothing
; about full engagement or how much torque the teeth can take.
; Distance is decided to 1e-6 mm (1e-9 for an angle's sine), so a pair
; with no backlash placed at its numbers holds despite rounding.
; Its numbers may read params, but its parts' shapes are read when the
; model loads. If the shapes read a ranged param (one given a range of
; values), its claims over the range are refused.
;
; Its coupling, data for packages built on the kernel, is the tooth force
; along either line of action. That runs through the pitch point (mid
; faces' overlap, or a bevel's mean cone distance) at pa to the pitch
; surfaces' common tangent, pushing B from A. Its tangential part is the
; torque over the pitch radius, its separating part that times tan pa
; (AGMA's and ISO 6336's Ft and Fr; a bevel's at its mean radius, AGMA
; 2003's).
;
; A mesh's numbers after teeth and module:
; (vec pa backlash room efficiency clearance). room is how far the pitch
; surfaces may part (mm). efficiency is a vec as a coupling takes it,
; empty where unknown. clearance is the bottom clearance, a quarter module.
(fn mesh-numbers (mo more)
  (let ((n (if (> (len more) 3) (error "a gear mesh takes, after its teeth and module, pa [backlash [efficiency]]") (len more)))
        (given (if (> n 0) (nth more 0) 20))
        (pa (if (< given 10) (error "a pressure angle under 10 degrees, no gear's: a gear mesh's numbers after its module are pa [backlash [efficiency]], involute-gear-2d's order, not the backlash first") given))
        (c (* 0.25 mo)))
    (vec pa (if (> n 1) (nth more 1) "unknown")
         (if (> n 1) (/ (nth more 1) (* 2 (tan (deg->rad pa)))) c)
         (if (> n 2) (vec (nth more 2)) (vec))
         c)))
; mesh-close: the least parting of the pitch surfaces, -min(room,
; clearance) (mm). mesh-tilt: the largest sine of the axes' error,
; sin(room tan pa / face), the angle (the backlash over twice the face)
; capped at a right angle. mesh-face: the faces' overlap, or A's own face
; where they do not overlap (faces-meet fails then).
(fn mesh-close (m) (neg (min (nth m 2) (nth m 4))))
(fn mesh-face (ov span) (let ((f (- (nth ov 1) (nth ov 0)))) (select (neg f) f (- (nth span 1) (nth span 0)))))
; For a moving overlap, also pass the gear's own span. The overlap can
; approach zero before the whole face takes its place. A face shorter
; than the width at the angle cap changes nothing. With zero backlash
; every positive width gives zero tilt. A bevel's fixed face needs no span.
(fn mesh-tilt (m face w ...)
  (let ((b (* (nth m 2) (tan (deg->rad (nth m 0))))) (cap (* 0.5 pi))
        (across (if (len w)
          (let ((span (nth w 0)) (width (- (nth span 1) (nth span 0)))
                (shortest (select (neg (abs b)) (min width (/ b cap)) width)))
            (max face shortest))
          face)))
    (sin (min cap (/ b across)))))
; The two lines of action through pitch point p, A's axis ka through oa,
; n the pitch surfaces' normal there from A toward B. Each is at pa to
; their common tangent, the way A's surface moves turning about ka (for
; a rack, its pitch line).
(fn mesh-lines (oa ka p n pa)
  (let ((d (- p oa)) (along (cross ka (unit (- d (* (dot d ka) ka)))))
        (c (cos (deg->rad pa))) (s (sin (deg->rad pa))))
    (vec (vec p (+ (* c along) (* s n))) (vec p (- (* s n) (* c along))))))
; The outer box of gear s's teeth, or their axial runs given a
; resolution. Here z and mo are its teeth and module:
; s within the ring about its z where its mate's teeth work, from half a
; module inside its pitch circle (by centre teeth; a ring's outside) to
; its tip circle,
; which leaves out a shaft or hub. Nothing there is an error: no gear of
; these teeth.
(fn mesh-teeth (s z mo ends-z ...)
  (let ((r (len2 x y)) (rp (abs (* 0.5 mo (gear-centre-teeth z))))
        ; out from an external gear's pitch circle, in from a ring's
        (v (* (if (< (gear-teeth z) 0) -1 1) (- r rp)))
        (ring (max (- v mo) (- (* -0.5 mo) v)))
        (teeth (max s ring))
        (missing (lambda () (error "a gear of a mesh has no material where its mate's teeth work, from half a module inside its pitch circle to its tip circle about its z: is it a gear of that count and module, its axis its z (or read at a frame on its axis, (PATH FRAME))?"))))
    (if (len ends-z) (bounds teeth (missing) (runs z (nth ends-z 0))) (bounds teeth (missing)))))
; Where two spans overlap along a gear's axis ka through oa, (vec lo hi)
; along ka: its own a, (vec a0 a1) along ka, and another's b, (vec b0 b1)
; along kb from ob.
(fn mesh-overlap (oa ka a ob kb b)
  (span-overlap a (dot (- ob oa) ka) (dot kb ka) b))
(fn span-overlap (a t0 u b)
  (let ((e0 (+ t0 (* u (nth b 0)))) (e1 (+ t0 (* u (nth b 1)))))
    (vec (max (nth a 0) (min e0 e1)) (min (nth a 1) (max e0 e1)))))
(fn z-span (b) (vec (nth (nth b 0) 2) (nth (nth b 1) 2)))
; What the body at an end of a gear relation declares under key ("gear"
; or "rack"; attrs its attributes): (vec) or (vec it), it of n numbers
; ((vec z module pressure-angle), z teeth or (vec teeth centre-teeth);
; (vec module pressure-angle)). Numbers declared any other way, under the
; other key or of another shape are refused, never left unchecked.
(fn flat-len (v) (len (flatten (vec v))))
; 1 where every one of xs is a number; a list among them is refused.
(fn numbers (xs) (fold (lambda (a x) (if x a a)) 1 xs))
(fn gear-shaped (d)
  (if (< (flat-len d) 3) 0
    (if (> (flat-len d) 4) 0
      (if (== (len d) 3)
        (if (== (flat-len (nth d 0)) 1) (numbers d)
          (if (== (len (nth d 0)) 2) (numbers (concat (nth d 0) (vec (nth d 1) (nth d 2)))) 0))
        0))))
(fn rack-shaped (d) (if (== (flat-len d) 2) (if (== (len d) 2) (numbers d) 0) 0))
; Whether attrs holds key (absent, it reads as -1e300).
(fn holds-key (attrs key)
  (let ((v (get attrs key (vec -1e300)))) (if (== (flat-len v) 1) (if (== (nth (flatten (vec v)) 0) -1e300) 0 1) 1)))
(fn end-declared (attrs key n)
  (let ((old (fold (lambda (a k) (if (holds-key attrs k) (error (concat "'" k "' is not how this end declares its numbers: a gear (attr gear (vec teeth module pressure-angle)), teeth (vec teeth centre-teeth) if shifted; a rack (attr rack (vec module pressure-angle)); a cluster none")) a))
                   0 (vec "teeth" "centre-teeth" "module" "pressure-angle" "gears" (if (== n 3) "rack" "gear"))))
        (d (get attrs key (vec))))
    (if (if (holds-key attrs key) 0 1) (vec)
      (if (if (== n 3) (gear-shaped d) (rack-shaped d)) (vec d)
        (error (if (== n 3) "a gear declares (vec teeth module pressure-angle), teeth (vec teeth centre-teeth) if shifted" "a rack declares (vec module pressure-angle)"))))))
; A declared gear g's centre teeth, as a list, where it or the mesh's z is
; shifted.
(fn mesh-centre (g z)
  (if (> (+ (flat-len (nth g 0)) (flat-len z)) 2) (vec (gear-centre-teeth (nth g 0))) (vec)))
; A number's sign, known at load: -1 or 1.
(fn sign-of (a) (if (< a 0) -1 1))
; A pair's counts, refused where no gears mesh so: two rings, or a ring
; of no more teeth than its pinion.
(fn mesh-pair (na nb)
  (if (< (* na nb) 0) (if (> (abs (min na nb)) (max na nb)) 0 (error "a ring meshes only a pinion of fewer teeth than its own"))
    (if (< na 0) (error "two rings do not mesh: a ring's pair is a pinion inside it") 0)))
(fn gear-mesh (za zb mo more ...)
  (lambda (fa fb sa sb aa ab)
    (let ((m (mesh-numbers mo more)) (na (gear-teeth za)) (nb (+ (gear-teeth zb) (mesh-pair (gear-teeth za) (gear-teeth zb))))
          (oa (get fa "origin")) (axis (get fa "z"))
          (ob (get fb "origin")) (kb (get fb "z"))
          (bands (mesh-teeth sa za mo 1e-7))
          (mates (mesh-teeth sb zb mo 1e-7))
          (extent (lambda (runs) (vec (nth (nth runs 0) 0) (nth (nth runs (- (len runs) 1)) 1))))
          (span (extent bands))
          (d (- ob oa))
          (across (- d (* (dot d axis) axis)))
          (apart (norm across))
          (a0 (mesh-distance za zb mo))
          ; 1, or -1 for a ring's pair: its centres parting closes the mesh
          (s (sign-of (+ na nb)))
          (e (unit across))
          ; Clip A's pitch line against both sets of end planes, reading
          ; its coordinates along B. On parallel axes the radial step
          ; contributes exactly zero even as the line of centres turns.
          (tilt (norm (cross axis kb)))
          (ra (* s 0.5 mo (gear-centre-teeth za)))
          (t0 (- (select (neg tilt) (* ra (dot e kb)) 0) (dot d kb)))
          (u (dot axis kb))
          ; Compare individual runs. Never add widths across a void.
          ; Keep the larger length even in a tie where the midpoint
          ; could be on either ring.
          (contact (lambda (a b)
            (let ((ov (span-overlap b t0 u a)))
              (vec (- (nth ov 1) (nth ov 0)) (* 0.5 (+ (nth ov 0) (nth ov 1)))))))
          (better (lambda (a b)
            (vec (max (nth a 0) (nth b 0)) (select (- (nth a 0) (nth b 0)) (nth b 1) (nth a 1)))))
          (best (lambda (a) (reduce better (map (lambda (b) (contact a b)) mates))))
          (hit (reduce better (map best bands)))
          ; Read the length and midpoint back along A's pitch line.
          ; At right angles the projected span is already zero.
          (step (select (neg (abs u)) u 1))
          (face (/ (nth hit 0) (abs step)))
          ; A gap does not buy extra room for tilt across the two ends.
          (reach (/ (nth (contact span (extent mates)) 0) (abs step)))
          ; At the middle of that overlap measure B's radius to the same
          ; point. A tilt over a long hub can move the teeth apart even
          ; at nominal shaft spacing.
          (mid (nth hit 1))
          (za-mid (/ (- mid t0) step))
          (to-b (- (+ d (* mid kb)) (+ (* ra e) (* za-mid axis))))
          (spacing (select (neg tilt) (+ ra (* (sign (dot to-b e)) (norm to-b))) apart))
          (p (+ oa (* za-mid axis) (* (/ (* na apart) (+ na nb)) e))))
      (relation gear-mesh
        (claim centre-distance spacing (+ a0 (if (> s 0) (mesh-close m) (neg (nth m 2)))) (+ a0 (if (> s 0) (nth m 2) (neg (mesh-close m)))) (accuracy 1e-6))
        (claim parallel-axes tilt 0 (mesh-tilt m (mesh-face (vec 0 reach) span) span) (accuracy 1e-9))
        (claim faces-meet face 0 (* 2 (- (nth span 1) (nth span 0))) (strict))
        (for g (end-declared aa "gear" 3)
          (claim a-teeth (gear-teeth (nth g 0)) (gear-teeth za) (gear-teeth za))
          (claim a-module (nth g 1) mo mo (accuracy 1e-9))
          (claim a-pressure-angle (nth g 2) (nth m 0) (nth m 0) (accuracy 1e-9))
          (for c (mesh-centre g za) (claim a-centre-teeth c (gear-centre-teeth za) (gear-centre-teeth za))))
        (for g (end-declared ab "gear" 3)
          (claim b-teeth (gear-teeth (nth g 0)) (gear-teeth zb) (gear-teeth zb))
          (claim b-module (nth g 1) mo mo (accuracy 1e-9))
          (claim b-pressure-angle (nth g 2) (nth m 0) (nth m 0) (accuracy 1e-9))
          (for c (mesh-centre g zb) (claim b-centre-teeth c (gear-centre-teeth zb) (gear-centre-teeth zb))))
        (optional (couple (mesh-lines oa axis p (* s e) (nth m 0)) 0 (nth m 3)))
        ; The axial extent can include a hub entering the working ring.
        ; A rating needs to distinguish it from the maker's tooth width.
        (data teeth (vec na nb) module mo ratio (/ nb na) pressure-angle (nth m 0) backlash (nth m 1)
              band-a (- (nth span 1) (nth span 0)) band-b (- (nth (extent mates) 1) (nth (extent mates) 0)))))))
; Straight bevel gears meshing at right angles (std's straight-bevel-gear):
; za and zb plain tooth counts, mo the module at the heel, face (mm) the
; teeth's length along the pitch cone. Each gear's z is its axis, toward
; its apex at its origin. The pitch angles are atan(za / zb) and its
; complement. The pitch point is on A's pitch cone at the mean cone
; distance, toward B. Claims:
; pitch-cones: B's pitch cone's distance from it (the parting). Moving a
;   pinion out along its axis by d parts them by d sin(its pitch angle).
; square-axes: the cosine of the angle between the axes.
; apexes: their distance apart, within the room.
; Its shapes are not read: face stands for their faces.
(fn bevel-mesh (za zb mo face more ...)
  (lambda (fa fb sa sb aa ab)
    (let ((plain (if (> (len (flatten (vec za zb))) 2) (error "bevel-mesh takes plain tooth counts, not (vec teeth centre-teeth)") 0))
          (m (mesh-numbers mo more))
          (oa (get fa "origin")) (ka (get fa "z")) (ob (get fb "origin")) (kb (get fb "z"))
          (da (atan2 za zb)) (db (atan2 zb za))
          (rm (- (/ (* 0.5 mo za) (sin da)) (* 0.5 face)))
          (kc (unit (- kb (* (dot kb ka) ka))))
          (p (- oa (* rm (+ (* (cos da) ka) (* (sin da) kc)))))
          (n (- (* (sin da) ka) (* (cos da) kc)))
          (q (- p ob))
          (h (neg (dot q kb)))
          (parting (- (* (norm (- q (* (dot q kb) kb))) (cos db)) (* h (sin db)))))
      (relation bevel-mesh
        (claim pitch-cones parting (mesh-close m) (nth m 2) (accuracy 1e-6))
        (claim square-axes (abs (dot ka kb)) 0 (mesh-tilt m face) (accuracy 1e-9))
        (claim apexes (norm (- ob oa)) 0 (nth m 2) (accuracy 1e-6))
        (for g (end-declared aa "gear" 3)
          (claim a-teeth (gear-teeth (nth g 0)) (gear-teeth za) (gear-teeth za))
          (claim a-module (nth g 1) mo mo (accuracy 1e-9))
          (claim a-pressure-angle (nth g 2) (nth m 0) (nth m 0) (accuracy 1e-9))
          (for c (mesh-centre g za) (claim a-centre-teeth c (gear-centre-teeth za) (gear-centre-teeth za))))
        (for g (end-declared ab "gear" 3)
          (claim b-teeth (gear-teeth (nth g 0)) (gear-teeth zb) (gear-teeth zb))
          (claim b-module (nth g 1) mo mo (accuracy 1e-9))
          (claim b-pressure-angle (nth g 2) (nth m 0) (nth m 0) (accuracy 1e-9))
          (for c (mesh-centre g zb) (claim b-centre-teeth c (gear-centre-teeth zb) (gear-centre-teeth zb))))
        (optional (couple (mesh-lines oa ka p n (nth m 0)) 0 (nth m 3)))
        (data teeth (vec za zb) module mo face face ratio (/ zb za) pitch-angles (vec (rad->deg da) (rad->deg db))
              pressure-angle (nth m 0) backlash (nth m 1))))))
; The outer box (bounds) of a rack's teeth, s its shape in the rack's
; coordinates (pitch line y = 0, teeth facing +y), mo its module, c its
; bottom clearance: from half a module below its pitch line to its tip
; line, its tooth spaces (air with metal half a pitch either side along
; x) and the teeth beside them. A plate, a finger or a blank end is no
; tooth space, so a rack cut into a larger part is measured by its teeth,
; not by the part. Air and metal are counted c deep, so a face that runs
; along x is neither: the span found is about c short of the teeth at each
; end, and bounds' box, up to about a 256th of the rack's size too big,
; gives some of that back. Nothing there is an error: no rack of this
; module.
(fn rack-teeth (s mo c)
  (let ((h (* 0.5 pi mo))
        (band (max (- y mo) (- (* -0.5 mo) y)))
        (metal (+ s c))
        (gap (max (- c s) (warp metal (+ x h) y z) (warp metal (- x h) y z) band))
        (tooth (max metal band (min (warp gap (+ x h) y z) (warp gap (- x h) y z)))))
    (bounds (min gap tooth)
            (error "a rack of a mesh has no teeth of this module where its pinion works: no gap in its material, half a module below its pitch line to its tip line, with metal half a pitch either side along its x (its teeth facing +y)"))))
; Where along its pitch line, in a rack's teeth box (rack-teeth's), a rack
; of module mo has teeth: (vec (vec x0 x1) ...), in order, each run
; unbroken. At x a rack shows a tooth pattern when, within two thirds of a
; pitch either side along its pitch line (y = 0, z the box's middle), it
; has both metal and a space c deep, read at nine points a sixth of a
; pitch apart: a whole tooth and a whole space lie in that window, and one
; point falls well inside each. A recessed or toothless stretch, or a
; tooth ground off, shows none: a break. Breaks are looked for a pitch in
; from each end of the box, by bounds over at most twelve pitches at a
; time (so its 256th is a fraction of a module), then the teeth inside a
; break's box, and so on, eight deep; past that the whole box counts as a
; break. Every box bounds gives is the most a break can span, so a run is
; never longer than its teeth; the box's own ends are rack-teeth's.
(fn rack-pattern (s mo c zc)
  (let ((q (/ (* pi mo) 6))
        (line (warp s x 0 zc))
        (reads (map (lambda (k) (warp line (+ x (* (- k 4) q)) y z)) (range 9))))
    (max (+ (reduce min reads) c) (- c (reduce max reads)))))
(fn rack-breaks (pat a b w depth)
  (if (> (- b a) (* 12 w))
    (let ((m (* 0.5 (+ a b)))) (concat (rack-breaks pat a m w depth) (rack-breaks pat m b w depth)))
    (let ((line (max (- (abs y) 0.01) (- (abs z) 0.01)))
          (found (bounds (max (neg pat) line (slab-x a b)) (vec))))
      (if (== (len found) 0) (vec)
        (let ((b0 (nth (nth found 0) 0)) (b1 (nth (nth found 1) 0))
              (teeth (if (<= depth 0) (vec) (bounds (max pat line (slab-x b0 b1)) (vec)))))
          (if (== (len teeth) 0) (vec (vec b0 b1))
            (let ((t0 (nth (nth teeth 0) 0)) (t1 (nth (nth teeth 1) 0)))
              (concat (vec (vec b0 t0)) (rack-breaks pat t0 t1 w (- depth 1)) (vec (vec t1 b1))))))))))
(fn rack-runs (s mo c box)
  (let ((x0 (nth (nth box 0) 0)) (x1 (nth (nth box 1) 0)) (w (* pi mo)))
    (if (<= (- x1 x0) (* 3 w)) (vec (vec x0 x1))
      (let ((zc (* 0.5 (+ (nth (nth box 0) 2) (nth (nth box 1) 2))))
            (breaks (rack-breaks (rack-pattern s mo c zc) (+ x0 w) (- x1 w) w 8))
            (cut (fold (lambda (acc br) (vec (concat (nth acc 0) (vec (vec (nth acc 1) (nth br 0)))) (nth br 1)))
                       (vec (vec) x0) breaks)))
        (concat (nth cut 0) (vec (vec (nth cut 1) x1)))))))
; How far inside one of runs (rack-runs') a point at along lies, along x:
; the most of min(along - x0, x1 - along) over them.
(fn rack-along (runs along) (reduce max (map (lambda (r) (min (- along (nth r 0)) (- (nth r 1) along))) runs)))
; A pinion A, z teeth (or (vec z centre-teeth)) of module mo, on a rack B
; along its x, its teeth along its z facing +y, its pitch line its x axis
; (std's involute-rack-2d, extruded along z). Claims:
; pitch-line: the height of the pinion's axis above the rack's pitch
;   plane, its pitch radius within the parting.
; parallel-axes: the sine of the angle between the pinion's axis and the
;   rack's z.
; faces-meet: the least of how far the pinion's teeth overlap the rack's
;   across it, and how far inside the rack's teeth along it the pitch
;   point lies. The rack's teeth are read off its shape (rack-teeth): a
;   rack cut over part of a larger body is as long as its teeth, and a
;   pitch point within about a module and a half of a cut end, where the
;   last tooth space is partial, is off it. Its teeth are runs (rack-runs):
;   a pitch point over a recessed or toothless stretch, or a ground-off
;   tooth, between two runs is off them too.
; Its lead, the rack's travel per turn of the pinion, is pi mo z.
(fn rack-mesh (z mo more ...)
  (lambda (fa fb sa sb aa ab)
    (let ((m (mesh-numbers mo more))
          (oa (get fa "origin")) (axis (get fa "z")) (ob (get fb "origin")) (xb (get fb "x")) (yb (get fb "y"))
          (span (z-span (mesh-teeth sa z mo)))
          (rack (rack-teeth sb mo (nth m 4)))
          (runs (rack-runs sb mo (nth m 4) rack))
          (ov (mesh-overlap oa axis span ob (get fb "z") (z-span rack)))
          (face (- (nth ov 1) (nth ov 0)))
          (r0 (* 0.5 mo (gear-centre-teeth z)))
          (e (unit (- (neg yb) (* (dot (neg yb) axis) axis))))
          (p (+ oa (* 0.5 (+ (nth ov 0) (nth ov 1)) axis) (* 0.5 mo (gear-teeth z) e)))
          (along (dot (- p ob) xb)))
      (relation rack-mesh
        (claim pitch-line (dot (- oa ob) yb) (+ r0 (mesh-close m)) (+ r0 (nth m 2)) (accuracy 1e-6))
        (claim parallel-axes (norm (cross axis (get fb "z"))) 0 (mesh-tilt m (mesh-face ov span) span) (accuracy 1e-9))
        (claim faces-meet (min face (rack-along runs along)) 0 (* 2 (- (nth span 1) (nth span 0)))
               (accuracy 1e-6))
        (for g (end-declared aa "gear" 3)
          (claim a-teeth (gear-teeth (nth g 0)) (gear-teeth z) (gear-teeth z))
          (claim a-module (nth g 1) mo mo (accuracy 1e-9))
          (claim a-pressure-angle (nth g 2) (nth m 0) (nth m 0) (accuracy 1e-9))
          (for c (mesh-centre g z) (claim a-centre-teeth c (gear-centre-teeth z) (gear-centre-teeth z))))
        (for r (end-declared ab "rack" 2)
          (claim b-module (nth r 0) mo mo (accuracy 1e-9))
          (claim b-pressure-angle (nth r 1) (nth m 0) (nth m 0) (accuracy 1e-9)))
        (optional (couple (mesh-lines oa axis p e (nth m 0)) 0 (nth m 3)))
        (data teeth (gear-teeth z) module mo lead (* pi mo (gear-teeth z)) pressure-angle (nth m 0) backlash (nth m 1))))))
; Signed room at the nearer end of a track. Project both ends of each
; local interval, since a follower can face either way along the track.
(fn travel-room (o k ca r0 r1)
  (let ((ends (map (lambda (i) (vec (* (nth k i) (nth (nth ca 0) i)) (* (nth k i) (nth (nth ca 1) i)))) (range (len k))))
        (lo (+ o (reduce + (map (lambda (e) (min (nth e 0) (nth e 1))) ends))))
        (hi (+ o (reduce + (map (lambda (e) (max (nth e 0) (nth e 1))) ends)))))
    (min (- lo r0) (- r1 hi))))

; A carriage A on a linear rail B along B's x: (relate carriage rail
; (rail-guide)). Claims:
; on-rail: how far inside the rail's ends the carriage's own ends lie,
;   along the rail. A carriage run past an end fails, over the motion
;   that runs it there.
; along-rail: the sine of the angle between A's x and B's x.
; The ends along x are bracketed between air and material in the two
; shapes. A margin smaller than the remaining uncertainty may be unsettled.
; The carriage's ends are its whole shape's, its box placed
; by its frame, end seals and a grease nipple included (relate a
; carriage's block, at a frame of it, where only the block need stay on
; the rail). Each claim is decided to 1e-6 mm (1e-9 for the sine).
; Ends given (the proof's, for a catalog pair) are the running block's
; two along x, in place of the whole shape's with its fittings.
(fn rail-guide (ends-x ...)
  (lambda (fa fb sa sb)
    (let ((ra (bounds sb (error "a rail-guide's rail has no shape: (relate CARRIAGE RAIL (rail-guide)), the rail along its x") (ends x 1e-6)))
          (ca (if (== (len ends-x) 2)
                  (vec (vec (nth ends-x 0) 0 0) (vec (nth ends-x 1) 0 0))
                  (bounds sa (error "a rail-guide's carriage has no shape: (relate CARRIAGE RAIL (rail-guide))") (ends x 1e-6))))
          (xb (get fb "x"))
          ; the carriage's box along the rail: its frame's origin, and each of its axes' share of the box
          (k (vec (dot (get fa "x") xb) (dot (get fa "y") xb) (dot (get fa "z") xb)))
          (o (dot (- (get fa "origin") (get fb "origin")) xb))
          (r0 (nth (nth ra 0) 0)) (r1 (nth (nth ra 1) 0)))
      (relation rail-guide
        (claim on-rail (travel-room o k ca r0 r1) 0 (- r1 r0) (accuracy 1e-6))
        (claim along-rail (norm (cross (get fa "x") xb)) 0 0 (accuracy 1e-9))
        (data rail-length (- r1 r0) carriage-length (- (nth (nth ca 1) 0) (nth (nth ca 0) 0)))))))

; Fits: two parts meant to share space, each with a zone no wider than the
; fit: pressed further in or off its axis they still overlap in interfere.
; A's z is its axis, along which its own length ends the zone.
; heat-set: an insert A melted into a plastic part B. spec is A's catalog
; record (rx.spec of its import), hole (mm) its hole's diameter, the
; record's if not given. Its knurl may bite from the hole out to the
; insert's outer diameter; in a smaller hole it still overlaps. Claims
; hole: that one takes the insert's lead-in, 0.1 mm under the record's, and
; is bitten by its knurl. That B's own hole is no wider than the knurl,
; `ink verify fastener-fit` measures.
(fn heat-set (spec more ...)
  (let ((od (get (get spec "geometry") "outer-d")) (wants (get (get spec "installation") "hole-diameter"))
        (hole (if (len more) (nth more 0) wants)))
    (lambda (fa fb sa sb)
      (relation heat-set
        (zone "the knurl, melted in from the hole out" (extrude-z (ring-2d (- (/ hole 2) 0.02) (+ (/ od 2) 0.05)) -100 100))
        (claim hole hole (- wants 0.1) od)
        (data hole-diameter hole)))))
; self-tapped: a screw A, major diameter d, seat at z = 0 and shank below,
; that cuts its own thread in B's plain hole. engaged is the length of
; thread it is to have there, 2 d if not given. `ink verify fastener-fit`
; measures the hole and that length, says what it found, and takes no
; statement of a hole over 0.88 d + 0.2 mm or of less than a diameter.
(fn self-tapped (d hole more ...)
  (lambda (fa fb sa sb)
    (relation self-tapped
      (zone "the thread the screw cuts, from the hole out" (extrude-z (ring-2d (- (/ hole 2) 0.02) (+ (/ d 2) 0.02)) -500 0.05))
      (data thread-hole hole thread-engaged (if (len more) (nth more 0) (* 2 d))))))

; Couplings by a belt, a chain or a screw: relations (relate A B KIND), A
; the input (the motor's side), giving what A and B exert on each other
; as data for packages built on the kernel. Each optionally takes its
; efficiency last: the share of the power A gives that B receives, then
; of what B gives A, by default the same (a screw's: below). Not given, it
; is unknown, as is any effort it moves power for.
; A belt's pretension t0 (N) is installed and locked, as in Gates'
; synchronous drives (Light Power & Precision manual, V.D: an idler locked
; after installation). Its spans' tensions less t0, weighted by length,
; sum to 0: two equal spans carry t0 +- the torque over twice the pitch
; radius (Formulas 5 and 6). A span that would push goes slack. (held t0)
; is a constant-force tensioner (a spring idler) holding the slack span
; at t0.
(fn held (t0) (vec "held" t0))
; Among a belt's or chain's optional arguments, (tensile-stiffness EA)
; makes each span a spring of EA / its length, for packages simulating the
; drive: (belt-span span t0 0.95 (tensile-stiffness 16903N)). EA, a
; force said in its unit, would stretch it by its own length: a maker's
; tension for 0.1% elongation, times 1000. Not given, spans are rigid.
(fn tensile-stiffness (ea) (vec "tensile-stiffness" ea))
; Among a coupling's optional arguments, (share weight) declares how parallel
; couplings (e.g. twin left/right cascade ropes, parallel chains or belts)
; divide load proportionally to their positive weights: two identical parallel
; ropes each given (share 1) split load 50/50.
(fn share (weight) (vec "share" weight))
;
; An open (uncrossed) belt's or chain's two spans on pitch circles ra
; about A's z through its origin and rb about B's: their outer tangents,
; each a coupling line from its point on B's circle toward A's, with its
; length.
(fn open-belt-lines (fa fb ra rb)
  (let ((axis (get fa "z"))
        (ca (get fa "origin"))
        (cb (get fb "origin"))
        (d (- cb ca))
        (e (unit (- d (* (dot d axis) axis))))
        (n (cross axis e))
        (s (/ (- ra rb) (norm (- d (* (dot d axis) axis)))))
        (c (sqrt (- 1 (square s)))))
    (map (lambda (side) (let ((m (+ (* s e) (* side c n))) (q (+ cb (* rb m))) (p (+ ca (* ra m)))) (vec q (unit (- p q)) 0 (norm (- p q))))) (vec 1 -1))))
; A belt drive: an open belt at t0 (N) a span on pulleys of pitch radii ra
; and rb, on parallel axes, each frame's origin on the belt's centre plane
; (as a catalog pulley's is). The spans pull the pulleys together; Gates'
; belt pull is their vector sum (VI).
(fn belt-drive (ra rb t0 more ...)
  (lambda (fa fb sa sb)
    (relation belt-drive (couple (open-belt-lines fa fb ra rb) t0 more) (data pitch-radii (vec ra rb)))))
; A chain drive: sprockets of pitch radii ra and rb (p / (2 sin (180 /
; N)), p the chain pitch, N teeth). The tight span pulls with the torque
; over the pitch radius, the slack span not at all (iwis' chain pull,
; centrifugal pull ignored).
(fn chain-drive (ra rb more ...)
  (lambda (fa fb sa sb)
    (relation chain-drive (couple (open-belt-lines fa fb ra rb) 0 more) (data pitch-radii (vec ra rb)))))
; One span of a belt at t0: span (vec p q) runs from p, where it leaves A,
; to q, where it meets B (the relating assembly's coordinates). A belt
; round several pulleys and idlers is a relation per span; the parts'
; balance tightens them together, keeping its length. Give each span the
; whole drive's efficiency.
(fn belt-span (span t0 more ...)
  (lambda (fa fb sa sb)
    (relation belt-span (couple (vec (vec (nth span 1) (unit (- (nth span 0) (nth span 1))) 0 (norm (- (nth span 0) (nth span 1))))) t0 more))))
; One run of a roller chain, as belt-span is a belt's: span (vec p q) on
; its mean line, tangent to circles of each sprocket's teeth times the
; pitch over 2 pi, where its pull is the torque over the radius. t0 is 0N
; for a chain hung slack (the tight side carries the load, the slack side
; none), or (held T0) under a sprung tensioner.
(fn chain-span (span t0 more ...)
  (lambda (fa fb sa sb)
    (relation chain-span (couple (vec (vec (nth span 1) (unit (- (nth span 0) (nth span 1))) 0 (norm (- (nth span 0) (nth span 1))))) t0 more))))
; One run of a cable or tendon, from p where it leaves A to q where it
; meets B, anywhere in space: it pulls and never pushes. t0 is the tension
; it is installed at.
(fn cable-span (span t0 more ...)
  (lambda (fa fb sa sb)
    (relation cable-span (couple (vec (vec (nth span 1) (unit (- (nth span 0) (nth span 1))) 0 (norm (- (nth span 0) (nth span 1))))) t0 more))))
; A cord, cable or strap wound on a drum A (pitch radius r about A's z,
; through A's frame origin) and tied to B at B's frame origin (pass named
; frames via (relate (a drum-frame) (b tie-frame) (cord r ...)) so parts need
; not place their origin at the tie point): one line from B's tie point to
; where it leaves the drum, its tangent on the side r's sign says (r > 0:
; the side that winds the cord in as A turns about +z). It pulls and never
; pushes: what hangs from it must weigh on it. B's motion is the design's
; to write, r a radian of A's turning: (slide y (* r (/ angle 1rad))).
(fn cord (r more ...)
  (lambda (fa fb sa sb)
    (let ((axis (get fa "z")) (q (get fb "origin")) (ca (get fa "origin"))
          (c (+ ca (* (dot (- q ca) axis) axis)))
          (u (unit (- q c))) (n (cross axis u))
          (k (/ (abs r) (norm (- q c))))
          (p (+ c (* (abs r) (+ (* k u) (* (/ r (abs r)) (sqrt (- 1 (square k))) n))))))
      (relation cord (couple (vec (vec q (unit (- p q)) 0 (norm (- p q)))) 0 more) (data radius r)))))

; A screw A driving a nut B along A's z: the nut advances lead (mm) per
; turn of A, signed as the nut's slide reads A's turn (a right-hand thread
; turned about +z draws the nut toward -z). Thrust F comes with torque F
; lead / (2 pi), plus the efficiency's loss: drive torque F lead / (2 pi
; eta), back-driven F lead eta' / (2 pi) (Rexroth, screw assemblies, eq. 9
; and 10). eta' defaults to 2 - 1 / eta, the thread's friction to first
; order. At or below 0 the screw self-locks (Ewellix's "not
; backdriving"): lowering a load, the motor drives it down. The estimate
; alone cannot establish that the thread will hold a stationary load.
(fn lead-screw (lead more ...)
  (lambda (fa fb sa sb)
    (let ((o (get fa "origin")) (axis (get fa "z")) (h (/ lead (* 2 pi)))
          (is-opt (lambda (v) (> (len (flatten (vec v))) 1)))
          (nums (fold (lambda (acc v) (if (is-opt v) acc (concat acc (vec v)))) (vec) more))
          (opts (fold (lambda (acc v) (if (is-opt v) (concat acc (vec v)) acc)) (vec) more))
          (track (member-frames fa screw-start screw-end)) (nut (member-frames fb nut-start nut-end))
          (known (== (* (len track) (len nut)) 1))
          (room (if known
                  (let ((shaft (nth track 0)) (ends (nth nut 0))
                        (p (get (nth shaft 0) "origin")) (q (get (nth shaft 1) "origin"))
                        (a (get (nth ends 0) "origin")) (b (get (nth ends 1) "origin"))
                        (thread-axis (unit (- q p))) (run (norm (- q p)))
                        ; Require distinct ends, but project the segment directly. Dividing
                        ; by its length only to multiply it back loses the bound in motion.
                        (check-nut-axis (unit (- b a))))
                    (vec (travel-room (dot (- a p) thread-axis) (vec (dot (- b a) thread-axis)) (vec (vec 0) (vec 1)) 0 run) run
                         (norm (cross (- b a) thread-axis))))
                  (vec)))
          (eff (if (== (len nums) 1) (concat (vec (nth nums 0) (- 2 (/ 1 (nth nums 0)))) opts) more)))
      (relation lead-screw (couple (vec (vec o axis h) (vec o (neg axis) h)) 0 eff)
        (for once (range known)
          (claim on-thread (nth room 0) 0 (nth room 1) (accuracy 1e-6))
          (claim nut-skew (nth room 2) 0 0 (accuracy 1e-6)))
        (data lead lead explicit-reverse (== (len nums) 2))))))
; A shaft coupling (a jaw, bellows or disc coupling) from A's shaft to B's
; on one axis: a torque-only line each way about A's z, through its
; origin, so it passes torque and no force, and each part's joint carries
; its own bodies' weight. Both ride turns of their own on that axis,
; turning as one. It is rigid and loses nothing: an efficiency, a
; pretension or a stiffness given it is an error saying why.
(fn shaft-coupling (more ...)
  (lambda (fa fb sa sb)
    (let ((o (get fa "origin")) (axis (get fa "z")))
      (relation shaft-coupling (couple (vec (vec "torque" o axis) (vec "torque" o (neg axis))) 0 more)))))
; A part that hangs on a wire, a cable or a hose on purpose, as a joint
; between two cables does: (relate PART WIRE hanging). Without it the part
; is loose.
(fn hanging (fa fb sa sb) (relation hanging))
; A pin closing a loop at a frame F on A: A and B turn about F's z through
; its origin, and the pin holds them together across it, its two tensions
; the force on B along F's x and along its y (docs/DYNAMICS.md, Loops). A
; link's line, so it pushes as it pulls, takes no pretension, no efficiency
; and no stiffness (each an error saying why), and (tension A B) gives its
; two components in that order.
(fn pin (f)
  (lambda (fa fb sa sb)
    (relation pin (couple (vec (vec "link" (get f "origin") (get f "x")) (vec "link" (get f "origin") (get f "y"))) 0))))
; A rigid link pinned at P on A and at Q on B: one line between its two
; pins, written from Q toward P, that pushes as it pulls (above 0 pulls B
; toward P, below 0 pushes). Its length and direction are read from P and
; Q. A link's line, so it takes no pretension, no efficiency and no
; stiffness (each an error), and (tension A B) gives its force signed.
(fn pin-link (p q)
  (lambda (fa fb sa sb)
    (relation pin-link (couple (vec (vec "link" q (unit (- p q)))) 0))))

; ISO metric external screw thread (60 degree profile) along +z, unbounded:
; intersect with a slab for length. Major diameter d, pitch p (M6: d 6 p
; 1). Crest flat p/8 at d, root flat p/4 at the minor diameter d - 1.0825
; p. The field is distance-like, measured in the axial plane (the helix's
; lead angle is ignored). So offsets give clearances, provably: a tapped
; (internal) thread is the void (- (thread-iso d p) clearance).
(fn thread-iso (d p)
  ; The helix's phase in turns. Across atan2's cut it moves by exactly
  ; one (360 degrees), which q - floor(q) takes off, and its wrap there is
  ; 1/2 on both sides: the field has no jump, and its slopes are bounded
  ; across both. On the axis, which has no direction, a crest's centre.
  (let ((r (len2 x y))
        (r-major (* 0.5 d))
        (r-minor (- (* 0.5 d) (* 0.5412659 p)))
        (q (- (/ (rad->deg (atan2 y x)) 360) (/ z p)))
        ; Distance along z from the nearest crest centre, 0 .. p/2.
        (w (select (neg r) (* p (abs (- q (floor q) 0.5))) 0))
        ; The field's Lipschitz bound (its greatest slope). A pitch too
        ; coarse for the diameter (r-flank <= 0) makes the field jump at the
        ; axis, so it has none (0 promises nothing).
        (r-flank (- r-minor (* 0.65 p)))
        (slope (select (neg (min r-flank p))
                 (sqrt (+ 1 (* 0.75 (square (/ p (* 2 pi r-flank))))))
                 0)))
    (lipschitz slope
      (min (- r r-minor)
           (max (- r r-major)
                (+ (* 0.5 (- r r-minor)) (* 0.8660254 (- w (* 0.375 p)))))))))

; Radial blade sections on a cylinder or a plane, twist in radians.
; Rows give radius, chord, twist, leading edge, rake, thickness and optional camber.
; Linear interpolation at every source station; outside the tabulated span
; clamp to the endpoint (the below-first-station root is estimated).
(fn blade-station (rows col r)
  (fold (lambda (acc i)
    (let ((a (nth rows (- i 1))) (b (nth rows i))
          (u (clamp (/ (- r (nth a 0)) (- (nth b 0) (nth a 0))) 0 1))
          (v (+ (nth a col) (* u (- (nth b col) (nth a col))))))
      (select (- r (nth a 0)) acc v)))
    (nth (nth rows 0) col) (range 1 (len rows))))

(fn radial-station-section (rows root-radius tip-radius hub-center transverse hand section-skew)
  (let ((rad tip-radius)
        (station-radius (len2 x y))
        (ch (max 0.0001 (blade-station rows 1 station-radius)))
        (angle (* hand (blade-station rows 2 station-radius)))
        (c (cos angle)) (s (sin angle))
        (le (blade-station rows 3 station-radius))
        (rake (blade-station rows 4 station-radius))
        (thick (max 0.0001 (blade-station rows 5 station-radius)))
        (center (- le (* 0.5 ch c)))
        (zz (- z (+ hub-center rake)))
        (v (- transverse center))
        (u (+ (* c v) (* s zz)))
        (q (- (* c zz) (* s v)))
        ; Cambered section. Without tabulated airfoil coordinates the
        ; sectional shape is estimated, even where stations are published.
        (camber-height (if (> (len (nth rows 0)) 6)
          (blade-station rows 6 station-radius) (* 0.018 ch)))
        (chord-u (/ (* 2 u) ch))
        (chord-bowl (- 1 (square chord-u)))
        (camber (* camber-height chord-bowl))
        (section-u (- chord-u (* section-skew (max 0 chord-bowl))))
        (section (* 0.5 (min thick ch)
          (- (len2 section-u (/ (* 2 (- q camber)) thick)) 1)))
        (radial (max (- root-radius x) (- (len2 x y) rad))))
    (max section radial
      ; Analytic enclosing slab keeps bounds/check/render independent of
      ; the dependency loss through variable section and station selects.
      (let ((extent (+ (* 0.5 (reduce max (map (lambda (a) (nth a 1)) rows)))
                       (reduce max (map (lambda (a)
                         (if (> (len a) 6) (abs (nth a 6)) (* 0.018 (nth a 1)))) rows))
                       (* 0.5 (reduce max (map (lambda (a) (nth a 5)) rows)))
                       (reduce max (map (lambda (a) (abs (nth a 4))) rows)))))
        (slab-z (- hub-center extent) (+ hub-center extent))))))
