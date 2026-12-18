; Three bodies placed by an assembly: a plate turned a quarter about z and
; moved 30 along x, twice; a pin with no colour of its own (the kernel's
; palette); a clear lens; and the plate painted by a field (red where
; x < 0, blue where x > 0, in the plate's own frame).
(import "std")
(body plate (shape (box 20 10 4))
  (attr color (mix (vec 1 0 0) (vec 0 0 1) (clamp (+ 0.5 x) 0 1))))
(body pin (shape (cylinder-z 2 12)))
(body lens (shape (sphere 3)) (attr transmission 0.9))
(assembly root
  (instance left plate (at (rot-z 90) (move 30 0 0)))
  (instance right plate (at (rot-z 90) (move -30 0 0)))
  (instance pin pin)
  (instance lens lens (at (move 0 0 20))))
