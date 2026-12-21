; flick.ink with its arm driven by an actuator (effort-limits), whose speed is read the same way.
; A motor flicks an arm 90 degrees in 10 ms (a smoothstep from t = 1.003 s to 1.013 s) and holds it
; there: its peak speed, at t = 1.008 s, is 1.5 x 90 / 0.01 = 13,500 deg/s, 13.5 times the 1,000 deg/s
; its rating allows. Every one of the 66 moments the written motion is read at (the span's ends and the
; middles of 64 even steps) lies outside the flick, and reads 0 deg/s.
(import "std")
(t-span 0 2s)
(def rated (read-json "flick.json"))
(body arm (shape (move (box 200 20 10) 100 0 0)) (attr material "aluminum-6061") (attr ratings (get rated "ratings")))
(fn s (t) (max 0 (min 1 (/ (- t 1.003s) 0.01s))))
(assembly (joint (angle 0))
  (instance arm arm (at) (turn y angle) (effort-limits -150N*mm 150N*mm)))
(assembly root
  (instance j (joint (* 90deg (* (s t) (s t) (- 3 (* 2 (s t))))))))
(require rated (within-ratings root))
