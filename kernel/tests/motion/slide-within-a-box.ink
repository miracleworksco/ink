; A carriage slides 140 along a plate over t 0..1, a knurled dial on its side
; 2 off the box's -y face all the way. The plate stands on two feet 0.01 above
; the box's floor, a knurled thumbscrew 0.5 inside its +x face. The knurls read
; atan2 (60 ribs): fields that overstate a distance near their flanks.
; Asked of the whole assembly, a moving frame (the carriage's) would set the box
; and every fixed part sweeping with t: the search would have to cut t finer than
; the thumbscrew's 0.5 gap all along the 140 of travel. In the world only the
; carriage moves, so it is asked there (motion::exact_moving_frame).
(import "std")
(t-span 0 1s)
(fn knurled (r h) (max (- (len2 x y) (- r (* 0.2 (+ 1 (cos (* 60 (atan2 y x))))))) (- (abs z) (* 0.5 h))))
; Two halves met by a smooth union: its bulge stands 0.5 proud of the +y face at the seam (x 100).
(body plate (shape (smooth-union (move (box 100 40 6) 50 0 3) (move (box 100 40 6) 150 0 3) 2)))
(body foot (shape (box 10 10 2)))
(body thumb (shape (knurled 6 8)))
(body block (shape (box 30 30 20)))
(body dial (shape (knurled 8 6)))
(assembly carriage
  (instance block block (at (move 0 0 16)))
  (instance dial dial (at (rot-x 90) (move 0 -18 16))))
(assembly root
  (instance plate plate)
  (instance foot-0 foot (at (move 10 0 -1)))
  (instance foot-1 foot (at (move 190 0 -1)))
  (instance thumb thumb (at (rot-y 90) (move 204 0 10)))
  (instance carriage carriage (at (move (+ 30 (* 140 (/ t 1s))) 0 0))))
(require inside (within (shape-of root) (-1 -23 -2.01) (208.5 23 30)))
; The thumbscrew's head, fixed, stands 0.5 past this box at every moment.
(require thumb-out (within (shape-of root) (-1 -23 -2.01) (207.5 23 30)))
; The dial reaches x 176 only past t 0.986: out of a notch cut there.
(require dial-out (subset (shape-of root) (subtract (move (box 209.5 46 32.01) 103.75 0 13.995) (move (box 14 10 18) 183 -23 17))))
; Each half lies within y 20.3, their smooth union does not.
(require bulge-out (within (shape-of root) (-1 -23 -2.01) (208.5 20.3 30)))
; expect-status: inside holds
; expect-status: thumb-out fails
; expect-status: dial-out fails
; expect-status: bulge-out fails
