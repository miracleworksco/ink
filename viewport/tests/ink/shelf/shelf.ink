; Catalog parts placed: a block twice, a screw on one block's tap, and a
; plate of the design's own. shelf.json beside it is not read: it names
; nothing here.
(import "std")
(import "PX-100.ink" as px)
(import "S-7.ink" as s)
(def notes (read-json "notes.json"))
(body plate (shape (box 60 30 2)))
(assembly root
  (instance plate plate)
  (instance left px.block (at (move -15 0 6)))
  (instance right px.block (at (move 15 0 6)))
  (instance screw s.screw (frame-of left tap-0)))
