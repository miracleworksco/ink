; Subsystems for isolating and focusing: a red base, and two arms (a blue
; link and a green tip each) placed by a nested assembly, far apart in y.
(import "std")
(body base (shape (box 24 24 6)) (attr color "#D02020"))
(body link (shape (box 30 6 6)) (attr color "#2040D0"))
(body tip (shape (box 8 8 8)) (attr color "#20B040"))
(assembly arm
  (instance link link (at (move 15 0 0)))
  (instance tip tip (at (move 34 0 0))))
(assembly root
  (instance base base)
  (instance left arm (at (move 0 40 0)))
  (instance right arm (at (move 0 -40 0))))
