; A block that grows over a fiftieth of a second: one window of time, its
; formula read at the time shown (tests/window.rs).
(import "std")
(t-span 0 0.02s)
(body growing (shape (box 4 4 (+ 2 (* 400 (/ t 1s))))))
