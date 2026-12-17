use crate::query::{Cover, box_samples};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_interval_grad, eval_points};
use ink_core::interval::{I, norm};
use ink_core::tape::{BOTH, Ins, Op, Tape};
use std::collections::HashMap;
use std::sync::Arc;

pub(super) struct Ask {
    pub(super) material: bool,
    pub(super) whole: Arc<Tape>,
    pub(super) cover: Cover,
    simplified: std::sync::Mutex<(HashMap<Box<[u8]>, Simplified>, usize)>,
}

type Simplified = (Arc<Tape>, Option<Arc<[u32]>>);

const SIMPLIFIED_BYTES: usize = 32 << 20;

impl Ask {
    pub(super) fn new(whole: &Arc<Tape>, e: f64) -> Ask {
        let all = [I::new(f64::NEG_INFINITY, f64::INFINITY); 3];
        let cover = Cover { tol: e, region: all, asked: all, sign: -1.0, read: [true; 3], still: [false; 3] };
        Ask { material: false, whole: whole.clone(), cover, simplified: Default::default() }
    }

    /// A zero plateau is air even when we reverse the field.
    pub(super) fn full(&self, r: I) -> bool {
        if self.material { r.clear_of_surface() } else { r.none_inside() }
    }

    pub(super) fn simplified(&self, choices: &[u8]) -> Simplified {
        if let Some(s) = self.simplified.lock().expect("simplified").0.get(choices) {
            return s.clone();
        }
        let sub = self.whole.simplify(choices);
        let ids: Option<Arc<[u32]>> = values_of(&self.whole, choices, &sub).map(Into::into);
        let s = (Arc::new(sub), ids);
        let mut kept = self.simplified.lock().expect("simplified");
        let bytes = choices.len() + s.0.bytes() + 4 * s.1.as_ref().map_or(0, |i| i.len());
        if kept.1 + bytes > SIMPLIFIED_BYTES {
            *kept = Default::default();
        }
        kept.1 += bytes;
        kept.0.insert(choices.into(), s.clone());
        s
    }

    pub(super) fn thin(&self, t: &Tape, ctx: &Ctx, b: [I; 3]) -> bool {
        let side = b.map(|x| x.hi - x.lo);
        if !(self.cover.tol > 0.0) || norm(side) > 8.0 * self.cover.tol {
            return false;
        }
        let pts = box_samples(b, 4);
        let mut v = Vec::new();
        eval_points(t, ctx, &pts, &mut v);
        let wide = std::cell::OnceCell::new();
        let grown = || {
            wide.get_or_init(|| {
                let mut ch = vec![BOTH; self.whole.len()];
                eval_interval(&self.whole, ctx, self.cover.grown(b), Some(&mut ch));
                self.whole.simplify(&ch)
            })
        };
        self.cover.covered(t, &grown, &|r: I, _: &Ctx, _: [I; 3]| r.all_inside(), ctx, b, side, &pts, &v)
    }

    pub(super) fn deep(&self, ctx: &Ctx, b: [I; 3]) -> bool {
        fn full_cube(ask: &Ask, ctx: &Ctx, b: [I; 3], depth: u32) -> bool {
            let r = eval_interval(&ask.whole, ctx, b, None);
            if ask.full(r) {
                return true;
            }
            if depth == 0 || r.all_inside() {
                return false;
            }
            (0..8).all(|o: usize| full_cube(ask, ctx, std::array::from_fn(|k| if o >> k & 1 == 0 { I::new(b[k].lo, b[k].mid()) } else { I::new(b[k].mid(), b[k].hi) }), depth - 1))
        }
        let e = self.cover.tol;
        // Material cells can include zeros on their boundary. At equality
        // a closed ball touches those faces and needs a strict field proof.
        let side = b[0].hi - b[0].lo;
        if side > 2.0 * e || !self.material && side == 2.0 * e {
            return true;
        }
        full_cube(self, ctx, b.map(|x| I::new((x.mid() - e).next_down(), (x.mid() + e).next_up())), 3)
    }

    /// Capped at 64 accepted steps so climbing into an unbounded outside cannot spin. A guess: `deep_at` shows it.
    pub(super) fn climb(&self, ctx: &Ctx, mut p: V3, mut step: f64) -> V3 {
        let mut v = ink_core::eval::eval_point(&self.whole, ctx, p);
        let least = step / 1024.0;
        let mut taken = 0usize;
        while step > least && taken < 64 {
            let g = eval_interval_grad(&self.whole, ctx, p.map(I::point)).d.map(|d| d.mid());
            let len = norm(g);
            if !(len > 0.0 && len.is_finite()) {
                break;
            }
            let q: V3 = std::array::from_fn(|k| p[k] + step * g[k] / len);
            let w = ink_core::eval::eval_point(&self.whole, ctx, q);
            if w > v && w.is_finite() {
                (p, v) = (q, w);
                taken += 1;
            } else {
                step *= 0.5;
            }
        }
        p
    }

    pub(super) fn deep_at(&self, ctx: &Ctx, p: V3) -> bool {
        self.deep(ctx, p.map(I::point))
    }
}

pub(super) fn values_of(whole: &Tape, choices: &[u8], sub: &Tape) -> Option<Vec<u32>> {
    let live = whole.live(choices);
    let ids: Vec<u32> = (0..whole.len()).filter(|&i| live[i] && whole.picked(choices, i) == i).map(|i| i as u32).take(sub.len()).collect();
    let same = |a: Op, b: Op| Tape::op_words(a) == Tape::op_words(b);
    let shown = ids.len() == sub.len()
        && whole.picked(choices, whole.len() - 1) == *ids.last()? as usize
        && sub.ssa.iter().zip(&ids).all(|(s, &w)| {
            let w = whole.ssa[w as usize];
            let ((sa, n), (wa, m)) = (s.args(), w.args());
            let raw = |x: &Ins| [x.a, x.b, x.c];
            same(s.op, w.op) && n == m && (0..n).all(|x| ids[sa[x] as usize] as usize == whole.picked(choices, wa[x] as usize)) && (n..3).all(|x| raw(s)[x] == raw(&w)[x])
        });
    shown.then_some(ids)
}
