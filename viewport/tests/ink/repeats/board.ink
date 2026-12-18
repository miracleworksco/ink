; A board as an electronics tool draws one: one body, its parts pieces of a paint.
; Two 20-pin headers, each row of housings and of posts one repeat-linear.
(import "std")
(def pitch 2.54)
(fn row (f n) (move (repeat-linear f n pitch 0 0) (* -0.5 pitch (- n 1)) 0 0))
(def housing (extrude-z (max (rect-2d pitch pitch) (* (sqrt 0.5) (- (+ (abs x) (abs y)) (- pitch 0.25)))) 0 2.5))
(def post (extrude-z-chamfer-ends (rect-2d 0.64 0.64) -3 8.5 0.19 0.19))
(def parts (vec
  (component (move (box 60 24 1.6) 0 0 -0.8) (vec 0.05 0.3 0.1) 0 0.6)
  (component (move (row housing 20) 0 8 0) (vec 0.05 0.05 0.06) 0 0.5)
  (component (move (row post 20) 0 8 0) (vec 0.9 0.75 0.4) 1 0.25)
  (component (move (row housing 20) 0 -8 0) (vec 0.05 0.05 0.06) 0 0.5)
  (component (move (row post 20) 0 -8 0) (vec 0.9 0.75 0.4) 1 0.25)
  (component (move (rounded-box 8 8 1.2 0.2) -12 0 0.6) (vec 0.07 0.07 0.08) 0 0.55)
  (component (move (rounded-box 5 6 1.0 0.2) 10 0 0.5) (vec 0.07 0.07 0.08) 0 0.55)))
(body board (shape (paint-shape parts))
  (attr color (paint parts 1))
  (attr metallic (paint parts 2))
  (attr roughness (paint parts 3)))
