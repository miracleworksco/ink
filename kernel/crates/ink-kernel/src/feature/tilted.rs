//! Extrusions along any direction. A rotation reaches the field as sums of constants times x, y
//! and z, so each conjunct reads space only through linear forms: the instructions affine in
//! x, y, z that feed one that is not. The shape is an extrusion where its conjuncts split in two:
//! a span whose forms are all one direction, so its caps are planes, and a profile whose forms
//! share a plane, so it is the same all along the line square to that plane.
//!
//! Both are decided exactly, never within a tolerance: a form a hair off its plane, read beside
//! one in it, can have the hair divided back out into a full reading of the axis, and an
//! interval that holds 0 does not say its number is 0. A coefficient is kept as the real the
//! tape's constants make, a polynomial with rational coefficients in the values known only
//! within bounds (a turn's sine and cosine, a square root). Parallel is a cross product that is
//! the zero polynomial, and sharing a plane a determinant that is.
//!
//! One angle is held to a bound instead, the one between the profile's line and the caps'
//! normal: two turns written in floats are square only to their rounding. Across the whole
//! region rays reach it moves no point by more than `slack`, a quarter of a ray's entry reach.
//! Nothing can divide that lean back out: the walls are the same on every slice and the caps are
//! planes whatever it is, and every ray is still traced on the shape.

use super::thickness::Frame;
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::interval::{self, I, add_o, add_up, div_o, mag, mul_o, mul_up, sub_o};
use ink_core::tape::{Ins, Op, Tape};
use ink_core::v3::{cross, dot, norm, scale, sub, unit};
use num_rational::BigRational as Q;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::Arc;

/// Candidate axes tried at most.
const AXES: usize = 16;

