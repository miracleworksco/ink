; A catalog-style part: it reads its own record beside it, declares no
; (attr spec ...), and has two interfaces.
(import "std")
(def spec (read-json "PX-100.json"))
(body block (shape (box 20 10 10)) (frame mount (at)) (frame tap-0 (at (move 0 0 5))))
