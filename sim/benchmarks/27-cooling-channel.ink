; Benchmark 27: cooling channel: pressure drop and conjugate heat.
;
; Task: (1) oil through a straight r = 2 bore; (2) the same bore as a U-bend
; (legs at y = +-6, bend radius 6) in a 50 x 24 x 12 aluminium block: the
; pressure drop against Hagen-Poiseuille. (3) Water through the U-bend, with
; a 10 W heater pad on the block's top face: an energy balance.
;
; Hand calc:
;   Oil (the kernel's: mu 0.1 Pa s, rho 880), Q = 2000 mm^3/s = 2e-6 m^3/s.
;   Mean speed 159.2 mm/s, Re = rho V D / mu = 5.6 (creeping-ish), entry
;   length 0.06 Re D = 1.3 mm; centreline speed 2V = 318.3 mm/s.
;   Straight: ports are the first and last mm (x < -24, x > 24), so L = 48:
;     dp = 8 mu L Q / (pi r^4) = 8 x 0.1 x 0.048 x 2e-6 / (pi 1.6e-11) = 1527.9 Pa
;   U-bend: centreline between ports 2 x 39 + pi 6 = 96.85 mm -> 3082.9 Pa.
;     Dean number Re sqrt(r / Rc) = 3.2, so the bend adds well under 1%.
;   Heat: water (rho 998, cp 4186), Q = 1000 mm^3/s (Re 318, laminar); the
;   block is otherwise adiabatic, so all 10 W leave with the water:
;     dT = P / (rho cp Q) = 10 / (998 x 4186 x 1e-6) = 2.394 K -> 22.394 C.
;   Ports are regions held at one pressure (reservoirs): creeping flow into
;   and out of the bore loses about 3 mu Q / r^3 more in all (Sampson, 75 Pa
;   for the oil), which the dp above leaves out.
;
; Pass criteria (ink flow --name ...):
;   - straight and U-bend dp within 10% of Hagen-Poiseuille;
;   - the U-bend / straight dp ratio within 3% of 96.85 / 48 = 2.018;
;   - mass conserved (port flows equal to 0.1%);
;   - energy balance within 0.5%: the flow carries out 10 W, and the
;     outlet is at 22.394 C.

(import "std")

(param r 2)             ; channel radius
(param leg 40)          ; straight leg length (x = -25 .. 15)
(param bend 6)          ; U-bend centreline radius (legs at y = +-bend)
(param q 2000)          ; mm^3/s
(param watts 10)        ; heater power, W

; ---------------------------------------------------------------- straight
(def straight (max (- (len2 y z) r) (- (abs x) 25)))

(flow straight-oil (shape straight) (fluid oil)
  (inlet in (region (+ x 24)) (flow-rate (* 1mm3/s q)))
  (outlet out (region (- 24 x)))
  (res 0.25))

; ---------------------------------------------------------------- U-bend
; Two legs along x at y = -bend (in) and y = +bend (out), joined by a half
; torus round (15, 0). Ports: the first mm of each leg (x < -24).
(def legs (max (- (len2 (- (abs y) bend) z) r) (- (abs (- x -5)) 20)))
(def turn (max (- (len2 (- (len2 (- x 15) y) bend) z) r) (- 15 x)))
(def ubend (min legs turn))
(def in-port (max (+ x 24) y))
(def out-port (max (+ x 24) (neg y)))

(flow ubend-oil (shape ubend) (fluid oil)
  (inlet in (region in-port) (flow-rate (* 1mm3/s q)))
  (outlet out (region out-port))
  (res 0.333))

; Conjugate heat: the U-bend bored through an aluminium block, a heater pad
; on top, water at 20 C. Everything else is adiabatic.
(def block (box 50 24 12))
(def pad (max (- (abs (- x 5)) 10) (- (abs y) 8) (- 5 z)))

(flow ubend-heat (shape ubend) (fluid water)
  (inlet in (region in-port) (flow-rate 1000mm3/s))
  (outlet out (region out-port))
  (heat (solid block) (material aluminum-6061) (inlet-temperature 20degC)
        (source heater (power (* 1W watts)) (region pad)))
  (res 0.5))

(body plate (shape (subtract block ubend)) (attr material "aluminum-6061") (attr color "#B8C2CC"))
