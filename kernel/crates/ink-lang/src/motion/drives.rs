use super::*;

pub(super) const DRIVE: &str = "searched over one period of the drive every read of t passes through (each shape turned with it repeating by its own turn symmetry): that period's angles stand for every moment";

pub(super) struct Drive {
    pub(super) node: u32,
    pub(super) window: (f64, f64),
    pub(super) range: (f64, f64),
    pub(super) slack: f64,
    #[cfg_attr(not(test), expect(dead_code))]
    pub(super) travel: f64,
}

pub(super) fn xy_radius(lo: V3, hi: V3) -> f64 {
    lo[0].abs().max(hi[0].abs()).hypot(lo[1].abs().max(hi[1].abs())).next_up()
}

/// The drive a search over a turn reads the claim (its roots) through.
pub(super) fn drive(v: &mut ModelView, claim: &Claim, roots: &[u32], span: (f64, f64), k: u32, first: Option<u32>) -> Option<Drive> {
    over_bands(v, roots, |v, _| drive_over(v, claim, roots, span, k, first))
}

fn drive_over(v: &mut ModelView, claim: &Claim, roots: &[u32], span: (f64, f64), k: u32, first: Option<u32>) -> Option<Drive> {
    use ink_core::symmetry::{Order, Symmetry, turn_symmetry};
    // A shape's own turn symmetry, at the values its fixed params have (a fold of
    // 2 pi / blades is one of a number), or a cover's as `covered` placed it. One
    // with slack only where the claim may read it by one (`slack_read`).
    let symmetry = |v: &mut ModelView, w: u32, shape: u32| {
        let sym = match v.covers.iter().find(|c| c.0 == w) {
            Some(c) => c.1,
            None => {
                let fixed = fixed_params(v, shape);
                turn_symmetry(&v.doc.g, fixed)
            }
        };
        match sym.slack > 0.0 && !slack_read(&v.doc.g, claim, roots, w) {
            true => Symmetry { order: Order::Of(1), slack: 0.0 },
            false => sym,
        }
    };
    let mut tries = tries(v, roots, k)?;
    if let Some(d) = first.filter(|d| v.doc.g.reachable(roots).contains(d)) {
        tries.retain(|&x| x != d);
        tries.insert(0, d);
    }
    let g = &v.doc.g;
    // What the claim reads, a cover read whole: it stands for the placements it is
    // made of, which turn within its slack of it.
    let reached = {
        let covers: std::collections::HashSet<u32> = v.covers.iter().map(|c| c.0).collect();
        let (mut seen, mut todo) = (std::collections::HashSet::new(), roots.to_vec());
        while let Some(n) = todo.pop() {
            if !seen.insert(n) || covers.contains(&n) {
                continue;
            }
            todo.extend(node_reads(g, n));
        }
        seen
    };
    let moving = |n: u32| g.depends_on_t(n);
    let placed: Vec<(u32, crate::Placed)> =
        v.doc.placements().into_iter().filter(|(w, p)| reached.contains(w) && p.at.r.iter().flatten().chain(&p.at.t).any(|&n| moving(n)) && !g.depends_on_t(p.shape)).collect();
    let (mut shapes, mut rows) = (Vec::new(), Vec::new());
    for (w, p) in placed {
        if ink_kernel::stop::reached() {
            return None;
        }
        let sym = symmetry(v, w, p.shape);
        if sym.order != Order::Of(1) {
            shapes.push((w, p, sym));
        } else if let Some(pitch) = stand::row_pitch(v, p.shape) {
            rows.push((w, p, pitch));
        }
    }
    let g = &v.doc.g;
    let mut every: Vec<(u32, crate::Placed)> = v.doc.placements().into_iter().filter(|(w, p)| reached.contains(w) && !g.depends_on_t(p.shape)).collect();
    // Identity placements aren't recorded. A fixed side at the origin still
    // turns in the carrier frame and must contribute its own symmetry.
    if let Claim::Disjoint(a, b) | Claim::Clearance(a, b, _) = *claim {
        for side in [a, b] {
            if !v.doc.g.depends_on_t(side) && !every.iter().any(|&(w, _)| w == side) {
                every.push((side, crate::Placed { shape: side, at: v.doc.identity() }));
            }
        }
    }
    let every: Vec<(u32, crate::Placed, ink_core::symmetry::Symmetry)> = every.into_iter().map(|(w, p)| (w, p, symmetry(v, w, p.shape))).collect();
    for d in tries {
        if ink_kernel::stop::reached() {
            return None;
        }
        let found = through(v, roots, &shapes, &rows, d, span, k).or_else(|| carried_round(v, claim, roots, &every, d, span, k));
        if let Some(x) = found {
            return (!ink_kernel::stop::reached()).then_some(x);
        }
    }
    None
}

