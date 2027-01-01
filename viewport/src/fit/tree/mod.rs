//! A formula's tree over a box: where it is below zero, as a boolean tree of atoms (each a plane,
//! quadric, or a quadric's root), built step by step from each step's pieces (`pieces`) and
//! checked against the formula's values at the box's points (`build`).

mod build;
mod decide;
mod factor;
mod form;
mod misfit;
mod pieces;
mod table;

#[cfg(test)]
pub use build::run;
pub use table::{Table, Tables};

use super::Step;
use super::algebra::{Form, Poly};
use std::cell::Cell;
use table::Lists;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Built {
    pub state: i32,
    pub why: i32,
    pub atoms: Vec<Form>,
    pub ops: Vec<u8>,
}

type R = u32;
const NO_PIECE: u32 = u32::MAX;

const NO_Q: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct One {
    p: Poly,
    k: f64,
    q_idx: u32,
    deg: u8,
    jet: bool,
    bad: bool,
}

impl Default for One {
    fn default() -> One {
        One { p: [0.0; 10], k: 0.0, q_idx: NO_Q, deg: 0, jet: false, bad: false }
    }
}

#[derive(Clone, Copy, Default)]
struct Dec {
    kink: i32,
    branch: i32,
    node: i32,
    free: bool,
    any: bool,
    na: i32,
    nb: i32,
    own_idx: u32,
    lost: bool,
}
impl Dec {
    fn new(kink: i32, branch: i32, node: i32) -> Dec {
        Dec { kink, branch, node, own_idx: NO_PIECE, ..Default::default() }
    }
}

const STEP_NONE: u32 = u32::MAX;
const STEP_SUB: u32 = u32::MAX - 1;
const NO_ROW: u32 = u32::MAX;

#[derive(Clone)]
struct Piece {
    d_off: u32,
    d_len: u32,
    f: One,
    j_idx: u32,
    lo: f64,
    hi: f64,
    own: bool,
    coef: f64,
    fac_off: u32,
    fac_len: u32,
    via_op: u8,
    via_flip: bool,
    esign_neg: bool,
    via_idx: u32,
    step_idx: u32,
    ek: i32,
    ea: R,
    eb: R,
    ec: R,
    mis: Cell<f64>,
    outer_row: Cell<u32>,
    inner_row: Cell<u32>,
}

impl Default for Piece {
    fn default() -> Piece {
        Piece {
            d_off: 0,
            d_len: 0,
            f: One::default(),
            j_idx: u32::MAX,
            lo: f64::NEG_INFINITY,
            hi: f64::INFINITY,
            own: true,
            coef: 1.0,
            fac_off: 0,
            fac_len: 0,
            via_op: 0,
            via_flip: false,
            esign_neg: false,
            via_idx: NO_PIECE,
            step_idx: STEP_NONE,
            ek: 0,
            ea: NO_PIECE,
            eb: NO_PIECE,
            ec: NO_PIECE,
            mis: Cell::new(-1.0),
            outer_row: Cell::new(NO_ROW),
            inner_row: Cell::new(NO_ROW),
        }
    }
}

#[derive(Default)]
struct Pp {
    pieces: Vec<Piece>,
    spans: Vec<(u32, u32)>,
}

impl Pp {
    #[inline(always)]
    fn slice(&self, step: usize) -> &[Piece] {
        let (off, len) = self.spans[step];
        &self.pieces[off as usize..(off + len) as usize]
    }
    #[inline(always)]
    fn get(&self, idx: u32) -> &Piece {
        &self.pieces[idx as usize]
    }
    #[inline(always)]
    fn span(&self, step: usize) -> (u32, u32) {
        self.spans[step]
    }
}

#[derive(Clone, Copy)]
struct Fac {
    idx: u32,
    is_x: bool,
    inv: bool,
}

#[derive(Clone, Copy)]
struct Node {
    kind: u8,
    a: i32,
    b: i32,
}

#[derive(Clone)]
struct Held {
    p: R,
    d: Vec<Dec>,
    fixed: i32,
}

pub struct TreeBuilder<'a> {
    s: &'a [Step],
    tol: f64,
    /// What a value worked out in the box may be off by for rounding alone: it is made from
    /// coordinates' squares at most, as a rule.
    noise: f64,
    c: [f64; 3],
    h: [f64; 3],
    pub exact: bool,
    /// The most atoms an exact tree is kept with (`fit_exact`).
    pub surfaces: usize,
    out_why: i32,
    out_ops: Vec<u8>,
    failed: bool,
    l: Lists,
}

