; A control box, wired: mains to a supply, 24 V to a board, the board to a motor. Tie mounts on the plate hold the
; wires; each stretch between them hangs and rests by itself. Move a mount and only its stretches change.
; Every pin and what it does: ink inspect control-box.ink --ports. The cut list: ink bom control-box.ink
; ink require control-box.ink --plain looks for faults in the volts, the amps and the earth. It proves none of it safe:
; someone who knows mains wiring must go through it before it has power.
(import "std")

; ---- the parts, each with its pins: a port's z is the way a wire leaves, its x runs along the row ----
; What a wire ends on is metal: a row of terminals, as it is looked at.
(fn terminals (row) (select row 1 0))
(body plate (shape (box-bounds -160 120 -105 100 -3 0)) (attr color "#AEB6C2") (attr metallic 0.8) (attr roughness 0.4))
(body inlet (shape (box-bounds -152 -128 -100 -80 0 24)) (attr color "#1B1D21") (attr roughness 0.6)
  (attr metallic (terminals (box-bounds -149 -131 -82 -79 9 15)))
  (port mains (at (rot-x -90) (move -140 -80 12)) (pins l n pe) (pitch 6) (lead 3) (limit 16A 400V)
    (gives (l n) 230V 10A ac (trip 14A)) (earth pe origin)))
(body supply (shape (box-bounds -140 -40 30 90 0 30)) (attr color "#C9CDD2") (attr metallic 0.7) (attr roughness 0.45)
  (port in (at (rot-x 90) (move -120.5 30 15)) (pins l n pe) (pitch 9.5) (lead 3) (limit 16A 300V)
    (takes (l n) (range 100V 240V) 1.2A ac) (earth pe))
  (port out (at (rot-x 90) (move -96.75 30 15)) (pins - +) (pitch 9.5) (lead 3) (limit 16A 300V)
    (gives (+ -) 24V 4A (trip 6A) (when (powered in/l in/n)))))
(def board-shape (min (box-bounds 30 110 0 60 8 9.6) (box-bounds 36 50 0 9 9.6 18) (box-bounds 67 81 0 6 9.6 18)
  (at-frames (cylinder-z 3 8) (map (lambda (p) (at (move (nth p 0) (nth p 1) 4))) (vec (vec 34 14) (vec 106 5) (vec 34 56) (vec 106 56))))))
(body board (shape board-shape) (attr color "#0D6046") (attr roughness 0.5)
  (attr metallic (terminals (min (box-bounds 38 48 -1 2 11 17) (box-bounds 68 80 -1 2 11 17))))
  (port power (at (rot-x 90) (move 42.5 0 14)) (pins - +) (pitch 5) (lead 3) (limit 12A 300V)
    (takes (+ -) 24V 2A))
  (port motor (at (rot-x 90) (move 73.75 0 14)) (pins a+ a- b+ b-) (pitch 2.5) (lead 3) (limit 3A 250V)
    (gives (a+ a-) 24V 1.5A (trip 2A) (when (powered power/+ power/-))) (gives (b+ b-) 24V 1.5A (trip 2A) (when (powered power/+ power/-)))))
(body motor (shape (min (box-bounds -111 -69 -95 -53 0 42) (box-bounds -98 -82 -53 -47 25 35))) (attr color "#2A2D33") (attr roughness 0.5)
  (attr metallic (terminals (box-bounds -96 -84 -49 -46 27 33)))
  (port coils (at (rot-z 180) (rot-x -90) (move -90 -47 30)) (pins a+ a- b+ b-) (pitch 2.5) (lead 3) (limit 3A 250V)
    (takes (a+ a-) 1.2A either-way) (takes (b+ b-) 1.2A either-way)))
(body mount (shape tie-mount-shape) (attr color "#9E9E96") (attr roughness 0.5) (attr process "buy") (attr description "adhesive cable tie mount, 19 x 19 mm")
  (hold clip (at) (grip 9.2) (face 4.6) (wide 9.2) (tie 1.2)))

(assembly root
  (instance plate plate) (instance inlet inlet) (instance supply supply) (instance board board) (instance motor motor)
  (instance entry mount (axes (origin -128 -20 0) (x -1 0 0) (z 0 1 0)))
  (for k (range 2) (instance gutter-$k mount (axes (origin (- 5 (* 55 k)) -30 0) (x 0 1 0) (z 1 0 0))))
  (wiring loom
    (set board/motor 1.2A)
    (wire L  inlet/mains/l  supply/in/l  (pvc-wire 16 "brown") entry)
    (wire N  inlet/mains/n  supply/in/n  (pvc-wire 16 "blue") entry)
    (wire PE inlet/mains/pe supply/in/pe (pvc-wire 16 "green-yellow") entry)
    (wire "0V"  supply/out/- board/power/- (pvc-wire 18 "black") gutter-1 gutter-0)
    (wire "24V" supply/out/+ board/power/+ (pvc-wire 18 "red") gutter-1 gutter-0)
    (wire A+ board/motor/a+ motor/coils/a+ (fep-wire 24 "black") gutter-0 gutter-1)
    (wire A- board/motor/a- motor/coils/a- (fep-wire 24 "green") gutter-0 gutter-1)
    (wire B+ board/motor/b+ motor/coils/b+ (fep-wire 24 "red") gutter-0 gutter-1)
    (wire B- board/motor/b- motor/coils/b- (fep-wire 24 "blue") gutter-0 gutter-1)))
(require bonded (earthed root/supply))
