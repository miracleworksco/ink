; The slide of cable-chain.ink, wired: a power cable, a sensor's cable and an
; air tube go from the box on the beam through the chain to the head on the
; carriage. Each is tied down beside both ends of the chain, its strain
; relief. Ink places them in the chain, hangs what is free, cuts each to
; length, and claims what the makers ask: that they fit, how full the chain
; is, and that none bends too tight as it rolls.
(import "std")
(import "cable-chain.ink" as slide)
(t-span 0 4s)

; What goes through, by its maker's page: outside diameter mm, g/m, and the
; tightest it may bend while it moves. How stiff is not published: worked out
; for strands of 0.1 mm and a jacket of 100 MPa.
(fn chain-cable (od weight mm2 strands moving name color)
  (let ((s (stranded-wire strands 0.1 od 100 1.2 3)))
    (wire-make (* 0.5 od) (* 3 od) weight (nth s 3) (nth s 4) name (vec "cores" "+" "-") (vec "mm2" mm2) (vec "moving-bend" moving) (coloured color))))
; igus chainflex CF9, 5 x its diameter moving and 3 x lying still (09/2020):
; https://treotham.com.au/media/catalog/PDFs/Chainflex/1.3.1.CF9.pdf
(def power (chain-cable 5.0 26 0.5 128 25 "igus CF9.05.02 2x0.5" "black"))
(def sensor (chain-cable 4.5 18 0.25 64 22.5 "igus CF9.02.02 2x0.25" "grey"))
; Festo PUN-H-4x0,75, 16 mm at full flow and 8 mm at the least; 52 Shore D
; polyurethane, taken as 120 MPa:
; https://ftp.festo.com/public/PNEUMATIC/SOFTWARE_SERVICE/DataSheet/EN_GB/8048671.pdf
(def stiff (* 120 (/ pi 64) (- (pow 4 4) (pow 2.6 4))))
(def air (wire-make 2 8 8.5 stiff stiff "Festo PUN-H-4x0,75" (vec "cores") (vec "moving-bend" 16) (coloured "blue")))

; A box with a gland for each. X is the way they leave. In a cable's gland are its contacts, metal.
(fn case (x) (move (box 40 40 30) x 0 0))
(def contacts (select (- (min (len2 (+ y 14) z) (len2 y z)) 3) 1 0))
(body box-on-beam (shape (case -20))
  (port power (axes (origin 0 -14 0) (x 0 1 0) (z 1 0 0)) (pins + -) (pitch 2) (lead 5) (gives (+ -) 24V 2A (trip 2A)) (limit 2A 30V))
  (port sensor (axes (origin 0 0 0) (x 0 1 0) (z 1 0 0)) (pins + -) (pitch 2) (lead 5))
  (port air (axes (origin 0 14 0) (x 0 1 0) (z 1 0 0)) (lead 8))
  (attr color (vec .2 .22 .25)) (attr metallic contacts) (attr roughness .5) (attr density 1.2g/cm3))
(body head (shape (case -20))
  (port power (axes (origin 0 -14 0) (x 0 1 0) (z 1 0 0)) (pins + -) (pitch 2) (lead 5) (takes (+ -) 24V 1A) (limit 2A 30V))
  (port sensor (axes (origin 0 0 0) (x 0 1 0) (z 1 0 0)) (pins + -) (pitch 2) (lead 5))
  (port air (axes (origin 0 14 0) (x 0 1 0) (z 1 0 0)) (lead 8))
  (attr color (vec .2 .22 .25)) (attr metallic contacts) (attr roughness .5) (attr density 1.2g/cm3))
(body tie-mount (shape tie-mount-shape) (hold clip (at) (grip 9.2) (face 4.6) (wide 9.2) (tie 1.2))
  (attr color (vec .62 .62 .59)) (attr density 1.14g/cm3))
; The carriage with a longer arm: the head hangs under it, behind the chain.
(body carriage
  (shape (min (shape-of slide.carriage) (box-bounds -190 -44 -66 -20 41 48)))
  (attr color (vec .85 .42 .12)) (attr roughness .5) (attr density 2.7g/cm3)
  (frame seat (at (rot-x 180) (move -20 -41.5 41))))

(assembly (axis (travel 0))
  (instance beam slide.beam)
  (instance carriage carriage (at) (slide x travel) (limits -100 200))
  (instance fixed-end slide.socket-end (frame-of beam seat) mount)
  (instance moving-end slide.pin-end (frame-of carriage seat) mount)
  (drive chain (cable-chain slide.link 18) (clamp fixed-end chain) (clamp moving-end chain))
  (instance supply box-on-beam (at (move -140 -41.5 -22)))
  (instance head head (at (move (+ travel -140) -41.5 26)))
  (instance relief-a tie-mount (axes (origin -70 -41.5 -37) (x 0 1 0) (z 1 0 0)))
  (instance relief-b tie-mount (axes (origin (+ travel -70) -41.5 41) (x 0 -1 0) (z 1 0 0)))
  (wiring loom (clearance 0.5)
    (way through relief-a chain relief-b)
    (wire power supply/power head/power power through)
    (wire sensor supply/sensor head/sensor sensor through)
    (wire air supply/air head/air air through)))
(assembly root (instance axis (axis (* -100 (cos (* pi (/ t 2s)))))))
