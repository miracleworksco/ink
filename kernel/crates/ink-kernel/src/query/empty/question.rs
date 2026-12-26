use super::*;
use crate::query::proof::{box_samples, confirm_inside, contract, scope_shares, share, signed, worked};
use crate::scope;
use ink_core::eval::{eval_grad, eval_interval, eval_point, eval_points};
use ink_core::sign::inside;

impl search::Question for Empty {
    type State = Pieces;
    type Witness = Witness;

    fn test(&self, n: &search::Node<Pieces>) -> search::Test<Pieces, Witness> {
        use search::Test::{Found, Open, Settled};
        let Some(b) = self.clip(n.b) else { return Settled };
        let ctx = &*n.ctx;
        let (from, given) = (n.state.0.tape(), n.state.1.tape());
        let mut ch = vec![BOTH; from.len()];
        let r = eval_interval(&from, ctx, b, Some(&mut ch));
        let cell = std::cell::OnceCell::new();
        let narrowed = || {
            cell.get_or_init(|| {
                n.state.2.as_ref().map(|(a, z)| {
                    let (a, z) = (a.tape(), z.tape());
                    let (mut cha, mut chz) = (vec![BOTH; a.len()], vec![BOTH; z.len()]);
                    eval_interval(&a, ctx, self.grown(b), Some(&mut cha));
                    eval_interval(&z, ctx, self.grown(b), Some(&mut chz));
                    (Except { a: a.narrowed(&cha), b: z.narrowed(&chz) }, (a, cha), (z, chz))
                })
            })
            .as_ref()
        };
        let except = || narrowed().map(|n| &n.0);
        let by_h = std::cell::OnceCell::new();
        let by_h = |x: [I; 3]| *by_h.get_or_init(|| Self::by_h(except(), ctx, x));
        let shallow = std::cell::OnceCell::new();
        let shallow = || *shallow.get_or_init(|| if n.state.2.is_none() { Allowed::Exact } else { self.shallow(except(), &by_h, ctx, b) });
        let settled = |a: Allowed, at: [I; 3]| {
            if a == Allowed::Loose {
                self.keep_loose(r.lo, at, ctx);
            }
            Settled
        };
        if r.clear_of_surface() {
            return Settled;
        }
        if r.none_inside() && shallow() != Allowed::No {
            return settled(shallow(), b);
        }
        if r.hi <= 0.0
            && let Some(w) = self.found_except(except(), r, ctx, b)
        {
            return Found(w);
        }
        let sub = from.narrowed(&ch);
        if self.by_section(&sub, &n.ctx, b) && shallow() != Allowed::No {
            return settled(shallow(), b);
        }
        let wide_cell = std::cell::OnceCell::<Arc<Tape>>::new();
        let wide = || {
            wide_cell.get_or_init(|| match self.tol > 0.0 {
                false => sub.clone(),
                true if 2 * sub.len() <= given.len() => {
                    let mut chw = vec![BOTH; given.len()];
                    eval_interval(&given, ctx, self.grown(b), Some(&mut chw));
                    given.narrowed(&chw)
                }
                true => given.clone(),
            })
        };
        let c: V3 = std::array::from_fn(|k| b[k].mid());
        if r.all_inside() && (self.cube_fits(b, c) || self.deep(&sub, wide(), &mut Confirm::new(ctx), c)) {
            return Found((c, At::of(ctx), eval_point(&sub, ctx, c)));
        }
        let Some(narrow) = contract(&sub, ctx, b) else { return Settled };
        let mut signed = signed(&sub, ctx, narrow);
        if narrow != b {
            let rs = eval_interval(&signed, ctx, narrow, None);
            if rs.clear_of_surface() {
                return Settled;
            }
            if rs.none_inside() && shallow() != Allowed::No {
                return settled(shallow(), narrow);
            }
        }
        let (whole, b) = (b, narrow);
        let (ps, ts) = (scope::splittable(&signed, ctx, scope::PARAM_SPLITS), scope::spans_t(&signed, ctx));
        let held = |signed: &Tape, mid: &Ctx, shares: &[(u32, f64)]| -> Vec<u32> {
            let gs = scope::groups(signed, ctx, &ps);
            if gs.is_empty() {
                return Vec::new();
            }
            let next =
                |g: &[u32]| g.iter().copied().max_by(|&i, &j| share(shares, i).total_cmp(&share(shares, j)).then(scope::halvings(ctx, j).total_cmp(&scope::halvings(ctx, i))));
            let halves = |g: &(Vec<u32>, Tape)| {
                next(&g.0).is_some_and(|k| {
                    let (lo, hi) = scope::halves(ctx, k);
                    eval_interval(&g.1, &lo, b, None).lo >= 0.0 || eval_interval(&g.1, &hi, b, None).lo >= 0.0
                })
            };
            let near = |g: &(Vec<u32>, Tape)| eval_interval(&g.1, mid, b, None).lo - g.0.iter().map(|&k| share(shares, k)).sum::<f64>();
            let nearest = |only: &dyn Fn(&(Vec<u32>, Tape)) -> bool| {
                gs.iter()
                    .enumerate()
                    .filter(|g| only(g.1))
                    .map(|(j, g)| (j, near(g)))
                    .fold(None, |a: Option<(usize, f64)>, (j, x)| if a.is_some_and(|a| !(x > a.1)) { a } else { Some((j, x)) })
            };
            let halvable = |k: usize| n.b[k].hi - n.b[k].lo > 1.5 * self.finest;
            let space_narrows = gs.iter().any(|g| g.1.space_read().iter().enumerate().any(|(k, &r)| r && halvable(k)));
            let best = nearest(&halves).or_else(|| if space_narrows { None } else { nearest(&|_| true) });
            gs.iter().enumerate().filter(|&(j, _)| Some(j) != best.map(|x| x.0)).flat_map(|(_, g)| g.0.iter().copied()).collect()
        };
        let mid = (!ps.is_empty() || ts).then(|| scope::middle(ctx, ts));
        let (mut params, mut t, mut rates, mut centred) = (Vec::new(), 0.0, None, false);
        if let Some(mid) = &mid {
            let m = eval_interval(&signed, mid, b, None);
            if m.all_inside() && self.deep(&sub, wide(), &mut Confirm::new(mid), c) {
                return Found((c, At::of(mid), eval_point(&sub, mid, c)));
            }
            if m.none_inside() {
                let mut chp = vec![BOTH; signed.len()];
                let (r1, blur) = ink_core::eval::eval_interval_scope_blur(&signed, ctx, b, Some(&mut chp));
                if r1.none_inside() && shallow() != Allowed::No {
                    return settled(shallow(), b);
                }
                signed = signed.narrowed(&chp);
                if shallow() != Allowed::No && crate::centred::centred_at_least(&[(&signed, 0.0)], ctx, b, 0.0) {
                    return settled(shallow(), b);
                }
                centred = true;
                let (shares, tb) = scope_shares(ctx, &[(&blur, 1.0)]);
                let held = held(&signed, mid, &shares);
                params = ps.iter().filter(|k| !held.contains(k)).map(|&k| (k, share(&shares, k))).collect();
                t = if ts { tb } else { 0.0 };
                rates = Some(ink_core::eval::eval_interval_grad(&signed, ctx, b));
            }
        }
        let still = signed.space_read().map(|r| !r);
        let pts = box_samples(b, 4);
        let mut v = Vec::new();
        eval_points(&sub, ctx, &pts, &mut v);
        let within = |k: usize| (0..3).all(|a| b[a].contains(pts[k][a]));
        let mut below: Vec<usize> = (0..pts.len()).filter(|&k| inside(v[k]) && within(k)).collect();
        below.sort_by(|&i, &j| v[i].total_cmp(&v[j]));
        let tries = if self.tol == 0.0 { below.len() } else { DEEP_TRIES };
        let mut confirm = (!below.is_empty()).then(|| Confirm::new(ctx));
        if let Some(&k) = below.iter().take(tries).find(|&&k| confirm.as_mut().is_some_and(|c| self.deep(&sub, wide(), c, pts[k]))) {
            return Found((pts[k], At::of(ctx), v[k]));
        }
        // A speed rule: skipping a bound never makes a wrong answer.
        use crate::centred::Settles;
        let bounded = below.is_empty() && !centred;
        let settles = || match self.tol > 0.0 {
            _ if shallow() == Allowed::No => Settles::No,
            true => match crate::centred::centred_settles(&signed, ctx, b, self.tol, bounded) {
                Settles::Covered if !by_h(self.grown(b)) => Settles::No,
                s => s,
            },
            false if bounded && crate::centred::centred_at_least(&[(&signed, 0.0)], ctx, b, 0.0) => Settles::AtLeast,
            false => Settles::No,
        };
        // The centred bound settles most boxes air would: one it bounds at least 0 is settled as
        // air settles it, so air need not be read.
        let early = (bounded && shallow() != Allowed::No).then(settles);
        if early == Some(Settles::AtLeast) {
            return settled(shallow(), b);
        }
        if bounded && ink_core::sign::air(&signed, ctx, b) {
            if shallow() != Allowed::No {
                return settled(shallow(), b);
            }
            if let Some(e) = except()
                && Self::by_h(Some(e), ctx, b)
                && let at @ (Allowed::Exact | Allowed::Loose) = self.at_edge(e, ctx, b, I::none_inside)
            {
                return settled(at, b);
            }
            if let Some(at) = self.in_b(except(), ctx, b) {
                return settled(at, b);
            }
        }
        match early.unwrap_or_else(settles) {
            Settles::AtLeast => return settled(shallow(), b),
            Settles::Covered => return settled(self.in_b(except(), ctx, b).unwrap_or(Allowed::Loose), b),
            Settles::No => {}
        }
        // The shallow check above is already cached. If it failed, no
        // combination of select branches can settle this subset box here.
        if bounded && shallow() != Allowed::No && sub.ssa.iter().any(|x| matches!(x.op, ink_core::tape::Op::Select)) {
            worked(&sub);
            if ink_core::eval::eval_interval_derivative_cases(&sub, ctx, b).is_some_and(I::none_inside)
                || ink_core::eval::eval_interval_switches_none_inside(&sub, ctx, b)
                || ink_core::eval::eval_interval_cases_none_inside(&sub, ctx, b)
            {
                return settled(shallow(), b);
            }
        }
        let sides = b.map(|x| x.hi - x.lo);
        // A pulley tilted by rounding its placement reads all three axes. Where
        // even the finest grid cannot cover a side, try a column along it.
        // Little change on a line through the lowest sample is only a hint.
        // The cover checks each proposed outside point over the entire side.
        // Subset queries pay for both fields at the boundary, so keep their
        // ordinary split order.
        let long = sides.map(|s| s / 8.0 > self.tol);
        let columns = if self.tol > 0.0 && n.state.2.is_none() && !ts && ps.is_empty() && !still.contains(&true) && long.contains(&true) {
            let j = (0..v.len()).min_by(|&i, &j| v[i].total_cmp(&v[j])).unwrap();
            let mut lines = ink_core::eval::SpatialIntervals::new(&signed, ctx);
            std::array::from_fn(|k| {
                if !long[k] {
                    return false;
                }
                let mut line = pts[j].map(I::point);
                line[k] = b[k];
                let r = lines.eval(line);
                r.hi - r.lo < self.finest
            })
        } else {
            still
        };
        let cover = Cover { still: columns, ..self.cover() };
        if cover.covered(&signed, &|| wide().as_ref(), &|r, x, p| Self::out_at(except(), r, x, p), ctx, b, sides, &pts, &v) {
            return settled(self.in_b(except(), ctx, b).unwrap_or(Allowed::Loose), b);
        }
        let shared = !params.is_empty() || t != 0.0;
        if let Some(mid) = mid.as_ref().filter(|_| params.is_empty() && t == 0.0)
            && cover.covered(&signed, &|| wide().as_ref(), &|r, x, p| Self::out_at(except(), r, x, p), mid, b, sides, &pts, &v)
        {
            let held = held(&signed, mid, &[]);
            let halved = ps.iter().filter(|k| !held.contains(k)).map(|&k| (Some(k), scope::halvings(ctx, k))).chain(ts.then(|| (None, self.t_halvings(ctx))));
            match halved.min_by(|x, y| x.1.total_cmp(&y.1)).map(|x| x.0) {
                Some(Some(k)) => params.push((k, f64::INFINITY)),
                Some(None) => t = f64::INFINITY,
                None => {}
            }
        }
        if !ps.is_empty() || !scope::read_params(&sub, ctx).is_empty() {
            let mut order: Vec<usize> = (0..pts.len()).filter(|&k| within(k)).collect();
            order.sort_by(|&i, &j| v[i].total_cmp(&v[j]));
            for &k in order.iter().take(4) {
                let Some((pushed, x)) = scope::pushed(&[&sub], ctx, pts[k]) else { continue };
                if inside(x[0]) && self.deep(&sub, wide(), &mut Confirm::new(&pushed), pts[k]) {
                    return Found((pts[k], At::of(&pushed), x[0]));
                }
            }
        }
        // When a crossing at midspan misses both quarter points, try bounding the
        // whole cell over shorter intervals. A sample never proves clearance:
        // both closed halves must pass. If either stays open, keep the original
        // spatial search, including its budget and choice of axis.
        if params.is_empty()
            && !ts
            && let [k] = ps[..]
            && shallow() == Allowed::Exact
        {
            fn clear(t: &Tape, ctx: &Ctx, b: [I; 3], k: u32) -> bool {
                if eval_interval(t, ctx, b, None).none_inside() || crate::centred::centred_at_least(&[(t, 0.0)], ctx, b, 0.0) {
                    return true;
                }
                if scope::halvable(&[k], ctx, scope::PARAM_SPLITS).is_empty() {
                    return false;
                }
                let (a, z) = scope::halves(ctx, k);
                clear(t, &a, b, k) && clear(t, &z, b, k)
            }
            let (a, z) = scope::halves(ctx, k);
            let misses = |at: &Ctx| eval_interval(&signed, &scope::middle(at, false), b, None).none_inside();
            if misses(&a) && misses(&z) && clear(&signed, &a, b, k) && clear(&signed, &z, b, k) {
                return Settled;
            }
        }
        let hw: V3 = std::array::from_fn(|k| if still[k] { 0.0 } else { 0.5 * (n.b[k].hi - n.b[k].lo) });
        let spread = |g: &ink_core::interval::G| (0..3).map(|k| reach(ink_core::interval::mag(g.d[k]), sides[k])).sum::<f64>();
        let space = match &rates {
            Some(g) if !spread(g).is_finite() && (t > 0.0 || params.iter().any(|p| !(p.1 <= 0.0))) => match shared {
                true => {
                    let (across, shares, tb) = seams(&signed, ctx, b);
                    let by = |own: f64, seam: f64| if own.is_finite() || !(seam > 0.0) { own } else { seam };
                    params.iter_mut().for_each(|p| p.1 = by(p.1, share(&shares, p.0)));
                    t = by(t, tb);
                    across
                }
                false => [0.0; 3],
            },
            Some(g) => shares_of(hw, spread(g)),
            // Defer splitting a column. Only a genuinely unread axis is unsplittable:
            // the search still takes the widest remaining side when all shares are zero.
            None => std::array::from_fn(|k| if columns[k] { 0.0 } else { hw[k] }),
        };
        // The tapes narrowed here, kept as they are where there is room: built again, each is the same tape.
        // (Over the box they were narrowed over: what follows halves that one, not the part of it `contract` left.)
        let (ctx, about) = (&n.ctx, self.grown(whole));
        let wide = if self.tol > 0.0 && 2 * sub.len() <= given.len() {
            let w = wide();
            if 2 * w.len() <= given.len() { n.state.1.cut(&given, w, ctx, about, self.room) } else { n.state.1.clone() }
        } else {
            n.state.1.clone()
        };
        let except = match cell.into_inner() {
            Some(Some((e, (a, _), (z, _)))) => n.state.2.as_ref().map(|(ka, kz)| (ka.cut(&a, &e.a, ctx, about, self.room), kz.cut(&z, &e.b, ctx, about, self.room))),
            _ => n.state.2.clone(),
        };
        Open { bound: 0.0, smear: search::Smear { space, params, t, still }, state: (n.state.0.cut(&from, &sub, ctx, whole, self.room), wide, except) }
    }

