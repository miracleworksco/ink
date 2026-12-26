use crate::grids::Grid;
use std::sync::Arc;

mod wgsl;
pub(crate) use wgsl::{LEAF, Leaf, Says};

#[cfg(test)]
pub(crate) mod tests;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub op: u32,
    pub a: u32,
    pub b: u32,
    pub c: u32,
    pub v: f64,
}

/// The step that reads a grid (its `v`'s bits name the grid and its component: `grid_of`).
pub(crate) const GRID: u32 = 25;

pub fn arity(op: u32) -> usize {
    match op {
        0..=4 => 0,
        5..=14 => 1,
        15..=23 => 2,
        24 | 25 => 3,
        _ => panic!("unknown step {op}"),
    }
}

pub fn kinds(code: &[Step]) -> Vec<u8> {
    let mut k: Vec<u8> = Vec::with_capacity(code.len());
    for s in code {
        let v = match s.op {
            0 => 0,
            4 => 1,
            1..=3 => 2,
            op => [s.a, s.b, s.c][..arity(op)].iter().map(|&j| k[j as usize]).max().unwrap_or(0),
        };
        k.push(v);
    }
    k
}

pub(crate) const UNARY: [ink_core::graph::UnOp; 10] = {
    use ink_core::graph::UnOp::*;
    [Neg, Abs, Sqrt, Square, Exp, Ln, Sin, Cos, Tan, Floor]
};
pub(crate) const BINARY: [ink_core::graph::BinOp; 9] = {
    use ink_core::graph::BinOp::*;
    [Add, Sub, Mul, Div, Min, Max, Atan2, Pow, Emax]
};

pub fn value_of(op: u32, a: f64, b: f64, c: f64) -> f64 {
    match op {
        5..=14 => ink_core::graph::un_f64(UNARY[op as usize - 5], a),
        15..=23 => ink_core::graph::bin_f64(BINARY[op as usize - 15], a, b),
        24 => {
            if a < 0.0 {
                b
            } else {
                c
            }
        }
        _ => panic!("step {op} has no value of its own"),
    }
}

#[derive(Clone, Debug)]
pub struct Changing {
    pub code: Vec<Step>,
    pub kinds: Vec<u8>,
    pub frontier: Vec<u32>,
    pub grids: Arc<Vec<Grid>>,
    unprovable: Option<String>,
    folded: Vec<(u32, Step)>,
    parts: std::sync::OnceLock<Arc<Parts>>,
}

#[derive(Debug)]
struct Parts {
    op: u32,
    pieces: Vec<u32>,
    owner: Vec<Option<usize>>,
    chain: Vec<bool>,
    closures: Vec<Vec<u32>>,
}

pub const MASK_PIECES: usize = 32;

pub fn piece_words(n: usize, on: impl Fn(usize) -> bool) -> Vec<u32> {
    let mut w = vec![0u32; n.div_ceil(32).max(1)];
    for k in (0..n).filter(|&k| on(k)) {
        w[k / 32] |= 1 << (k % 32);
    }
    w
}

pub fn piece_in(words: &[u32], k: usize) -> bool {
    words.get(k / 32).is_some_and(|w| w >> (k % 32) & 1 != 0)
}

pub fn grid_of(v: f64) -> (usize, u32) {
    let w = v as u64;
    ((w / 8) as usize, (w % 8) as u32)
}

fn split_op(n: usize, step: impl Fn(usize) -> Step) -> u32 {
    n.checked_sub(1).map(|i| step(i).op).filter(|op| matches!(op, 19 | 20)).unwrap_or(0)
}

fn piece_chain(n: usize, step: impl Fn(usize) -> Step, op: u32) -> Vec<bool> {
    let mut chain = vec![false; n];
    if op != 0 {
        chain[n - 1] = true;
        for i in (0..n).rev() {
            let s = step(i);
            if chain[i] && s.op == op {
                chain[s.a as usize] = true;
                chain[s.b as usize] = true;
            } else {
                chain[i] = false;
            }
        }
    }
    chain
}

impl Changing {
    pub fn new(code: Vec<Step>) -> Changing {
        Changing::with_grids(code, Arc::new(Vec::new()))
    }

