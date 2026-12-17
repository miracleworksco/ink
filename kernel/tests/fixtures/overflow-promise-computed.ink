; overflow-promise.ink with every number written well inside 1e+-100: the
; ends are computed (1e308), and their difference still overflows.
; expect-warning: overflow-promise-computed.ink:7): check (value slant-length < inf) fails: inf < inf is false
; expect-status: gap unknown
(import "std")
(def e (* 1e100 1e100 1e100 1e8))
(def a (max (- (cone-z 1 1 (neg e) e) 0.1) (box 4 4 4)))
(def b (move (sphere 0.01) 1.05 0 0))
(require gap (clearance a b 0.1))

; Both differences fit but the length of the slanted side overflows.
; expect-warning: overflow-promise-computed.ink:14): check (value slant-length < inf) fails: inf < inf is false
(def big (* 1.5 e))
(def tilted (cone-z 0 big 0 big))
; expect-warning: overflow-promise-computed.ink:7 (def a ...), in cone-z (
; expect-warning: overflow-promise-computed.ink:14 (def tilted ...), in cone-z (
