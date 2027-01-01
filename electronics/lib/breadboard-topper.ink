; Reusable parametric breadboard topper library (pure Ink SDF, zero core bloat).
; Every symbol starts with `bbt-` so it composes cleanly beside "std" and catalog parts.
;
; Conventions (mm, degrees unless noted):
; - Breadboard frame: centered in XY, adhesive bottom at z = 0, top face at z = board_h.
;   Long axis is X (column 1 on -X, column N on +X).
;   Rows a..e sit on -Y (-13.97..-3.81), rows f..j sit on +Y (+3.81..+13.97).
;   Power rails are parameterized by (rail_gap, rail_pitch, rail_x_offset, rail_groups)
;   because real breadboard brands vary by ~2 mm in rail-to-grid gap and ~1 mm in X offset.
; - Topper frame: underside contact plane at z = 0, exposed top face at z = plate_t.
;   Skirt and center trench alignment rib extend into -z.
;   Place topper on breadboard with (move topper 0 0 board_h).
;   Flip for support-free bed-side printing with (bbt-flip-for-print topper plate_t).
; - Guide: breadboard-topper.md and `ink spec --section "Electronics/Breadboard toppers"`.

; ---------------------------------------------------------------- grid coordinates

; Column index (1-based, 1..cols) -> X coordinate (mm).
(fn bbt-col-x (col cols pitch)
  (* (- (- col 1) (* 0.5 (- cols 1))) pitch))

; Main row index (0..9 for a..j; 0=a, 4=e, 5=f, 9=j) -> Y coordinate (mm).
(fn bbt-row-y (row-idx pitch)
  (if (< row-idx 5)
    (neg (+ (* 1.5 pitch) (* (- 4 row-idx) pitch)))
    (+ (* 1.5 pitch) (* (- row-idx 5) pitch))))

; Rail row Y coordinate: side (+1 top, -1 bottom), outer (0 inner, 1 outer).
(fn bbt-rail-y (side outer rail-gap rail-pitch pitch)
  (let ((base (+ (* 5.5 pitch) rail-gap (* outer rail-pitch))))
    (* side base)))

; ---------------------------------------------------------------- exact 2D path primitives

; Exact 2D Euclidean distance from (x, y) to segment (ax, ay) -> (bx, by).
; Uses the segment's orthonormal frame (and axis-aligned fast paths) so interval
; arithmetic stays exact along the run without x - px dependency blowup.
(fn bbt-seg-2d (ax ay bx by)
  (let ((dx (- bx ax)) (dy (- by ay))
        (L (len2 dx dy))
        (mx (* 0.5 (+ ax bx))) (my (* 0.5 (+ ay by)))
        (half (* 0.5 L)))
    (if (< L 1e-9)
      (lipschitz 1 (len2 (- x ax) (- y ay)))
      (if (< (abs dy) 1e-9)
        (lipschitz 1 (len2 (max 0.0 (- (abs (- x mx)) half)) (- y my)))
        (if (< (abs dx) 1e-9)
          (lipschitz 1 (len2 (- x mx) (max 0.0 (- (abs (- y my)) half))))
          (let ((ux (/ dx L)) (uy (/ dy L))
                (rx (- x mx)) (ry (- y my))
                (u (+ (* rx ux) (* ry uy)))
                (v (- (* ry ux) (* rx uy))))
            (lipschitz 1 (len2 (max 0.0 (- (abs u) half)) v))))))))

; Exact 2D Euclidean distance from (x, y) to a circular arc with |sweep| <= pi.
; In the arc's symmetric frame (u along mid-angle, v = |perp| >= 0) rotated into
; the endpoint-ray frame (e along endpoint ray, w >= 0 outside the sector, w <= 0 inside):
; since |sweep|/2 <= pi/2, e >= 0 whenever w <= 0, so
;   e-eff = min(0, e) + len2(max(0, e), min(0, w))
; equals rho = len2(u, v) inside the sector and e outside, giving exact distance
; len2(e-eff - r, max(0, w)) with zero select branches and exact 1-Lipschitz gradient.
(fn bbt-arc-half-2d (cx cy r a0 sweep)
  (let ((mid (+ a0 (* 0.5 sweep)))
        (half (* 0.5 (abs sweep)))
        (cm (cos mid)) (sm (sin mid))
        (ch (cos half)) (sh (sin half))
        (qx (- x cx)) (qy (- y cy))
        (u (+ (* qx cm) (* qy sm)))
        (v (abs (+ (* (neg qx) sm) (* qy cm))))
        (e (+ (* u ch) (* v sh)))
        (w (- (* v ch) (* u sh)))
        (e-eff (+ (min 0.0 e) (len2 (max 0.0 e) (min 0.0 w)))))
    (lipschitz 1 (len2 (- e-eff r) (max 0.0 w)))))