    fn seek(&self, n: &search::Node<Pieces>) -> Option<Witness> {
        let b = self.clip(n.b)?;
        let ctx = &*n.ctx;
        let (sub, wide) = (&n.state.0.tape(), &n.state.1.tape());
        let pts = box_samples(b, 4);
        let mut v = Vec::new();
        eval_points(sub, ctx, &pts, &mut v);
        let mut order: Vec<usize> = (0..pts.len()).collect();
        order.sort_by(|&i, &j| v[i].total_cmp(&v[j]));
        let inside = |p: &V3| (0..3).all(|a| b[a].contains(p[a]));
        let mut confirm = Confirm::new(ctx);
        order.into_iter().take(DEEP_TRIES).find_map(|k| {
            let p = match self.tol {
                0.0 => confirm_inside(sub, ctx, pts[k], max_extent(b.map(|x| x.lo), b.map(|x| x.hi))).filter(inside)?,
                tol => {
                    let [f, gx, gy, gz] = eval_grad(sub, ctx, pts[k]);
                    let g2 = gx * gx + gy * gy + gz * gz;
                    let s = (f + 1.01 * 3f64.sqrt() * tol * g2.sqrt()) / g2;
                    let p = [pts[k][0] - s * gx, pts[k][1] - s * gy, pts[k][2] - s * gz];
                    (s.is_finite() && inside(&p) && self.deep(sub, wide, &mut confirm, p)).then_some(p)?
                }
            };
            Some((p, At::of(ctx), eval_point(sub, ctx, p)))
        })
    }
}

