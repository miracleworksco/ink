; A ball that is not there before t = 0.5 s and there after: windows of time
; with no boxes, then windows with some (tests/ink_open.rs).
(import "std")
(t-span 0 1s)
(body ball (shape (max (sphere 10) (- 0.5 (/ t 1s)))))
