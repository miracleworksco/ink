; A belt round two pulleys and an idler on its back, one held at both ends by a carriage that runs along it, and a chain:
; every way a piece of one rides its path.
(import "std")
(t-span 0 2s)
(def s (* 6 (/ t 1s)))
(fn wheel (n) (subtract (extrude-z (gt-pulley-teeth-2d n 2 0) -3.5 3.5) (cylinder-z 2.5 10)))
(body p24 (shape (wheel 24)))
(body p60 (shape (wheel 60)))
(body slab (shape (box 16 16 7)))
(body drum (shape (subtract (cylinder-z 8 7) (cylinder-z 2.5 10))))
(body cog16 (shape (extrude-z (roller-sprocket-2d ANSI-25 16) -1.3 1.3)))
(body cog32 (shape (extrude-z (roller-sprocket-2d ANSI-25 32) -1.3 1.3)))
(assembly loop
  (instance a p24 (at) (turn z (* (/ 180 pi) (/ s (sync-pitch-r 2 24)))))
  (instance b p60 (at (move 47 0 0)))
  (instance i drum (at (move 17 12.472988 0)))
  (drive belt (timing-belt gt2-2mm 6) (pulley a 24) (pulley b 60) (idler i 8) (teeth 92) (advance s)))
(assembly held
  (instance car slab (at (move 40 20 0)) (slide x (* 3 s)))
  (instance m drum (at))
  (instance n drum (at (move 100 0 0)))
  (drive belt (timing-belt gt2-2mm 6) (clamp car (vec -5 -11.624 0)) (idler m 8) (idler n 8) (clamp car (vec 5 -11.624 0)) (length 242.6) (fit 1) (phase 0.7)))
(assembly chained
  (instance a cog16 (at))
  (instance b cog32 (at (move (roller-chain-center-distance ANSI-25 16 32 54) 0 0)))
  (drive belt (chain ANSI-25) (sprocket a 16) (sprocket b 32) (links 54) (advance s)))
(assembly root
  (instance loop loop (at (rot-x 30) (move 0 0 40)) (slide y (* 2 s)))
  (instance held held (at (move 0 60 0)))
  (instance chained chained (at (move 0 -80 0))))
