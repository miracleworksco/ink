//! A solved drafted polygon kept on disk: a cold load reads it back instead of
//! solving it again. Every number is kept as its bits and every shared curve once,
//! so what is read back is what was solved, bit for bit and shared as it was.

use super::curve::{Ex, X};
use super::walls::{Drafted, Part, Path};
use super::{Normal, T};
use crate::graph::BinOp;
use std::sync::Arc;

const KIND: &str = "drafted-v2";

/// Where a drafted polygon of this key is kept, with the code that solves it.
fn disk_key(key: &[u64]) -> Option<u128> {
    if !ink_kernel::cache::enabled() {
        return None;
    }
    let mut fp = crate::graph::Fingerprint::default();
    fp.word(key.len() as u64);
    key.iter().for_each(|&w| _ = fp.word(w));
    Some(ink_kernel::cache::key(crate::code(), fp.value()))
}

/// The polygon kept for `key`, else solved (and kept).
pub(super) fn kept(key: &[u64], solve: impl FnOnce() -> Result<Drafted, String>) -> Result<Drafted, String> {
    let Some(k) = disk_key(key) else { return solve() };
    if let Some(d) = ink_kernel::cache::load::<Stored>(KIND, k).and_then(|s| s.read(key)) {
        return Ok(d);
    }
    let d = solve();
    if let Ok(d) = &d {
        ink_kernel::cache::store_if_absent(KIND, k, &Stored::of(key, d));
    }
    d
}

#[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
pub(super) struct Stored {
    /// The whole key, so two keys whose hashes meet are told apart.
    key: Vec<u64>,
    /// Each curve once, its operands before it.
    ex: Vec<FlatEx>,
    pieces: Vec<FlatPart>,
    lo: [u64; 2],
    hi: [u64; 2],
    caps: [Option<Vec<[u64; 3]>>; 2],
    closed: [Option<u64>; 2],
}

#[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
enum FlatEx {
    K(u64),
    Lin(u64, u64),
    Bin(u8, u32, u32),
    Sqrt(u32),
}

#[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
enum FlatT {
    Lin(u64, u64, u64, Option<(u8, usize, usize)>),
    Disc(u64, u64, u64, Option<usize>),
    Round { c: [u64; 2], r: u64, n0: [u64; 2], n1: [u64; 2], drafted: Vec<FlatT> },
    Max(Vec<FlatT>),
    Neg(Box<FlatT>),
    Min(Vec<FlatT>),
}

#[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
struct FlatPart {
    t: FlatT,
    range: [u64; 2],
    held: [u64; 2],
    z: [u64; 2],
    pts: Vec<[u32; 2]>,
    circles: Vec<([u32; 2], u32)>,
    on_walls: Vec<Vec<usize>>,
    planes: Vec<Option<([u64; 2], u64, u64)>>,
    arcs: Vec<bool>,
    eps: u64,
}

fn bits<const N: usize>(v: [f64; N]) -> [u64; N] {
    v.map(f64::to_bits)
}

fn float<const N: usize>(v: [u64; N]) -> [f64; N] {
    v.map(f64::from_bits)
}

/// Each curve's place in `ex`, by its allocation: one entry per `Arc`, however
/// many read it.
#[derive(Default)]
struct Arena {
    ex: Vec<FlatEx>,
    at: std::collections::HashMap<*const Ex, u32>,
}

impl Arena {
    fn put(&mut self, x: &X) -> u32 {
        if let Some(&i) = self.at.get(&Arc::as_ptr(x)) {
            return i;
        }
        let flat = match &**x {
            Ex::K(v) => FlatEx::K(v.to_bits()),
            Ex::Lin(a, b) => FlatEx::Lin(a.to_bits(), b.to_bits()),
            Ex::Bin(op, a, b) => {
                let (a, b) = (self.put(a), self.put(b));
                FlatEx::Bin(op.index() as u8, a, b)
            }
            Ex::Sqrt(a) => FlatEx::Sqrt(self.put(a)),
        };
        let i = self.ex.len() as u32;
        self.ex.push(flat);
        self.at.insert(Arc::as_ptr(x), i);
        i
    }

    fn pair(&mut self, p: &[X; 2]) -> [u32; 2] {
        [self.put(&p[0]), self.put(&p[1])]
    }
}

fn flat_t(t: &T) -> FlatT {
    match t {
        T::Lin(a, b, c, n) => FlatT::Lin(
            a.to_bits(),
            b.to_bits(),
            c.to_bits(),
            n.map(|n| match n {
                Normal::Line(i, j) => (0, i, j),
                Normal::Arc(i, j) => (1, i, j),
                Normal::Toward(i, j) => (2, i, j),
            }),
        ),
        T::Disc(a, b, c, e) => FlatT::Disc(a.to_bits(), b.to_bits(), c.to_bits(), *e),
        T::Round { c, r, n0, n1, drafted } => FlatT::Round { c: bits(*c), r: r.to_bits(), n0: bits(*n0), n1: bits(*n1), drafted: drafted.iter().map(flat_t).collect() },
        T::Max(v) => FlatT::Max(v.iter().map(flat_t).collect()),
        T::Neg(a) => FlatT::Neg(Box::new(flat_t(a))),
        T::Min(v) => FlatT::Min(v.iter().map(flat_t).collect()),
    }
}