impl Empty {
    fn shallow(&self, except: Option<&Except>, by_h: &dyn Fn([I; 3]) -> bool, ctx: &Ctx, x: [I; 3]) -> Allowed {
        let Some(e) = except else { return Allowed::Exact };
        worked(&e.a);
        if eval_interval(&e.a, ctx, x, None).none_inside() {
            return Allowed::Exact;
        }
        let grown = self.grown(x);
        worked(&e.b);
        let sb = signed(&e.b, ctx, grown);
        if !(sb.zeros_rise(&ink_core::eval::eval_interval_grad_every(&sb, ctx, grown)) || by_h(grown)) {
            return Allowed::No;
        }
        self.at_edge(e, ctx, x, I::none_inside)
    }

    fn at_edge(&self, e: &Except, ctx: &Ctx, x: [I; 3], out: fn(I) -> bool) -> Allowed {
        let faces = (0..3).flat_map(|k| [(k, self.asked[k].lo, x[k].lo <= self.asked[k].lo), (k, self.asked[k].hi, x[k].hi >= self.asked[k].hi)]);
        let inside = faces.filter(|f| f.2).all(|(k, at, _)| {
            let mut face = x;
            face[k] = I::point(at);
            worked(&e.a);
            out(eval_interval(&e.a, ctx, face, None))
        });
        if inside {
            Allowed::Exact
        } else if self.tol > 0.0 {
            Allowed::Loose
        } else {
            Allowed::No
        }
    }

