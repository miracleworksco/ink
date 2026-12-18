; Sold as one: a wheel hex and its pin.
(import "std")
(def spec (read-json "HEX-1.json"))
(body part (shape (box 12 12 8)) (attr density 1.15g/cm3))
(body pin (shape (cylinder-x 1.2 10)) (attr density 7.85g/cm3))
(assembly root (instance hex part) (instance pin pin))
