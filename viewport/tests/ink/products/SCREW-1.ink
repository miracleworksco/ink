; A bought screw, one body and no assembly of its own: each placed is a product.
(import "std")
(def spec (read-json "SCREW-1.json"))
(body part (shape (cylinder-z 1.5 10)) (attr density 7.85g/cm3) (frame seat (at (move 0 0 10))))
