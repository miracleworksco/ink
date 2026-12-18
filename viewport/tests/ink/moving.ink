; A slider moved 10 mm along x over a second, and a block whose height
; grows with t: a motion table and windows of boxes.
(import "std")
(t-span 0 1s)
(body slider (shape (box 4 4 4)))
(body growing (shape (move (box 4 4 (+ 2 (* 4 (/ t 1s)))) 0 0 0)))
(assembly root
  (instance slider slider (at (move (* 10 (/ t 1s)) 0 0)))
  (instance growing growing (at (move 0 10 0))))
