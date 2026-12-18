; A gusseted wall bracket in 6061: four M6 bolts hold its back plate to a
; wall, and 1500 N hangs from a pin through the arm's tip. Is it stiff
; enough, and strong enough?
;   ink require showcase/gusset-bracket.ink        both hold (0.27 mm; safety factor 2.2)
;   ink-viewport showcase/gusset-bracket.ink --solve hang     its stress, on the part
(import "std")

(param load 1500)         ; N, straight down at the tip (about 150 kg)
(param reach 120)         ; arm length from the wall
(param thick 6)           ; back plate and arm thickness
(param web 6)             ; gusset thickness
(param r-corner 14)       ; the round where the arm meets the back plate
(param r-fillet 6)        ; the gusset's rounds: under half r-corner, so its fillet rolls round the corner without a crease

(def width 50)
(def under (- 20 thick))                    ; the arm's underside; its top face is z = 20
; The back plate and the arm, their inside corner rounded. Both are drawn 10 mm
; oversize behind, above and to each side, filleted, then trimmed to size: a
; fillet between faces that end flush would grow a bead past them.
(def back (move (box (+ thick 10) (+ width 20) 100) (- (* 0.5 thick) 5) 0 -20))         ; x -10..thick, z -70..30
(def arm (move (box (+ reach 10) (+ width 20) (+ thick 10)) (- (* 0.5 reach) 5) 0 (- 25 (* 0.5 thick))))   ; z under..30
(def frame (max (fillet-union back arm r-corner 90 (max (- (abs y) (+ (* 0.5 width) 10)) (- -10 x) (- z 30)))
                (- (abs y) (* 0.5 width)) (neg x) (- z 20)))
; The gusset: a triangle under the arm with a window through it. Each end
; stops in a short square nose, so every inside corner is a square one that
; fillet-union rounds exactly.
(def nose 6)
(def tri (vec (vec (- thick 1) (+ under 1)) (vec (- thick 1) -62) (vec (+ thick nose) -62)
              (vec (- reach 22) (- under nose)) (vec (- reach 22) (+ under 1))))
(def window (vec (vec 22 4 0 r-fillet) (vec 22 -26 0 r-fillet) (vec 60 4 0 r-fillet)))
(def gusset (subtract (gusset-y tri (* -0.5 web) (* 0.5 web)) (gusset-y window -10 10)))
(def bolt-holes (min (move (cylinder-x 3.3 40) 0 15 -8) (move (cylinder-x 3.3 40) 0 -15 -8)
                     (move (cylinder-x 3.3 40) 0 15 -58) (move (cylinder-x 3.3 40) 0 -15 -58)))
(def pin-hole (move (cylinder-z 5 60) (- reach 12) 0 0))
(body bracket (shape (subtract (fillet-union frame gusset r-fillet 90) bolt-holes pin-hole))
  (attr material "aluminum-6061") (attr color "#B8C2CC"))

(study hang
  (shape (shape-of bracket))
  (elastic (material aluminum-6061))
  (fix bolts (- (min (len2 (- (abs y) 15) (+ z 8)) (len2 (- (abs y) 15) (+ z 58))) 4.3))
  (load pin (force 0 0 (* -1N load)) (region (- (len2 (- x (- reach 12)) y) 6)))
  (res 1) (refine (- (len3 (- x (- reach 22)) y (- z under)) 12) 0.5)   ; finer cells round the gusset's nose, where the stress peaks
  (support-margin 3))

(require stiff (max-displacement hang < 0.5))
(require strong (min-safety-factor hang > 1.5 (excluding support-margin)))
