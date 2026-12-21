; A T-shaped part: a 4 x 4 arm (x 0..10) out of a 10 x 10 x 4 block (x -4..0), sharp inside corners where
; they meet. The block held on its back face (x < -3), 100 N down at the arm's tip (x > 9). Beam theory at
; the arm's root (x = 0): M = 100 * 9.5 = 950 N mm, sigma = 950 * 2 / 21.33 = 89 MPa, times a sharp
; corner's Kt (unbounded elastically; at least 2 for any real small round).
(import "std")
(def rated (read-json "sharp-tee.json"))
(body t (shape (min (move (box 10 4 4) 5 0 0) (move (box 4 10 10) -2 0 0))) (attr ratings (get rated "ratings")))
(study pull
  (shape (shape-of t))
  (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))
  (fix back (+ x 3))
  (load tip (force 0 0 -100N) (region (- 9 x)))
  (res 0.25))
(assembly root (instance t t (at)))
(require via-rating (within-ratings root))