; Exact 2D Euclidean distance from (x, y) to circular arc (cx, cy, r, a0_rad, sweep_rad).
; Exact for all sweeps: zero, positive, negative, > 180 deg (split at midpoint), and >= 360 deg.
(fn bbt-arc-2d (cx cy r a0 sweep)
  (let ((as (abs sweep)))
    (if (>= as (* 2.0 pi))
      (lipschitz 1 (abs (- (len2 (- x cx) (- y cy)) r)))
      (if (> as pi)
        (let ((h (* 0.5 sweep)))
          (min (bbt-arc-half-2d cx cy r a0 h)
               (bbt-arc-half-2d cx cy r (+ a0 h) h)))
        (bbt-arc-half-2d cx cy r a0 sweep)))))

; Exact 2D distance to one path piece:
;   line: (vec 0 ax ay bx by)
;   arc:  (vec 1 cx cy r a0 sweep)
(fn bbt-piece-2d (p)
  (if (< (nth p 0) 0.5)
    (bbt-seg-2d (nth p 1) (nth p 2) (nth p 3) (nth p 4))
    (bbt-arc-2d (nth p 1) (nth p 2) (nth p 3) (nth p 4) (nth p 5))))

; Exact 2D distance to a filleted wire centerline (vector of line/arc pieces).
(fn bbt-path-2d (pieces)
  (reduce min (map bbt-piece-2d pieces)))

; ---------------------------------------------------------------- parametric breadboard

; Parametric breadboard body + appearance components (warm white ABS, dark wells,
; nickel clips, polarity stripes, center trench, adhesive base).
; top-pos-outer / bot-pos-outer: 1 if the '+' (red) rail is the outer row, 0 if inner.
(fn bbt-breadboard-components (L W H cols pitch rail-groups rail-gap rail-pitch rail-x-off trench-w trench-d top-pos-outer bot-pos-outer)
  (let ((hd 1.0)
        (bottom 1.5)
        (main-h (move (repeat-linear (repeat-linear (extrude-z (rect-2d hd hd) bottom (+ H 1)) cols pitch 0 0) 5 0 pitch 0)
                      (* -0.5 (- cols 1) pitch) (* 1.5 pitch) 0))
        (terminal (tag terminal-holes (warp main-h x (abs y) z)))
        (rail-y0 (+ (* 5.5 pitch) rail-gap))
        (rail-one (if (> rail-groups 0)
                    (move (repeat-linear
                            (move (repeat-linear (repeat-linear (extrude-z (rect-2d hd hd) bottom (+ H 1)) 5 pitch 0 0) 2 0 rail-pitch 0)
                                  (* -2 pitch) rail-y0 0)
                            rail-groups (* 6 pitch) 0 0)
                          (+ (* (- 2 (* 0.5 (- cols 1))) pitch) rail-x-off) 0 0)
                    (extrude-z (rect-2d 0.1 0.1) (+ H 2) (+ H 3))))
        (rail-holes (if (> rail-groups 0) (tag rail-holes (warp rail-one x (abs y) z)) rail-one))
        (split (tag centre-channel (extrude-z (rect-2d (- L 4.0) trench-w) (- H trench-d) (+ H 1))))
        (shape (subtract (tag outline (extrude-z (rounded-rect-2d L W 0.8) 0 H)) (min terminal rail-holes split)))
        (wells (- (min terminal rail-holes) 0.04))
        (rail-span (+ (* (max 0 (- rail-groups 1)) 6 pitch) (* 4 pitch) 4))
        (top-red-y (if (> top-pos-outer 0.5) (+ rail-y0 rail-pitch 1.25) (- rail-y0 1.25)))
        (top-blu-y (if (> top-pos-outer 0.5) (- rail-y0 1.25) (+ rail-y0 rail-pitch 1.25)))
        (bot-red-y (neg (if (> bot-pos-outer 0.5) (+ rail-y0 rail-pitch 1.25) (- rail-y0 1.25))))
        (bot-blu-y (neg (if (> bot-pos-outer 0.5) (- rail-y0 1.25) (+ rail-y0 rail-pitch 1.25))))
        (stripe-at (lambda (sy)
                     (if (> rail-groups 0)
                       (max (- (abs (- y sy)) 0.28)
                            (- (abs (- x rail-x-off)) (* 0.5 rail-span))
                            (- (abs (- z H)) 0.35))
                       1e6)))
        (red-stripes (min (stripe-at top-red-y) (stripe-at bot-red-y)))
        (blu-stripes (min (stripe-at top-blu-y) (stripe-at bot-blu-y))))
    (vec
      (vec shape (vec 0.94 0.93 0.90) 0 0.28)
      (vec shape (vec 0.82 0.12 0.10) 0 0.40 red-stripes)
      (vec shape (vec 0.10 0.28 0.68) 0 0.40 blu-stripes)
      (vec shape (vec 0.13 0.13 0.14) 0 0.65 wells)
      (vec shape (vec 0.80 0.80 0.79) 0.92 0.22 (max wells (- z (- H 1.6))))
      (vec (max shape (- z 1.0)) (vec 0.68 0.67 0.64) 0 0.80 (- z 1.0)))))

