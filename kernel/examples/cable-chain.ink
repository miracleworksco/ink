; A cable chain on a linear axis: a carriage runs 400 mm along a beam, and
; the chain that carries its cables rolls out and back beside it. The chain
; is one (drive ...) between two clamps, the fixed end in the middle of the
; travel: its links, each hinged on the next at every pose, and the claims
; that it has enough of them (closure) and bends no tighter than they let it
; (bend). Too few, and closure says how many the motion takes.
(import "std")
(t-span 0 4s)

; One link, 20 mm from hinge to hinge: x along the chain, y across, the
; bend's inside +z. The plates at its near end are inside the ones at its far
; end, with a pin each; two bars close the channel, 18 x 10 mm.
(def PITCH 20)
(def inner (vec 9 10.5)) (def outer (vec 10.6 12))                ; the plates, mm out from the middle
(fn plate (outline at) (warp (extrude-z outline (nth at 0) (nth at 1)) x z (abs y)))
(fn eye (x0 x1) (min (move (circle-2d 7) x0 0 0) (move (rect-2d (- x1 x0) 14) (* 0.5 (+ x0 x1)) 0 0)))
(fn pin (r at) (plate (move (circle-2d r) at 0 0) (vec 9 13)))
(def dark (vec .13 .13 .14))
(body link
  (shape (min (plate (eye 0 13) inner) (max (pin 3 0) (- (abs y) 11.8))
              (subtract (plate (eye PITCH 7.6) outer) (pin 3.1 PITCH))
              (symmetric-z (move (box 5.4 24 2) 10.3 0 6))))
  (attr color dark) (attr roughness .45) (attr density 1.14g/cm3)
  (attr bend-radius 28)                                             ; the least its hinges' line may bend to
  (attr cable-chain (data width 18 inside 5 outside 5 cable 8))     ; the room in it, for what it carries
  (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move PITCH 0 0))))

; What holds an end: two cheeks and a foot. The first link's pins are in the
; one with holes, the last link's holes on the one with pins.
(fn bracket (at) (min (plate (eye 0 -32) at) (move (box 22 24 3) -21 0 -6.5)))
(body socket-end (shape (subtract (bracket outer) (pin 3.1 0))) (attr color dark) (attr roughness .45) (attr density 1.14g/cm3)
  (frame mount (at (rot-x 180) (move -20 0 -8))) (frame chain (at (rot-x 90))))
(body pin-end (shape (min (bracket inner) (max (pin 3 0) (- (abs y) 11.8)))) (attr color dark) (attr roughness .45) (attr density 1.14g/cm3)
  (frame mount (at (rot-x 180) (move -20 0 -8))) (frame chain (at (rot-x 90))))

; The axis: a beam, the tray the chain lies in beside it, and a carriage with
; an arm out over the tray. The two seats are what stands 2 x 31 mm apart.
(body beam
  (shape (subtract (min (box-bounds -300 300 -20 20 -40 0) (box-bounds -300 300 -66 -20 -40 -37) (box-bounds -300 300 -66 -63 -40 -28))
                   (symmetric-y (box-bounds -301 301 16 21 -24 -16))))
  (attr color (vec .72 .74 .77)) (attr metallic .7) (attr roughness .4) (attr density 2.7g/cm3)
  (frame seat (at (move -20 -41.5 -37))))
(body carriage
  (shape (min (box-bounds -45 45 -28 28 0.2 24) (box-bounds -45 5 -56 -27 41 48) (box-bounds -45 5 -27 0 24 48)))
  (attr color (vec .85 .42 .12)) (attr roughness .5) (attr density 2.7g/cm3)
  (frame seat (at (rot-x 180) (move -20 -41.5 41))))

(assembly (axis (travel 0))
  (instance beam beam)
  (instance carriage carriage (at) (slide x travel) (limits -200 200))
  (instance fixed-end socket-end (frame-of beam seat) mount)
  (instance moving-end pin-end (frame-of carriage seat) mount)
  (drive chain (cable-chain link 18) (clamp fixed-end chain) (clamp moving-end chain)))
(assembly root (instance axis (axis (* -200 (cos (* pi (/ t 2s)))))))
