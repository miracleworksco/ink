; A catalog product holding another: its shell and a bought bearing.
(import "std")
(import "BEARING-1.ink" as b)
(def spec (read-json "GEARBOX-1.json"))
(body shell (shape (box 30 30 20)) (attr density 2.7g/cm3))
(assembly unit (instance shell shell) (instance bearing b.bearing (at (move 0 0 12))))
(assembly root (instance unit unit))