struct DriveParam {
    tn: u32,
    by: std::collections::HashMap<u32, u32>,
    range: interval::I,
    ctx: Ctx,
}

fn drive_param(v: &mut ModelView, d: u32, span: (f64, f64), k: u32) -> Option<DriveParam> {
    // A drive is one number at a moment: what reads a coordinate is a number at each
    // point, and two shapes read through it do not share one.
    if v.doc.g.depends_on_spatial(d) {
        return None;
    }
    let tn = v.doc.g.var(Var::T);
    let a = v.doc.g.var(Var::Param(k));
    let by: std::collections::HashMap<u32, u32> = [(d, a)].into();
    let over = Ctx { t: ink_core::eval::span_mid(span), t_span: Some(span), ..v.ctx.clone() };
    let range = ink_core::eval::eval_interval_scope(&Tape::new(&v.doc.g, d), &over, [interval::I::point(0.0); 3], None);
    if !(range.lo.is_finite() && range.hi.is_finite() && range.lo < range.hi) {
        return None;
    }
    let mut ctx = v.ctx.clone();
    if ctx.params.len() <= k as usize {
        ctx.params.resize(k as usize + 1, f64::NAN);
    }
    ctx.params[k as usize] = ink_core::eval::span_mid((range.lo, range.hi));
    let ctx = ctx.with_band(k, (range.lo, range.hi));
    Some(DriveParam { tn, by, range, ctx })
}

fn winding_rate(g: &ink_core::graph::Graph, a: Var, ctx: &Ctx, wound: &[(u32, i32)]) -> Option<Option<ink_core::period::Coef>> {
    use ink_core::period::{Coef, form};
    wound.iter().try_fold(None, |sum: Option<Coef>, &(n, m)| match form(&Tape::new(g, n), a, ctx)? {
        None => Some(sum),
        Some(c) => {
            let c = c.times(m as i128)?;
            match sum {
                None => Some(Some(c)),
                Some(s) => s.plus(c),
            }
        }
    })
}