(fn bbt-paint-shape (cs) (nth (nth cs 0) 0))
(fn bbt-paint (cs i)
  (fold (lambda (a c) (select (- (if (> (len c) 4) (nth c 4) (nth c 0)) 0.001) (nth c i) a))
        (nth (nth cs 0) i) (slice cs 1)))

; ---------------------------------------------------------------- topper shell & alignment

; Continuous slip-on topper blank (plate z=0..plate_t + outer flex-corner skirt z=-skirt_h..plate_t
; + optional center trench alignment rib z=-rib_d..0).
; board-L, board-W: measured breadboard face dimensions.
; fit-clear: per-side skirt clearance (0.10 mm for snug slip-on fit).
; flex-gap: width of the 4 corner relief cuts in the skirt (stops cleanly at z=0 so top plate is solid).
(fn bbt-topper-blank (board-L board-W plate-t skirt-h wall-t fit-clear corner-r flex-gap rib-w rib-d rib-len)
  (let ((in-L (+ board-L (* 2 fit-clear)))
        (in-W (+ board-W (* 2 fit-clear)))
        (out-L (+ in-L (* 2 wall-t)))
        (out-W (+ in-W (* 2 wall-t)))
        (outer (extrude-z (rounded-rect-2d out-L out-W corner-r) (neg skirt-h) plate-t))
        (cavity (extrude-z (rounded-rect-2d in-L in-W (max 0.3 (- corner-r wall-t))) (- (neg skirt-h) 1.0) 0.0))
        (skirt-shell (subtract outer cavity))
        ; 4 corner flex cuts through the skirt only (z <= 0) so each wall springs cleanly over the board.
        (flex-cuts (if (> flex-gap 0.05)
                     (let ((cx (* 0.5 out-L)) (cy (* 0.5 out-W))
                           (cut-box (extrude-z (rect-2d (* 2 flex-gap) (* 2 flex-gap)) (- (neg skirt-h) 1.0) 0.0)))
                       (warp (move cut-box cx cy 0) (abs x) (abs y) z))
                     1e6))
        (shell (if (> flex-gap 0.05) (subtract skirt-shell flex-cuts) skirt-shell))
        ; Center trench alignment rib on underside (z = -rib_d .. 0.1).
        (rib (if (> rib-d 0.05)
               (extrude-z (rounded-rect-2d rib-len rib-w (* 0.35 rib-w)) (neg rib-d) 0.15)
               1e6)))
    (if (> rib-d 0.05) (min shell rib) shell)))

