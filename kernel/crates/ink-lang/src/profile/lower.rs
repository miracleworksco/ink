//! `polygon` in a document: flat and drafted profiles lowered into the field graph.

use super::*;

mod pies;

pub(super) const MOVING: &str = "constants and params work here; x, y, z and t do not. A profile whose walls lean with z (a mould's draft) \
                      is its profile at z = 0 drafted: (polygon pts drafts z0 z1), each wall leaning out by its angle (degrees; one \
                      for all, or one an edge) over z0..z1; a corner rounded (vec u v bulge round) keeps its radius as its walls lean";

#[derive(Clone, Copy)]
pub(super) struct Span<'a> {
    pub(super) z0: f64,
    pub(super) z1: f64,
    pub(super) ta: f64,
    pub(super) tb: f64,
    pub(super) zc: NodeId,
    pub(super) xc: NodeId,
    pub(super) yc: NodeId,
    pub(super) lo: P,
    pub(super) hi: P,
    /// The polygon's allowance: how far its field may read from its walls.
    pub(super) allow: f64,
    /// A part of the span (its t range and clamped z) its construction holds over, where
    /// the span's lines are read over the whole span first, so its parts share them.
    pub(super) part: Option<(f64, f64, NodeId)>,
    pub(super) mv: &'a walls::Path,
}

pub(super) fn unit_scale(rate: f64, dz: f64) -> f64 {
    ink_core::interval::inv_norm_down(&[1.0, if rate == 0.0 { 0.0 } else { (rate / dz).next_up() }])
}

pub(super) fn unbounded(sp: &Span) -> String {
    format!(
        "the drafted polygon over z = {}..{}: a curve's rate has no bound over part of the span (its walls meet, or a hull line touches its arc, too nearly tangentially there): give them one draft, or shorten the span",
        sp.z0, sp.z1
    )
}