/// The extrusions along tilted axes: each one's frame, profile, and caps along the axis.
/// `certify` is given the span, the frame, a line along its axis, the box's range along it, and
/// how far along the axis the caps move between that line and any other across the box, at most.
pub(crate) fn extrusions(
    shape: &Arc<Tape>,
    ctx: &Ctx,
    padded: (V3, V3),
    h: f64,
    diag: f64,
    slack: f64,
    certify: impl Fn(&Tape, &Frame, [f64; 2], I, f64) -> Option<super::thickness::CertifiedSpan>,
) -> Vec<(Frame, Arc<Tape>, super::thickness::CertifiedSpan)> {
    let (pad, padhi) = padded;
    // Every point within diag + h of the slab the axis cuts through the box, whatever the axis.
    let bounds: [I; 3] = std::array::from_fn(|k| I::new(pad[k], padhi[k]));
    if !bounds.iter().all(|b| b.is_finite() && b.lo <= b.hi) {
        return Vec::new();
    }
    let centre = bounds.map(|b| b.mid());
    let half_widths = std::array::from_fn(|k| mag(sub_o(bounds[k], I::point(centre[k]))));
    let r = mul_up(1.75, add_up(interval::norm(half_widths), add_up(diag, h)));
    // A tilted frame's point is rounded in each world coordinate, some 8 times over: this far
    // out the rounding alone moves it by the slack.
    let far = add_up(centre.iter().fold(0.0f64, |m, c| m.max(c.abs())), r);
    if !(mul_up(16.0 * f64::EPSILON, far) <= slack) {
        return Vec::new();
    }
    let reach = centre.map(|c| add_o(I::point(c), I::new(-r, r)));
    let ta = crate::query::signed(shape, ctx, reach);
    let Some(lin) = Linear::of(&ta) else { return Vec::new() };
    let cs = ta.conjuncts_in(true);
    let mut stamp = vec![0u32; ta.ssa.len()];
    let mut budget = 16 * ta.ssa.len() + 1024;
    let mut terms: Vec<((usize, bool), Vec<&Form>)> = Vec::with_capacity(cs.len());
    for (n, &(i, below, _)) in cs.iter().enumerate() {
        let Some(forms) = lin.frontier(&ta, i, &mut stamp, n as u32 + 1, &mut budget) else { return Vec::new() };
        terms.push(((i, below), forms));
    }
    let mut axes: Vec<&Form> = Vec::new();
    for (_, forms) in &terms {
        let Some(&first) = forms.first() else { continue };
        if forms.iter().all(|f| parallel(f, first)) && !axes.iter().any(|a| parallel(a, first)) {
            axes.push(first);
        }
        if axes.len() >= AXES {
            break;
        }
    }
    let mut found = Vec::new();
    let mut extra_pass = cs.len() as u32 + 1;
    for z in axes {
        // A term is a span if all its forms are along the axis, a profile if none are, and
        // mixed otherwise: a disjunction like `-max(hole, cap_cut)` whose hole reads the plane and
        // cap_cut the axis. Its cap_cut disjunct is strictly negative wherever the extrusion's
        // own span is, so the disjunction's sign there is the hole's alone: the term stays in
        // the profile with only its plane forms heading the plane set.
        let (mut profile, mut span, mut plane): (Vec<(usize, bool)>, Vec<(usize, bool)>, Vec<&Form>) = Default::default();
        let mut mixed: Vec<((usize, bool), Vec<&Form>)> = Vec::new();
        for (t, forms) in &terms {
            if forms.is_empty() {
                continue;
            }
            let any_z = forms.iter().any(|f| parallel(f, z));
            let all_z = forms.iter().all(|f| parallel(f, z));
            if all_z {
                span.push(*t);
            } else if !any_z {
                profile.push(*t);
                plane.extend(forms);
            } else {
                let only_plane: Vec<&Form> = forms.iter().copied().filter(|f| !parallel(f, z)).collect();
                mixed.push((*t, only_plane));
            }
        }
        if span.is_empty() {
            continue;
        }
        let Some(&p_init) = plane.first().or_else(|| mixed.first().and_then(|(_, f)| f.first())) else { continue };
        let w = unit(z.bound.map(|c| c.mid()));
        let m = p_init.bound.map(|c| c.mid());
        let e0 = sub(m, scale(w, dot(m, w)));
        if !(norm(w) > 0.0 && norm(e0) > 0.0) {
            continue;
        }
        let e0 = unit(e0);
        let frame = Frame { e: [e0, unit(cross(w, e0)), w], axis: None };
        let (a, b) = frame.ranges(padded);
        if !a.into_iter().chain(b).all(f64::is_finite) {
            continue;
        }
        let line = [I::new(a[0], b[0]).mid(), I::new(a[1], b[1]).mid()];
        let radius = [0, 1].map(|k| mag(sub_o(I::new(a[k], b[k]), I::point(line[k]))));
        let across = interval::norm([radius[0], radius[1], 0.0]);
        let Some(lean) = cap_transfer(&z.bound, &frame, padded, line, across) else { continue };
        // Settle mixed terms once the span certifies: certify just the span conjuncts, use the
        // certified axial slab as the region to prove each mixed term's axis-reading disjuncts
        // strictly negative in, and demand the surviving disjuncts read only the plane. Each
        // mixed term's conjunct is then rewritten in the profile cone as the OR of its surviving
        // plane sub-disjuncts alone: dropping an axis sub-disjunct strictly on the wrong side of
        // its condition throughout the slab is value-exact on the solid's slab interior and
        // surface (its gradient on a surface point comes from the strictly-active plane branch),
        // and keeps the 2D slice tape's gradient non-trivial in the exterior air where the full
        // tape's axis disjunct could dominate with a plane-zero gradient and stall Newton.
        let mut extra_ins: Vec<Ins> = Vec::new();
        if !mixed.is_empty() {
            let span_t_only = ta.cone_terms(&span);
            if !crate::scope::read_params(&span_t_only, ctx).is_empty() || crate::scope::spans_t(&span_t_only, ctx) {
                continue;
            }
            // The certified outer brackets enclose the solid along the axis across the whole
            // box; prove the dropped cap sub-branches strictly positive throughout that outer
            // slab, not just between point-evaluated roots that can round inward.
            let Some(cert_only) = certify(&span_t_only, &frame, line, I::new(a[2], b[2]), lean) else { continue };
            let slab_i = I::new(cert_only.outer_lo, cert_only.outer_hi);
            let mut all_refined = true;
            for (mi, mi_plane) in &mixed {
                let (mt, mbelow) = *mi;
                let mut budget_d = 512;
                let Ok(Some((repl, repl_below))) = prune_disjuncts(&ta, mt, mbelow, &mut extra_ins, &mut budget_d, &mut |sub_i, sub_below| {
                    extra_pass += 1;
                    let sub_forms = lin.frontier(&ta, sub_i, &mut stamp, extra_pass, &mut budget)?;
                    if sub_forms.is_empty() {
                        return Some(true);
                    }
                    let any_z = sub_forms.iter().any(|f| parallel(f, z));
                    let any_plane = sub_forms.iter().any(|f| !parallel(f, z));
                    if any_z && !any_plane {
                        let sub_tape = ta.cone_terms(&[(sub_i, sub_below)]);
                        if !crate::scope::read_params(&sub_tape, ctx).is_empty() || crate::scope::spans_t(&sub_tape, ctx) {
                            return None;
                        }
                        let v = frame.range(&sub_tape, ctx, line, slab_i);
                        (v.lo.is_finite() && v.lo > 0.0).then_some(false)
                    } else if !any_z && any_plane {
                        Some(true)
                    } else {
                        None
                    }
                }) else {
                    all_refined = false;
                    break;
                };
                profile.push((repl, repl_below));
                plane.extend(mi_plane);
            }
            if !all_refined {
                continue;
            }
        }
        plane.sort_unstable_by_key(|&f| std::ptr::from_ref(f));
        plane.dedup_by_key(|f| std::ptr::from_ref(*f));
        let Some((&p, rest)) = plane.split_first() else { continue };
        // The line the profile is the same along: square to two of its forms where they differ
        // in direction, and where none does, the line square to the one that lies nearest the axis.
        let still = match rest.iter().find(|q| !parallel(p, q)) {
            Some(q) if plane.iter().all(|f| coplanar(p, q, f)) => cross_o(&p.bound, &q.bound),
            Some(_) => continue,
            None => {
                let (w_i, pp, pw) = (w.map(I::point), dot_o(&p.bound, &p.bound), dot_o(&p.bound, &w.map(I::point)));
                std::array::from_fn(|k| sub_o(mul_o(w_i[k], pp), mul_o(p.bound[k], pw)))
            }
        };
        let Some(drift) = off(&still, &frame, mul_up(2.0, r)) else { continue };
        if !(lean <= slack && drift <= slack) {
            continue;
        }
        let span_t = ta.cone_terms(&span);
        if !crate::scope::read_params(&span_t, ctx).is_empty() || crate::scope::spans_t(&span_t, ctx) {
            continue;
        }
        if let Some(cert) = certify(&span_t, &frame, line, I::new(a[2], b[2]), lean) {
            let profile_tape = if extra_ins.is_empty() { ta.cone_terms(&profile) } else { ta.appended(&extra_ins).cone_terms(&profile) };
            found.push((frame, Arc::new(profile_tape), cert));
        }
    }
    found
}

