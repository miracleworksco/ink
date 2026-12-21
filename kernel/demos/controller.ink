; Two controller cards. Move the second card with --param pose=1 (0..1).
; Read the eleven lengths with ink check controller.ink --name cuts.
; The two near sockets trade places. Route the loom first, then take the
; flat cable over it. Each conductor remains a separate interference target.
(import "std")
(param pose 0)
(def left (at (move -92 0 12)))
(def right (at (rot-z (+ 171 (* 18 pose))) (move (+ 85 (* 16 pose)) (- (* 26 pose) 13) (+ 12 (* 5 pose)))))
(def sink-box (move (box 36 66 28) 0 0 14))
(def plate (move (rounded-box 268 134 6 2) 0 0 -3))
(def card (extrude-z (rounded-rect-2d 46 82 3) -1.6 0))

; Common footprint in the card frame. The board top is z=0.
(fn corners (f dx dy)
  (reduce min (map (lambda (sx) (min (move f sx dy 0) (move f sx (neg dy) 0))) (vec dx (neg dx)))))
(fn mounts (f) (corners f 18 37))
(body base
  (shape (subtract plate (corners (min (cylinder-z 2.4 18) (move (cylinder-z 4.5 4) 0 0 -.4)) 126 59)))
  (attr color "#AEB6C2") (attr metallic .78) (attr roughness .38))
(body sink
  (shape (min (move (rounded-box 36 66 5 1) 0 0 2.5)
              (pattern-linear (move (rounded-box 1.8 65 24 .5) -16.5 0 16) 11 3.3 0 0)))
  (attr color "#262D38") (attr metallic .65) (attr roughness .36))
(body pcb (shape (subtract card (mounts (cylinder-z 1.7 8)))) (attr color "#0D6046") (attr roughness .4))
(fn posts (height) (mounts (extrude-z (hexagon-2d 5.5) (neg height) -1.6)))
(body short-posts (shape (posts 12)) (attr color "#C69B51") (attr metallic .86))
(body tall-posts (shape (posts (nth (get right "origin") 2))) (attr color "#C69B51") (attr metallic .86))
(body screws
  (shape (mounts (subtract (extrude-z (circle-2d 2.8) 0 1.8) (extrude-z (hexagon-2d 2.5) .6 2))))
  (attr color "#C7CBD0") (attr metallic .9) (attr roughness .26))

; JST-style five-way housings, with individual crimp cavities and latch.
(fn pin-row (f) (pattern-linear (move f 0 -5 0) 5 0 2.5 0))
(body plug
  (frame pins (axes (origin (vec 32 0 4)) (x (vec 0 1 0)) (z (vec 1 0 0))))
  (shape (subtract (min (move (rounded-box 9 15 8 .55) 17 0 4)
                        (move (rounded-box 12 14 6.6 .35) 26.8 0 4)
                        (move (rounded-box 9 6 1.6 .3) 22 0 8.2)
                        (move (rounded-box 1.7 6 1.6 .25) 25.5 0 9))
                   (pin-row (move (box 4 2 2.5) 32 0 4))
                   (pin-row (move (box 2.8 1.5 1) 29 0 7.3))))
  (attr color "#F5F2EA") (attr roughness .38))
(body socket-base
  (frame pins (axes (origin (vec 32 0 2)) (x (vec 0 1 0)) (z (vec 1 0 0))))
  (shape (subtract (move (rounded-box 17 17 4 .4) 24.3 0 2)
                   (move (box 4 13 1) 32 0 2)))
  (attr color "#EEEDE6"))
(body clamp (shape (move (rounded-box 5 15.4 1.2 .2) 28.8 0 4.6)) (attr color "#292A32"))
(assembly ffc (instance housing socket-base) (instance lock clamp))

