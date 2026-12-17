use super::*;

fn section_holds(section: &Arc<Tape>, ctx: &Arc<Ctx>, r: I, lead: f64, floor: f64) -> (bool, usize) {
    let (lo, hi) = ([r.lo, 0.0, 0.0], [r.hi, 0.0, lead]);
    let Some((blo, bhi, _)) = bounds_quick(section, ctx, lo, hi) else { return (true, 0) };
    let mut finest = max_extent(blo, bhi) / 32.0;
    while finest > floor {
        finest *= 0.5;
    }
    let Some(root) = lattice(blo, bhi, finest) else { return (false, 0) };
    let q = Empty::new(0.0, (blo, bhi), (lo, hi), ctx, section, finest);
    let state = (Kept::of(section), Kept::of(section), None);
    let mut s = search::Search::new(&q, vec![search::Node { b: root, ctx: ctx.clone(), state }], search::Precision::holds(1.5 * finest));
    let held = matches!(s.finish(&q, SECTION_BOXES), search::Outcome::Proven);
    (held, s.tested())
}

/// A screw's cross-section of a tape (its lead, the section and the section's key): a function
/// of the tape alone, which neighbouring boxes share.
struct ScrewSection {
    lead: I,
    section: Arc<Tape>,
    key: Arc<str>,
}

/// Kept a while per thread, by the tape's allocation: a weak reference holds the address
/// while it is kept, so a tape alive with that address is that tape.
fn screw_section(sub: &Arc<Tape>) -> Option<Arc<ScrewSection>> {
    use ink_core::graph::Var;
    use ink_core::tape::Op;
    const KEPT: usize = 32;
    thread_local! {
        static KEPT_SECTIONS: std::cell::RefCell<std::collections::VecDeque<(std::sync::Weak<Tape>, Option<Arc<ScrewSection>>)>> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
    }
    let at = Arc::as_ptr(sub);
    if let Some(hit) = KEPT_SECTIONS.with_borrow(|k| k.iter().find(|e| std::sync::Weak::as_ptr(&e.0) == at).map(|e| e.1.clone())) {
        return hit;
    }
    let made = (|| {
        let s = ink_core::screw::screw(sub)?;
        let terms: Vec<(usize, bool)> = sub.conjuncts().into_iter().filter(|t| s.invariant(t.0)).map(|t| (t.0, t.1)).collect();
        if terms.is_empty() {
            return None;
        }
        let kept = sub.cone_terms(&terms);
        let ys: Vec<(usize, f64)> = kept.ssa.iter().enumerate().filter(|x| matches!(x.1.op, Op::Var(Var::Y))).map(|x| (x.0, 0.0)).collect();
        let section = Arc::new(kept.with_consts(&ys));
        let key: String = section.ssa.iter().map(|x| format!("{:?} {} {} {};", x.op, x.a, x.b, x.c)).collect();
        Some(Arc::new(ScrewSection { lead: s.lead, section, key: key.into() }))
    })();
    KEPT_SECTIONS.with_borrow_mut(|k| {
        if k.len() >= KEPT {
            k.pop_front();
        }
        k.push_back((Arc::downgrade(sub), made.clone()));
    });
    made
}

const SECTION_FAILS: usize = 4;

pub(super) const SECTION_BOXES: usize = 1 << 14;

impl Empty {
    pub(in crate::query) fn by_section(&self, sub: &Arc<Tape>, ctx: &Arc<Ctx>, b: [I; 3]) -> bool {
        use ink_core::graph::BinOp;
        use ink_core::tape::Op;
        if !sub.ssa.iter().any(|x| matches!(x.op, Op::Bin(BinOp::Atan2))) {
            return false;
        }
        let radius = |x: f64, y: f64| x.hypot(y);
        let near = |x: I| x.lo.max(-x.hi).max(0.0);
        let far = |x: I| x.lo.abs().max(x.hi.abs());
        let lo = radius(near(b[0]), near(b[1])) * (1.0 - 1e-15);
        let hi = radius(far(b[0]), far(b[1])) * (1.0 + 1e-15);
        if !(lo > 0.0 && hi.is_finite()) {
            return false;
        }
        let Some(found) = screw_section(sub) else { return false };
        let (s, section, key) = (&*found, &found.section, &found.key);
        let r = I::new(lo, hi);
        let wide = I::new(0.5 * lo, hi.max(radius(far(self.region[0]), far(self.region[1])) * (1.0 + 1e-15)));
        let (known, tried) = {
            let all = self.sections.lock().unwrap();
            let mine: Vec<&Section> = all.get(&**key).map_or(&[][..], |v| &v[..]).iter().filter(|x| Arc::ptr_eq(&x.ctx, ctx)).collect();
            let within = |x: &Section, w: I| x.r.lo <= w.lo && w.hi <= x.r.hi;
            let known = if mine.iter().any(|x| x.held && within(x, r)) {
                Some(true)
            } else if mine.iter().filter(|x| !x.held).count() >= SECTION_FAILS || mine.iter().any(|x| !x.held && r.lo <= x.r.lo && x.r.hi <= r.hi) {
                Some(false)
            } else {
                None
            };
            (known, mine.iter().any(|x| within(x, wide)))
        };
        if let Some(k) = known {
            return k;
        }
        let asked = |w: I| -> bool {
            let floor = self.finest.min(s.lead.lo) / 64.0;
            let (held, tested) = section_holds(section, ctx, w, s.lead.hi, floor);
            self.sections.lock().unwrap().entry(key.to_string()).or_default().push(Section { ctx: ctx.clone(), r: w, held, tested });
            held
        };
        (!tried && asked(wide)) || asked(r)
    }
}
