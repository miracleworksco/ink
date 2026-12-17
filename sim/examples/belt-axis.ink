; The smallest machine: a belt axis (docs/START.md). A stepper turns a 20-tooth GT2
; pulley, the belt runs round an idler of the same size and is clamped to a 500 g
; carriage, which slides 300 mm out and back every 4 s. Self-contained: the motor is a
; stand-in with a catalog motor's frames (mount, shaft), a NEMA 17's envelope whose rotor
; gives at most 400 N mm. A parts catalog's motor swaps in for it (docs/START.md).
; By hand: the carriage peaks at 150 mm x (90 deg/s)^2 = 0.37 m/s2, 0.19 N on the belt,
; 1.18 N mm on the pulley's 6.37 mm radius.
(import "std")
(gravity 0 0 -9.81m/s2)
(t-span 0 4s)
(def r 6.366)                        ; a 20-tooth GT2 pulley's pitch radius, mm
(def L 400)                          ; motor to idler, mm
(def bz 18.5)                        ; the belt's height: the pulley's middle, 5 mm under the shaft's end
(def t0 20N)                         ; the belt's pretension
(def travel (* 150 (- 1 (cos (* 90deg/s t)))))   ; the carriage: 300 mm out and back in 4 s, again and again
(def turned (* (/ travel r) 1rad))        ; the motor's angle that moves it there

; The stand-in motor: its mount face at z = 0, its shaft's end 23.5 mm above it.
(body housing (shape (subtract (move (box 42.3 42.3 39.3) 0 0 -19.65) (cylinder-z 3 100)))
  (attr mass 280g) (frame mount (at)))
(body rotor (shape (move (cylinder-z 2.5 61.5) 0 0 -7.25)) (attr material "steel")
  (frame shaft (at (move 0 0 23.5))))
(assembly (drive (angle 0))
  (instance housing housing)
  (instance rotor rotor (at) (turn z angle) (effort-limits -400N*mm 400N*mm))
  (frame mount (frame-of housing mount))
  (frame shaft (frame-of rotor shaft)))

(body pulley (shape (subtract (move (cylinder-z r 6) 0 0 -5) (cylinder-z 2.5 30))) (attr material "aluminum-6061"))
(body idler (shape (subtract (cylinder-z r 6) (cylinder-z 1.5 10))) (attr material "aluminum-6061"))
(body carriage (shape (box 60 40 30)) (attr mass 500g))
(assembly (axis (a 0deg))
  (instance motor (drive a))
  (instance p pulley (frame-of motor shaft))                        ; on the shaft: the motor turns it
  (instance i idler (at (move L 0 bz)) (turn z a))                  ; the same size: it turns as the motor does
  (instance c carriage (at (move 50 (- r) bz)) (slide x (* r (/ a 1rad))))   ; clamped to the run a +z turn moves +x
  ; the belt, a span at a time: pulley to carriage, carriage to idler, and back from the idler to the pulley
  (relate p c (belt-span (vec (vec 0 (- r) bz) (vec (+ 50 (* r (/ a 1rad))) (- r) bz)) t0 0.95))
  (relate c i (belt-span (vec (vec (+ 50 (* r (/ a 1rad))) (- r) bz) (vec L (- r) bz)) t0 0.95))
  (relate i p (belt-span (vec (vec L r bz) (vec 0 r bz)) t0 0.95)))
(assembly root (instance x (axis turned)))
