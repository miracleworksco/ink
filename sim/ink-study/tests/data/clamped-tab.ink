; A short cantilever tab, 4 x 4 mm, held over x < 1 (a clamp), pulled down 100 N spread over its last mm
; (x > 7, centroid 7.5). Beam theory at the clamp's edge (x = 1): M = 100 N * 6.5 mm = 650 N mm,
; sigma = M c / I = 650 * 2 / (4^4 / 12) = 60.9 MPa, over its 55 MPa allowable. At x = 3, 2 mm in (the
; support margin a study leaves out): 42.2 MPa.
(import "std")
(def rated (read-json "clamped-tab.json"))
(body tab (shape (move (box 8 4 4) 4 0 0)) (attr ratings (get rated "ratings")))
(study pull
  (shape (shape-of tab))
  (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))
  (fix clamp (- x 1))
  (load tip (force 0 0 -100N) (region (- 7 x)))
  (res 0.25))
(assembly root (instance tab tab (at)))
(require via-rating (within-ratings root))