impl Doc {
    pub(crate) fn eval_polygon(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let usage = "usage: (polygon (vec (vec u v) ...) [drafts z0 z1]): a closed profile in the xy plane through those corners; \
                     a point (vec u v b) makes the edge to the next point an arc of bulge b = tan(sweep / 4), \
                     positive turning counter-clockwise, and (vec u v b r) rounds the corner there to radius r. \
                     Drafted, the profile is pts at z = 0 with each edge's wall leaning out by its angle (degrees: one for all \
                     edges, or a vec, one an edge, from each point to the next) as z goes from 0, solved over z0..z1 and \
                     straight beyond; its rounds keep their radius";
        let (l, draft) = match args {
            [l] => (l, None),
            [l, d, z0, z1] => (l, Some((d, z0, z1))),
            _ => return Err(self.err_hint(e, "polygon takes a list of points, and drafts with their span", Some(usage.into()))),
        };
        let items = self.list(l, env)?;
        let mut pts = Vec::with_capacity(items.len());
        for it in items.iter() {
            let Value::Vec(c) = it else {
                return Err(self.err_hint(l, format!("a polygon's point is a vec, not a {}", it.kind()), Some(usage.into())));
            };
            if !(2..=4).contains(&c.len()) {
                return Err(self.err_hint(l, format!("a polygon's point is (vec u v), (vec u v bulge) or (vec u v bulge round), not {} numbers", c.len()), Some(usage.into())));
            }
            let mut p = [0.0; 4];
            for (k, v) in c.iter().enumerate() {
                let Value::Field(f, _) = v else { return Err(self.err_hint(l, "a polygon's point holds numbers", Some(usage.into()))) };
                let x = self.load_number(l, *f)?.ok_or_else(|| self.err_hint(l, "a polygon's points must be known at load time", Some(MOVING.into())))?;
                if !x.is_finite() {
                    return Err(self.err_hint(l, "a polygon needs finite coordinates, bulges and round radii", Some(usage.into())));
                }
                p[k] = x;
            }
            if c.len() == 4 && p[3] < 0.0 {
                return Err(self.err_hint(l, format!("a polygon corner's round radius must be nonnegative, got {}", p[3]), Some(usage.into())));
            }
            pts.push(p);
        }
        let bad = |d: &mut Doc, m: String| d.err_hint(e, m, Some(usage.into()));
        let flat = |d: &mut Doc| -> R<Value> {
            let drawn = pts.iter().all(|p| p[3] == 0.0);
            let q = if drawn { Ok(pts.iter().map(|p| [p[0], p[1], p[2]]).collect()) } else { Walls::new(&pts, &vec![0.0; pts.len()]).and_then(|w| Ok(w.solve(0.0)?.0)) };
            let f = q.and_then(|q| d.flat_polygon(&q)).map_err(|m| bad(d, m))?;
            if pts.iter().all(|p| p[2] == 0. || p[2].abs() == 1.) {
                use crate::model::SheetOutline;
                let oblique = pts.iter().zip(pts.iter().cycle().skip(1)).any(|(a, b)| a[0] != b[0] && a[1] != b[1]);
                let straight = drawn && pts.iter().all(|p| p[2] == 0.);
                if straight && oblique {
                    d.sheet_polygons.entry(f).or_insert_with(|| SheetOutline::Oblique(pts.iter().map(|p| [p[0], p[1]]).collect()));
                } else if !straight && !oblique {
                    d.sheet_polygons.entry(f).or_insert_with(|| SheetOutline::Rounded(pts.as_slice().into()));
                }
            }
            d.record_polygon(&pts, None, f);
            Ok(Value::Field(f, None))
        };
        let Some((d, z0, z1)) = draft else {
            return flat(self);
        };
        let known = |doc: &mut Doc, f: NodeId| doc.load_number(d, f)?.ok_or_else(|| doc.err_hint(d, "a polygon's drafts must be known at load time", Some(MOVING.into())));
        let angles: Vec<f64> = match self.eval(d, env)? {
            Value::Vec(v) => {
                if v.len() != pts.len() {
                    return Err(self.err_hint(
                        d,
                        format!("a polygon of {} points has {} edges, so {} drafts, not {}", pts.len(), pts.len(), pts.len(), v.len()),
                        Some(usage.into()),
                    ));
                }
                let mut a = Vec::with_capacity(v.len());
                for x in v.iter() {
                    let Value::Field(f, _) = x else { return Err(self.err_hint(d, "a polygon's drafts are numbers (degrees)", Some(usage.into()))) };
                    a.push(known(self, *f)?);
                }
                a
            }
            Value::Field(f, _) => vec![known(self, f)?; pts.len()],
            other => return Err(self.err_hint(d, format!("a polygon's drafts are a number or a vec of numbers, not a {}", other.kind()), Some(usage.into()))),
        };
        if let Some(a) = angles.iter().find(|a| !(a.abs() < 90.0)) {
            return Err(self.err_hint(d, format!("a draft is an angle in degrees within (-90, 90), not {a}"), Some(usage.into())));
        }
        let (z0, z1) = (self.const_num(z0, env)?, self.const_num(z1, env)?);
        if !(z0 != z1 && z0.is_finite() && z1.is_finite()) {
            return Err(self.err_hint(e, format!("a drafted polygon's span z0..z1 must be two different heights, not {z0}..{z1}"), Some(usage.into())));
        }
        let (z0, z1) = (z0.min(z1), z0.max(z1));
        let slopes: Vec<f64> = angles.iter().map(|a| a.to_radians().tan()).collect();
        if slopes.iter().all(|&s| s == 0.0) {
            return flat(self);
        }
        let key = drafted_key(&pts, &slopes, z0, z1);
        let solved = Solved::of(self.source.as_ref().map(|o| &*o.polygons), DRAFTED, key, || drafted(&pts, &slopes, z0, z1));
        let d = solved.as_ref().as_ref().map_err(|m| bad(self, m.clone()))?;
        let out = self.walls_drafted(d, &pts).map_err(|m| bad(self, m))?;
        self.record_polygon(&pts, Some((angles, z0, z1)), out);
        Ok(Value::Field(out, None))
    }