    fn in_b(&self, except: Option<&Except>, ctx: &Ctx, x: [I; 3]) -> Option<Allowed> {
        let e = except.filter(|_| self.tol > 0.0)?;
        worked(&e.b);
        ink_core::sign::solid(&e.b, ctx, self.grown(x)).then(|| self.at_edge(e, ctx, x, I::clear_of_surface))
    }

    fn by_h(except: Option<&Except>, ctx: &Ctx, x: [I; 3]) -> bool {
        fn parts(e: &Except, ctx: &Ctx, x: [I; 3], depth: u32) -> bool {
            worked(&e.a);
            let mut ch = vec![BOTH; if depth > 0 { e.a.len() } else { 0 }];
            if eval_interval(&e.a, ctx, x, (depth > 0).then_some(&mut ch)).none_inside() {
                return true;
            }
            worked(&e.b);
            let b = signed(&e.b, ctx, x);
            let rb = eval_interval(&b, ctx, x, None);
            if rb.clear_of_surface() || rb.all_inside() {
                return true;
            }
            let g = ink_core::eval::eval_interval_grad(&b, ctx, x);
            if (0..3).any(|k| g.d[k].lo > 0.0 || g.d[k].hi < 0.0) {
                return true;
            }
            if depth == 0 {
                return false;
            }
            let e = Except { a: e.a.narrowed(&ch), b };
            (0..8).all(|o: usize| parts(&e, ctx, ink_core::interval::octant(x, o), depth - 1))
        }
        except.is_none_or(|e| parts(e, ctx, x, 3))
    }

