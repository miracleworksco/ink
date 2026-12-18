; A block that grows over a t-span of 10,000 s: at 30 windows a second, 300,000
; windows, which are capped before any is made (tests/ink_open.rs).
(import "std")
(t-span 0 10000s)
(body growing (shape (box 4 4 (+ 2 (* 0.001 (/ t 1s))))))
