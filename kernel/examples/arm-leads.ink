; Six loops across five moving joints of a bus-servo arm. Only
; the clamps and free spans are shown. The lead to the elbow crosses
; both yaw and shoulder. The cuts are design choices.
(import "std")
(param yaw 0 (limits -110 110))
(param shoulder 0 (limits -30 110))
(param elbow 0 (limits -110 110))
(param pitch 0 (limits -105 90))
(param roll 0 (limits -75 75))

; Three slipping 22 AWG PVC cores, 1.7 mm across each, as one rod.
; 5.2 mm is a design constraint. No moving bend rating is known.
(def lead (wire-make 1.83 5.2 16.5 216 216 "Servo lead"
             (vec "cores" "return" "supply" "data") (vec "coloured" "orange")))
(body clamp (shape (box-bounds -4 4 -3 3 -4 0))
  (port p (at) (pins return supply data) (pitch 2) (lead 4)))
; The joint turns about its local z. Both ends leave behind it.
(fn behind (u v w) (at (rot-x 180) (move u v w)))
(assembly tool
  (instance cheek clamp (behind 29 7.1 -38)))
(assembly wrist
  (instance cheek clamp (behind 25 7.1 -38))
  (instance plug clamp (at (behind -13.3 -5 -37) (rot-y 90) (move 90 0 6)))
  (instance tool tool (at (rot-z roll) (rot-y 90) (move 90 0 6))))
(assembly forearm
  (instance cheek clamp (behind 29 -7.1 -38))
  (instance plug clamp (behind (- 120 13.3) -5 (- 6 37)))
  (instance wrist wrist (at (rot-z (neg pitch)) (move 120 0 6))))
(assembly upper
  (instance cheek clamp (behind 29 7.1 -38))
  (instance plug clamp (behind (- 130 13.3) -5 (- 6 37)))
  (instance forearm forearm (at (rot-z (neg elbow)) (move 130 0 6))))
(assembly turret
  (instance rear clamp (behind 29 -7.1 -38))
  (instance front clamp (behind 29 7.1 -38))
  (instance post clamp (at (behind -5 19 -37) (rot-x -90) (move 0 22 45)))
  (instance upper upper (at (rot-z (neg shoulder)) (rot-x -90) (move 0 22 45))))
(assembly arm
  (instance plug clamp (behind -13.3 -5 -37))
  (instance cradle clamp (behind -27 -20 -38))
  (instance turret turret (at (rot-z yaw)))
  (wiring loom
    (wire yaw-lead plug/p turret/rear/p lead (stretch 70))
    (wire past-yaw cradle/p turret/front/p lead (stretch 95))
    (wire shoulder-lead turret/post/p turret/upper/cheek/p lead (stretch 85))
    (wire elbow-lead turret/upper/plug/p turret/upper/forearm/cheek/p lead (stretch 75))
    (wire pitch-lead turret/upper/forearm/plug/p turret/upper/forearm/wrist/cheek/p lead (stretch 80))
    (wire roll-lead turret/upper/forearm/wrist/plug/p turret/upper/forearm/wrist/tool/cheek/p lead (stretch 70))))

; What a lead ends on is not drawn: whether it is connected is not settled.
; expect-warning: which is not said to be metal there
; expect-status: wiring:arm/loom/ends unknown
; The sliders bound reach. The rest depends on how the joints moved.
; expect-warning: moving bend not available for this make
; expect-status: wiring:arm/loom/yaw-lead/motion/bend unknown
; expect-status: wiring:arm/loom/past-yaw/motion/bend unknown
; expect-status: wiring:arm/loom/shoulder-lead/motion/bend unknown
; expect-status: wiring:arm/loom/elbow-lead/motion/bend unknown
; expect-status: wiring:arm/loom/pitch-lead/motion/bend unknown
; expect-status: wiring:arm/loom/roll-lead/motion/bend unknown
