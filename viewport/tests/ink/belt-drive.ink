; A timing belt drive as a design draws one: a 92 tooth GT2 loop round a 24
; and a 60 tooth pulley. Over 16 s the motor's pulley passes the belt 240 mm,
; 120 teeth (five turns): a tooth wraps onto a pulley every 1/7.5 s, and every
; moving part ends where it started. The drive makes the belt's body, deforming
; over the motion, and turns the output pulley.
(import "std")
(t-span 0 16s)
(def ca (sync-belt-center-distance 2 24 60 92))
(fn pulley (n) (min (extrude-z (gt-pulley-teeth-2d n 2 0) -3.5 3.5) (subtract (cylinder-z (+ 1.2 (/ n pi)) 1) (cylinder-z 2.5 10))))
(body small (shape (pulley 24)) (attr density 2.7g/cm3))
(body large (shape (pulley 60)) (attr density 2.7g/cm3))
(assembly (belt-drive (s 0))
  (instance motor-pulley small (at) (turn z (neg (* (/ 180 pi) (/ s (/ 24 pi))))))
  (instance output-pulley large (at (move ca 0 0)))
  (drive belt (timing-belt gt2-2mm 6) (pulley motor-pulley 24) (pulley output-pulley 60)
    (teeth 92) (advance s) (attr density 1.31g/cm3)))
(assembly root (instance drive (belt-drive (* 15 (/ t 1s)))))
