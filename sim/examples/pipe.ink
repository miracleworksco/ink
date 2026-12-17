; Oil pumped through a bore 4 mm across at 2 mL/s. What pressure does it
; take? By hand (Hagen-Poiseuille; oil's viscosity mu 0.1 Pa s, Reynolds 6):
; between the ports, 19 mm apart (each meets the flow at its region's edge,
; x = -9.5 and 9.5),
;   pressure drop  8 mu L Q / (pi r^4) = 8 x 0.1 x 19 x 2000 / (pi x 2^4) = 605 Pa
; ink flow examples/pipe.ink: about 612 Pa, with a band of +-6% from the
; runs that measure it.
(import "std")

(def bore (max (- (len2 y z) 2) (- (abs x) 10)))   ; radius 2, x from -10 to 10
(body block (shape (subtract (box 20 8 8) bore)))

(flow feed (shape bore) (fluid oil)                 ; the fluid is where the shape is negative
  (inlet in (region (+ x 9.5)) (flow-rate 2000mm3/s))   ; mm^3/s, in at x = -10
  (outlet out (region (- 9.5 x)))                  ; out at x = 10, held at 0
  (res 0.25))                                      ; cells of 0.25 mm: 8 across the radius