    pub(super) fn walls_drafted(&mut self, d: &walls::Drafted, pts: &[[f64; 4]]) -> Result<NodeId, String> {
        let (x, y, z) = (self.g.var(Var::X), self.g.var(Var::Y), self.g.var(Var::Z));
        let clamp = |d: &mut Doc, v: NodeId, lo: f64, hi: f64| {
            let (lo, hi) = (d.g.constant(lo), d.g.constant(hi));
            let m = d.g.min(v, hi);
            d.g.max(m, lo)
        };
        let (blo, bhi) = (d.lo, d.hi);
        let (xc, yc) = (clamp(self, x, blo[0], bhi[0]), clamp(self, y, blo[1], bhi[1]));
        let slab = |doc: &mut Doc, mut f: NodeId, lo: Option<f64>, hi: Option<f64>| {
            if let Some(lo) = lo {
                let r0 = doc.g.constant(lo);
                let below = doc.g.sub(r0, z);
                f = doc.g.max(f, below);
            }
            if let Some(hi) = hi {
                let r1 = doc.g.constant(hi);
                let above = doc.g.sub(z, r1);
                f = doc.g.max(f, above);
            }
            f
        };
        let last = d.pieces.len() - 1;
        let width = ALLOWED * allowance(pts);
        let mut fs = Vec::with_capacity(d.pieces.len());
        let mut raw = Vec::with_capacity(d.pieces.len());
        for (k, pc) in d.pieces.iter().enumerate() {
            let [w0, w1] = pc.mv.z;
            let t = |z: f64| (z - w0) / (w1 - w0);
            let sp = Span {
                z0: w0,
                z1: w1,
                ta: t(pc.held[0]),
                tb: t(pc.held[1]),
                zc: clamp(self, z, pc.held[0], pc.held[1]),
                xc,
                yc,
                lo: blo,
                hi: bhi,
                allow: width,
                part: None,
                mv: &pc.mv,
            };
            let f = match self.pies(&pc.mv, &sp) {
                Some(f) => f?,
                None => self.lower_profile(&pc.t, Some(&sp))?,
            };
            raw.push(f);
            fs.push(slab(self, f, if k > 0 { Some(pc.range[0]) } else { d.closed[0] }, if k < last { Some(pc.range[1]) } else { d.closed[1] }));
        }
        for k in 0..last {
            let f = self.g.max(raw[k], raw[k + 1]);
            fs.push(slab(self, f, if k > 0 { Some(d.pieces[k].range[0]) } else { d.closed[0] }, if k + 1 < last { Some(d.pieces[k + 1].range[1]) } else { d.closed[1] }));
        }
        for (cap, h, past) in [(&d.caps[0], d.pieces[0].held[0], -1.0), (&d.caps[1], d.pieces[last].held[1], 1.0)] {
            if let Some(Ok(end)) = cap.as_ref().map(|q| self.flat_polygon(q)) {
                let cut = self.ramp(past * h, -past, z);
                fs.push(self.g.max(end, cut));
            }
        }
        let f = self.reduce(BinOp::Min, &fs);
        let b = self.lower_profile(&box_of(d.lo, d.hi), None)?;
        let f = self.g.max(f, b);
        Ok(self.allowed(f, width, "polygon allowance"))
    }

    pub(super) fn curved_line(&mut self, line: Normal, sp: &Span) -> Result<NodeId, String> {
        // A line moving linearly is read exactly: over the whole span first where it is a
        // part's (so parts share it), else over the part.
        if let Some((ta, tb, zc)) = sp.part {
            if let Some(f) = self.linear_line(line, &Span { part: None, ..*sp }) {
                return Ok(f);
            }
            return self.curved_line(line, &Span { ta, tb, zc, part: None, ..*sp });
        }
        if let Some(f) = self.linear_line(line, sp) {
            return Ok(f);
        }
        use curve::{Ex, pcross, pdot, pnorm, pscale, xdiv};
        use ink_core::interval::{I, add_up, mul_up};
        let (m, cs) = self.normal_of(line, sp);
        let n = pscale(&m, &xdiv(&curve::kx(1.0), &pnorm(&m)));
        let dz = sp.z1 - sp.z0;
        let sl = |x: &curve::X, t: I| x.at(curve::Sl::of(t)).e;
        let parts = |f: &dyn Fn(I) -> I| {
            let cut = |k: usize| sp.ta + (sp.tb - sp.ta) * k as f64 / 4.0;
            (0..4).map(|k| curve::most(f, cut(k), cut(k + 1))).try_fold(0.0f64, |a, b| b.map(|b| a.max(b)))
        };
        let most = |x: &curve::X| parts(&|t| sl(x, t));
        let ok = |l: f64| l.is_finite() && l > 0.0;
        let t = self.t_of(sp);
        let mut memo = HashMap::new();
        let (x, y) = (self.g.var(Var::X), self.g.var(Var::Y));
        let dm = [Ex::d(&m[0]), Ex::d(&m[1])];
        let lm = pnorm(&m);
        let turn = most(&xdiv(&pcross(&m, &dm), &pdot(&m, &m)));
        let reach = ink_core::interval::norm([(sp.hi[0] - sp.lo[0]).next_up(), (sp.hi[1] - sp.lo[1]).next_up(), 0.0]);
        let read = |c: &curve::XP| {
            let dc = [Ex::d(&c[0]), Ex::d(&c[1])];
            let (across, speed) = most(&xdiv(&pdot(&m, &dc), &lm)).zip(most(&pnorm(&dc)))?;
            let w = turn?;
            let boxed = unit_scale(add_up(mul_up(w, reach), across), dz);
            let rho = if w > 0.0 { dz / w } else { f64::INFINITY };
            let sat = unit_scale(add_up(mul_up(w, rho), across.max(0.5 * add_up(across, speed))), dz);
            Some((boxed, rho, sat))
        };
        let (c, (boxed, rho, sat)) =
            cs.iter().filter_map(|c| read(c).map(|v| (c.clone(), v))).min_by(|a, b| b.1.0.max(b.1.2).total_cmp(&a.1.0.max(a.1.2))).ok_or_else(|| unbounded(sp))?;
        let boxed = Some(boxed).filter(|&k| ok(k));
        let sat = Some((rho, sat)).filter(|&(r, k)| ok(r) && ok(k));
        let (nx, ny) = (self.lower_ex(&n[0], t, &mut memo), self.lower_ex(&n[1], t, &mut memo));
        let (cx, cy) = (self.lower_ex(&c[0], t, &mut memo), self.lower_ex(&c[1], t, &mut memo));
        let across = |d: &mut Doc, px: NodeId, py: NodeId| {
            let (dx, dy) = (d.g.sub(px, cx), d.g.sub(py, cy));
            let (ax, ay) = (d.g.mul(nx, dx), d.g.mul(ny, dy));
            (d.g.add(ax, ay), dx, dy)
        };
        match (boxed, sat) {
            (Some(k), s) if s.is_none_or(|s| k >= s.1) => {
                let (f, _, _) = across(self, sp.xc, sp.yc);
                let k = self.g.constant(k);
                let f = self.g.mul(f, k);
                Ok(self.lipschitz_1(f))
            }
            (_, Some((rho, k))) => {
                let (f, dx, dy) = across(self, x, y);
                let r = self.hypot(dx, dy);
                let kr = self.g.constant(rho);
                let far = self.g.max(r, kr);
                let w = self.g.bin(BinOp::Div, kr, far);
                let f = self.g.mul(f, w);
                let k = self.g.constant(k);
                let f = self.g.mul(f, k);
                Ok(self.lipschitz_1(f))
            }
            _ => Err(unbounded(sp)),
        }
    }

