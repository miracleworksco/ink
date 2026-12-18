; A bar 20 x 10 x 4, 7 mm off the axis it turns about, half a turn over a
; second: its corners swing out past any moment's (tests/ink_open.rs).
(import "std")
(t-span 0 1s)
(body bar (shape (box 20 10 4)))
(assembly root (instance bar bar (at (move 0 -7 0) (rot-z (* 180 (/ t 1s))))))