/// Walk a disjunction tree (`Max`/`Emax` at `below=false`, `Min` at `below=true`, through
/// `Neg`/`Tag`/`Real`/`Lipschitz`), dropping strictly out-of-slab axis leaves (`keep = Some(false)`)
/// while preserving surviving `Min`/`Max`/`Emax` subtrees and their exact gradients intact.
/// Returns `Err(())` if any leaf is rejected (`None`) or the budget is exhausted; `Ok(None)` if
/// every branch was dropped; `Ok(Some((idx, polarity)))` for the surviving rewritten subtree.
fn prune_disjuncts(
    ta: &Tape,
    i: usize,
    below: bool,
    extra: &mut Vec<Ins>,
    budget: &mut usize,
    keep: &mut impl FnMut(usize, bool) -> Option<bool>,
) -> Result<Option<(usize, bool)>, ()> {
    *budget = budget.checked_sub(1).ok_or(())?;
    let ins = &ta.ssa[i];
    let orient = |extra: &mut Vec<Ins>, (idx, pol): (usize, bool), want: bool| -> u32 {
        if pol == want {
            idx as u32
        } else {
            let n = (ta.len() + extra.len()) as u32;
            extra.push(Ins { op: Op::Un(UnOp::Neg), out: n, a: idx as u32, b: 0, c: 0 });
            n
        }
    };
    match (ins.op, below) {
        (Op::Bin(op @ (BinOp::Max | BinOp::Emax)), false) | (Op::Bin(op @ BinOp::Min), true) => {
            let a = prune_disjuncts(ta, ins.a as usize, below, extra, budget, keep)?;
            let b = prune_disjuncts(ta, ins.b as usize, below, extra, budget, keep)?;
            match (a, b) {
                (None, None) => Ok(None),
                (Some(s), None) | (None, Some(s)) => Ok(Some(s)),
                (Some((ai, ab)), Some((bi, bb))) => {
                    if ai == ins.a as usize && ab == below && bi == ins.b as usize && bb == below {
                        Ok(Some((i, below)))
                    } else {
                        let a_idx = orient(extra, (ai, ab), below);
                        let b_idx = orient(extra, (bi, bb), below);
                        let n = (ta.len() + extra.len()) as u32;
                        extra.push(Ins { op: Op::Bin(op), out: n, a: a_idx, b: b_idx, c: 0 });
                        Ok(Some((n as usize, below)))
                    }
                }
            }
        }
        (Op::Un(UnOp::Neg), _) => prune_disjuncts(ta, ins.a as usize, !below, extra, budget, keep),
        (Op::Tag(_) | Op::Real | Op::Lipschitz, _) => prune_disjuncts(ta, ins.a as usize, below, extra, budget, keep),
        _ => match keep(i, below) {
            Some(true) => Ok(Some((i, below))),
            Some(false) => Ok(None),
            None => Err(()),
        },
    }
}