    /// A line's normal m (unnormalised) and the points it may be read through.
    fn normal_of(&self, line: Normal, sp: &Span) -> (curve::XP, Vec<curve::XP>) {
        use curve::{padd, pdot, pscale, psub};
        use ink_core::interval::I;
        let pt = |i: usize| sp.mv.pts[i].clone();
        let centre = |e: usize| sp.mv.circles[e].0.clone();
        match line {
            Normal::Line(i, j) => {
                let e = psub(&pt(j), &pt(i));
                let mid = pscale(&padd(&pt(i), &pt(j)), &curve::kx(0.5));
                let chord = [i, j].into_iter().find(|&a| [i, j].contains(&((a + 1) % sp.mv.pts.len())) && sp.mv.arc(a)).and_then(|a| {
                    let r = psub(&mid, &centre(a));
                    let rr = pdot(&r, &r);
                    curve::hull(|t| rr.at(curve::Sl::of(t)).e, sp.ta, sp.tb).filter(|v| v.lo > 0.0)?;
                    let at = |x: &curve::X| x.at(curve::Sl::of(I::point(0.5 * (sp.ta + sp.tb)))).e.mid();
                    let same = at(&r[0]) * at(&e[1]) - at(&r[1]) * at(&e[0]) >= 0.0;
                    Some(if same { r } else { psub(&[curve::kx(0.0), curve::kx(0.0)], &r) })
                });
                (chord.unwrap_or_else(|| [e[1].clone(), psub(&[curve::kx(0.0), curve::kx(0.0)], &e)[0].clone()]), vec![mid, pt(i), pt(j)])
            }
            Normal::Arc(e, i) => (psub(&pt(i), &centre(e)), vec![pt(i)]),
            Normal::Toward(e, i) => (psub(&centre(e), &pt(i)), vec![pt(i)]),
        }
    }