impl<'a> TreeBuilder<'a> {
    pub fn new(s: &'a [Step], lo: [f32; 3], hi: [f32; 3], tol: f64) -> TreeBuilder<'a> {
        let mut c = [0.0; 3];
        let mut h = [0.0; 3];
        for k in 0..3 {
            c[k] = 0.5 * (lo[k] as f64 + hi[k] as f64);
            h[k] = 0.5 * (hi[k] as f64 - lo[k] as f64);
        }
        let far = (0..3).map(|k| c[k].abs() + h[k]).fold(1.0, f64::max);
        TreeBuilder { s, tol, noise: 1e-12 * far * far, c, h, out_why: 0, out_ops: Vec::new(), failed: false, exact: false, surfaces: usize::MAX, l: Lists::default() }
    }
    #[inline]
    fn ensure_pt(&self) {
        if !self.l.pt_ready.get() {
            let mut pt = self.l.pt.borrow_mut();
            let (c, h) = (&self.c, &self.h);
            for (n, p) in pt.iter_mut().enumerate() {
                p[0] = c[0] + ((n % 3) as f64 - 1.0) * h[0];
                p[1] = c[1] + ((n / 3 % 3) as f64 - 1.0) * h[1];
                p[2] = c[2] + ((n / 9) as f64 - 1.0) * h[2];
            }
            self.l.pt_ready.set(true);
        }
    }
    fn by_jet(&mut self) {
        if self.exact {
            self.fail(7);
        }
    }
    fn fail(&mut self, why: i32) {
        if !self.failed {
            self.out_why = why;
        }
        self.failed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_misfit_not_finite_at_every_point_is_checked_on_the_inner_grid_and_requires_its_recipe() {
        let steps =
            [Step { op: 1, ..Default::default() }, Step { op: 11, ..Default::default() }, Step { op: 5, ..Default::default() }, Step { op: 10, a: 1, ..Default::default() }];
        let b = TreeBuilder::new(&steps, [0.0; 3], [4.0; 3], 0.01);
        let axis = Piece { step_idx: 0, ..Default::default() };
        let wave = Piece { step_idx: 1, ea: 0, ..Default::default() };
        // The logarithm of a sine: none at the box's ends, and furthest from its form between.
        let log = Piece { step_idx: 3, ek: 1, ea: 1, ..Default::default() };
        let pp = Pp { pieces: vec![axis, wave.clone()], spans: vec![(0, 1), (1, 1)] };
        assert_eq!(b.misfit_of(&pp, &wave), 2.0_f64.sin());
        assert_eq!(b.misfit_of(&pp, &log), -0.5_f64.sin().ln());

        // (Values kept with no steps to take more by.)
        let (folded, mut kept) = (Piece::default(), [-1.0; 27]);
        kept[0] = f64::INFINITY;
        b.keep_outer(&folded, kept);
        let negate = Piece { step_idx: 2, ea: 0, ..Default::default() };
        let pp = Pp { pieces: vec![folded], spans: vec![(0, 1)] };
        assert_eq!(b.outer_samples(&pp, &negate), Some(kept.map(|v| -v)));
        assert_eq!(b.misfit_of(&pp, &negate), f64::INFINITY);
    }

    fn held(t: &Table) -> usize {
        let l = &t.spare;
        t.pp.pieces.capacity() * size_of::<Piece>()
            + t.pp.spans.capacity() * size_of::<(u32, u32)>()
            + t.cur.capacity() * size_of::<Piece>()
            + l.decs.capacity() * size_of::<Dec>()
            + l.fac_pool.capacity() * size_of::<i32>()
            + l.jets.capacity() * size_of::<Poly>()
            + l.qs.capacity() * size_of::<Poly>()
            + l.truth_vals.capacity() * size_of::<[f64; 27]>()
            + l.x.capacity() * size_of::<Piece>()
            + l.facs.capacity() * size_of::<Fac>()
            + l.nodes.capacity() * size_of::<Node>()
            + l.memo.capacity() * 4
            + l.seen.capacity()
            + l.forced.capacity()
    }

    fn balls(n: usize) -> Vec<Step> {
        let mut s = vec![Step { op: 1, ..Default::default() }, Step { op: 2, ..Default::default() }, Step { op: 3, ..Default::default() }];
        let mut push = |op: u8, a: usize, b: usize, v: f64| {
            s.push(Step { op, a: a as u32, b: b as u32, c: 0, v });
            s.len() - 1
        };
        let (y2, z2) = (push(8, 1, 0, 0.0), push(8, 2, 0, 0.0));
        let yz = push(15, y2, z2, 0.0);
        let mut all = None;
        for k in 0..n {
            let c = push(0, 0, 0, 0.5 + k as f64 * 1e-4);
            let dx = push(16, 0, c, 0.0);
            let dx2 = push(8, dx, 0, 0.0);
            let d2 = push(15, dx2, yz, 0.0);
            let r2 = push(0, 0, 0, 0.04);
            let ball = push(16, d2, r2, 0.0);
            all = Some(all.map_or(ball, |u| push(19, u, ball, 0.0)));
        }
        s
    }

    #[test]
    fn tables_are_lent_kept_while_the_fit_lasts_and_let_go_of_with_it() {
        let s = balls(4000);
        let tables = Tables::default();
        let build = |t: &mut Table| {
            let b = TreeBuilder::new(&s, [0.25, -0.05, -0.05], [0.35, 0.05, 0.05], 1e-3).build(t);
            assert_ne!(b.state, 2, "the box holds the surface");
            held(t)
        };
        let pool = rayon::ThreadPoolBuilder::new().num_threads(3).build().unwrap();
        let all = std::sync::Barrier::new(3);
        let grown = pool.broadcast(|_| {
            let mut t = tables.lend();
            all.wait();
            build(&mut t)
        });
        assert!(grown.iter().all(|&b| b > 4 << 20), "a long formula's table is large: {grown:?}");
        let kept = std::mem::take(&mut *tables.0.lock().unwrap());
        assert_eq!(kept.len(), 3, "every table lent given back");
        assert!(kept.iter().all(|t| held(t) > 4 << 20));
        *tables.0.lock().unwrap() = kept;
        assert!(held(&tables.lend()) > 4 << 20, "a build after is lent a grown table");
        assert_eq!(tables.0.lock().unwrap().len(), 3, "and gives it back");
        let lost = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _t = tables.lend();
            panic!("a build fails");
        }));
        assert!(lost.is_err() && tables.0.lock().unwrap().len() == 3);
    }

    #[test]
    fn a_full_product_can_take_a_constant_but_keeps_factor_order_on_overflow() {
        let mut b = TreeBuilder::new(&[], [0.; 3], [1.; 3], 0.);
        let mut out = Piece::default();
        out.f.jet = true;
        let mut base = Piece::default();
        let mut id = [0];
        b.factors_into(&base, 0, &mut id).unwrap();
        base.own = false;
        (base.fac_off, base.fac_len) = b.l.push_facs(&[id[0]; 64]);
        let scale = Piece { own: false, coef: 2., ..Piece::default() };
        let times = Step { op: 17, ..Step::default() };
        b.factor(&Pp::default(), &times, 0, &base, 1, &scale, 2, &mut out);
        assert_eq!((out.own, out.fac_len, out.coef), (false, 64, 2.));
        b.factor(&Pp::default(), &times, 0, &base, 1, &Piece::default(), 3, &mut out);
        assert!(out.own);
        assert_eq!(b.l.facs[1].idx, 3);
    }

    #[test]
    fn factor_caps_deep_square_chain_without_exponential_blowup() {
        // 30 chained squarings on a non-algebraic (jet) base would double `p.fac` 30 times
        // (2^30 = 1B entries, 4 GB) without the factor-length cap in `TreeBuilder::factor`.
        let mut s = vec![Step { op: 1, ..Default::default() }];
        let mut push = |op: u8, a: usize, b: usize, v: f64| {
            s.push(Step { op, a: a as u32, b: b as u32, c: 0, v });
            s.len() - 1
        };
        let mut cur = push(11, 0, 0, 0.0); // sin(x): jet piece so `factor` tracks factors
        for _ in 0..30 {
            cur = push(8, cur, 0, 0.0); // square
        }
        let half = push(0, 0, 0, 0.5);
        let _root = push(16, cur, half, 0.0);
        let mut table = Table::default();
        let t0 = std::time::Instant::now();
        let _built = TreeBuilder::new(&s, [0.5, 0.0, 0.0], [1.0, 0.5, 0.5], 1e-3).build(&mut table);
        assert!(t0.elapsed().as_secs_f64() < 2.0, "deep square chain should build quickly without exponential factor growth");
    }
}
