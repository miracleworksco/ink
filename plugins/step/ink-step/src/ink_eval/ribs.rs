//! A round grip with sinusoidal ribs. Keep each valley and crest, with
//! circular arcs in between, and bound the error against the original curve.
use super::*;
use cad_values::{Loop2, Seg2, Vec2};
use std::f64::consts::TAU;

fn call<'a>(e: &'a SExpr, op: &str) -> Option<&'a [SExpr]> {
    let SExpr::List(xs) = e else { return None };
    let [SExpr::Sym(head), args @ ..] = xs.as_slice() else { return None };
    (head == op).then_some(args)
}

impl InkEvaluator {
    pub(super) fn ribs(&mut self, items: &[SExpr], env: &Rc<Env>, file: &Path, frames: &HashMap<String, (Mat4, HashMap<String, Mat4>)>) -> Option<Val> {
        let [_, norm, radius] = items else { return None };
        let [x, y] = call(norm, "len2")? else { return None };
        let [outer, modulation] = call(radius, "-")? else { return None };
        let [depth, wave] = call(modulation, "*")? else { return None };
        let [SExpr::Num(1., false), cosine] = call(wave, "+")? else { return None };
        let [phase] = call(cosine, "cos")? else { return None };
        let [count, angle] = call(phase, "*")? else { return None };
        let [v, u] = call(angle, "atan2")? else { return None };
        if x != u || y != v || ["-", "len2", "*", "+", "cos", "atan2"].iter().any(|op| self.has_closure(env, op)) {
            return None;
        }
        let mut value = |e| self.eval_expr_with_insts(e, env, file, frames).ok();
        let (Val::Linear(x), Val::Linear(y)) = (value(x)?, value(y)?) else { return None };
        if x.a != [1., 0., 0.] || y.a != [0., 1., 0.] || x.c != 0. || y.c != 0. {
            return None;
        }
        let (Val::Num(r, false), Val::Num(a, false), Val::Num(n, false)) = (value(outer)?, value(depth)?, value(count)?) else { return None };
        let region = profile(r, a, n)?;
        Some(Val::Profile(Profile2D { regions: vec![region], provenance: vec![format!("ribbed grip: {n} ribs, circular arcs within 0.008 mm")], ..Default::default() }))
    }
}

fn profile(r: f64, a: f64, n: f64) -> Option<Region2> {
    if !(n >= 1. && n.fract() == 0. && a > 0. && 2. * a < r) {
        return None;
    }
    // For p(t)=(r-a-a cos(nt)) (cos t,sin t), |p''| <= r+2an+an².
    // Its distance to linear interpolation is at most max|p''| h²/8.
    // The minor arc lies within the same distance of the chord by its
    // sagitta, the signed midpoint displacement normal to that chord.
    let m = r + a * n * (2. + n);
    let half = (TAU / (2. * n) * (m / (8. * 0.004)).sqrt()).ceil();
    let spans = 2. * n * half;
    if !(4.0..=4096.0).contains(&spans) {
        return None;
    }
    let point = |i: f64| {
        let t = TAU * (i % spans) / spans;
        let rho = r - a * (1. + (n * t).cos());
        Vec2::new(rho * t.cos(), rho * t.sin())
    };
    let mut segs = Vec::new();
    for i in 0..spans as usize {
        let i = i as f64;
        let (a, b, p) = (point(i), point(i + 1.), point(i + 0.5));
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len = dx.hypot(dy);
        let (x, y) = ((a.x + b.x) / 2., (a.y + b.y) / 2.);
        let s = ((p.y - y) * dx - (p.x - x) * dy) / len;
        if !(s.abs() < len / 2. && s.abs() <= 0.004) {
            return None;
        }
        segs.push(if s.abs() < 1e-8 {
            Seg2::Line { a, b }
        } else {
            let offset = (s * s - len * len / 4.) / (2. * s);
            let center = Vec2::new(x - dy * offset / len, y + dx * offset / len);
            Seg2::Arc { center, radius: (s - offset).abs(), start: (a.y - center.y).atan2(a.x - center.x), sweep: -4. * (2. * s / len).atan() }
        });
    }
    Some(Region2 { outer: Loop2 { segs }, holes: vec![] })
}
