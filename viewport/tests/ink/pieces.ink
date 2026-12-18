; One body, a union of more pieces than a box's mask has bits (40 balls
; in a grid and a plate), one of them a plate cut by a step of the union
; itself (the first two balls' own union): compiled.rs `owners` and
; `indexed` (a car's underbody can be such a union, of 850).
(import "std")
(def first-two (min (sphere 1.4) (move (sphere 1.4) 3 0 0)))
(def plate (max (move (box 8 6 1) 1.5 0 -1) (- first-two)))
(body row (shape (min first-two (move (sphere 1.4) 6 0 0) (move (sphere 1.4) 9 0 0) (move (sphere 1.4) 12 0 0) (move (sphere 1.4) 15 0 0) (move (sphere 1.4) 18 0 0) (move (sphere 1.4) 21 0 0) (move (sphere 1.4) 0 3 0) (move (sphere 1.4) 3 3 0) (move (sphere 1.4) 6 3 0) (move (sphere 1.4) 9 3 0) (move (sphere 1.4) 12 3 0) (move (sphere 1.4) 15 3 0) (move (sphere 1.4) 18 3 0) (move (sphere 1.4) 21 3 0) (move (sphere 1.4) 0 6 0) (move (sphere 1.4) 3 6 0) (move (sphere 1.4) 6 6 0) (move (sphere 1.4) 9 6 0) (move (sphere 1.4) 12 6 0) (move (sphere 1.4) 15 6 0) (move (sphere 1.4) 18 6 0) (move (sphere 1.4) 21 6 0) (move (sphere 1.4) 0 9 0) (move (sphere 1.4) 3 9 0) (move (sphere 1.4) 6 9 0) (move (sphere 1.4) 9 9 0) (move (sphere 1.4) 12 9 0) (move (sphere 1.4) 15 9 0) (move (sphere 1.4) 18 9 0) (move (sphere 1.4) 21 9 0) (move (sphere 1.4) 0 12 0) (move (sphere 1.4) 3 12 0) (move (sphere 1.4) 6 12 0) (move (sphere 1.4) 9 12 0) (move (sphere 1.4) 12 12 0) (move (sphere 1.4) 15 12 0) (move (sphere 1.4) 18 12 0) (move (sphere 1.4) 21 12 0) plate)) (attr color "#88AACC"))