fn carried_round(
    v: &mut ModelView,
    claim: &Claim,
    roots: &[u32],
    placed: &[(u32, crate::Placed, ink_core::symmetry::Symmetry)],
    d: u32,
    span: (f64, f64),
    k: u32,
) -> Option<Drive> {
    use ink_core::period::{Coef, Shown, period_kept};
    use ink_core::symmetry::Order;
    if placed.len() < 2 {
        return None;
    }
    let DriveParam { tn, by, range, ctx } = drive_param(v, d, span, k)?;
    let is_a = |x: Var| x == Var::Param(k);
    let is_const = |g: &ink_core::graph::Graph, n: u32, x: f64| {
        let i = ink_core::eval::eval_interval(&Tape::new(g, n), &ctx, [interval::I::point(0.0); 3], None);
        i.lo == x && i.hi == x
    };
    let mut each: Vec<(u32, ink_core::symmetry::Symmetry, Option<Coef>, [u32; 3], u32)> = Vec::new();
    for &(w, p, sym) in placed {
        if ink_kernel::stop::reached() {
            return None;
        }
        let r = p.at.r.map(|row| row.map(|n| v.doc.g.replace(n, &by)));
        let t = p.at.t.map(|n| v.doc.g.replace(n, &by));
        let g = &v.doc.g;
        if !(is_const(g, r[0][2], 0.0)
            && is_const(g, r[1][2], 0.0)
            && is_const(g, r[2][0], 0.0)
            && is_const(g, r[2][1], 0.0)
            && (is_const(g, r[2][2], 1.0) || is_const(g, r[2][2], -1.0)))
        {
            return None;
        }
        let moving = |n: u32| g.depends_on(n, is_a);
        Isometry::over(g, &r, &t, &ctx)?;
        ink_kernel::rigid::own_turn(g, &r, &ctx, moving)?;
        let turned = winding_rate(g, Var::Param(k), &ctx, &ink_kernel::rigid::carried(g, r[0][0], r[1][0], &ctx, moving)?)?;
        each.push((w, sym, turned, t, p.shape));
    }
    let first = each[0].3;
    let mut round: Option<Coef> = None;
    for e in &each[1..] {
        let off: Vec<u32> = (0..3).map(|j| v.doc.g.sub(e.3[j], first[j])).collect();
        let off = ink_kernel::rigid::simplified(&mut v.doc.g, &off, &ctx).unwrap_or(off);
        let g = &v.doc.g;
        let moving = |n: u32| g.depends_on(n, is_a);
        if moving(off[2]) {
            return None;
        }
        if !moving(off[0]) && !moving(off[1]) {
            if !(is_const(g, off[0], 0.0) && is_const(g, off[1], 0.0)) {
                return None;
            }
            continue;
        }
        let th = winding_rate(g, Var::Param(k), &ctx, &ink_kernel::rigid::carried(g, off[0], off[1], &ctx, moving)?)??;
        if round.is_some_and(|r| r != th) {
            return None;
        }
        round = Some(th);
    }
    let round = round?;
    let (mut map, mut kept, mut slack) = (by.clone(), Vec::new(), 0.0);
    let mut kept_ctx = ctx.clone();
    for (w, sym, turned, _, shape) in each {
        let less = round.times(-1)?;
        let mut angle = interval::mul_up(2.0, sym.slack);
        let own = match turned {
            None => Some(less),
            Some(c) => match c.plus(less) {
                Some(exact) => exact,
                None => {
                    // The orbit may use a rounded radian rate and the spin an
                    // exact degree conversion. Propose an integral ratio, then
                    // bound the angular drift between any two drive values.
                    if !slack_read(&v.doc.g, claim, roots, w) {
                        return None;
                    }
                    let multiple = (c.value().mid() / round.value().mid()).round() as i128;
                    let nominal = round.times(multiple)?;
                    let drift = interval::sub_o(c.value(), nominal.value());
                    if !drift.is_finite() || !drift.contains(0.0) {
                        return None;
                    }
                    angle = interval::add_up(angle, interval::mul_up(interval::mag(drift), interval::add_up(range.hi, -range.lo)));
                    nominal.plus(less)?
                }
            },
        };
        let coef = match (sym.order, own) {
            (Order::Of(n), Some(c)) => Some(c.times(n as i128)?),
            (Order::Of(_), None) | (Order::Every, _) => None,
        };
        if !angle.is_finite() {
            return None;
        }
        if angle > 0.0 {
            let (lo, hi, _) = v.whole(shape).then(|| v.bounds(shape)).flatten()?;
            slack = interval::add_up(slack, interval::mul_up(angle, xy_radius(lo, hi)));
            if !slack.is_finite() {
                return None;
            }
        }
        let kd = kept_ctx.params.len().max(v.doc.params.len()) as u32;
        kept_ctx.params.resize(kd as usize + 1, 0.0);
        kept_ctx = kept_ctx.with_band(kd, (0.0, 0.0));
        map.insert(w, v.doc.g.var(Var::Param(kd)));
        kept.push((Var::Param(kd), coef));
    }
    let tops: Vec<u32> = roots.iter().map(|&n| v.doc.g.replace(n, &map)).collect();
    if v.doc.g.reachable(&tops).iter().any(|&n| n == tn || matches!(v.doc.g.nodes[n as usize], Node::Var(Var::X | Var::Y | Var::Z))) {
        return None;
    }
    let tapes: Vec<Tape> = tops.iter().map(|&n| Tape::new(&v.doc.g, n)).collect();
    let Shown::Base(b) = period_kept(&tapes.iter().collect::<Vec<_>>(), Var::Param(k), &kept_ctx, &kept)? else { return None };
    Some(Drive { node: d, window: b.window((range.lo, range.hi))?, range: (range.lo, range.hi), slack, travel: range.hi - range.lo })
}

