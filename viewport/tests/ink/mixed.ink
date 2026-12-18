; Four bodies of three kinds. Two still blocks alike in all but name and
; look (fitted, once: the same boxes): the block's colour a field, red
; where x < 0 and blue where x > 0 in its own frame, the twin green. A ball
; baked into a grid of samples, and a block whose height grows with t:
; both drawn from their formula (fitted boxes carry neither).
(import "std")
(t-span 0 1s)
(body block (shape (box 10 10 10))
  (attr color (mix (vec 1 0 0) (vec 0 0 1) (clamp (+ 0.5 (/ x 4)) 0 1))))
(body twin (shape (box 10 10 10)) (attr color "#00FF00"))
(def baked (grid-bake (sphere 4) (res 0.5)))
(body ball (shape baked) (attr color "#FFFF00"))
(body grows (shape (box 6 6 (+ 2 (* 4 (/ t 1s))))) (attr color "#FF00FF"))
(assembly root
  (instance block block (at (move -14 0 0)))
  (instance twin twin)
  (instance ball ball (at (move 14 0 0)))
  (instance grows grows (at (move 0 14 0))))
