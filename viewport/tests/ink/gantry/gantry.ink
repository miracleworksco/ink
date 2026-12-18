; A gantry's corner as a printer's frame is drawn: the design's own plates (an
; aluminium tool plate, two printed ends) and spacer, and bought parts from files
; beside it and beyond: a stepper sold whole and turning, standard screws in its
; taps, and a bearing.
(import "std")
(import "STEPPER-1.ink" as motor)
(import "M3x8.ink" as s3)
(import "../products/BEARING-1.ink" as b5)
(import "custom.ink" as custom)
(t-span 0 2s)
(body toolplate (shape (box 60 40 6)) (attr material "aluminum-6061"))
(body end-left (shape (box 20 40 30)) (attr material "petg"))
(body end-right (shape (box 20 40 30)) (attr material "petg"))
(assembly xy
  (instance motorB (motor.drive (* 90 (/ t 1s))))
  (for i (range 4) (instance motor-screwB-$i s3.part (at (along-thread 4 0.5) (frame-of motorB tap-$i)) seat))
  (instance bearing b5.bearing (at (move 60 0 0))))
(assembly root
  (instance toolplate toolplate (at (move 0 0 60)))
  (instance end-left end-left (at (move -60 0 0)))
  (instance end-right end-right (at (move 60 0 0)))
  (instance spacer custom.spacer-5 (at (move 0 60 0)))
  (instance xy xy (at (move 0 0 100))))