    pub(super) fn out_at(except: Option<&Except>, r: I, ctx: &Ctx, p: [I; 3]) -> bool {
        r.none_inside() && (r.clear_of_surface() || except.is_none_or(|e| eval_interval(&e.a, ctx, p, None).none_inside()))
    }

    fn found_except(&self, except: Option<&Except>, r: I, ctx: &Ctx, x: [I; 3]) -> Option<Witness> {
        let e = except?;
        if !(r.hi <= 0.0 && eval_interval(&e.a, ctx, x, None).all_inside()) {
            return None;
        }
        let c: V3 = std::array::from_fn(|k| x[k].mid());
        let deep = self.cube_fits(x, c)
            || self.cube_in_region(c).is_some_and(|cube| eval_interval(&e.a, ctx, cube, None).all_inside() && eval_interval(&e.b, ctx, cube, None).none_inside());
        deep.then(|| (c, At::of(ctx), eval_point(&e.a, ctx, c).max(-eval_point(&e.b, ctx, c))))
    }
}

#[test]
fn a_box_outside_a_needs_no_slopes_of_b() {
    use crate::query::proof::WORK;
    use ink_core::graph::{Graph, Var};

    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let xy = g.add(x, y);
    let e = Except { a: Arc::new(Tape::new(&g, x)), b: Arc::new(Tape::new(&g, xy)) };
    WORK.set((0, 0));
    assert!(Empty::by_h(Some(&e), &Ctx::new(0.0, vec![]), [I::new(0.0, 1.0); 3]));
    assert_eq!(WORK.get().0, e.a.len());
}
