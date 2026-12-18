; A pin standing on the ground: the ground, all of space below z = 0, is
; not bounded (tests/ink_open.rs).
(import "std")
(body ground (shape z))
(body pin (shape (move (cylinder-z 2 12) 0 0 6)))