/// Transverse motion in the actual frame coordinates over `reach` in its third coordinate.
/// The rows of the inverse frame are these cross products divided by the same determinant,
/// which cancels in the slope. This also works when the rounded axes are not quite orthogonal.
fn off(v: &[I; 3], frame: &Frame, reach: f64) -> Option<f64> {
    let v = normalized(v)?;
    displacement(cofactors(frame).map(|row| dot_o(&row, &v)), reach)
}

fn cofactors(frame: &Frame) -> [[I; 3]; 3] {
    let [a, b, w] = frame.e.map(|e| e.map(I::point));
    [cross_o(&b, &w), cross_o(&w, &a), cross_o(&a, &b)]
}

/// Enclose both the actual parameters of every world point and the rounded dot products
/// used for sampling it. A tilted frame's transpose need not be its inverse.
pub(super) fn coordinate_ranges(frame: &Frame, (lo, hi): (V3, V3)) -> [I; 3] {
    let rows = cofactors(frame);
    let det = dot_o(&rows[2], &frame.e[2].map(I::point));
    if det.contains(0.0) {
        return [I::ENTIRE; 3];
    }
    let world = std::array::from_fn(|k| I::new(lo[k], hi[k]));
    std::array::from_fn(|j| {
        let actual = div_o(dot_o(&rows[j], &world), det);
        let e = frame.e[j];
        // A rounded dot product is monotone in each world coordinate.
        let corner = |upper| std::array::from_fn(|k| if (e[k] >= 0.0) == upper { hi[k] } else { lo[k] });
        interval::hull(actual, I::new(dot(e, corner(false)), dot(e, corner(true))))
    })
}

fn displacement([a, b, s]: [I; 3], reach: f64) -> Option<f64> {
    let along = if s.lo > 0.0 { s.lo } else { -s.hi };
    if along <= 0.0 {
        return None;
    }
    let slope = div_o(I::point(interval::norm([mag(a), mag(b), 0.0])), I::point(along)).hi;
    let t = mul_up(slope, reach);
    t.is_finite().then_some(t)
}

fn normalized(v: &[I; 3]) -> Option<[I; 3]> {
    let m = v.iter().map(|&c| mag(c)).fold(0.0, f64::max);
    (m > 0.0 && m.is_finite()).then(|| v.map(|c| div_o(c, I::point(m))))
}

