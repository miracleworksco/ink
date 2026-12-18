; Definitions only: no body, no assembly. The last field that reads space
; and is bounded is drawn (the ground, all of space below z = -10, is not).
(import "std")
(def r 5)
(def ball (sphere r))
(def ring (subtract (cylinder-z 8 2) (cylinder-z 6 4)))
(def ground (+ z 10))
