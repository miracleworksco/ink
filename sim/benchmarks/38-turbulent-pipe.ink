; Benchmark 38: turbulent pipe flow, fed turbulent.
;
; Task: water through a straight bore 5 mm across, 8 diameters long, fed by
; a velocity inlet at 1.06 m/s: bulk Reynolds 5300, El Khoury et al.'s
; (2013) DNS case at Re_tau 180. Past Reynolds 2300 the inlet brings in
; developed pipe flow and its eddies, so the bore is turbulent from the
; inlet on: its wall friction against the DNS's.
;
; Hand calc:
;   Water (rho 998, mu 0.001 Pa s: nu 1.002 mm^2/s); Re = 1060 x 5 / 1.002
;   = 5289. The inlet's flow is its speed times its section: 1060 x 19.63
;   = 20,813 mm^3/s (the lattice's section, its faces' summed areas, 19.55
;   mm^2 at 40 cells across).
;   DNS (El Khoury et al. 2013, Re_b 5300): u_tau / U_b = 0.06832, so a
;   wall stress rho (0.06832 x 1.06)^2 = 5.234 Pa; over the lattice's wetted
;   wall (pi 5 mm x 39.5 mm, the bore between its ports) 3.248e-3 N.
;
; Pass criteria (ink flow; 40 cells across, first node y+ 4.5, no wall model):
;   - the inlet's flow within 0.5% of its speed times its section;
;   - mass conserved (port flows equal to 0.1%);
;   - u_tau / U_b from the wall force within 20% of the DNS's 0.06832
;     (the inlet's developing flow and grid resolution affect friction; docs/FLOW.md).
(import "std")
(param r 2.5)           ; bore radius, mm
(param half 20)         ; half length, mm
(param speed 1060)      ; mm/s
(def bore (max (- (len2 y z) r) (- (abs x) half)))
(flow pipe (shape bore) (fluid water) (res 0.125) (steps 40000)
  (inlet in (region (max (+ x (- half 0.25)) (- (abs y) r))) (speed (* 1mm/s speed)))
  (outlet out (region (max (- (- half 0.25) x) (- (abs y) r)))))