pub(super) fn tries(v: &ModelView, roots: &[u32], k: u32) -> Option<Vec<u32>> {
    let g = &v.doc.g;
    let tn = g.nodes.iter().position(|n| matches!(n, Node::Var(Var::T)))? as u32;
    let reach = g.reachable(roots);
    // Params derived from `k` depend on time values directly, not a rewritten drive.
    if reach.iter().any(|&n| matches!(g.nodes[n as usize], Node::Var(Var::Param(j)) if v.ctx.p_spans.is_derived(j) && v.ctx.p_spans.sources(j).contains(&k))) {
        return None;
    }
    let (mut on_t, mut on_p) = (std::collections::HashSet::new(), std::collections::HashSet::new());
    let mut ts: Vec<u32> = Vec::new();
    for &n in &reach {
        let (c, m) = g.nodes[n as usize].children();
        let node = g.nodes[n as usize];
        if n == tn || c[..m].iter().any(|a| on_t.contains(a)) {
            on_t.insert(n);
            ts.push(n);
        }
        if matches!(node, Node::Var(Var::X | Var::Y | Var::Z)) || c[..m].iter().any(|a| on_p.contains(a)) {
            on_p.insert(n);
        }
    }
    let at: std::collections::HashMap<u32, usize> = ts.iter().enumerate().map(|(i, &n)| (n, i)).collect();
    let first_root = roots.iter().filter_map(|r| at.get(r)).min().copied()?;
    let mut over = vec![0i64; ts.len() + 1];
    for (i, &n) in ts.iter().enumerate() {
        let (c, m) = g.nodes[n as usize].children();
        for a in &c[..m] {
            if let Some(&j) = at.get(a)
                && j + 1 < i
            {
                over[j + 1] += 1;
                over[i] -= 1;
            }
        }
    }
    let mut covered = 0;
    let mut chain: Vec<u32> = Vec::new();
    for (i, &n) in ts.iter().enumerate().take(first_root + 1) {
        covered += over[i];
        if on_p.contains(&n) {
            break;
        }
        if covered == 0 {
            chain.push(n);
        }
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Read {
        Lin,
        Kept,
        Other,
    }
    let read_of = |n: u32, read: &std::collections::HashMap<u32, Read>| {
        let (c, m) = g.nodes[n as usize].children();
        let arg = |a: u32| if on_t.contains(&a) { read.get(&a).copied().unwrap_or(Read::Other) } else { Read::Kept };
        let free = |a: u32| !on_t.contains(&a);
        let args: Vec<Read> = c[..m].iter().map(|&a| arg(a)).collect();
        if args.contains(&Read::Other) {
            return Read::Other;
        }
        if !args.contains(&Read::Lin) {
            return Read::Kept;
        }
        match g.nodes[n as usize] {
            Node::Un(UnOp::Neg | UnOp::Rad | UnOp::Deg, _) | Node::Tag(..) | Node::Real(_) => Read::Lin,
            Node::Un(UnOp::Sin | UnOp::Cos | UnOp::Tan, _) => Read::Kept,
            Node::Bin(BinOp::Add | BinOp::Sub, a, b) if (arg(a) == Read::Lin || free(a)) && (arg(b) == Read::Lin || free(b)) => Read::Lin,
            Node::Bin(BinOp::Mul, a, b) if free(a) || free(b) => Read::Lin,
            Node::Bin(BinOp::Div, _, b) if free(b) => Read::Lin,
            _ => Read::Other,
        }
    };
    let last = *chain.last()?;
    let mut read: std::collections::HashMap<u32, Read> = std::collections::HashMap::new();
    let mut keeps: Vec<Read> = Vec::new();
    let mut next = 1;
    for &n in &ts[at[&chain[0]]..=at[&last]] {
        if n == chain[0] {
            read.insert(n, Read::Lin);
            continue;
        }
        let r = read_of(n, &read);
        if chain.get(next) == Some(&n) {
            keeps.push(r);
            read.insert(n, Read::Lin);
            next += 1;
        } else {
            read.insert(n, r);
        }
    }
    let mut proposed = vec![last];
    for j in (0..keeps.len()).rev() {
        match keeps[j] {
            Read::Other => break,
            Read::Kept => proposed.push(chain[j]),
            Read::Lin => {}
        }
    }
    let mut tries = vec![tn];
    for d in proposed.into_iter().rev() {
        if !tries.contains(&d) {
            tries.push(d);
        }
    }
    Some(tries)
}

fn through(
    v: &mut ModelView,
    roots: &[u32],
    shapes: &[(u32, crate::Placed, ink_core::symmetry::Symmetry)],
    rows: &[(u32, crate::Placed, f64)],
    d: u32,
    span: (f64, f64),
    k: u32,
) -> Option<Drive> {
    use ink_core::period::{Coef, Shown, common_base, form, period_kept};
    use ink_core::symmetry::Order;
    let DriveParam { tn, by, range, ctx } = drive_param(v, d, span, k)?;
    let mut kept_ctx = ctx.clone();
    let (mut map, mut kept, mut also, mut slack) = (by.clone(), Vec::new(), Vec::new(), 0.0);
    let mut rates: Vec<(f64, f64)> = Vec::new();
    let is_a = |x: Var| x == Var::Param(k);
    for &(w, p, sym) in shapes {
        if ink_kernel::stop::reached() {
            return None;
        }
        let r = p.at.r.map(|row| row.map(|n| v.doc.g.replace(n, &by)));
        let g = &v.doc.g;
        let Some(wound) = ink_kernel::rigid::own_turn(g, &r, &ctx, |n| g.depends_on(n, is_a)) else { continue };
        let Some(rate) = winding_rate(g, Var::Param(k), &ctx, &wound) else { continue };
        if let Some(c) = rate {
            let reach = v.whole(p.shape).then(|| v.bounds(p.shape)).flatten().map_or(f64::INFINITY, |(lo, hi, _)| xy_radius(lo, hi));
            let c = c.value();
            rates.push((c.lo.abs().max(c.hi.abs()), reach));
        }
        let coef = match (sym.order, rate) {
            (Order::Of(n), Some(c)) => match c.times(n as i128) {
                Some(c) => Some(c),
                None => continue,
            },
            _ => None,
        };
        let moved = match sym.slack > 0.0 {
            false => 0.0,
            true => {
                let Some((lo, hi, _)) = v.whole(p.shape).then(|| v.bounds(p.shape)).flatten() else { continue };
                interval::mul_up(interval::mul_up(2.0, sym.slack), xy_radius(lo, hi))
            }
        };
        let kd = kept_ctx.params.len().max(v.doc.params.len()) as u32;
        kept_ctx.params.resize(kd as usize + 1, 0.0);
        kept_ctx = kept_ctx.with_band(kd, (0.0, 0.0));
        let stand = v.doc.g.var(Var::Param(kd));
        map.insert(w, stand);
        kept.push((Var::Param(kd), coef));
        let t = p.at.t.map(|n| v.doc.g.replace(n, &by));
        also.extend(ink_kernel::rigid::simplified(&mut v.doc.g, &t, &ctx).unwrap_or(t.to_vec()));
        slack = interval::add_up(slack, moved);
    }
    // A row slid along itself stands as a gear does, a pitch for a tooth. What it is moved by any other way is charged.
    let mut slid: Vec<Coef> = Vec::new();
    for &(w, p, pitch) in rows {
        let (r, t) = (p.at.r.map(|row| row.map(|n| v.doc.g.replace(n, &by))), p.at.t.map(|n| v.doc.g.replace(n, &by)));
        if r.iter().flatten().any(|&n| v.doc.g.depends_on(n, is_a)) {
            continue;
        }
        let own: Vec<Option<Option<Coef>>> = (0..3)
            .map(|j| {
                let g = &mut v.doc.g;
                let part: Vec<u32> = (0..3).map(|i| g.mul(r[i][j], t[i])).collect();
                let sum = g.add(part[0], part[1]);
                let sum = g.add(sum, part[2]);
                form(&Tape::new(g, sum), Var::Param(k), &ctx)
            })
            .collect();
        let [Some(Some(along)), Some(up), Some(out)] = own[..] else { continue };
        let Some(round) = along.round(pitch) else { continue };
        let rate = |c: Coef| interval::mag(c.value());
        for c in [up, out].into_iter().flatten() {
            slack = interval::add_up(slack, interval::mul_up(rate(c), interval::add_up(range.hi, -range.lo)));
        }
        rates.push((rate(along), 1.0));
        slid.push(round);
        let kd = kept_ctx.params.len().max(v.doc.params.len()) as u32;
        kept_ctx.params.resize(kd as usize + 1, 0.0);
        kept_ctx = kept_ctx.with_band(kd, (0.0, 0.0));
        map.insert(w, v.doc.g.var(Var::Param(kd)));
        kept.push((Var::Param(kd), None));
    }
    let tops: Vec<u32> = roots.iter().map(|&n| v.doc.g.replace(n, &map)).chain(also).collect();
    if v.doc.g.reachable(&tops).contains(&tn) {
        return None;
    }
    let tapes: Vec<Tape> = tops.iter().map(|&n| Tape::new(&v.doc.g, n)).collect();
    if slid.is_empty() {
        let Shown::Base(b) = period_kept(&tapes.iter().collect::<Vec<_>>(), Var::Param(k), &kept_ctx, &kept)? else { return None };
        if let Some(window) = b.window((range.lo, range.hi)) {
            return Some(Drive { node: d, window, range: (range.lo, range.hi), slack, travel: range.hi - range.lo });
        }
    }
    let none: Vec<(Var, Option<ink_core::period::Coef>)> = kept.iter().map(|k| (k.0, None)).collect();
    let Shown::Base(turns) = period_kept(&[], Var::Param(k), &kept_ctx, &kept)? else { return None };
    match period_kept(&tapes.iter().collect::<Vec<_>>(), Var::Param(k), &kept_ctx, &none)? {
        Shown::Base(rest) => slid.push(rest),
        Shown::Every if slid.is_empty() => return None,
        Shown::Every => {}
    }
    let rest = common_base(&slid)?;
    nearly(turns.shift(), rest.shift(), (range.lo, range.hi)).map(|(window, off)| {
        let moved = rates.iter().fold(0.0, |sum, &(rate, reach)| interval::add_up(sum, interval::mul_up(interval::mul_up(2.0, interval::mul_up(off, rate)), reach)));
        Drive { node: d, window, range: (range.lo, range.hi), slack: interval::add_up(slack, moved), travel: range.hi - range.lo }
    })
}

// Match rational multiples i*turns ~= j*rest (within 1e-9) and bound cumulative drift `off` over `range`.
fn nearly(turns: interval::I, rest: interval::I, range: (f64, f64)) -> Option<((f64, f64), f64)> {
    const NEARLY: u32 = 64;
    if !(turns.lo > 0.0 && rest.lo > 0.0 && turns.hi.is_finite() && rest.hi.is_finite()) {
        return None;
    }
    let (i, apart) = (1..=NEARLY)
        .flat_map(|i| (1..=NEARLY).map(move |j| (i, j)))
        .map(|(i, j)| {
            let (a, b) = (interval::mul_o(interval::I::point(i as f64), turns), interval::mul_o(interval::I::point(j as f64), rest));
            (i, (a.hi - b.lo).abs().max((b.hi - a.lo).abs()).next_up())
        })
        .find(|&(i, apart)| apart <= 1e-9 * i as f64 * turns.lo)?;
    let period = interval::mul_up(i as f64, turns.hi);
    let whole = ((range.1 - range.0) / (i as f64 * turns.lo)).ceil() + 1.0;
    let off = interval::mul_up(whole, apart);
    let end = interval::add_up(interval::add_up(range.0, period), interval::mul_up(2.0, off));
    (off.is_finite() && end < range.1).then_some(((range.0, end), off))
}

// Past 2^PARAM_SPLITS body sizes, even the finest t-subdivision sweeps over more than one body size.
const FAR: f64 = (1u32 << ink_kernel::scope::PARAM_SPLITS) as f64;

pub(super) fn sweeps_far(v: &mut ModelView, roots: &[u32], span: (f64, f64)) -> Option<String> {
    let (travel, own) = sweeps(v, roots, span, FAR)?;
    Some(format!(
        "a body it reads travels {travel:.1} over the span, over {FAR} times its size ({own:.2}). Even the finest pieces of t would sweep it by more than its size, so t ranged was not tried"
    ))
}

pub(super) fn sweeps(v: &mut ModelView, roots: &[u32], span: (f64, f64), far: f64) -> Option<(f64, f64)> {
    let within: Vec<u32> = v.doc.g.reachable(roots).into_iter().filter(|n| v.doc.placed.contains_key(n)).collect();
    let placed: Vec<(u32, u32, Xf)> = within
        .iter()
        .filter(|&&n| !within.iter().any(|&o| o != n && v.doc.g.reachable(&[o]).contains(&n)))
        .filter_map(|n| v.doc.placed.get(n).map(|p| (*n, p.shape, p.at)))
        .collect();
    let size = |(lo, hi): (V3, V3)| (0..3).map(|k| hi[k] - lo[k]).fold(0.0, f64::max);
    for (n, shape, at) in placed {
        if !claims::reads_t(v, &at.r.iter().flatten().chain(&at.t).copied().collect::<Vec<u32>>()) {
            continue;
        }
        // Where its boxes over the motion are known, the least of them is about its size: finding that may take longer than
        // the search this may spare.
        if let Some(pieces) = v.known.get(&n) {
            let met = || pieces.iter().filter(|p| p.0.0 <= span.1 && span.0 <= p.0.1).map(|p| p.1);
            if let (Some(own), Some(hull)) = (met().map(size).reduce(f64::min), met().reduce(ink_core::v3::box_union))
                && own > 0.0
                && size(hull) > far * own
            {
                return Some((size(hull), own));
            }
            continue;
        }
        // Travel divided by size is a shortcut for a rigid part. Bounding a
        // deforming wire over the span can cost more than the search itself.
        if claims::reads_t(v, &[shape]) {
            continue;
        }
        let local = v.whole(shape).then(|| v.bounds(shape)).flatten();
        let Some((lo, hi, _)) = local else { continue };
        let Some(iso) = Isometry::over(&v.doc.g, &at.r, &at.t, &Ctx { t_span: Some(span), ..v.ctx.clone() }) else { continue };
        let Some(pieces) = swept(&v.doc.g, &v.ctx, &Sweep::from(&iso), (lo, hi), span, false) else { continue };
        let hull = pieces.iter().map(|p| p.1).reduce(ink_core::v3::box_union).expect("pieces");
        let (own, travel) = (size((lo, hi)), size(hull));
        if own > 0.0 && travel > far * own {
            return Some((travel, own));
        }
    }
    None
}
