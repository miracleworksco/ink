//! A drawn roller chain's length, read from the chain builder its body's source calls.
//!
//! A chain loop's pitch path is a value the builder computes and the geometry no longer carries:
//! an envelope reads a loop on unequal sprockets long. So the body's `(shape ...)` is read for the
//! builder it calls (a chain drive, or a std path a chain runs along) and that
//! call's numbers are worked out from literals, the body's arguments and the file's `def`s, the way
//! std computes the path. Anything it cannot work out exactly (a user function, a value only the
//! loaded model knows) gives no length, and the caller falls back to the envelope.

use super::source::def_rhs;
use ink::sexp::{self, SK, Sexp};
use std::f64::consts::PI;

/// How deep definitions and arguments are followed before giving up (a cycle, or a long chain).
const MAX_DEPTH: usize = 32;

/// The pitch-path length (mm) of the chain drawn by the body `form` (a `(body ...)` form in a file
/// whose top-level forms are `forms`), its arguments `params` as written (name, text), for chain of
/// `pitch` mm.
pub(super) fn drawn_length_mm(form: &Sexp, forms: &[Sexp], params: &[(String, String)], pitch: f64) -> Option<f64> {
    let shape = form.list()?.iter().find(|f| f.head_args().is_some_and(|(h, _)| h == "shape"))?;
    let mut ev = Eval { forms, params, pitch, locals: Vec::new(), depth: 0 };
    let len = ev.find_chain(shape)?;
    (len.is_finite() && len > 0.0).then_some(len)
}

#[derive(Clone, Debug)]
enum V {
    Num(f64),
    Str,
    Vec(Vec<V>),
    /// A path piece (`path-line`, `path-arc`): its length.
    Piece(f64),
    /// A path, or a chain drawn along one: its length.
    Path(f64),
}

impl V {
    fn num(&self) -> Option<f64> {
        match self {
            V::Num(x) => Some(*x),
            _ => None,
        }
    }

    /// A whole tooth or link count.
    fn count(&self) -> Option<f64> {
        self.num().filter(|n| n.fract() == 0.0 && *n >= 1.0)
    }
}

struct Eval<'s> {
    forms: &'s [Sexp],
    params: &'s [(String, String)],
    pitch: f64,
    locals: Vec<(String, V)>,
    depth: usize,
}

/// The chain library's builders, read under whatever alias it is imported as.
const CHAIN_FNS: &[&str] = &["chain-drive-moving", "chain-along-moving", "chain-drive", "chain-drive-wrapped", "chain-path", "chain-drive-center", "chain-drive-link-count"];

/// `alias.name` read as `name` for the chain library's builders; anything else as written.
fn bare(head: &str) -> &str {
    head.rsplit_once('.').map(|(_, n)| n).filter(|n| CHAIN_FNS.contains(n)).unwrap_or(head)
}

/// Pitch radius of an `n`-tooth sprocket (std `roller-chain-r`).
fn pitch_radius(p: f64, n: f64) -> f64 {
    p / (2.0 * (PI / n).sin())
}

/// Length of std's `roller-chain-path`: round A (`ta` teeth) at the origin, the lower run to B
/// (`tb`) at `c`, round B and back; round a sprocket of N teeth it advances N p / 2 pi per radian.
fn roller_chain_length(p: f64, ta: f64, tb: f64, c: f64) -> Option<f64> {
    if ta < 3.0 || tb < 3.0 || p <= 0.0 {
        return None;
    }
    let cos_th = (pitch_radius(p, ta) - pitch_radius(p, tb)) / c;
    if !(c > 0.0 && cos_th.abs() < 1.0) {
        return None;
    }
    let th = cos_th.acos();
    Some(ta * p / (2.0 * PI) * (2.0 * PI - 2.0 * th) + tb * p / (2.0 * PI) * (2.0 * th) + 2.0 * c * th.sin())
}

/// Centre distance of chain.ink's chord-exact `chain-drive-center`.
fn drive_center(p: f64, ta: f64, tb: f64, m: f64, wa: f64, wb: f64) -> Option<f64> {
    let (ra, rb) = (pitch_radius(p, ta), pitch_radius(p, tb));
    let (a, b) = (PI - PI * wa / ta, PI * wb / tb);
    let dy = rb * b.sin() - ra * a.sin();
    (wa < ta && wb < tb && m * p > dy.abs()).then(|| ((m * p).powi(2) - dy * dy).sqrt() + ra * a.cos() - rb * b.cos())
}