    pub fn read(code: Vec<Step>, grids: Arc<Vec<Grid>>) -> Result<Changing, String> {
        Self::validate(&code, &grids)?;
        Ok(Changing::with_grids(code, grids))
    }

    /// The original paint already folded its constants. Pruning can remove the last
    /// coordinate from an expression, but every remaining operation must still run
    /// in the shader, with the same f32 rounding as before the cut.
    pub(crate) fn read_paint_leaf(code: Vec<Step>, grids: Arc<Vec<Grid>>) -> Result<Changing, String> {
        Self::validate(&code, &grids)?;
        if code.iter().any(|s| s.op == 4) {
            return Err("a paint cell cannot depend on time".into());
        }
        let kinds = code.iter().map(|s| if s.op == 0 { 0 } else { 2 }).collect();
        let unprovable = unprovable(&code, &grids);
        Ok(Changing { code, kinds, frontier: vec![], grids, unprovable, folded: vec![], parts: Default::default() })
    }

    fn validate(code: &[Step], grids: &[Grid]) -> Result<(), String> {
        for (i, s) in code.iter().enumerate() {
            if s.op > GRID {
                return Err(format!("a formula step of unknown kind {}", s.op));
            }
            // (Every step reads only steps before it: `kinds` and the piece walks rely on it.)
            if let Some(j) = [s.a, s.b, s.c][..arity(s.op)].iter().find(|&&j| j as usize >= i) {
                return Err(format!("formula step {i} reads step {j}, not one before it"));
            }
            if s.op == GRID && grid_of(s.v).0 >= grids.len() {
                return Err(format!("a formula reads grid {} of {}", grid_of(s.v).0, grids.len()));
            }
        }
        Ok(())
    }

    pub fn with_grids(given: Vec<Step>, grids: Arc<Vec<Grid>>) -> Changing {
        let kinds = kinds(&given);
        let folds = |s: &Step, k: u8| k == 0 && s.op != 0;
        let v = given.iter().zip(&kinds).any(|(s, &k)| folds(s, k)).then(|| {
            let probe = Changing { code: given.clone(), kinds: kinds.clone(), frontier: vec![], grids: grids.clone(), unprovable: None, folded: vec![], parts: Default::default() };
            probe.values(0.0, [0.0; 3])
        });
        let mut read = vec![false; given.len()];
        for (j, x) in given.iter().enumerate() {
            if kinds[j] == 2 {
                for &i in &[x.a, x.b, x.c][..arity(x.op)] {
                    read[i as usize] = true;
                }
            }
        }
        if let Some(r) = read.last_mut() {
            *r = true;
        }
        let op = split_op(given.len(), |i| given[i]);
        let on_chain = piece_chain(given.len(), |i| given[i], op);
        if op != 0 && kinds.contains(&1) {
            for (s, &on) in given.iter().zip(&on_chain) {
                if on {
                    for i in [s.a, s.b].map(|i| i as usize) {
                        read[i] |= given[i].op != op;
                    }
                }
            }
        }
        let frontier = (0..given.len() as u32).filter(|&i| kinds[i as usize] == 1 && read[i as usize]).collect();
        let mut code = given;
        let mut folded = Vec::new();
        if let Some(v) = v {
            for (i, (s, &k)) in code.iter_mut().zip(&kinds).enumerate() {
                if folds(s, k) {
                    folded.push((i as u32, *s));
                    *s = Step { op: 0, a: 0, b: 0, c: 0, v: v[i] };
                }
            }
        }
        let unprovable = unprovable(&code, &grids);
        Changing { code, kinds, frontier, grids, unprovable, folded, parts: Default::default() }
    }

    pub fn unprovable(&self) -> Option<&str> {
        self.unprovable.as_deref()
    }

    fn one(&self, s: &Step, g: &dyn Fn(u32) -> f64) -> f64 {
        let n = arity(s.op);
        if s.op == GRID {
            let (k, m) = grid_of(s.v);
            return self.grids[k].component([g(s.a), g(s.b), g(s.c)], m);
        }
        value_of(s.op, g(s.a), if n > 1 { g(s.b) } else { 0.0 }, if n > 2 { g(s.c) } else { 0.0 })
    }

