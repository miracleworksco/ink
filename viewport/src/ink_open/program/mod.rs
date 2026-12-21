use ink_core::{
    eval::Ctx,
    graph::{BinOp, UnOp, bin_f64, un_f64},
    interval::{self, I},
    tape::Tape,
};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

mod bounds;
mod emit;
#[cfg(test)]
mod tests;

use bounds::CodeBounds;
use emit::emit_tape;

#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub op: u8,
    pub a: usize,
    pub b: usize,
    pub c: usize,
    pub v: f64,
}

impl Node {
    pub fn args(self) -> ([usize; 3], usize) {
        (
            [self.a, self.b, self.c],
            match self.op {
                0..=4 => 0,
                5..=14 => 1,
                15..=23 => 2,
                24 | 25 => 3,
                _ => panic!("unsupported {}", self.op),
            },
        )
    }

    fn key(self) -> (u8, usize, usize, usize, u64) {
        (self.op, self.a, self.b, self.c, self.v.to_bits())
    }
}

pub fn un(op: u8) -> UnOp {
    crate::compiled::UNARY[op as usize - 5]
}

pub fn bin(op: u8) -> BinOp {
    crate::compiled::BINARY[op as usize - 15]
}

pub(super) fn un_op(o: UnOp) -> u8 {
    match o {
        UnOp::Neg => 5,
        UnOp::Abs => 6,
        UnOp::Sqrt => 7,
        UnOp::Square => 8,
        UnOp::Exp => 9,
        UnOp::Ln => 10,
        UnOp::Sin => 11,
        UnOp::Cos => 12,
        UnOp::Tan => 13,
        UnOp::Floor => 14,
        #[allow(unreachable_patterns)]
        _ => unreachable!(),
    }
}

pub(super) fn bin_op(o: BinOp) -> u8 {
    match o {
        BinOp::Add => 15,
        BinOp::Sub => 16,
        BinOp::Mul => 17,
        BinOp::Div => 18,
        BinOp::Min => 19,
        BinOp::Max => 20,
        BinOp::Atan2 => 21,
        BinOp::Pow => 22,
        BinOp::Emax => 23,
    }
}

pub fn grid_step(g: u32, m: u8) -> f64 {
    (g as u64 * 8 + m as u64) as f64
}

pub fn grid_of(v: f64) -> (u32, u8) {
    let w = v as u64;
    ((w / 8) as u32, (w % 8) as u8)
}

pub(super) fn constant_read(t: &Tape, code: &[Node], n: &Node, g: u32, m: u8) -> Option<f64> {
    let p = [n.a, n.b, n.c].map(|j| (code[j].op == 0).then_some(code[j].v));
    Some(t.grids[g as usize].component([p[0]?, p[1]?, p[2]?], m))
}

#[derive(Clone, Debug)]
pub struct Program {
    pub code: Vec<Node>,
}

pub(super) type Seen = HashMap<(u8, usize, usize, usize, u64), usize, ink_core::hash::MixHash>;

#[derive(Default)]
struct LowerScratch {
    code: Vec<Node>,
    seen: Seen,
    cmap: Vec<usize>,
}

fn with_scratch<R>(f: impl FnOnce(&mut LowerScratch) -> R) -> R {
    thread_local! {
        static SCRATCH: std::cell::RefCell<LowerScratch> = std::cell::RefCell::new(LowerScratch::default());
    }
    SCRATCH.with(|cell| {
        let (mut spare, mut lent) = (LowerScratch::default(), cell.try_borrow_mut());
        let sc = lent.as_deref_mut().unwrap_or(&mut spare);
        sc.seen.clear();
        let out = f(sc);
        if sc.code.capacity() > 65536 {
            sc.code.clear();
            sc.code.shrink_to_fit();
        }
        if sc.seen.capacity() > 65536 {
            sc.seen = Seen::default();
        }
        out
    })
}

impl Program {
    pub fn from_tape(t: &Tape, ctx: &Ctx) -> Self {
        Self::from_tape_in(t, ctx, None)
    }

    pub fn from_tape_in(t: &Tape, ctx: &Ctx, bounds: Option<([f64; 3], [f64; 3])>) -> Self {
        with_scratch(|sc| {
            let mut p = Self { code: Vec::with_capacity(t.ssa.len()) };
            let mut bnds = bounds.map(|(lo, hi)| CodeBounds::new(lo, hi, ctx));
            let root = emit_tape(t, ctx, &mut p.code, &mut sc.seen, None, bnds.as_mut());
            compact_code(&mut p.code, root, &mut sc.cmap);
            if p.code.len() < p.code.capacity() / 2 {
                p.code.shrink_to_fit();
            }
            p
        })
    }

    /// Lower `t` directly into `Vec<Step>` reusing thread-local `Node`/`Seen`/compaction buffers
    /// (zero intermediate `Program` or `HashMap` heap allocations).
    pub fn steps_from_tape(t: &Tape, ctx: &Ctx) -> Vec<crate::fit::Step> {
        with_scratch(|sc| {
            sc.code.clear();
            let root = emit_tape(t, ctx, &mut sc.code, &mut sc.seen, None, None);
            compact_code(&mut sc.code, root, &mut sc.cmap);
            sc.code.iter().map(|n| crate::fit::Step { op: n.op, a: n.a as u32, b: n.b as u32, c: n.c as u32, v: n.v }).collect()
        })
    }

    #[cfg(test)]
    fn compact(&mut self, root: usize) {
        compact_code(&mut self.code, root, &mut Vec::new());
    }

