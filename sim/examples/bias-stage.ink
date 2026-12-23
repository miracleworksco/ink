; The bias field of a nitrogen-vacancy magnetometer: two N52 disc magnets on one axis hold the
; field, and a Helmholtz pair round them trims it. The diamond sits in the middle.
; ink magnetics examples/bias-stage.ink: the field over the diamond, and the forces;
; add --out field.png for a picture.
(import "std")

(def gap 60)                                 ; between the magnets' near faces, mm
(def bias-current 0.5)                       ; the coils' current, A

(body disc (shape (cylinder-z 10 5)) (attr density 7.5g/cm3)
  (attr magnetic (permanent-magnet (cylinder 10mm 5mm) (remanence 1.45))))
(def winding (subtract (cylinder-z 42 4) (cylinder-z 38 5)))
(body coils (shape (min (move winding 0 0 20) (move winding 0 0 -20)))
  (attr magnetic (current-coil (helmholtz 40mm) (turns 100) (current bias-current))))
(body diamond (shape (box 2 2 0.5)) (frame centre (at)))

(assembly root
  (instance low disc (at (move 0 0 (- 0 (/ gap 2) 2.5))))
  (instance high disc (at (move 0 0 (+ (/ gap 2) 2.5))))
  (instance coils coils (at))
  (instance diamond diamond (at)))

(magnetics bias (region (sphere 1mm) (frame-of root/diamond centre)))   ; 2 mm across

(require strong-enough (min-flux-density bias > 0.010))     ; tesla
(require even-enough (flux-variation bias < 0.01))          ; largest less least, over the mean
(require on-axis (flux-tilt bias < 0.5deg))
(require magnets-hold (magnetic-force bias < 1N (of root/high)))
