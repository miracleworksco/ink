; A flange and its circle of 12 bolts: the holes and the bolts each one repeat-polar.
(import "std")
(def hole (move (cylinder-z 2.6 20) 30 0 0))
(def bolt (move (min (cylinder-z 4 3) (move (cylinder-z 2.5 12) 0 0 -6)) 30 0 4.5))
(body flange (shape (subtract (cylinder-z 40 6) (min (cylinder-z 18 20) (repeat-polar hole 12)))) (attr color "#808890") (attr metallic 1))
(body bolts (shape (repeat-polar bolt 12)) (attr color "#303030") (attr metallic 1))