; QFP, flash, bypass capacitors and a 2.54 mm plated header.
(fn pads (f) (pattern-linear (move f 0 -5.2 0) 14 0 .8 0))
(fn passives (f)
  (min (pattern-linear (move f -5 12 0) 6 2.5 0 0)
       (pattern-linear (move f -5 -12 0) 6 2.5 0 0)
       (pattern-linear (move f -6 32 0) 5 2.5 0 0)
       (pattern-linear (move f -6 -32 0) 5 2.5 0 0)))
(fn header (f) (pattern-linear (move f -19 -22.86 0) 19 0 2.54 0))
(fn memory (f) (min (move f 0 23 0) (move f 0 -23 0)))
(body chips
  (shape (min (subtract (move (rounded-box 14 14 2 .35) 0 0 1)
                        (move (cylinder-z .65 .6) -5 5 2))
              (memory (move (rounded-box 8 12 1.6 .3) 0 0 .8))))
  (attr color "#22262A") (attr roughness .52))
(body tin
  (shape (min (pattern-polar (pads (move (box 2 .38 .45) 8.1 0 .25)) 4)
              (memory (min (pads (move (box 1.7 .38 .4) 5 0 .2)) (pads (move (box 1.7 .38 .4) -5 0 .2))))
              (passives (min (move (box 1.3 .6 .9) 0 1.25 .45) (move (box 1.3 .6 .9) 0 -1.25 .45)))))
  (attr color "#CECED1") (attr metallic .79))
(body ceramic (shape (passives (move (box 1.28 1.9 .85) 0 0 .43))) (attr color "#BB865A"))
(body gold (shape (header (subtract (move (cylinder-z .99 .18) 0 0 .09) (cylinder-z .53 2))))
  (attr color "#EAB850") (attr metallic .81))
(assembly controller
  (instance laminate pcb) (instance fasteners screws)
  (instance processor chips) (instance solder tin) (instance capacitors ceramic) (instance header gold))
(assembly main
  (instance card controller) (instance legs short-posts)
  (instance power plug (at (move 0 -25 0))) (instance data ffc) (instance logic plug (at (move 0 25 0))))
(assembly remote
  (instance card controller) (instance legs tall-posts)
  (instance power plug) (instance data ffc (at (move 0 25 0))) (instance logic plug (at (move 0 -25 0))))
(assembly chassis
  (instance base base) (instance sink sink)
  (instance main main left) (instance remote remote right))

; Keep-outs for the fins and populated boards. Socket mouths extend beyond them.
(def card-box (move (box 46 82 12) 0 0 3))
(def fixed (min sink-box plate (place card-box left) (place card-box right)))
; The remote sockets are pinned in the opposite order in their local frame.
(fn near-port (pins) (port-at pins 4))
(fn far-port (pins) (port-at (at (rot-z 180) pins) 4))
(def colors (vec "#C82D26" "#1E2024" "#1E2024" "#1E2024" "#1E2024"))
(def power (wire-bundle (near-port (frame-of chassis/main/power pins)) (far-port (frame-of chassis/remote/power pins))
             fixed 2.5 .8 .35 8 colors))
(def flex (ribbon-cable (near-port (frame-of chassis/main/data/housing pins)) (far-port (frame-of chassis/remote/data/housing pins))
            (min fixed (cable-shape power)) 12 .48 .5 10 "#DFD6C7"))
(def logic (wire-bundle (near-port (frame-of chassis/main/logic pins)) (far-port (frame-of chassis/remote/logic pins))
             (min fixed (cable-shape power) (cable-shape flex)) 2.5 .8 .35 8 colors))
(def cuts (concat (cut-lengths power) (cut-lengths flex) (cut-lengths logic)))
(def wires (concat (cable-shapes power) (cable-shapes flex) (cable-shapes logic)))
(def jackets (concat (cable-colors power) (cable-colors flex) (cable-colors logic)))
(body (wire (index 0))
  (shape (nth wires index)) (attr color (nth jackets index)) (attr roughness .42))

(assembly root
  (instance chassis chassis)
  (for i (range (len wires)) (instance wire-$i (wire i))))
