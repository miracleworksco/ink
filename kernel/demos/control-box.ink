; A control box, wired: mains to a supply, 24 V to a board, the board to a motor. Three tie
; mounts on the plate hold the wires; each stretch between them hangs and rests by itself.
; Move a mount and only its stretches change. The cut list: ink bom control-box.ink
(import "std")
(def RED "#C42A1E") (def BLACK "#1C1D20") (def BROWN "#6B3A1E") (def BLUE "#1F4FB5") (def EARTH "#3F8F2E") (def GREEN "#1E8C4A")

; ---- the box: a plate, a supply, a board, a motor and the mains gland ----
(def plate (box-bounds -160 120 -105 100 -3 0))
(def supply (box-bounds -140 -40 30 90 0 30))
(def board (min (box-bounds 30 110 0 60 8 9.6) (box-bounds 36 50 0 9 9.6 18) (box-bounds 67 81 0 6 9.6 18)))
(def posts (at-frames (cylinder-z 3 8) (map (lambda (p) (at (move (nth p 0) (nth p 1) 4))) (vec (vec 34 14) (vec 106 5) (vec 34 56) (vec 106 56)))))
(def motor (min (box-bounds -111 -69 -95 -53 0 42) (box-bounds -98 -82 -53 -47 25 35)))
(def gland (box-bounds -152 -128 -100 -80 0 24))
(def box-parts (min plate supply board posts motor gland))

; ---- terminals: a name, where the wire enters and the way it leaves, 3 mm straight. On bought parts these are the part's own frames ----
(fn down (name x0 y0 z0) (terminal name (axes (origin x0 y0 z0) (x 1 0 0) (z 0 -1 0)) 3))
(fn up (name x0 y0 z0) (terminal name (axes (origin x0 y0 z0) (x 1 0 0) (z 0 1 0)) 3))
(def SUPPLY (map (lambda (n k) (down n (+ -130 (* 9.5 k)) 30 15)) (vec "supply L" "supply N" "supply PE" "supply V-" "supply V+") (range 5)))
(def POWER (map (lambda (n k) (down n (+ 40 (* 5 k)) 0 14)) (vec "board GND" "board 24V") (range 2)))
(def BOARD (map (lambda (n k) (down n (+ 70 (* 2.5 k)) 0 14)) (vec "board A+" "board A-" "board B+" "board B-") (range 4)))
(def MOTOR (map (lambda (n k) (up n (- -86.25 (* 2.5 k)) -47 30)) (vec "motor A+" "motor A-" "motor B+" "motor B-") (range 4)))
(def GLAND (map (lambda (n k) (up n (+ -146 (* 6 k)) -80 12)) (vec "mains L" "mains N" "mains PE") (range 3)))

; ---- holds: tie mounts on the plate, z along the wires, y off the plate ----
(fn mount (px py dx dy opts ...) (tie-mount (axes (origin px py 0) (x (neg dy) dx 0) (z dx dy 0)) opts))
(def ENTRY (mount -128 -20 0 1 (called "entry")))
(def FOUR (vec "m-1" "m-2" "m-3" "m-4"))
(def GUTTER (map (lambda (px n) (mount px -30 1 0 (called n) (rows (vec "0V" "24V") (vec FOUR)))) (vec -50 5) (vec "gutter 1" "gutter 2")))

; ---- wires: from, to, what of, then its way, in order ----
(fn wire (name color a b make way ...) (loose-wire a b make (called name) (coloured color) way))
(def loom (settle-wires (vec
    (wire "L"   BROWN (nth GLAND 0) (nth SUPPLY 0) (pvc-wire 16) (spare 4) ENTRY (spare 4))
    (wire "N"   BLUE  (nth GLAND 1) (nth SUPPLY 1) (pvc-wire 16) (spare 4) ENTRY (spare 4))
    (wire "PE"  EARTH (nth GLAND 2) (nth SUPPLY 2) (pvc-wire 16) (spare 6) ENTRY (spare 6))
    (wire "0V"  BLACK (nth SUPPLY 3) (nth POWER 0) (pvc-wire 18) (spare 4) GUTTER (spare 4))
    (wire "24V" RED   (nth SUPPLY 4) (nth POWER 1) (pvc-wire 18) (spare 4) GUTTER (spare 4))
    (map (lambda (name color k) (wire name color (nth BOARD k) (nth MOTOR k) (fep-wire 24) (spare 5) (nth GUTTER 1) (nth GUTTER 0) (spare 5)))
      FOUR (vec BLACK GREEN RED BLUE) (range 4)))
  box-parts))

(body plate (shape plate) (attr color "#AEB6C2") (attr metallic 0.8) (attr roughness 0.4))
(body supply (shape supply) (attr color "#C9CDD2") (attr metallic 0.7) (attr roughness 0.45))
(body board (shape (min board posts)) (attr color "#0D6046") (attr roughness 0.5))
(body motor (shape motor) (attr color "#2A2D33") (attr roughness 0.5))
(body gland (shape gland) (attr color "#1B1D21") (attr roughness 0.6))
(assembly root (instance plate plate) (instance supply supply) (instance board board) (instance motor motor) (instance gland gland)
  (harness wiring loom))
