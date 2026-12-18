; A stepper as a parts catalog draws one:
; one body whole (`motor`, its root's), or a housing and a rotor its
; `drive` turns, the published mass spread over them.
(import "std")
(def spec (read-json "MOTOR-1.json"))
(body motor (shape (box 42 42 40)) (attr density 1g/cm3) (frame mount (at)))
(assembly root (instance motor motor))
(body housing (shape (box 42 42 34)) (frame mount (at)) (frame tap-0 (at (move 15 15 17))))
(body rotor (shape (cylinder-z 2.5 24)) (attr spec spec) (frame shaft (at (move 0 0 24))))
(assembly (drive (angle 0)) (attr mass (* 1g (get spec "mass-g")))
  (instance housing housing)
  (instance rotor rotor (at (move 0 0 17)) (turn z angle))
  (frame mount (frame-of housing mount)))
