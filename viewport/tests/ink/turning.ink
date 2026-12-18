; A bar 20 x 10 x 4 turned a whole turn about z over a second: its corners
; sweep past where any one moment puts them (tests/ink_open.rs).
(import "std")
(t-span 0 1s)
(body bar (shape (box 20 10 4)))
(assembly root (instance bar bar (at (rot-z (* 360 (/ t 1s))))))