    /// A line whose normal and point both move linearly: a plane where it hardly turns
    /// over the span, else its exact quadratic; None where neither is read.
    fn linear_line(&mut self, line: Normal, sp: &Span) -> Option<NodeId> {
        use curve::Ex;
        let (m, cs) = self.normal_of(line, sp);
        let c = &cs[0];
        let dz = sp.z1 - sp.z0;
        let (x, y) = (self.g.var(Var::X), self.g.var(Var::Y));
        let lin = |x: &curve::X| match **x {
            Ex::K(v) => Some((v, 0.0)),
            Ex::Lin(a, b) => Some((a, b)),
            _ => None,
        };
        if let (Some(mx), Some(my), Some(cx), Some(cy)) = (lin(&m[0]), lin(&m[1]), lin(&c[0]), lin(&c[1])) {
            let at = |t: f64| [mx.0 + mx.1 * t, my.0 + my.1 * t];
            let mid = at(0.5 * (sp.ta + sp.tb));
            let n0 = unit(mid);
            let side = cross(n0, at(sp.ta)).abs().max(cross(n0, at(sp.tb)).abs());
            let d1 = [mx.1, my.1];
            let foot = if dot(d1, d1) > 0.0 { (-dot([mx.0, my.0], d1) / dot(d1, d1)).clamp(sp.ta, sp.tb) } else { sp.ta };
            let least = norm(at(foot)).min(norm(at(sp.ta))).min(norm(at(sp.tb)));
            let reach = norm(sub(sp.hi, sp.lo));
            if n0.iter().all(|v| v.is_finite()) && least > 0.0 && side / least * reach * (1.0 + 1e-9) <= 100.0 * sp.mv.eps() {
                let (o0, o1) = (n0[0] * cx.0 + n0[1] * cy.0, n0[0] * cx.1 + n0[1] * cy.1);
                let s = o1 / dz;
                return Some(self.unit_plane([n0[0], n0[1], -s, -(o0 - s * sp.z0)], [x, y, sp.zc]));
            }
            let cs: Vec<[(f64, f64); 2]> = cs.iter().filter_map(|c| Some([lin(&c[0])?, lin(&c[1])?])).collect();
            return self.quadratic_line([mx, my], &cs, sp);
        }
        None
    }

    /// A line whose normal m and point c both move linearly, read as k m(z)·(p - c(z)): a
    /// polynomial of degree 2 in x, y and z, with no root and no quotient, of the sign and
    /// zero set of the distance to the line wherever m is not 0 (held over the span). k is
    /// at most 1 / |∇(m·(p - c))| over the span and the clamp box, by intervals: there
    /// p - c = α e + β m with e = (-m1, m0), so its z slope m'·(p - c) - m·c' is
    /// α m'·e + β m'·m - m·c'. None where m nears 0, or k would read under a thousandth.
    pub(super) fn quadratic_line(&mut self, m: [(f64, f64); 2], cs: &[[(f64, f64); 2]], sp: &Span) -> Option<NodeId> {
        use ink_core::interval::{I, add_o, div_o, inv_norm_down, mag, mul_o, sub_o, un};
        const PARTS: usize = 16;
        let dz = sp.z1 - sp.z0;
        // A coefficient pair over t made one over z, v0 + s z, as lowered.
        let in_z = |(a, b): (f64, f64)| {
            let s = b / dz;
            (a - s * sp.z0, s)
        };
        let (za, zb) = (sp.z0 + sp.ta * dz, sp.z0 + sp.tb * dz);
        let pad = 8.0 * f64::EPSILON * (za.abs().max(zb.abs()) + dz.abs());
        let (zl, zh) = (za.min(zb) - pad, za.max(zb) + pad);
        let cut = |k: usize| if k == PARTS { zh } else { zl + (zh - zl) * k as f64 / PARTS as f64 };
        let zs: Vec<I> = (0..PARTS).map(|k| I::new(cut(k), cut(k + 1))).collect();
        let m = m.map(in_z);
        let iv = I::point;
        let at = |(v0, s): (f64, f64), z: I| add_o(iv(v0), mul_o(iv(s), z));
        let mms: Vec<I> = zs.iter().map(|&z| add_o(un(UnOp::Square, at(m[0], z)), un(UnOp::Square, at(m[1], z)))).collect();
        let least = mms.iter().fold(f64::INFINITY, |a, v| a.min(v.lo));
        if !(least > 0.0 && least.is_finite()) {
            return None;
        }
        let (bx, by) = (I::new(sp.lo[0], sp.hi[0]), I::new(sp.lo[1], sp.hi[1]));
        let dm = [iv(m[0].1), iv(m[1].1)];
        let scale = |c: [(f64, f64); 2]| -> f64 {
            let dc = [iv(c[0].1), iv(c[1].1)];
            zs.iter().zip(&mms).fold(f64::INFINITY, |k, (&z, &mm)| {
                let (mv, cv) = ([at(m[0], z), at(m[1], z)], [at(c[0], z), at(c[1], z)]);
                let d = [sub_o(bx, cv[0]), sub_o(by, cv[1])];
                let alpha = div_o(sub_o(mul_o(d[1], mv[0]), mul_o(d[0], mv[1])), mm);
                let beta = div_o(add_o(mul_o(d[0], mv[0]), mul_o(d[1], mv[1])), mm);
                let (me, mm1) = (sub_o(mul_o(dm[1], mv[0]), mul_o(dm[0], mv[1])), add_o(mul_o(dm[0], mv[0]), mul_o(dm[1], mv[1])));
                let gz = sub_o(add_o(mul_o(alpha, me), mul_o(beta, mm1)), add_o(mul_o(mv[0], dc[0]), mul_o(mv[1], dc[1])));
                k.min(inv_norm_down(&[mag(mv[0]), mag(mv[1]), mag(gz)]))
            })
        };
        let (k, c) = cs.iter().map(|c| c.map(in_z)).map(|c| (scale(c), c)).filter(|(k, _)| k.is_finite() && *k > 0.0).max_by(|a, b| a.0.total_cmp(&b.0))?;
        if !(k * least.sqrt() > 1e-3) {
            return None;
        }
        // k folded into m: (k m)(z)·(p - c(z)), k m's coefficients enclosed in reals and
        // emitted within their enclosures. Their rounding δ tilts it by δ(z)·(p - c(z)),
        // of slope bounded over the box; k is taken a billionth short so that fits under 1.
        let k = k * (1.0 - 1e-9);
        let km = [m[0].0, m[0].1, m[1].0, m[1].1].map(|v| mul_o(iv(k), iv(v)));
        let emit = km.map(|v| v.mid());
        let [da, db, dc, dd] = std::array::from_fn(|i| {
            let e = mag(sub_o(iv(emit[i]), km[i]));
            I::new(-e, e)
        });
        let z = I::new(zl, zh);
        let (ex, ey) = (add_o(da, mul_o(db, z)), add_o(dc, mul_o(dd, z)));
        let (px, py) = (sub_o(bx, at(c[0], z)), sub_o(by, at(c[1], z)));
        let tilt = sub_o(add_o(mul_o(db, px), mul_o(dd, py)), add_o(mul_o(ex, iv(c[0].1)), mul_o(ey, iv(c[1].1))));
        if !(ink_core::interval::norm([mag(ex), mag(ey), mag(tilt)]) <= 5e-10) {
            return None;
        }
        let ramp = |doc: &mut Doc, (v0, s): (f64, f64)| doc.ramp(v0, s, sp.zc);
        let (mx, my) = (ramp(self, (emit[0], emit[1])), ramp(self, (emit[2], emit[3])));
        let (cx, cy) = (ramp(self, c[0]), ramp(self, c[1]));
        let (dx, dy) = (self.g.sub(sp.xc, cx), self.g.sub(sp.yc, cy));
        let (ax, ay) = (self.g.mul(mx, dx), self.g.mul(my, dy));
        let f = self.g.add(ax, ay);
        Some(self.lipschitz_1(f))
    }

