; A servo's horn and a 31 mm link lift a lid: a closed loop, the servo's
; shaft, the horn's tip, the lug on the lid and the lid's hinge. The lid's
; angle is the loop's closed form of the servo's, and the link is a line
; between its two pins that pushes as it pulls: it closes the loop.
; By hand, as the lid starts level (the servo at -45 deg): its 1.47 N, 60 mm
; from the hinge, is 88.3 N mm about it; the link's line passes 39.7 mm from
; the hinge, so it pushes with 2.22 N on each of its pins; the hinge holds
; the 0.78 N left, and the servo 21.0 N mm.
; ink require examples/lid-link.ink: each holds over the lift.
(import "std")
(gravity 0 -9.81m/s2 0)
(t-span 0 1s)
(def sx 28) (def sy -22)                    ; the servo's shaft from the hinge, mm
(def arm 12) (def along 40) (def rod 31)    ; the horn, the lug along the lid, the link
(body horn (shape (move (box 12 4 3) 6 0 0)) (attr mass 2g) (frame tip (at (move arm 0 0))))
(body lid (shape (move (box 120 3 80) 60 0 0)) (attr mass 150g) (frame lug (at (move along 0 0))))
; the horn's tip at the servo's angle a (deg), and the lid's angle there (rad):
; the triangle of the hinge, the tip and the lug
(fn kx (a) (+ sx (* arm (cos (deg->rad a)))))
(fn ky (a) (+ sy (* arm (sin (deg->rad a)))))
(fn far (a) (sqrt (+ (square (kx a)) (square (ky a)))))
(fn lift (a) (+ (atan2 (ky a) (kx a)) (acos (/ (- (+ (* along along) (square (far a))) (* rod rod)) (* 2 along (far a))))))
(assembly (flap (a 0))
  (instance horn horn (at (move sx sy 0)) (turn z a) (effort-limits -40N*mm 40N*mm))   ; the servo
  (instance lid lid (at) (turn z (rad->deg (lift a))))                                 ; its hinge
  (relate horn lid (pin-link (get (frame-of horn tip) "origin") (get (frame-of lid lug) "origin"))))
(def s (/ t 1s))
(def swing (- (* 105 s s s (+ 10 (* s (- (* 6 s) 15)))) 45))                           ; -45 to 60 deg in a second, from rest to rest
(assembly root (instance e (flap swing)))
(def hinge (reaction root/e/lid (at)))
(require hinge-load (value (norm (vec (nth hinge 0) (nth hinge 1))) < 1N))              ; 0.78 N as it starts
(require link-load (value (nth (tension root/e/horn root/e/lid) 0) > -2.5N))            ; it pushes (below 0) with 2.22 N
