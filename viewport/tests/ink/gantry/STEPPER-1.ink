; A stepper sold whole: its housing and the rotor its `drive` turns, the
; housing's taps its drive's frames too, so a screw placed on the drive is
; on the housing.
(import "std")
(def spec (read-json "STEPPER-1.json"))
(body housing (shape (box 42 42 34)) (attr density 2g/cm3) (frame mount (at))
  (for i (range 4) (frame tap-$i (at (move (* 15.5 (- (* 2 (mod i 2)) 1)) (* 15.5 (- (* 2 (floor (/ i 2))) 1)) 17)))))
(body rotor (shape (cylinder-z 2.5 24)) (attr spec spec) (attr density 7.85g/cm3))
(assembly (drive (angle 0))
  (instance housing housing)
  (instance rotor rotor (at (move 0 0 17)) (turn z angle))
  (frame mount (frame-of housing mount))
  (for i (range 4) (frame tap-$i (frame-of housing tap-$i))))
(assembly root (instance motor (drive 0)))
