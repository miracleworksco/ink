; A standard screw: its record names it and its standard, and no maker's number.
(import "std")
(def spec (read-json "M3x8.json"))
(body part (shape (cylinder-z 1.5 8)) (attr density 7.85g/cm3) (frame seat (at (move 0 0 8))))
