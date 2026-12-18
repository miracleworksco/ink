; A 2 x 20 pin header on a plate, each row of housings and of posts one
; repeat-linear (tests/ink_open.rs writes the copies out to compare).
(import "std")
(def pitch 2.54)
(fn row (f n) (move (repeat-linear f n pitch 0 0) (* -0.5 pitch (- n 1)) 0 0))
(fn two (f) (min (move f 0 (* -0.5 pitch) 0) (move f 0 (* 0.5 pitch) 0)))
(def housing (extrude-z (max (rect-2d pitch pitch) (* (sqrt 0.5) (- (+ (abs x) (abs y)) (- pitch 0.25)))) 0 2.5))
(def post (extrude-z-chamfer-ends (rect-2d 0.64 0.64) -3 8.5 0.19 0.19))
(body housings (shape (row (two housing) 20)) (attr color "#202024"))
(body posts (shape (row (two post) 20)) (attr color "#C0A040") (attr metallic 1))
(body plate (shape (move (box 60 12 1.6) 0 0 -0.8)) (attr color "#104020"))