    pub fn values(&self, t: f64, p: [f64; 3]) -> Vec<f64> {
        let mut v: Vec<f64> = Vec::with_capacity(self.code.len());
        for s in &self.code {
            let x = match s.op {
                0 => s.v,
                1..=3 => p[s.op as usize - 1],
                4 => t,
                _ => self.one(s, &|j: u32| v[j as usize]),
            };
            v.push(x);
        }
        v
    }

    pub fn at(&self, t: f64, p: [f64; 3]) -> f64 {
        *self.values(t, p).last().unwrap()
    }

    pub fn moment(&self, t: f64) -> Vec<f32> {
        self.moment_for(t, None)
    }

    pub fn moment_paint(&self, t: f64, roots: &[i32; 6]) -> Vec<f32> {
        self.moment_for(t, Some(roots))
    }

    pub(crate) fn moment_frontier<'a>(&'a self, paint: Option<&'a [i32; 6]>) -> impl Iterator<Item = u32> + 'a {
        let extra = paint.into_iter().flat_map(move |roots| {
            roots.iter().enumerate().filter_map(move |(k, &r)| {
                if r < 0 || roots[..k].contains(&r) {
                    return None;
                }
                let i = r as u32;
                (self.kinds[i as usize] == 1 && self.frontier.binary_search(&i).is_err()).then_some(i)
            })
        });
        self.frontier.iter().copied().chain(extra)
    }

    fn moment_for(&self, t: f64, paint: Option<&[i32; 6]>) -> Vec<f32> {
        let mut frontier = self.moment_frontier(paint).peekable();
        if frontier.peek().is_none() {
            return Vec::new();
        }
        let mut v: Vec<f64> = Vec::with_capacity(self.code.len());
        for (i, s) in self.code.iter().enumerate() {
            let x = if self.kinds[i] == 2 {
                0.0
            } else {
                match s.op {
                    0 => s.v,
                    4 => t,
                    _ => self.one(s, &|j: u32| v[j as usize]),
                }
            };
            v.push(x);
        }
        frontier.map(|i| moment_word(v[i as usize])).collect()
    }

    pub fn space_steps(&self) -> usize {
        if self.indexed() { self.emitted_steps() } else { self.paint_steps() }
    }

    pub fn emitted_steps(&self) -> usize {
        self.steps(u32::MAX)
    }

    pub fn pieces(&self) -> (u32, Vec<u32>) {
        let n = self.code.len();
        if n == 0 {
            return (0, Vec::new());
        }
        let root = n as u32 - 1;
        let op = split_op(n, |i| self.given_step(i));
        if op == 0 {
            return (0, vec![root]);
        }
        let mut out = Vec::new();
        let mut pending = vec![root];
        while let Some(i) = pending.pop() {
            let s = self.given_step(i as usize);
            if s.op == op {
                pending.extend([s.b, s.a]);
            } else {
                out.push(i);
            }
        }
        (op, out)
    }

