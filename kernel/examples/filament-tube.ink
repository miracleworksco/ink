; A printer's 4 x 3 mm PTFE tube. The head can go anywhere in a
; 250 x 260 mm rectangle. The path taken can change where the loop lies.
(import "std")
(param head-x 0 (limits -125 125))
(param head-y 130 (limits 0 260))

; Flexural modulus 72,000 psi and density 2.15 g/cm³
; https://www.curbellplastics.com/materials/plastics/ptfe/
; 20 mm is a design constraint. The maker's moving bend is unknown.
(def stiffness (* 496.422525096 (/ pi 64) (- (pow 4 4) (pow 3 4))))
(def ptfe (wire-make 2 20 (* 2.15 (/ pi 4) (- (* 4 4) (* 3 3)))
                     stiffness stiffness "PTFE 4 x 3 mm" (vec "cores") (vec "coloured" "white")))

(body fitting (shape (subtract (box 12 12 10) (cylinder-z 2.1 12)))
  (port mouth (at (move 0 0 5)) (pins tube) (lead 4)))
(assembly printer
  (instance inlet fitting (at (move 0 -30 0)))
  (instance head fitting (at (move head-x head-y 0)))
  (wiring feed (wire tube inlet/mouth head/mouth ptfe (length 390))))

; The sliders bound reach. The rest depends on how the joints moved.
; expect-warning: moving bend not available for this make
; expect-status: wiring:printer/feed/tube/motion/bend unknown
