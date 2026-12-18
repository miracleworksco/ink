(import "std")
(def spec (read-json "BEARING-1.json"))
(body bearing (shape (cylinder-z 8 5)) (attr density 7.8g/cm3))
(assembly root (instance bearing bearing))