    /// The steps as originally given, before constant folding replaced `kind == 0` steps.
    pub fn given(&self) -> std::borrow::Cow<'_, [Step]> {
        if self.folded.is_empty() {
            return std::borrow::Cow::Borrowed(&self.code);
        }
        let mut out = self.code.clone();
        for &(i, s) in &self.folded {
            out[i as usize] = s;
        }
        std::borrow::Cow::Owned(out)
    }

    /// Hash the folded-step overrides directly (uniquely determines `given()` given `code` without cloning).
    pub(crate) fn hash_folded(&self, h: &mut crate::ink_open::cache::Keyed) {
        h.folded_steps(&self.folded);
    }

    fn given_step(&self, i: usize) -> Step {
        match self.folded.binary_search_by_key(&(i as u32), |&(j, _)| j) {
            Ok(k) => self.folded[k].1,
            Err(_) => self.code[i],
        }
    }

    pub fn owners(&self) -> (u32, Vec<u32>, Vec<Option<usize>>, Vec<bool>) {
        let p = self.parts();
        (p.op, p.pieces.clone(), p.owner.clone(), p.chain.clone())
    }

    fn parts(&self) -> &Parts {
        self.parts.get_or_init(|| {
            let (op, pieces) = self.pieces();
            let n = self.code.len();
            let mut owner: Vec<Option<usize>> = vec![None; n];
            let mut chain = piece_chain(n, |i| self.given_step(i), op);
            let mut st = Vec::new();
            let mut seen = vec![usize::MAX; n];
            let mut closures = Vec::with_capacity(pieces.len());
            for (k, &root) in pieces.iter().enumerate() {
                let mut mine = Vec::new();
                st.push(root);
                while let Some(i) = st.pop() {
                    let i = i as usize;
                    if self.kinds[i] != 2 || std::mem::replace(&mut seen[i], k) == k {
                        continue;
                    }
                    mine.push(i as u32);
                    owner[i] = match owner[i] {
                        None => Some(k),
                        _ => Some(usize::MAX),
                    };
                    let x = &self.code[i];
                    st.extend_from_slice(&[x.a, x.b, x.c][..arity(x.op)]);
                }
                mine.sort_unstable();
                closures.push(mine);
            }
            for i in 0..n {
                if chain[i] && owner[i].is_some() {
                    chain[i] = false;
                }
            }
            Arc::new(Parts { op, pieces, owner, chain, closures })
        })
    }

    pub fn closures(&self) -> &[Vec<u32>] {
        &self.parts().closures
    }

    pub fn indexed(&self) -> bool {
        let p = self.parts();
        p.op != 0 && p.pieces.len() > MASK_PIECES
    }

    pub fn steps(&self, pieces: u32) -> usize {
        self.steps_in(&|k| pieces & 1u32 << k.min(31) != 0)
    }

    pub fn steps_in(&self, on: &dyn Fn(usize) -> bool) -> usize {
        let p = self.parts();
        if p.op == 0 {
            return self.paint_steps();
        }
        if self.indexed() {
            return p.closures.iter().enumerate().filter(|(k, _)| on(*k)).map(|(_, c)| c.len()).sum();
        }
        (0..self.code.len())
            .filter(|&i| !p.chain[i] && self.kinds[i] == 2)
            .filter(|&i| match p.owner[i] {
                Some(usize::MAX) => true,
                Some(k) => on(k),
                None => false,
            })
            .count()
    }

    pub fn paint_steps(&self) -> usize {
        self.kinds.iter().filter(|&&k| k == 2).count()
    }
}

pub const IV_BIG: f32 = 1e18;
pub const IV_INF: f32 = 1e19;

pub fn interval_of(v: f64) -> (f32, f32) {
    if v.is_nan() {
        return (-IV_INF, IV_INF);
    }
    let (lo, hi) = around(v);
    if lo > IV_BIG {
        return (IV_BIG, IV_INF);
    }
    if hi < -IV_BIG {
        return (-IV_INF, -IV_BIG);
    }
    (if lo < -IV_BIG { -IV_INF } else { lo }, if hi > IV_BIG { IV_INF } else { hi })
}

pub const MOMENT_PAST: f32 = f32::MAX;

pub fn moment_word(x: f64) -> f32 {
    if x.is_nan() {
        MOMENT_PAST
    } else if x.abs() > IV_BIG as f64 {
        MOMENT_PAST.copysign(x as f32)
    } else {
        x as f32
    }
}

pub(crate) fn plain(v: f64) -> f32 {
    if v.is_nan() { 0.0 } else { (v as f32).clamp(-f32::MAX, f32::MAX) }
}

fn around(v: f64) -> (f32, f32) {
    let x = v as f32;
    if v != 0.0 && v.abs() < f32::MIN_POSITIVE as f64 {
        return (-f32::MIN_POSITIVE, f32::MIN_POSITIVE);
    }
    if !v.is_finite() || x as f64 == v {
        return (x, x);
    }
    if (x as f64) < v { (x, x.next_up()) } else { (x.next_down(), x) }
}

fn unprovable(code: &[Step], grids: &[Grid]) -> Option<String> {
    for (i, s) in code.iter().enumerate() {
        if s.op == 0 && s.v.is_nan() {
            return Some(format!("step {i} is a NaN constant"));
        }
        if s.op == GRID {
            let g = grid_of(s.v).0;
            if let Some(why) = grids.get(g).and_then(|g| g.unsound()) {
                return Some(format!("step {i} reads grid {g}, {why}"));
            }
        }
    }
    None
}

pub const PRELUDE: &str = include_str!("../prelude.wgsl");
