; A family of wheel hubs: a part for each member of its table in the
; families.json beside it (HUB-1.ink, HUB-2.ink, ...), its record the
; family's with the member's own over it.
(import "std")
(members spec)
(body part (shape (subtract (cylinder-z 9 5) (cylinder-z (* 0.5 (get (get spec "geometry") "bore")) 6)))
  (attr density 2.7g/cm3) (frame seat (at)))
(assembly root (instance part part) (frame seat (frame-of part seat)))