    pub(super) fn moving_disc(&mut self, c: &curve::XP, r: &curve::X, sp: &Span) -> Result<NodeId, String> {
        use curve::{Ex, Val};
        use ink_core::interval::{I, mag};
        let (dc, dr) = ([Ex::d(&c[0]), Ex::d(&c[1])], Ex::d(r));
        let dz = sp.z1 - sp.z0;
        let iv = <I as Val>::bin;
        let sl = |x: &curve::X, t: I| x.at(curve::Sl::of(t)).e;
        let rate = curve::most(
            |t| {
                let d = [sl(&dc[0], t), sl(&dc[1], t)];
                let speed = <I as Val>::sqrt(iv(BinOp::Add, iv(BinOp::Mul, d[0], d[0]), iv(BinOp::Mul, d[1], d[1])));
                iv(BinOp::Add, speed, I::point(mag(sl(&dr, t))))
            },
            sp.ta,
            sp.tb,
        )
        .ok_or_else(|| unbounded(sp))?;
        let (x, y) = (self.g.var(Var::X), self.g.var(Var::Y));
        let t = self.t_of(sp);
        let mut memo = HashMap::new();
        let (cx, cy, rr) = (self.lower_ex(&c[0], t, &mut memo), self.lower_ex(&c[1], t, &mut memo), self.lower_ex(r, t, &mut memo));
        let (dx, dy) = (self.g.sub(x, cx), self.g.sub(y, cy));
        let d = self.hypot(dx, dy);
        let mut f = self.g.sub(d, rr);
        if rate != 0.0 {
            let s = self.g.constant(unit_scale(rate, dz));
            f = self.g.mul(f, s);
        }
        Ok(self.lipschitz_1(f))
    }

