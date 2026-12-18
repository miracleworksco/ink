; A part whose record is its own (attr spec ...), and that reads another
; part's record too (which names it nothing).
(import "std")
(def spec (read-json "S-7.spec.json"))
(def other (read-json "PX-100.json"))
(body screw (shape (cylinder-z 1.5 8)) (attr spec spec) (frame seat (at)))
