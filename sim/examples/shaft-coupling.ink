; A motor turns a cable drum on a shaft of its own through a coupling that
; passes torque alone. By hand, the shaft level (gravity across it): the
; rotor (140 g) weighs 1.37 N on the motor's bearings and the drum (1 kg)
; 9.81 N on its own, none of either on the other's. Spun up at 2000 deg/s2
; (34.9 rad/s2), the motor gives (10080 + 450000) g mm2 x 34.9 = 16.1 N mm,
; and the coupling passes the drum's 15.7 of it.
(import "std")
(gravity 0 -9.81m/s2 0)                     ; the shaft level, along z
(t-span 0 1s)
(body rotor (shape (move (cylinder-z 12 40) 0 0 20)) (attr mass 140g) (attr spin-inertia 10080g*mm2))
(body drum (shape (move (cylinder-z 30 50) 0 0 80)) (attr mass 1kg) (attr spin-inertia 450000g*mm2))
(assembly (hoist (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -40N*mm 40N*mm))
  (instance drum drum (at) (turn z a))        ; on a joint of its own, on the motor's axis
  (relate rotor drum (shaft-coupling)))        ; std's: torque alone, about the rotor's z
(assembly root (instance h (hoist (* 1000 (/ t 1s) (/ t 1s)))))
(require motor-bearings (value (nth (reaction root/h/rotor (at)) 1) < 1.4N))   ; the rotor's 1.37 N alone
(require drum-bearings (value (nth (reaction root/h/drum (at)) 1) < 9.9N))     ; the drum's 9.81 N alone
(require passed (value (nth (tension root/h/rotor root/h/drum) 0) < 16N*mm))   ; the drum's 15.7 N mm
