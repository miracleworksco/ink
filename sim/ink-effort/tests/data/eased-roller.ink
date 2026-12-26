; An arm raised 90 degrees over 3 to 4 s, eased by ln cosh, beside a roller turning at 100 turns a second with its
; mass 0.2 mm off its axis: 800 turns, more than the run's steps can follow. The roller's shake is on its own
; motor alone, 0.15 N mm of 1,000, and the ease is nothing but rounding long before and after the move. Beside
; them a cam, 2 mm off its axis, turns 25 times in a burst at 250 turns a second: few enough steps would follow
; it, each shorter than a step may be.
(import "std")
(gravity 0 0 -9.81m/s2)
(t-span 0 8s)
(def rated (get (read-json "eased-roller.json") "ratings"))
(body arm (shape (move (box 200 20 10) 100 0 0)) (attr material "aluminum-6061") (attr ratings rated))
(body roller (shape (move (cylinder-z 10 30) 0.2 0 0)) (attr density 7.8g/cm3) (attr ratings rated))
(fn lncosh (z) (ln (* 0.5 (+ (exp z) (exp (neg z))))))
(def tau 0.01s)
(def raised (* 90deg/s tau (+ 50 (lncosh (/ (- t 3s) (* 2 tau))) (neg (lncosh (/ (- t 4s) (* 2 tau)))))))
(body cam (shape (move (cylinder-z 10 30) 2 0 0)) (attr density 7.8g/cm3) (attr ratings rated))
(def ease 0.02s)
(def burst (* 90000deg/s ease (+ 2.5 (lncosh (/ (- t 5s) (* 2 ease))) (neg (lncosh (/ (- t 5.1s) (* 2 ease)))))))
(assembly (pair (angle 0) (spin 0) (turned 0))
  (instance arm arm (at) (turn y angle) (optional (actuator -1000N*mm 1000N*mm)))
  (instance roller roller (at (move 0 200 0) (rot-x 90)) (turn z spin) (optional (actuator -1000N*mm 1000N*mm)))
  (instance cam cam (at (move 0 400 0) (rot-x 90)) (turn z turned) (optional (actuator -1000N*mm 1000N*mm))))
(assembly root
  (instance j (pair (/ raised 1deg) (* 36000 (/ t 1s)) (/ burst 1deg))))
(require motors-ok (within-ratings root))