fn read_t(t: &FlatT) -> Option<T> {
    Some(match t {
        FlatT::Lin(a, b, c, n) => T::Lin(
            f64::from_bits(*a),
            f64::from_bits(*b),
            f64::from_bits(*c),
            match *n {
                None => None,
                Some((0, i, j)) => Some(Normal::Line(i, j)),
                Some((1, i, j)) => Some(Normal::Arc(i, j)),
                Some((2, i, j)) => Some(Normal::Toward(i, j)),
                Some(_) => return None,
            },
        ),
        FlatT::Disc(a, b, c, e) => T::Disc(f64::from_bits(*a), f64::from_bits(*b), f64::from_bits(*c), *e),
        FlatT::Round { c, r, n0, n1, drafted } => {
            T::Round { c: float(*c), r: f64::from_bits(*r), n0: float(*n0), n1: float(*n1), drafted: drafted.iter().map(read_t).collect::<Option<_>>()? }
        }
        FlatT::Max(v) => T::Max(v.iter().map(read_t).collect::<Option<_>>()?),
        FlatT::Neg(a) => T::Neg(Box::new(read_t(a)?)),
        FlatT::Min(v) => T::Min(v.iter().map(read_t).collect::<Option<_>>()?),
    })
}

impl Stored {
    pub(super) fn of(key: &[u64], d: &Drafted) -> Stored {
        let mut arena = Arena::default();
        let pieces = d
            .pieces
            .iter()
            .map(|p| {
                let m = &p.mv;
                FlatPart {
                    t: flat_t(&p.t),
                    range: bits(p.range),
                    held: bits(p.held),
                    z: bits(m.z),
                    pts: m.pts.iter().map(|q| arena.pair(q)).collect(),
                    circles: m.circles.iter().map(|(c, r)| (arena.pair(c), arena.put(r))).collect(),
                    on_walls: m.on_walls.clone(),
                    planes: m.planes.iter().map(|p| p.map(|(n, k, s)| (bits(n), k.to_bits(), s.to_bits()))).collect(),
                    arcs: m.arcs.clone(),
                    eps: m.eps.to_bits(),
                }
            })
            .collect();
        Stored {
            key: key.to_vec(),
            ex: arena.ex,
            pieces,
            lo: bits(d.lo),
            hi: bits(d.hi),
            caps: d.caps.each_ref().map(|c| c.as_ref().map(|q| q.iter().map(|&p| bits(p)).collect())),
            closed: d.closed.map(|c| c.map(f64::to_bits)),
        }
    }

    /// The polygon, where it was kept for `key` (and reads back whole).
    pub(super) fn read(&self, key: &[u64]) -> Option<Drafted> {
        if self.key != key || self.pieces.is_empty() {
            return None;
        }
        let mut ex: Vec<X> = Vec::with_capacity(self.ex.len());
        for (i, f) in self.ex.iter().enumerate() {
            // Each operand comes before what reads it.
            let get = |j: u32| (j as usize) < i;
            let x = match *f {
                FlatEx::K(v) => Ex::K(f64::from_bits(v)),
                FlatEx::Lin(a, b) => Ex::Lin(f64::from_bits(a), f64::from_bits(b)),
                FlatEx::Bin(op, a, b) if get(a) && get(b) => Ex::Bin(*BinOp::ALL.get(op as usize)?, ex[a as usize].clone(), ex[b as usize].clone()),
                FlatEx::Sqrt(a) if get(a) => Ex::Sqrt(ex[a as usize].clone()),
                _ => return None,
            };
            ex.push(Arc::new(x));
        }
        let x = |i: u32| ex.get(i as usize).cloned();
        let pair = |p: [u32; 2]| Some([x(p[0])?, x(p[1])?]);
        let mut pieces = Vec::with_capacity(self.pieces.len());
        for p in &self.pieces {
            let mv = Path {
                z: float(p.z),
                pts: p.pts.iter().map(|&q| pair(q)).collect::<Option<_>>()?,
                circles: p.circles.iter().map(|&(c, r)| Some((pair(c)?, x(r)?))).collect::<Option<_>>()?,
                on_walls: p.on_walls.clone(),
                planes: p.planes.iter().map(|q| q.map(|(n, k, s)| (float(n), f64::from_bits(k), f64::from_bits(s)))).collect(),
                arcs: p.arcs.clone(),
                eps: f64::from_bits(p.eps),
            };
            pieces.push(Part { t: read_t(&p.t)?, range: float(p.range), held: float(p.held), mv });
        }
        Some(Drafted {
            pieces,
            lo: float(self.lo),
            hi: float(self.hi),
            caps: self.caps.each_ref().map(|c| c.as_ref().map(|q| q.iter().map(|&p| float(p)).collect())),
            closed: self.closed.map(|c| c.map(f64::from_bits)),
        })
    }
}
