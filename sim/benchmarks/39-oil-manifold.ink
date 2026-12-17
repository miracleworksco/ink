; Benchmark 39: an oil manifold's split, driven by pressure, against an
; independent finite-volume solve.
;
; Task: the example manifold (examples/manifold.ink: a supply pipe of radius
; 2.5 along x feeding branches of radius 1.2, 1.6 and 2 along y) carrying
; oil, its supply held at 2000 Pa and its three outlets at 0. How much
; flows, and how does it split?
;
; Reference: OpenFOAM v2412 icoFoam (laminar, transient run to steady),
; static pressure 2000 Pa at x = -1.5 (the inlet region's surface), 0 at
; y = 19.5 (the outlets'), velocity normal at the inlet
; (pressureInletOutletVelocity), zero gradient at the outlets; the same
; geometry from exact CAD, on snappyHexMesh hex meshes of 0.2, 0.14 and
; 0.1 mm cells (160 k, 470 k, 1.29 M cells), each steady to 1e-6:
;
;   mm^3/s     0.2 mm   0.14 mm   0.1 mm
;   total      5713.0   5710.9    5713.4
;   out1        717.3    717.1     697.3
;   out2       1702.6   1702.4    1716.7
;   out3       3293.1   3291.5    3299.4
;
; The 0.1 mm mesh snapped branch 1's section 1.9% under its area (0.2 and
; 0.14 mm: 0.8% and 0.4%), so its out1 reads low; the reference is the
; range over the three meshes.
;
; Checks the reference passed, on the 0.2 and 0.1 mm meshes:
;   - Hagen-Poiseuille: each straight run's pressure gradient against
;     4 mu u_max / R^2 from its own centreline speed, within 0.4% on the
;     supply and 2.3% on the branches (branch 1, 6 cells per radius at
;     0.2 mm, the most);
;   - momentum: on the 0.2 mm mesh each run's pressure force against its
;     wall shear (supply x = 0..8, branches y = 6..18) within 0.2%, 1.2%
;     (branch 1), 0.2% and 0.2%; started from rest it settles to the same
;     5713.0.
; Steady simpleFoam and pimpleFoam cases, set up as this one, fail both
; checks along x (the supply pipe 24% too resistant for its own profile,
; its momentum 20% unbalanced, the total 5141; a straight pipe along x 20%
; short of Hagen-Poiseuille, along y and z exact), cause not found; they
; are not the reference. By hand (a Hagen-Poiseuille network, the branches
; from the supply's axis or from its wall, no junction losses): 5421 to
; 5754.
;
; Pass criteria (benchmarks/run.sh, ink flow at 4 placements):
;   - each of the four port flows' band holds the reference's whole range;
;   - mass conserved (the port flows sum to 0.1% of the supply's).

(import "std")

(param r-main 2.5)
(param r1 1.2) (param r2 1.6) (param r3 2.0)

(def main-pipe (max (- (len2 y z) r-main) (- (abs (- x 20)) 22)))    ; x from -2 to 42
(fn branch (x0 r) (max (- (len2 (- x x0) z) r) (- y 20) (neg y)))     ; along +y, 20 long
(def channels (min main-pipe (branch 10 r1) (branch 22 r2) (branch 34 r3)))

(flow split (shape channels) (fluid oil)
  (inlet feed (region (+ x 1.5)) (pressure 2000Pa))
  (outlet out1 (region (max (- 19.5 y) (- (abs (- x 10)) 3))))
  (outlet out2 (region (max (- 19.5 y) (- (abs (- x 22)) 3))))
  (outlet out3 (region (max (- 19.5 y) (- (abs (- x 34)) 3))))
  (res 0.2))
