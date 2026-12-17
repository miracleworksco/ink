; A water manifold: one supply pipe feeding three branches of different
; bores. The flow solver finds how the supply splits between them, and the
; pressure the supply needs, with walls taken straight from the fields.
(import "std")

(param supply 2000)       ; mm^3/s (0.12 l/min)
(param r-main 2.5)
(param r1 1.2) (param r2 1.6) (param r3 2.0)

(def main-pipe (max (- (len2 y z) r-main) (- (abs (- x 20)) 22)))    ; x from -2 to 42
(fn branch (x0 r) (max (- (len2 (- x x0) z) r) (- y 20) (neg y)))     ; along +y, 20 long
(def channels (min main-pipe (branch 10 r1) (branch 22 r2) (branch 34 r3)))
(body block (shape (subtract (move (box 50 32 10) 20 10 0) channels)) (attr color "#9DB0C4"))

(flow split (shape channels) (fluid water)
  (inlet feed (region (+ x 1.5)) (flow-rate (* 1mm3/s supply)))
  (outlet out1 (region (max (- 19.5 y) (- (abs (- x 10)) 3))))
  (outlet out2 (region (max (- 19.5 y) (- (abs (- x 22)) 3))))
  (outlet out3 (region (max (- 19.5 y) (- (abs (- x 34)) 3))))
  (res 0.4))
