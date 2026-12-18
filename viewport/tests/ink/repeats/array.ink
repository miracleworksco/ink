; A 12 x 12 array of pins under a plate: a repeat-linear of a repeat-linear.
(import "std")
(def pitch 2.54)
(fn row-x (f n) (move (repeat-linear f n pitch 0 0) (* -0.5 pitch (- n 1)) 0 0))
(fn row-y (f n) (move (repeat-linear f n 0 pitch 0) 0 (* -0.5 pitch (- n 1)) 0))
(def pin (min (cylinder-z 0.25 6) (move (cylinder-z 0.5 0.6) 0 0 2.5)))
(body pins (shape (row-y (row-x pin 12) 12)) (attr color "#C0A040") (attr metallic 1))
(body plate (shape (move (box 34 34 1.6) 0 0 3.6)) (attr color "#104020"))