/// Transfer from both the constructed frame lines and the world points assigned to them.
/// For cap normal n and frame axis w, the reference-line parameter matching world point p
/// is n.(p - base) / n.w. Subtract w.p algebraically before evaluating over the whole box.
fn cap_transfer(n: &[I; 3], frame: &Frame, padded: (V3, V3), line: [f64; 2], across: f64) -> Option<f64> {
    let n = normalized(n)?;
    let [u, v, w] = frame.e.map(|e| e.map(I::point));
    let (nu, nv, along) = (dot_o(&n, &u), dot_o(&n, &v), dot_o(&n, &w));
    let constructed = displacement([nu, nv, along], across)?;
    let p = std::array::from_fn(|k| I::new(padded.0[k], padded.1[k]));
    let residual = std::array::from_fn(|k| sub_o(n[k], mul_o(along, w[k])));
    let base = add_o(mul_o(nu, I::point(line[0])), mul_o(nv, I::point(line[1])));
    let shift = mag(div_o(sub_o(dot_o(&residual, &p), base), along));
    // Three products and two sums in the rounded w.p. Each term goes through at most
    // three roundings. Include absolute underflow errors even at the origin.
    let size = interval::sum_up((0..3).map(|k| mul_up(mag(w[k]), mag(p[k]))));
    let rounding = add_up(mul_up(4.0 * f64::EPSILON, size), 8.0 * f64::from_bits(1));
    let transfer = constructed.max(add_up(shift, rounding));
    transfer.is_finite().then_some(transfer)
}

fn dot_o(x: &[I; 3], y: &[I; 3]) -> I {
    (0..3).fold(I::point(0.0), |s, k| add_o(s, mul_o(x[k], y[k])))
}

fn cross_o(x: &[I; 3], y: &[I; 3]) -> [I; 3] {
    std::array::from_fn(|k| {
        let (i, j) = ((k + 1) % 3, (k + 2) % 3);
        sub_o(mul_o(x[i], y[j]), mul_o(x[j], y[i]))
    })
}

/// Whether `f` and `g` are one direction (or either reads nothing): f x g is 0.
fn parallel(f: &Form, g: &Form) -> bool {
    (0..3).all(|k| minor(f, g, k).is_some_and(|m| m.0.is_empty()))
}

/// Whether `f`, `g` and `h` share a plane: their determinant is 0.
fn coplanar(f: &Form, g: &Form, h: &Form) -> bool {
    let det = (0..3).try_fold(Exact::default(), |det, k| det.sum(&f.exact[k].product(&minor(g, h, k)?)?, false));
    det.is_some_and(|d| d.0.is_empty())
}

/// Component k of f x g.
fn minor(f: &Form, g: &Form, k: usize) -> Option<Exact> {
    let (i, j) = ((k + 1) % 3, (k + 2) % 3);
    f.exact[i].product(&g.exact[j])?.sum(&f.exact[j].product(&g.exact[i])?, true)
}

/// A real the tape's constants make: a polynomial in the values known only within bounds, each
/// named by its instruction. A term's key is its values, sorted; none of its coefficients is 0.
#[derive(Clone, Default)]
struct Exact(BTreeMap<Vec<u32>, Q>);

impl Exact {
    /// Limits on term count, atoms per monomial and bits per coefficient numerator or denominator.
    const TERMS: usize = 64;
    const DEGREE: usize = 64;
    const BITS: u64 = 4096;

    fn constant(c: f64) -> Option<Exact> {
        Q::from_float(c).map(|q| Exact(BTreeMap::from([(Vec::new(), q)])).trimmed())
    }

    fn unknown(i: usize) -> Exact {
        Exact(BTreeMap::from([(vec![i as u32], Q::from_integer(1.into()))]))
    }

    /// Its value where it is a rational other than 0.
    fn rational(&self) -> Option<&Q> {
        self.0.get([].as_slice()).filter(|_| self.0.len() == 1)
    }

    fn trimmed(mut self) -> Exact {
        self.0.retain(|_, q| q.numer().bits() > 0);
        self
    }