    pub fn hash(&self, literals: bool) -> u64 {
        thread_local! {
            static HS: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        HS.with(|cell| {
            let (mut spare, mut lent) = (Vec::new(), cell.try_borrow_mut());
            let hs = lent.as_deref_mut().unwrap_or(&mut spare);
            hs.clear();
            hs.reserve(self.code.len());
            for n in &self.code {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                n.op.hash(&mut h);
                if (n.op == 0 && literals) || n.op == 25 {
                    n.v.to_bits().hash(&mut h)
                }
                let (a, k) = n.args();
                for &j in &a[..k] {
                    hs[j].hash(&mut h)
                }
                hs.push(h.finish())
            }
            let out = *hs.last().unwrap();
            if hs.capacity() > 65_536 {
                *hs = Vec::new();
            }
            out
        })
    }

    pub fn lipschitz(&self, lo: [f64; 3], hi: [f64; 3]) -> f64 {
        use ink_core::interval::G;
        let mut v: Vec<G> = vec![];
        for x in &self.code {
            let g = match x.op {
                0 => G::constant(x.v),
                4 => G::constant(0.),
                1..=3 => G::coordinate(I::new(lo[x.op as usize - 1], hi[x.op as usize - 1]), x.op as usize - 1),
                5..=14 => interval::g_un(un(x.op), v[x.a]),
                15..=23 => interval::g_bin(bin(x.op), v[x.a], v[x.b]),
                24 => interval::g_select(v[x.a], v[x.b], v[x.c], x.b == x.c),
                _ => panic!(),
            };
            v.push(g)
        }
        interval::lipschitz(v.last().unwrap())
    }

    #[cfg(test)]
    fn eval<const N: usize>(&self, pts: &[[f64; 3]; N], scratch: &mut Vec<[f64; N]>) -> [f64; N] {
        scratch.resize(self.code.len(), [0.; N]);
        for (i, x) in self.code.iter().enumerate() {
            scratch[i] = match x.op {
                0 => [x.v; N],
                4 => [0.; N],
                1..=3 => std::array::from_fn(|k| pts[k][x.op as usize - 1]),
                5..=14 => {
                    let a = scratch[x.a];
                    std::array::from_fn(|k| un_f64(un(x.op), a[k]))
                }
                15..=23 => {
                    let (a, b) = (scratch[x.a], scratch[x.b]);
                    std::array::from_fn(|k| bin_f64(bin(x.op), a[k], b[k]))
                }
                24 => {
                    let (c, a, b) = (scratch[x.a], scratch[x.b], scratch[x.c]);
                    std::array::from_fn(|k| if c[k] < 0. { a[k] } else { b[k] })
                }
                _ => panic!("no grid in a test's program"),
            }
        }
        *scratch.last().unwrap()
    }
}

fn compact_code(code: &mut Vec<Node>, root: usize, map: &mut Vec<usize>) {
    map.clear();
    map.resize(root + 1, usize::MAX);
    map[root] = 0;
    let mut reachable = 0;
    for i in (0..=root).rev() {
        if map[i] == usize::MAX {
            continue;
        }
        reachable += 1;
        let (a, k) = code[i].args();
        for &j in &a[..k] {
            map[j] = 0;
        }
    }
    if reachable == code.len() {
        return;
    }
    let mut next = 0;
    for i in 0..=root {
        if map[i] == usize::MAX {
            continue;
        }
        let mut n = code[i];
        let (_, k) = n.args();
        if k > 0 {
            n.a = map[n.a]
        }
        if k > 1 {
            n.b = map[n.b]
        }
        if k > 2 {
            n.c = map[n.c]
        }
        map[i] = next;
        code[next] = n;
        next += 1;
    }
    code.truncate(next);
}

pub(super) fn intern(code: &mut Vec<Node>, seen: &mut Seen, n: Node) -> usize {
    *seen.entry(n.key()).or_insert_with(|| {
        let j = code.len();
        code.push(n);
        j
    })
}

pub(super) fn c_const(code: &mut Vec<Node>, seen: &mut Seen, v: f64) -> usize {
    intern(code, seen, Node { op: 0, a: 0, b: 0, c: 0, v })
}

pub(super) fn c_un(code: &mut Vec<Node>, seen: &mut Seen, op: u8, a: usize) -> usize {
    if code[a].op == 0 {
        return c_const(code, seen, un_f64(un(op), code[a].v));
    }
    intern(code, seen, Node { op, a, b: 0, c: 0, v: 0. })
}

pub(super) fn c_bin(code: &mut Vec<Node>, seen: &mut Seen, op: u8, a: usize, b: usize) -> usize {
    if code[a].op == 0 && code[b].op == 0 {
        return c_const(code, seen, bin_f64(bin(op), code[a].v, code[b].v));
    }
    let ka = (code[a].op == 0).then_some(code[a].v);
    let kb = (code[b].op == 0).then_some(code[b].v);
    match op {
        15 if ka == Some(0.) => return b,
        15 | 16 if kb == Some(0.) => return a,
        16 if a == b => return c_const(code, seen, 0.),
        16 if ka == Some(0.) => return c_un(code, seen, 5, b),
        17 | 18 if ka == Some(0.) || kb == Some(0.) => return c_const(code, seen, 0.),
        17 if ka == Some(1.) => return b,
        17 | 18 if kb == Some(1.) => return a,
        17 if ka == Some(-1.) => return c_un(code, seen, 5, b),
        17 | 18 if kb == Some(-1.) => return c_un(code, seen, 5, a),
        _ => {}
    }
    intern(code, seen, Node { op, a, b, c: 0, v: 0. })
}

pub(super) fn c_sel(code: &mut Vec<Node>, seen: &mut Seen, c: usize, a: usize, b: usize) -> usize {
    if a == b {
        return a;
    }
    if code[c].op == 0 {
        return if code[c].v < 0. { a } else { b };
    }
    intern(code, seen, Node { op: 24, a: c, b: a, c: b, v: 0. })
}
