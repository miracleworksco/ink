; A coolant manifold: one supply splits into four outlets. The header tapers
; as the branches draw its flow off, which evens the split, and every
; junction is a smooth blend of the channels' fields, so no knife edge stands
; where two bores meet. Does each outlet get its share?
;   ink flow showcase/coolant-manifold.ink         496 to 505 mm^3/s each, 29 Pa at the supply
;   ink-viewport showcase/coolant-manifold.ink --solve split --slice 0,0,0:0,0,-1
(import "std")

(param supply 2000)       ; mm^3/s of water (0.12 l/min)
(param r-in 2.4)          ; header radius at the inlet
(param r-end 2.0)         ; header radius at the last branch
(param r-branch 1.25)     ; each branch's radius
(param blend 2)           ; how far each junction's blend reaches

; The header: a bore along x whose radius falls evenly from r-in at the inlet
; to r-end at the last branch, and closes in a round end a little past it.
(def taper (+ r-in (* (- r-end r-in) (/ (min x 50) 50))))     ; (x runs from -2: the inlet's port)
(def header (max (- (len3 (max (- x 53) 0) y z) taper) (- -2 x)))
(fn branch (x0) (max (- (len2 (- x x0) z) r-branch) (- y 20) (- 0.6 y)))   ; along +y, from inside the header to y = 20
(def branches (min (branch 8) (branch 22) (branch 36) (branch 50)))
(def channels (smooth-union header branches blend))
; The block ends where the ports begin (x = -1.5 and y = 19.5), the channels
; half a millimetre past it: a cutter ending flush with a face cuts no clean mouth.
(body block (shape (subtract (move (box 57.5 25.5 12) 27.25 6.75 0) channels))
  (attr material "aluminum-6061") (attr color "#9DB0C4"))

(fn outlet-at (x0) (max (- 19.5 y) (- (abs (- x x0)) 3)))
(flow split (shape channels) (fluid water)
  (inlet feed (region (+ x 1.5)) (flow-rate (* 1mm3/s supply)))
  (outlet out1 (region (outlet-at 8)))
  (outlet out2 (region (outlet-at 22)))
  (outlet out3 (region (outlet-at 36)))
  (outlet out4 (region (outlet-at 50)))
  (res 0.4))

; Each outlet gets its share: at least a fifth of the supply, where an even
; split is a quarter. And the pump has little to do.
(require share-1 (flow-out split > 400mm3/s (of out1)))
(require share-2 (flow-out split > 400mm3/s (of out2)))
(require share-3 (flow-out split > 400mm3/s (of out3)))
(require share-4 (flow-out split > 400mm3/s (of out4)))
(require easy-to-pump (pressure-drop split < 50Pa))
