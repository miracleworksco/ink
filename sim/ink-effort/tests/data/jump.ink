; examples/arm.ink's arm held level, then at t = 1 s driven at 360 deg/s at once, and stopped as suddenly
; at t = 1.5 s, level again: its speed steps twice, so its rigid inverse dynamics needs an unbounded
; (impulsive) torque at each step, which the run cannot follow. Its gravity torque alone is 105.9 N mm.
(import "std")
(gravity 0 0 -9.81m/s2)
(t-span 0 2s)
(def rated (read-json "jump.json"))
(body arm (shape (move (box 200 20 10) 100 0 0)) (attr material "aluminum-6061") (attr ratings (get rated "ratings")))
(assembly (joint (angle 0))
  (instance arm arm (at) (turn y angle) (effort-limits -150N*mm 150N*mm)))
(assembly root
  (instance j (joint (select (- t 1s) 0deg (select (- t 1.5s) (* 360deg/s (- t 1s)) 180deg)))))
(require rated (within-ratings root))
