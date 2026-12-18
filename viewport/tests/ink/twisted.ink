; A twisted bar over a plate, and a post that grows with t. The bar's
; twist no tree of quadrics fits at a coarse fit (tests/viewport.rs opens
; it so): nearly every fitted box of it refused, marched with its formula
; by the formula pass. The plate's boxes are solved. The growing post is
; drawn from its formula: a model of both kinds, the lamp's refused boxes
; parked among them.
(import "std")
(t-span 0 1s)
(body bar (shape (twist-z (box 4 4 16) 30)) (attr color "#FF0000"))
(body plate (shape (box 60 60 2)) (attr color "#D0D0D0"))
(body post (shape (box 3 3 (+ 2 (* 4 (/ t 1s))))) (attr color "#0000FF"))
(assembly root
  (instance bar bar (at (rot-x 90) (move 0 0 6)))
  (instance plate plate (at (move 0 0 -4)))
  (instance post post (at (move 20 20 0))))
