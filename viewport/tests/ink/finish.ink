; A finish is how a body is shaded, never its shape: a brushed bar (its grain
; along its longest axis, y), a glowing lens, a grain no one knows beside a
; glow that is kept, a glow written wrong beside a grain that is kept, and a
; clear LED lens that glows (drawn by the clear walls' pass, sheets.wgsl).
(import "std")
(body bar (shape (box 4 30 6)) (attr color "#C8CACD") (attr metallic 1) (attr roughness 0.3) (attr grain "brushed"))
(body lens (shape (move (sphere 3) 20 0 0)) (attr color "#FF2010") (attr glow 2.5))
(body odd (shape (move (box 2 2 2) -20 0 0)) (attr grain "knurled") (attr glow 1))
(body dim (shape (move (box 2 2 8) 0 30 0)) (attr grain "blasted") (attr glow "bright"))
(body led (shape (move (sphere 2) 0 -30 0)) (attr color "#20FF40") (attr transmission 0.9) (attr glow 2.5))
