; A block that grows with t and places that never move: the only motion is
; the shape's (tests/window.rs).
(import "std")
(t-span 0 1s)
(body growing (shape (box 4 4 (+ 2 (* 8 (/ t 1s))))))