    pub(super) fn hypot(&mut self, a: NodeId, b: NodeId) -> NodeId {
        let (sa, sb) = (self.g.un(UnOp::Square, a), self.g.un(UnOp::Square, b));
        let q = self.g.add(sa, sb);
        self.g.un(UnOp::Sqrt, q)
    }

    pub(super) fn lipschitz_1(&mut self, f: NodeId) -> NodeId {
        let one = self.g.constant(1.0);
        self.g.lipschitz(f, one)
    }

    pub(super) fn unit_plane(&mut self, v: [f64; 4], at: [NodeId; 3]) -> NodeId {
        let f = self.lin3(v, at);
        let k = ink_core::interval::inv_norm_down(&v[..3]).min(1.0);
        if k == 1.0 {
            return f;
        }
        let k = self.g.constant(k);
        self.g.mul(k, f)
    }

    pub(super) fn lin3(&mut self, [a, b, c, d]: [f64; 4], [x, y, z]: [NodeId; 3]) -> NodeId {
        let (a, b, d) = (self.g.constant(a), self.g.constant(b), self.g.constant(d));
        let (ax, by) = (self.g.mul(a, x), self.g.mul(b, y));
        let mut s = self.g.add(ax, by);
        if c != 0.0 {
            let c = self.g.constant(c);
            let cz = self.g.mul(c, z);
            s = self.g.add(s, cz);
        }
        self.g.add(s, d)
    }

    pub(super) fn t_of(&mut self, sp: &Span) -> NodeId {
        let (z0, dz) = (self.g.constant(sp.z0), self.g.constant(sp.z1 - sp.z0));
        let d = self.g.sub(sp.zc, z0);
        self.g.bin(BinOp::Div, d, dz)
    }

    pub(super) fn ramp(&mut self, v0: f64, k: f64, z: NodeId) -> NodeId {
        let v0 = self.g.constant(v0);
        if k == 0.0 {
            return v0;
        }
        let k = self.g.constant(k);
        let kz = self.g.mul(k, z);
        self.g.add(kz, v0)
    }

    pub(crate) fn flat_polygon(&mut self, input: &[[f64; 3]]) -> Result<NodeId, String> {
        let key = flat_key(input);
        let rules = self.g.rules();
        let (f, exact) = match self.lowered.get(&key) {
            Some(&(f, kept, exact)) if kept == rules => (f, exact),
            _ => {
                let t = Solved::of(self.source.as_ref().map(|o| &*o.polygons), FLAT, key.clone(), || polygon_with_box(input));
                let (tree, _) = t.as_ref().as_ref().map_err(String::clone)?;
                // Edges along the axes are faces floats hold exactly: built of those alone, and shown to be
                // the polygon written, it is that polygon and not one near it.
                let original = exact_on_axes(tree, input);
                let rebuilt = if original { None } else { rectangles(input).filter(|q| exact_on_axes(q, input)) };
                let exact = original || rebuilt.is_some();
                let mut f = self.lower_profile(rebuilt.as_ref().unwrap_or(tree), None)?;
                if rebuilt.is_some() {
                    // A plain max of slabs mitres each corner. Use the Euclidean
                    // distance outside each rectangle, also when read as a raw field.
                    f = ink_core::distance::exact(&mut self.g, f);
                } else if has_disc(tree) {
                    f = self.lipschitz_1(f);
                }
                if self.g.rules() == rules {
                    self.lowered.insert(key, (f, rules, exact));
                }
                (f, exact)
            }
        };
        // The allowance bounds how far the shape built may be from the one written: one proven to be it has
        // none. Within a band an edge a cut meets (a tab's side on the outline's) could stand a hair proud of
        // the cut, a fin of material no part has.
        Ok(if exact { f } else { self.allowed(f, ALLOWED * allowance(input), "polygon allowance") })
    }

