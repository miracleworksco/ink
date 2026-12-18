; A slider shaken 20 mm along x four times a second: a motion whose every
; half, quarter and eighth of the span puts it at x = 0 (tests/ink_open.rs).
(import "std")
(t-span 0 1s)
(body slider (shape (box 4 4 4)))
(assembly root (instance slider slider (at (move (* 20 (sin (* 25.132741228718345 (/ t 1s)))) 0 0))))
