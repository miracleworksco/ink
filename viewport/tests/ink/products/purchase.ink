; What a purchase is made of: the motor's housing and rotor placed in two
; assemblies (one motor bought), two screws (two bought), two boards (each its
; circuit's) and a body of the design's own.
(import "std")
(import "MOTOR-1.ink" as motor)
(import "SCREW-1.ink" as screw)
(import "BOARD-1.ink" as ctrl)

(assembly base (instance motor-case motor.housing))
(assembly tilt (instance motor-rotor motor.rotor))
(body widget (shape (box 20 20 20)))

(assembly root
  (instance base base)
  (instance tilt tilt (at (move 0 0 40)))
  (instance left ctrl.board (at (move 0 60 0)))
  (instance right ctrl.board (at (move 100 60 0)))
  (instance bolt-a screw.part (at (move 60 0 0)))
  (instance bolt-b screw.part (at (move 100 0 0)))
  (instance unknown widget (at (move 0 -60 0))))