    /// self + o, or self - o. None past the size kept.
    fn sum(mut self, o: &Exact, minus: bool) -> Option<Exact> {
        for (m, c) in &o.0 {
            let c = if minus { -c } else { c.clone() };
            match self.0.entry(m.clone()) {
                Entry::Vacant(e) => drop(e.insert(c)),
                Entry::Occupied(mut e) => *e.get_mut() += c,
            }
        }
        let r = self.trimmed();
        (r.0.len() <= Self::TERMS && r.0.values().all(|q| q.numer().bits().max(q.denom().bits()) <= Self::BITS)).then_some(r)
    }

    fn product(&self, o: &Exact) -> Option<Exact> {
        self.0.iter().try_fold(Exact::default(), |r, (m, c)| {
            let part = o.0.iter().map(|(n, d)| {
                if m.len() + n.len() > Self::DEGREE {
                    return None;
                }
                let mut both = [m.as_slice(), n.as_slice()].concat();
                both.sort_unstable();
                Some((both, c * d))
            });
            r.sum(&Exact(part.collect::<Option<_>>()?), false)
        })
    }
}

/// A linear form over x, y, z: its coefficients, and bounds of them.
#[derive(Clone)]
struct Form {
    exact: [Exact; 3],
    bound: [I; 3],
}

impl Form {
    fn zero() -> Form {
        Form { exact: Default::default(), bound: [I::point(0.0); 3] }
    }

    fn axis(k: usize) -> Option<Form> {
        let mut f = Form::zero();
        (f.exact[k], f.bound[k]) = (Exact::constant(1.0)?, I::point(1.0));
        Some(f)
    }

    fn sum(&self, o: &Form, minus: bool) -> Option<Form> {
        let [a, b, c] = [0, 1, 2].map(|k| self.exact[k].clone().sum(&o.exact[k], minus));
        let by = if minus { sub_o } else { add_o };
        Some(Form { exact: [a?, b?, c?], bound: std::array::from_fn(|k| by(self.bound[k], o.bound[k])) })
    }

    /// Times `v`, or over it where it is a rational.
    fn scaled(&self, v: &Value, over: bool) -> Option<Form> {
        let turned;
        let by = if over {
            turned = Exact(BTreeMap::from([(Vec::new(), v.exact.rational()?.recip())]));
            &turned
        } else {
            &v.exact
        };
        let [a, b, c] = [0, 1, 2].map(|k| self.exact[k].product(by));
        let bound = self.bound.map(|x| if over { div_o(x, v.bound) } else { mul_o(x, v.bound) });
        Some(Form { exact: [a?, b?, c?], bound })
    }
}

/// A value that reads no space, and bounds of it.
#[derive(Clone)]
struct Value {
    exact: Exact,
    bound: I,
}

/// Each instruction's linear form over x, y, z where it is one (0 where it reads no space), and
/// where it reads no space, its value if known.
struct Linear {
    form: Vec<Option<Form>>,
    space: Vec<bool>,
    value: Vec<Option<Value>>,
}

