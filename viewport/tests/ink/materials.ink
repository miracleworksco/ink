; Bodies with what they are made of: an aluminium arm placed twice (its
; density its material's); a pin with a density and no material; a petg
; cap whose own density stands over its material's; a weight whose
; density only its published mass gives; a gradient whose density is a
; field; and a block declaring nothing.
(import "std")
(body arm (shape (box 30 6 6)) (attr material "aluminum-6061"))
(body pin (shape (cylinder-z 2 12)) (attr density 7.85g/cm3))
(body cap (shape (sphere 4)) (attr material "petg") (attr density 1.2g/cm3))
(body weight (shape (box 4 4 4)) (attr mass 50g))
(body gradient (shape (box 4 4 4)) (attr density (* 1g/mm3 (+ 0.001 (* 0.00001 x)))))
(body block (shape (box 8 8 8)))
(assembly root
  (instance left_arm arm (at (move 0 20 0)))
  (instance right_arm arm (at (move 0 -20 0)))
  (instance pin pin)
  (instance cap cap (at (move 0 0 20)))
  (instance weight weight (at (move -30 0 0)))
  (instance gradient gradient (at (move -30 20 0)))
  (instance block block (at (move 30 0 0))))