fn zip(a: V, b: V, f: fn(f64, f64) -> f64) -> Option<V> {
    Some(match (a, b) {
        (V::Num(x), V::Num(y)) => V::Num(f(x, y)),
        (V::Vec(xs), V::Num(y)) => V::Vec(xs.into_iter().map(|x| zip(x, V::Num(y), f)).collect::<Option<_>>()?),
        (V::Num(x), V::Vec(ys)) => V::Vec(ys.into_iter().map(|y| zip(V::Num(x), y, f)).collect::<Option<_>>()?),
        (V::Vec(xs), V::Vec(ys)) if xs.len() == ys.len() => V::Vec(xs.into_iter().zip(ys).map(|(x, y)| zip(x, y, f)).collect::<Option<_>>()?),
        _ => return None,
    })
}

fn map1(v: V, f: fn(f64) -> f64) -> Option<V> {
    Some(match v {
        V::Num(x) => V::Num(f(x)),
        V::Vec(xs) => V::Vec(xs.into_iter().map(|x| map1(x, f)).collect::<Option<_>>()?),
        _ => return None,
    })
}

impl Eval<'_> {
    /// The length of the first chain builder `e` draws: its positive solid only (what a
    /// `subtract` cuts away is not the chain), through `def`s.
    fn find_chain(&mut self, e: &Sexp) -> Option<f64> {
        if self.depth > MAX_DEPTH {
            return None;
        }
        if let Some(s) = e.sym() {
            let rhs = def_rhs(self.forms, s)?;
            self.depth += 1;
            let found = self.find_chain(rhs);
            self.depth -= 1;
            return found;
        }
        let (head, args) = e.head_args()?;
        if head == "let" {
            let (mark, body) = self.bind(args)?;
            let found = self.find_chain(body);
            self.locals.truncate(mark);
            return found;
        }
        if matches!(bare(head), "chain-drive-moving" | "chain-along-moving" | "chain-drive" | "chain-drive-wrapped") {
            return match self.call(head, args)? {
                V::Path(len) => Some(len),
                _ => None,
            };
        }
        let keep = if matches!(head, "subtract" | "difference") { 1 } else { args.len() };
        args.iter().take(keep).find_map(|a| self.find_chain(a))
    }

    fn eval(&mut self, e: &Sexp) -> Option<V> {
        if self.depth > MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        let v = match &e.k {
            SK::Num(x, ..) => Some(V::Num(*x)),
            SK::Str(_) => Some(V::Str),
            SK::Sym(s) => self.symbol(s),
            SK::List(_) => e.head_args().and_then(|(h, args)| self.call(h, args)),
            _ => None,
        };
        self.depth -= 1;
        v
    }

    fn symbol(&mut self, s: &str) -> Option<V> {
        if let Some((_, v)) = self.locals.iter().rev().find(|(n, _)| n == s) {
            return Some(v.clone());
        }
        if s == "pi" {
            return Some(V::Num(PI));
        }
        if let Some((_, text)) = self.params.iter().find(|(n, _)| n == s) {
            // An argument's text, read among the file's definitions (never the arguments again).
            let form = sexp::parse(text).ok()?.into_iter().next()?;
            let (params, locals) = (std::mem::take(&mut self.params), std::mem::take(&mut self.locals));
            let v = self.eval(&form);
            (self.params, self.locals) = (params, locals);
            return v;
        }
        // A file-level definition sees neither the body's arguments nor its `let`s.
        let rhs = def_rhs(self.forms, s)?;
        let (params, locals) = (std::mem::take(&mut self.params), std::mem::take(&mut self.locals));
        let v = self.eval(rhs);
        (self.params, self.locals) = (params, locals);
        v
    }

    /// `(let ((name expr) ...) body)`'s names bound in order (each sees those before it): the
    /// locals' length before them, and the body. All or none are bound.
    fn bind<'e>(&mut self, args: &'e [Sexp]) -> Option<(usize, &'e Sexp)> {
        let ([bindings, .., body], mark) = (args, self.locals.len()) else { return None };
        for b in bindings.list().unwrap_or_default() {
            let bound = match b.list() {
                Some([n, e]) => n.sym().map(str::to_owned).zip(self.eval(e)),
                _ => None,
            };
            let Some(bound) = bound else {
                self.locals.truncate(mark);
                return None;
            };
            self.locals.push(bound);
        }
        Some((mark, body))
    }

    fn nums(&mut self, args: &[Sexp]) -> Option<Vec<f64>> {
        args.iter().map(|a| self.eval(a)?.num()).collect()
    }

    fn call(&mut self, head: &str, args: &[Sexp]) -> Option<V> {
        let p = self.pitch;
        let arg = |me: &mut Self, i: usize| -> Option<V> { me.eval(args.get(i)?) };
        let count = |me: &mut Self, i: usize| -> Option<f64> { arg(me, i)?.count() };
        let num = |me: &mut Self, i: usize| -> Option<f64> { arg(me, i)?.num() };
        Some(match bare(head) {
            // chain.ink: (chain-drive-moving size ta tb c shift), (chain-path size ta tb c).
            "chain-drive-moving" | "chain-path" if args.len() >= 4 => V::Path(roller_chain_length(p, count(self, 1)?, count(self, 2)?, num(self, 3)?)?),
            "roller-chain-path" if args.len() == 4 => V::Path(roller_chain_length(num(self, 0)?, count(self, 1)?, count(self, 2)?, num(self, 3)?)?),
            "chain-along-moving" if args.len() == 3 => match arg(self, 1)? {
                V::Path(len) => V::Path(len),
                _ => return None,
            },
            // (chain-drive size ta tb links c), (chain-drive-wrapped size ta tb c m wa wb): link counts.
            "chain-drive" if args.len() == 5 => V::Path(count(self, 3)? * p),
            "chain-drive-wrapped" if args.len() == 7 => V::Path((2.0 * count(self, 4)? + count(self, 5)? + count(self, 6)?) * p),
            "chain-drive-center" if args.len() == 6 => V::Num(drive_center(p, count(self, 1)?, count(self, 2)?, count(self, 3)?, count(self, 4)?, count(self, 5)?)?),
            "chain-drive-link-count" if args.len() == 3 => V::Num(2.0 * count(self, 0)? + count(self, 1)? + count(self, 2)?),
            // std paths: (path-line a b), (path-arc c u r f sweep [rho]), (path pieces up), (path-loop pieces up).
            "path-line" if args.len() == 2 => match (arg(self, 0)?, arg(self, 1)?) {
                (V::Vec(a), V::Vec(b)) if a.len() == b.len() => V::Piece(a.iter().zip(&b).map(|(x, y)| Some((y.num()? - x.num()?).powi(2))).sum::<Option<f64>>()?.sqrt()),
                _ => return None,
            },
            "path-arc" if matches!(args.len(), 5 | 6) => {
                let rho = if args.len() == 6 { num(self, 5)? } else { num(self, 2)? };
                V::Piece(rho * num(self, 4)?.abs())
            }
            "path" | "path-loop" if args.len() == 2 => match arg(self, 0)? {
                V::Vec(pieces) if !pieces.is_empty() => V::Path(pieces.iter().map(|q| if let V::Piece(l) = q { Some(*l) } else { None }).sum::<Option<f64>>()?),
                _ => return None,
            },
            "vec" => V::Vec(args.iter().map(|a| self.eval(a)).collect::<Option<_>>()?),
            "let" => {
                let (mark, body) = self.bind(args)?;
                let v = self.eval(body);
                self.locals.truncate(mark);
                v?
            }
            "+" | "*" if !args.is_empty() => {
                let f: fn(f64, f64) -> f64 = if head == "+" { |a, b| a + b } else { |a, b| a * b };
                let mut acc = arg(self, 0)?;
                for i in 1..args.len() {
                    acc = zip(acc, arg(self, i)?, f)?;
                }
                acc
            }
            "-" | "/" if args.len() >= 2 => {
                let f: fn(f64, f64) -> f64 = if head == "-" { |a, b| a - b } else { |a, b| a / b };
                let mut acc = arg(self, 0)?;
                for i in 1..args.len() {
                    acc = zip(acc, arg(self, i)?, f)?;
                }
                acc
            }
            "neg" if args.len() == 1 => map1(arg(self, 0)?, |x| -x)?,
            "abs" if args.len() == 1 => map1(arg(self, 0)?, f64::abs)?,
            "sqrt" if args.len() == 1 => map1(arg(self, 0)?, f64::sqrt)?,
            "square" if args.len() == 1 => map1(arg(self, 0)?, |x| x * x)?,
            "sin" if args.len() == 1 => map1(arg(self, 0)?, f64::sin)?,
            "cos" if args.len() == 1 => map1(arg(self, 0)?, f64::cos)?,
            "tan" if args.len() == 1 => map1(arg(self, 0)?, f64::tan)?,
            "asin" if args.len() == 1 => map1(arg(self, 0)?, f64::asin)?,
            "acos" if args.len() == 1 => map1(arg(self, 0)?, f64::acos)?,
            "deg->rad" if args.len() == 1 => map1(arg(self, 0)?, f64::to_radians)?,
            "rad->deg" if args.len() == 1 => map1(arg(self, 0)?, f64::to_degrees)?,
            "atan2" if args.len() == 2 => V::Num(num(self, 0)?.atan2(num(self, 1)?)),
            "min" | "max" if !args.is_empty() => {
                let xs = self.nums(args)?;
                V::Num(if head == "min" { xs.into_iter().fold(f64::INFINITY, f64::min) } else { xs.into_iter().fold(f64::NEG_INFINITY, f64::max) })
            }
            "norm" if args.len() == 1 => match arg(self, 0)? {
                V::Vec(xs) => V::Num(xs.iter().map(|x| Some(x.num()?.powi(2))).sum::<Option<f64>>()?.sqrt()),
                _ => return None,
            },
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P25: f64 = 6.35;

    fn length(src: &str, body: &str, params: &[(&str, &str)]) -> Option<f64> {
        let forms = sexp::parse(src).expect("valid Ink");
        let named = |f: &Sexp| -> Option<bool> {
            let ("body", [n, ..]) = f.head_args()? else { return Some(false) };
            Some(n.sym().or_else(|| n.list()?.first()?.sym()) == Some(body))
        };
        let form = forms.iter().find(|f| named(f) == Some(true)).expect("body");
        let params: Vec<(String, String)> = params.iter().map(|(n, t)| (n.to_string(), t.to_string())).collect();
        drawn_length_mm(form, &forms, &params, P25)
    }

    fn close(got: Option<f64>, want: f64) {
        let got = got.expect("a chain length");
        assert!((got - want).abs() < 1e-9, "{got} != {want}");
    }

    #[test]
    fn unequal_sprockets_read_their_pitch_path_not_the_envelope() {
        // A #25 chain on 14T / 36T at 95.834 mm closes 56 links (355.6 mm); the envelope read 378.
        let src = r#"(import "drive.ink" as ch)
(def chain-c 95.834)
(def chain-shift (* 0.635 3))
(body deploy-chain (shape (ch.chain-drive-moving "25" 14 36 chain-c chain-shift)) (attr stock "WCP-0764 #25 chain"))"#;
        let got = length(src, "deploy-chain", &[]).unwrap();
        assert!((got - 56.0 * P25).abs() < 0.01, "{got}");
        // The same drive by std's path, and the formula itself on equal sprockets (2 c + N p).
        close(length("(body b (shape (chain-along-moving \"25\" (roller-chain-path 6.35 14 36 95.834) 0)))", "b", &[]), got);
        close(roller_chain_length(P25, 16.0, 16.0, 40.0 * P25), (80.0 + 16.0) * P25);
    }

    #[test]
    fn arguments_defs_lets_and_cutouts_are_followed() {
        // A parametric loop: its centre distance an argument, passed as a def of the file.
        let src = r#"(def T38 38)
(def c38 (+ 700 36.6))
(fn cut-at (x) (box 1 8 10))
(body (chain38 (c 736.6) (shift 0))
  (shape (subtract (c-chain.chain-drive-moving "25" T38 T38 c shift) (cut-at 3) (c-chain.chain-drive-moving "25" 10 10 100 0))))"#;
        let pitch_path = |c: f64| 2.0 * c + 38.0 * P25;
        close(length(src, "chain38", &[("c", "c38"), ("shift", "0")]), pitch_path(736.6));
        close(length(src, "chain38", &[("c", "(* 2 400)"), ("shift", "0")]), pitch_path(800.0));
        // A value the file cannot work out (a user function) gives no length, not a guess.
        assert_eq!(length(src, "chain38", &[("c", "(cut-at 3)")]), None);
        let lets = r#"(body b (shape (let ((n 18) (c (* 30 6.35))) (move (chain-drive-moving "25" n n c 0) 0 0 5))))"#;
        close(length(lets, "b", &[]), (60.0 + 18.0) * P25);
    }

    #[test]
    fn link_counted_drives_and_chord_exact_centres_are_exact() {
        close(length("(body b (shape (ch.chain-drive \"25\" 16 16 56 120)))", "b", &[]), 56.0 * P25);
        close(length("(body b (shape (ch.chain-drive-wrapped \"25\" 15 21 99 20 7 11)))", "b", &[]), (40.0 + 18.0) * P25);
        // A climber path: 22T / 22T on chain-drive-center's 54 straight pitches.
        let climber = r#"(def path-1 (c-chain.chain-path "25" 22 22 (c-chain.chain-drive-center "25" 22 22 54 11 11)))
(body loop (shape (c-chain.chain-along-moving "25" path-1 0)))"#;
        close(length(climber, "loop", &[]), 130.0 * P25);
    }

    #[test]
    fn straight_runs_and_multi_sprocket_loops_sum_their_std_path_pieces() {
        // A straight run: an open path of one line, 120 links long.
        let straight = r#"(body run (shape (chain-along-moving "25" (path (vec (path-line (vec 0 0 0) (vec 762 0 0))) (vec 0 0 1)) 0)))"#;
        close(length(straight, "run", &[]), 762.0);
        // Three 18T sprockets on a right triangle (legs 40 p and 30 p, hypotenuse 50 p): each wrap's
        // arc advances 18 p / 2 pi per radian and the three turn a full circle between them.
        let rho = 18.0 * P25 / (2.0 * PI);
        let r = pitch_radius(P25, 18.0);
        let src = format!(
            r#"(def p 6.35)
(def r {r})
(def rho (/ (* 18 p) (* 2 pi)))
(def a1 (/ pi 2))
(def a2 (- pi (atan2 4 3)))
(def a3 (- (* 2 pi) a1 a2))
(def P (path-loop (vec
  (path-line (vec 0 (neg r) 0) (vec (* 40 p) (neg r) 0))
  (path-arc (vec (* 40 p) 0 0) (vec 0 0 1) r (vec 0 -1 0) a1 rho)
  (path-line (vec (+ (* 40 p) r) 0 0) (vec (+ (* 40 p) r) (* 30 p) 0))
  (path-arc (vec (* 40 p) (* 30 p) 0) (vec 0 0 1) r (vec 1 0 0) a2 rho)
  (path-line (+ (vec (* 40 p) (* 30 p) 0) (* r (vec -0.6 0.8 0))) (* r (vec -0.6 0.8 0)))
  (path-arc (vec 0 0 0) (vec 0 0 1) r (vec -0.6 0.8 0) a3 rho))
  (vec 0 0 1)))
(body tri (shape (c-chain.chain-along-moving "25" P 0)))"#
        );
        close(length(&src, "tri", &[]), (40.0 + 30.0 + 50.0) * P25 + 2.0 * PI * rho);
    }

    #[test]
    fn shapes_without_a_chain_builder_have_no_drawn_length() {
        assert_eq!(length("(body b (shape (box 100 10 8)))", "b", &[]), None);
        assert_eq!(length("(body b (shape (subtract (box 100 10 8) (chain-drive \"25\" 16 16 56 120))))", "b", &[]), None);
        // An open drive that cannot close (centres closer than the radii differ).
        assert_eq!(length("(body b (shape (chain-drive-moving \"25\" 12 60 10 0)))", "b", &[]), None);
    }
}
