; At t = 0 the plates span [-0.089,-0.029], [-0.03,0.03] and
; [0.029,0.089] along x. Their union holds a radius 0.05 ball at
; the origin even though min reads only -0.03 there. The field
; measures depth in a single plate, not distance to the union's exterior.
; Once the gaps open (t > 0.25), no plate is deeper than 0.03.
; Checking only the midpoint and charging the 0.004 travel against
; accuracy would miss the clash. The same ball fits inside the
; sphere in slits-in-ball regardless of the extra block.
(import "std")
(t-span 0 1s)
(def pitch (+ 0.059 (* 0.004 (/ t 1s))))
(def plates (min
  (place (box 0.06 1 1) (at (move (neg pitch) 0 0)))
  (box 0.06 1 1)
  (place (box 0.06 1 1) (at (move pitch 0 0)))))
(require slits (disjoint plates (box 1 1 1)) (accuracy 0.05))
(require slits-in-ball (disjoint (min plates (move (box 0.2 0.2 0.2) 0.4 0.4 0.4)) (sphere 0.5)) (accuracy 0.05))
; expect-status: slits fails
; expect-status: slits-in-ball fails