; Keyed snap-tab notch cut through one skirt wall so the topper seats only one way around.
; side: 0=+x (right), 1=-x (left), 2=+y (top), 3=-y (bottom).
(fn bbt-snap-notch (board-L board-W wall-t fit-clear skirt-h side pos-mm width-mm)
  (let ((hx (+ (* 0.5 board-L) fit-clear (* 0.5 wall-t)))
        (hy (+ (* 0.5 board-W) fit-clear (* 0.5 wall-t)))
        (cut-d (+ wall-t 2.0)))
    (if (< side 0.5)
      (move (extrude-z (rect-2d cut-d width-mm) (- (neg skirt-h) 1.0) 0.0) hx pos-mm 0)
      (if (< side 1.5)
        (move (extrude-z (rect-2d cut-d width-mm) (- (neg skirt-h) 1.0) 0.0) (neg hx) pos-mm 0)
        (if (< side 2.5)
          (move (extrude-z (rect-2d width-mm cut-d) (- (neg skirt-h) 1.0) 0.0) pos-mm hy 0)
          (move (extrude-z (rect-2d width-mm cut-d) (- (neg skirt-h) 1.0) 0.0) pos-mm (neg hy) 0))))))

; Stacked Layer 2 slip-on topper blank: wraps cleanly around Layer 1's outer perimeter
; (`out1-L x out1-W`) with flex-corner relief cuts, zero overhangs when printed face-down.
(fn bbt-layer2-blank (out1-L out1-W plate2-t skirt2-h wall2-t fit-clear corner-r flex-gap)
  (bbt-topper-blank out1-L out1-W plate2-t skirt2-h wall2-t fit-clear corner-r flex-gap 0.0 0.0 0.0))

; Asymmetric vertical alignment key rib on Layer 1's +X outer wall (`y = key-y`).
; Embeds 0.3 mm inside Layer 1's wall and protrudes exactly `key-d` outward; runs to `z = plate1-t` -> zero overhangs.
(fn bbt-layer-key-rib (out1-L plate1-t skirt1-h key-y key-w key-d)
  (let ((x0 (* 0.5 out1-L))
        (rib-w (+ key-d 0.3)))
    (move (extrude-z (rounded-rect-2d rib-w key-w (min 0.4 (* 0.3 key-w)))
                     (+ (neg skirt1-h) 0.4) plate1-t)
          (+ x0 (* 0.5 (- key-d 0.3))) key-y 0)))

; Matching vertical alignment key slot cut through Layer 2's +X skirt wall (`y = key-y`).
; Leaves `key-clear` per side around Layer 1's key rib; poka-yoke prevents 180-deg reversal.
(fn bbt-layer-key-slot (out1-L fit-clear wall2-t skirt2-h key-y key-w key-d key-clear)
  (let ((x-in (+ (* 0.5 out1-L) fit-clear))
        (slot-d (+ wall2-t key-d 1.5))
        (slot-w (+ key-w (* 2.0 key-clear))))
    (move (extrude-z (rect-2d slot-d slot-w) (- (neg skirt2-h) 1.0) 0.0)
          (+ x-in (* 0.5 wall2-t)) key-y 0)))

; ---------------------------------------------------------------- print-ready cuts & channels

; Through-cut of any 2D shape `d2` from z = -rib-clear to plate-t, with a 45-deg top-face chamfer `c`.
; Top-face chamfer sits on the build plate when printed upside down, eliminating elephant's foot.
(fn bbt-chamfered-cut (d2 plate-t c z-bot)
  (let ((bore (max d2 (slab-z z-bot (+ plate-t 0.6)))))
    (if (> c 0.01)
      (let ((funnel (max (* 0.70710678 (- d2 (- z (- plate-t c))))
                         (slab-z (- plate-t c) (+ plate-t 0.6)))))
        (min bore funnel))
      bore)))

; Chamfered rectangular opening (module window, Dupont slot, square leg hole).
(fn bbt-rect-opening (cx cy sx sy r plate-t c z-bot)
  (let ((d2 (move (if (> r 0.02) (rounded-rect-2d sx sy r) (rect-2d sx sy)) cx cy 0)))
    (bbt-chamfered-cut d2 plate-t c z-bot)))

; Chamfered circular opening (capacitor pocket, upright resistor hole).
(fn bbt-circle-opening (cx cy rad plate-t c z-bot)
  (bbt-chamfered-cut (move (circle-2d rad) cx cy 0) plate-t c z-bot))

