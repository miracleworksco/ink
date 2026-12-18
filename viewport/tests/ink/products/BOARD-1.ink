; A board as a circuit's generated file draws one: its plate a body marked
; `electronics`, with no record of its own (its parts are the circuit's).
(import "std")
(body board (shape (box 50 30 1.6)) (attr density 1.85g/cm3)
  (attr electronics "BOARD-1.circuit.json"))
(assembly root (instance board board))