impl Linear {
    fn of(t: &Tape) -> Option<Linear> {
        // Bound the tables before allocating them. Each of the 2048 retained terms can own at
        // most 64 atom indices and two 4096-bit integers, across all forms and scalar values.
        let n = t.ssa.len();
        if n > 16_384 {
            return None;
        }
        let mut terms_left = 2048;
        let mut l = Linear { form: Vec::with_capacity(n), space: Vec::with_capacity(n), value: Vec::with_capacity(n) };
        for (i, ins) in t.ssa.iter().enumerate() {
            // Leave room for the largest possible next form before cloning or multiplying.
            // Arithmetic scratch is bounded separately by the per-polynomial limits.
            if terms_left < 3 * Exact::TERMS {
                return None;
            }
            let (args, k) = ins.args();
            let (a, b) = (ins.a as usize, ins.b as usize);
            let space = matches!(ins.op, Op::Var(Var::X | Var::Y | Var::Z)) || args[..k].iter().any(|&x| l.space[x as usize]);
            l.space.push(space);
            if !space {
                let v = |j: usize| l.value[j].as_ref();
                let bound = match ins.op {
                    Op::Const(c) => Some(I::point(c)),
                    Op::Tag(_) | Op::Real => v(a).map(|x| x.bound),
                    Op::Within(_) => match (v(a), v(b), v(ins.c as usize)) {
                        (Some(x), Some(y), Some(z)) => Some(interval::hull(interval::hull(x.bound, y.bound), z.bound)),
                        _ => None,
                    },
                    Op::Un(op) => v(a).map(|x| interval::un(op, x.bound)),
                    Op::Bin(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div)) => v(a).zip(v(b)).map(|(x, y)| interval::bin(op, x.bound, y.bound).0),
                    _ => None,
                }
                .filter(|v| v.is_finite());
                // Bounds that meet are the number. One the constants do not make exactly is
                // a number all the same, whatever it is: an unknown of its own.
                let value = bound.map(|bound| {
                    let made = || match ins.op {
                        _ if bound.lo == bound.hi => Exact::constant(bound.lo),
                        Op::Tag(_) | Op::Real => Some(v(a)?.exact.clone()),
                        Op::Un(UnOp::Neg) => Exact::default().sum(&v(a)?.exact, true),
                        Op::Bin(BinOp::Add) => v(a)?.exact.clone().sum(&v(b)?.exact, false),
                        Op::Bin(BinOp::Sub) => v(a)?.exact.clone().sum(&v(b)?.exact, true),
                        Op::Bin(BinOp::Mul) => v(a)?.exact.product(&v(b)?.exact),
                        _ => None,
                    };
                    Value { exact: made().unwrap_or_else(|| Exact::unknown(i)), bound }
                });
                terms_left -= value.as_ref().map_or(0, |v| v.exact.0.len());
                l.value.push(value);
                l.form.push(Some(Form::zero()));
                continue;
            }
            let (f, v) = (|j: usize| l.form[j].as_ref(), |j: usize| l.value[j].as_ref());
            let form = match ins.op {
                Op::Var(v) => v.axis().and_then(Form::axis),
                Op::Tag(_) | Op::Real | Op::Lipschitz => f(a).cloned(),
                Op::Un(UnOp::Neg) => f(a).and_then(|x| Form::zero().sum(x, true)),
                Op::Bin(BinOp::Add) => f(a).zip(f(b)).and_then(|(x, y)| x.sum(y, false)),
                Op::Bin(BinOp::Sub) => f(a).zip(f(b)).and_then(|(x, y)| x.sum(y, true)),
                Op::Bin(BinOp::Mul) if !l.space[b] => f(a).zip(v(b)).and_then(|(x, v)| x.scaled(v, false)),
                Op::Bin(BinOp::Mul) if !l.space[a] => f(b).zip(v(a)).and_then(|(x, v)| x.scaled(v, false)),
                Op::Bin(BinOp::Div) if !l.space[b] => f(a).zip(v(b)).and_then(|(x, v)| x.scaled(v, true)),
                _ => None,
            }
            .filter(|f| f.bound.iter().all(|c| c.is_finite()));
            l.value.push(None);
            terms_left -= form.as_ref().map_or(0, |f| f.exact.iter().map(|p| p.0.len()).sum());
            l.form.push(form);
        }
        Some(l)
    }

    /// The linear forms `root` reads space through; None where it reads it otherwise, or past
    /// the budget.
    fn frontier(&self, t: &Tape, root: usize, stamp: &mut [u32], pass: u32, budget: &mut usize) -> Option<Vec<&Form>> {
        let (mut out, mut stack) = (Vec::new(), vec![root]);
        while let Some(j) = stack.pop() {
            if std::mem::replace(&mut stamp[j], pass) == pass || !self.space[j] {
                continue;
            }
            *budget = budget.checked_sub(1)?;
            if let Some(f) = &self.form[j] {
                // All three coefficients 0: it reads nothing.
                if f.exact.iter().any(|c| !c.0.is_empty()) {
                    out.push(f);
                }
                continue;
            }
            let ins = &t.ssa[j];
            match ins.op {
                // Their value is a's.
                Op::Tag(_) | Op::Real | Op::Lipschitz => stack.push(ins.a as usize),
                Op::Un(_) | Op::Bin(_) | Op::Select => {
                    let (args, k) = ins.args();
                    stack.extend(args[..k].iter().map(|&a| a as usize));
                }
                _ => return None,
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests;