; Round-bottomed U-channel along a 2D filleted centerline `d2` (distance field >= 0).
; Cross-section: semicircle of radius `hw` centered at z = floor-t + hw, opening straight up to plate-t.
; Upside-down for printing, the semicircular floor prints as a self-supporting arch with zero supports!
; Set `floorless` = 1 on runs beside an opening or under a module window to prevent 1-sided overhangs.
(fn bbt-channel-cut (d2 hw floor-t plate-t chamfer floorless)
  (let ((zc (+ floor-t hw))
        (u-groove (max (min (- (len2 d2 (- z zc)) hw)
                            (max (- d2 hw) (- zc z)))
                       (- z (+ plate-t 0.6))))
        (through (bbt-chamfered-cut (- d2 hw) plate-t chamfer -0.6)))
    (if (> floorless 0.5)
      through
      (if (> chamfer 0.01)
        (let ((lip (max (* 0.70710678 (- (- d2 hw) (- z (- plate-t chamfer))))
                        (slab-z (- plate-t chamfer) (+ plate-t 0.6)))))
          (min u-groove lip))
        u-groove))))

; Wire endpoint through-hole (optionally stretched by `slop-x`, `slop-y` for rail offset / length absorption).
(fn bbt-leg-hole (hx hy hole-w hole-h plate-t chamfer)
  (bbt-rect-opening hx hy hole-w hole-h (* 0.25 (min hole-w hole-h)) plate-t chamfer -0.6))

; Tweezer / pry relief pocket along a straight wire run: widens channel locally to `rw x rl`
; down to `floor-t` (never through the floor, so it bridges cleanly between walls upside-down).
(fn bbt-tweezer-relief (cx cy rw rl floor-t plate-t chamfer)
  (let ((d2 (move (rounded-rect-2d rw rl 0.4) cx cy 0))
        (pocket (max d2 (slab-z floor-t (+ plate-t 0.6)))))
    (if (> chamfer 0.01)
      (min pocket (max (* 0.70710678 (- d2 (- z (- plate-t chamfer))))
                       (slab-z (- plate-t chamfer) (+ plate-t 0.6))))
      pocket)))

; Flip topper upside-down so the exposed top face sits flat at z = 0 on the print bed.
(fn bbt-flip-for-print (topper plate-t)
  (move (rotate-x topper 180) 0 0 plate-t))

; ---------------------------------------------------------------- 3D color-coded jumper wires

; Exact 3D solid-core jumper wire seated in its channel (insulation in kit color + bare tinned legs).
; pieces: vector of 2D line/arc pieces.
; (x0, y0) -> (x1, y1): endpoint coordinates where vertical stripped legs plunge into breadboard clips.
; zc: wire centerline height in topper frame (floor-t + hw).
; Returns (vec insulation-sdf legs-sdf) so caller paints insulation in kit RGB and legs in tin-copper.
(fn bbt-jumper-wire-parts (pieces x0 y0 x1 y1 zc ins-r cond-r leg-len)
  (let ((d2 (bbt-path-2d pieces))
        (ins (- (len2 d2 (- z zc)) ins-r))
        (leg-at (lambda (lx ly)
                  (move (capsule-z (neg leg-len) cond-r) lx ly zc)))
        (legs (min (leg-at x0 y0) (leg-at x1 y1))))
    (vec ins legs)))

; Helper: build component list for one color-coded wire (insulation + tinned legs).
(fn bbt-jumper-wire-components (pieces x0 y0 x1 y1 zc ins-r cond-r leg-len rgb)
  (let ((parts (bbt-jumper-wire-parts pieces x0 y0 x1 y1 zc ins-r cond-r leg-len)))
    (vec
      (component (nth parts 0) rgb 0 0.35)
      (component (nth parts 1) (vec 0.84 0.85 0.87) 0.92 0.20))))

; ---------------------------------------------------------------- passive & connector 3D bodies

