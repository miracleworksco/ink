; A milled pocket and an adjacent removable wall on the same plate.
(import "std")
(body plate
  (shape (subtract (box 60 52 14) (move (box 18 18 16) 12 0 8)))
  (attr color "#A0A0A0") (attr metallic 0.7) (attr roughness 0.65))
(body wall (shape (box 4 24 14)))
(assembly root
  (instance plate plate)
  (instance wall wall (at (move -13 0 14))))