    pub(super) fn lower_profile(&mut self, a: &T, sp: Option<&Span>) -> Result<NodeId, String> {
        let (x, y) = (self.g.var(Var::X), self.g.var(Var::Y));
        match a {
            &T::Lin(a0, b0, c0, line) => {
                let Some(sp) = sp.filter(|_| line.is_some()) else {
                    for (v, (p, q)) in [(x, (a0, b0)), (y, (b0, a0))] {
                        if q == 0.0 && p.abs() == 1.0 {
                            let at = self.g.constant(-c0 * p);
                            let f = self.g.sub(v, at);
                            return Ok(if p > 0.0 { f } else { self.g.neg(f) });
                        }
                    }
                    return Ok(self.unit_plane([a0, b0, 0.0, c0], [x, y, x]));
                };
                let line = line.expect("a drafted line is the loop's");
                if let Normal::Line(i, j) = line
                    && let Some(&w) = sp.mv.on_walls[i].iter().find(|w| sp.mv.on_walls[j].contains(w))
                {
                    let (n, k, s) = sp.mv.planes[w].expect("a line wall");
                    let sg = (a0 * n[0] + b0 * n[1]).signum();
                    return Ok(self.unit_plane([sg * n[0], sg * n[1], -sg * s, -sg * k], [x, y, sp.zc]));
                }
                self.curved_line(line, sp)
            }
            &T::Disc(cx, cy, r, edge) => {
                if let Some(sp) = sp {
                    let (c, r) = &sp.mv.circles[edge.expect("a drafted disc is a loop edge's")];
                    return self.moving_disc(c, r, sp);
                }
                let (cx, cy, r) = (self.g.constant(cx), self.g.constant(cy), self.g.constant(r));
                let (dx, dy) = (self.g.sub(x, cx), self.g.sub(y, cy));
                let d = self.hypot(dx, dy);
                Ok(self.g.sub(d, r))
            }
            T::Round { c, r, n0, n1, drafted } => {
                if sp.is_some() {
                    let mut ids = Vec::with_capacity(drafted.len());
                    for d in drafted {
                        let id = self.lower_profile(d, sp)?;
                        if !ids.contains(&id) {
                            ids.push(id);
                        }
                    }
                    return Ok(self.reduce(BinOp::Max, &ids));
                }
                let (c, r, n0, n1) = (*c, *r, *n0, *n1);
                let kr = self.g.constant(r);
                let mut plane = |n: P| {
                    if n[0] == 0.0 && n[1].abs() == 1.0 {
                        let at = self.g.constant(c[1]);
                        let f = self.g.sub(y, at);
                        return if n[1] > 0.0 { f } else { self.g.neg(f) };
                    }
                    if n[1] == 0.0 && n[0].abs() == 1.0 {
                        let at = self.g.constant(c[0]);
                        let f = self.g.sub(x, at);
                        return if n[0] > 0.0 { f } else { self.g.neg(f) };
                    }
                    self.unit_plane([n[0], n[1], 0.0, -(n[0] * c[0] + n[1] * c[1])], [x, y, x])
                };
                let (l0, l1) = (plane(n0), plane(n1));
                let dot01 = dot(n0, n1);
                if dot01.abs() <= 1e-12 {
                    let e = self.g.bin(BinOp::Emax, l0, l1);
                    return Ok(self.g.sub(e, kr));
                }
                let (t0, t1) = (plane([-n0[1], n0[0]]), plane([n1[1], -n1[0]]));
                let v = self.g.max(l0, l1);
                let s = self.g.min(t0, t1);
                let e = self.g.bin(BinOp::Emax, v, s);
                // When dot(n0, n1) <= 0 (sweep >= 90 deg), v <= 0 implies s <= v <= 0, so emax(v, s) == v.
                let d = if dot01 <= 0.0 {
                    e
                } else {
                    let z = self.g.constant(0.0);
                    let inside = self.g.min(v, z);
                    let outside = self.g.max(z, e);
                    self.g.add(inside, outside)
                };
                Ok(self.g.sub(d, kr))
            }
            T::Neg(a) => {
                let a = self.lower_profile(a, sp)?;
                Ok(self.g.neg(a))
            }
            T::Max(v) | T::Min(v) => {
                let max = matches!(a, T::Max(_));
                fn flat<'a>(a: &'a T, max: bool, out: &mut Vec<&'a T>) {
                    match a {
                        T::Max(v) if max => v.iter().for_each(|a| flat(a, max, out)),
                        T::Min(v) if !max => v.iter().for_each(|a| flat(a, max, out)),
                        _ => out.push(a),
                    }
                }
                let mut leaves = Vec::new();
                v.iter().for_each(|a| flat(a, max, &mut leaves));
                let mut ids: Vec<NodeId> = Vec::with_capacity(leaves.len());
                for a in leaves {
                    let id = self.lower_profile(a, sp)?;
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                Ok(self.reduce(if max { BinOp::Max } else { BinOp::Min }, &ids))
            }
        }
    }
}

pub(super) fn has_disc(a: &T) -> bool {
    match a {
        T::Disc(..) | T::Round { .. } => true,
        T::Lin(..) => false,
        T::Neg(a) => has_disc(a),
        T::Max(v) | T::Min(v) => v.iter().any(has_disc),
    }
}