; Radial electrolytic capacitor seated at z = seat-z, straddling (x-pos, y-pos) and (x-neg, y-neg).
; Polarity stripe faces the negative lead (x-neg, y-neg) so polarity is immediately visible in 3D!
(fn bbt-electrolytic-cap (x-pos y-pos x-neg y-neg seat-z dia height leg-depth)
  (let ((cx (* 0.5 (+ x-pos x-neg)))
        (cy (* 0.5 (+ y-pos y-neg)))
        (r (* 0.5 dia))
        (dx (- x-neg x-pos)) (dy (- y-neg y-pos))
        (dl (max (len2 dx dy) 1e-6))
        (nx (/ dx dl)) (ny (/ dy dl))
        (can (move (extrude-z (circle-2d r) (+ seat-z 0.3) (+ seat-z height)) cx cy 0))
        (top-cap (move (extrude-z (circle-2d (* 0.82 r)) (+ seat-z height -0.15) (+ seat-z height 0.08)) cx cy 0))
        (leads (min (move (capsule-z (neg (+ leg-depth 0.4)) 0.30) x-pos y-pos (+ seat-z 0.4))
                    (move (capsule-z (neg (+ leg-depth 0.4)) 0.30) x-neg y-neg (+ seat-z 0.4))))
        ; Silver polarity stripe along the negative side of the cylindrical can.
        (proj (+ (* (- x cx) nx) (* (- y cy) ny)))
        (stripe-sel (- (* 0.72 r) proj))
        (body-col (select stripe-sel (vec 0.84 0.86 0.89) (vec 0.09 0.14 0.24))))
    (vec
      (component can body-col 0.15 0.32)
      (component top-cap (vec 0.80 0.82 0.84) 0.90 0.24)
      (component leads (vec 0.84 0.85 0.87) 0.92 0.20))))

; Upright 1/4W through-hole resistor (body vertical over (bx, by), bent lead dropping into (lx, ly)).
; band1/2/3/4: RGB color bands (e.g. 1k = brown, black, red, gold).
(fn bbt-upright-resistor (bx by lx ly seat-z leg-depth b1 b2 b3 b4)
  (let ((body-r 1.15)
        (body-h 6.2)
        (z0 (+ seat-z 1.0))
        (z1 (+ z0 body-h))
        (body (move (capsule-z (- body-h (* 2 body-r)) body-r) bx by (+ z0 body-r)))
        (bot-leg (move (capsule-z (neg (+ leg-depth 1.2)) 0.26) bx by (+ z0 0.2)))
        (top-z (+ z1 1.4))
        (top-rise (move (capsule-z 1.6 0.26) bx by (- z1 0.2)))
        (top-span (let ((d2 (bbt-seg-2d bx by lx ly)))
                    (- (len2 d2 (- z top-z)) 0.26)))
        (drop-leg (move (capsule-z (neg (+ (- top-z seat-z) leg-depth)) 0.26) lx ly top-z))
        (legs (min bot-leg top-rise top-span drop-leg))
        (band-at (lambda (zb hw) (- (abs (- z zb)) hw)))
        (col (select (band-at (+ z0 1.4) 0.38) b1
               (select (band-at (+ z0 2.5) 0.38) b2
                 (select (band-at (+ z0 3.6) 0.38) b3
                   (select (band-at (+ z0 4.8) 0.32) b4 (vec 0.84 0.72 0.50)))))))
    (vec
      (component body col 0 0.42)
      (component legs (vec 0.84 0.85 0.87) 0.92 0.20))))

; Vertical 1xN Dupont male plug housing standing at z = seat-z, with pins descending -z
; and colored insulated pigtails rising +z.
; along-y: 0 for row along X (e.g. 4-pin motor), 1 for row along Y (e.g. 2-pin vertical 12V).
(fn bbt-dupont-plug (cx cy n pitch along-y seat-z pin-depth wire-colors)
  (let ((span (* n pitch))
        (w-x (if (> along-y 0.5) 2.54 span))
        (w-y (if (> along-y 0.5) span 2.54))
        (housing (move (extrude-z (rounded-rect-2d w-x w-y 0.15) seat-z (+ seat-z 14.0)) cx cy 0))
        (pin-pos (lambda (i)
                   (let ((off (* (- i (* 0.5 (- n 1))) pitch)))
                     (if (> along-y 0.5) (vec cx (+ cy off)) (vec (+ cx off) cy)))))
        (pins (reduce min (map (lambda (i)
                                 (let ((p (pin-pos i)))
                                   (move (extrude-z (rect-2d 0.64 0.64) (- seat-z pin-depth) (+ seat-z 0.5)) (nth p 0) (nth p 1) 0)))
                               (range n))))
        (wires (map (lambda (i)
                      (let ((p (pin-pos i)))
                        (component (move (capsule-z 10.0 0.65) (nth p 0) (nth p 1) (+ seat-z 13.8))
                                   (nth wire-colors i) 0 0.40)))
                    (range n))))
    (concat
      (vec (component housing (vec 0.10 0.10 0.12) 0 0.55)
           (component pins (vec 0.84 0.76 0.42) 0.90 0.24))
      wires)))
