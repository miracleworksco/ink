use super::{BinOp, Graph, Node, NodeId, Var};
use rustc_hash::FxHashMap as HashMap;

impl Graph {
    pub(super) fn shape_of(&self, n: Node) -> u128 {
        let h = |a: NodeId| self.shapes[a as usize];
        let mut f = Fingerprint::default();
        match n {
            Node::Const(v) => f.word(1).f64(v),
            // Not its number: a param's number is where the model declared it, so an
            // expression's form is the same in any model that imports it.
            Node::Var(Var::Param(_)) => f.word(2),
            Node::Var(v) => f.word(3).word(match v {
                Var::X => 0,
                Var::Y => 1,
                Var::Z => 2,
                _ => 3,
            }),
            Node::Un(op, a) => f.word(4).word(op as u64).key(h(a)),
            Node::Bin(op, a, b) => f.word(5).word(op as u64).key(h(a)).key(h(b)),
            Node::Select(c, a, b) => f.word(6).key(h(c)).key(h(a)).key(h(b)),
            // Names are transparent: renaming a part reorders nothing.
            Node::Tag(_, a) => return h(a),
            Node::Grid(g, m, c) => {
                self.grids[g as usize].fingerprint(f.word(8).word(m as u64));
                c.iter().for_each(|n| _ = f.key(h(*n)));
                &mut f
            }
            Node::Read(g, path, a, at) => {
                self.grids[g as usize].fingerprint(f.word(11));
                self.paths[path as usize].iter().for_each(|&k| _ = f.word(k as u64));
                f.key(h(a)).key(h(at))
            }
            Node::Lipschitz(a, k, fr) => f.word(9).key(h(a)).key(h(k)).key(h(fr)),
            Node::Frame(c) => f.word(10).key(h(c[0])).key(h(c[1])).key(h(c[2])),
            Node::Deriv(a, fd, k) => f.word(12).word(k as u64).key(h(a)).key(h(fd)),
            Node::Real(a) => f.word(13).key(h(a)),
            Node::Within(l, hi, v, id) => f.word(14).word(id).key(h(l)).key(h(hi)).key(h(v)),
            Node::CornerReach(ci, r, g, at) => {
                let (a, b) = self.corners[ci as usize];
                f.word(15).key(h(a)).key(h(b)).key(h(r)).key(h(g)).key(h(at))
            }
        };
        f.value()
    }

    pub(crate) fn shape(&self, n: NodeId) -> u128 {
        self.shapes[n as usize]
    }

    pub fn fingerprint(&self, roots: &[NodeId], params: &[f64], with_names: bool, fp: &mut Fingerprint) {
        let ids = self.reach(roots, false, true);
        if ids.len() * 8 >= self.nodes.len() {
            let mut h = vec![0u128; self.nodes.len()];
            for &id in &ids {
                h[id as usize] = self.fingerprint_node(id, params, with_names, |c| h[c as usize]);
            }
            for &r in roots {
                fp.key(h[r as usize]);
            }
        } else {
            let h = self.fingerprint_map(&ids, params, with_names);
            for r in roots {
                fp.key(h[r]);
            }
        }
    }

    pub fn fingerprints(&self, roots: &[NodeId], params: &[f64], with_names: bool) -> std::collections::HashMap<NodeId, u128> {
        let ids = self.reach(roots, false, true);
        self.fingerprint_map(&ids, params, with_names).into_iter().collect()
    }

    /// Fingerprints of `roots` alone, using a dense table when the reachable subgraph is large.
    pub fn fingerprint_roots(&self, roots: &[NodeId], params: &[f64], with_names: bool) -> Vec<u128> {
        let ids = self.reach(roots, false, true);
        if ids.len() * 8 >= self.nodes.len() {
            let mut h = vec![0u128; self.nodes.len()];
            for &id in &ids {
                h[id as usize] = self.fingerprint_node(id, params, with_names, |c| h[c as usize]);
            }
            roots.iter().map(|&r| h[r as usize]).collect()
        } else {
            let h = self.fingerprint_map(&ids, params, with_names);
            roots.iter().map(|r| h[r]).collect()
        }
    }

    #[inline]
    fn fingerprint_node(&self, id: NodeId, params: &[f64], with_names: bool, h: impl Fn(NodeId) -> u128) -> u128 {
        if let Node::Tag(_, a) = self.nodes[id as usize]
            && !with_names
        {
            return h(a);
        }
        let mut f = Fingerprint::default();
        match self.nodes[id as usize] {
            Node::Const(v) if self.var_mask[id as usize] & super::WRITTEN != 0 => {
                let (_, n, d) = Self::written_as(v, self.stands_for(id).expect("a constant"));
                f.word(17).f64(v).key(n as u128).key(d as u128)
            }
            Node::Const(v) => f.word(1).f64(v),
            Node::Var(Var::Param(k)) => f.word(2).f64(params.get(k as usize).copied().unwrap_or(f64::NAN)),
            Node::Var(v) => f.word(3).word(match v {
                Var::X => 0,
                Var::Y => 1,
                Var::Z => 2,
                _ => 3,
            }),
            Node::Un(op, a) => f.word(4).word(op as u64).key(h(a)),
            Node::Bin(op, a, b) => {
                let (a, b) = (h(a), h(b));
                // Two like terms stand as they were made (`tied`), and a + b is b + a to the last bit.
                let turned = !with_names && b < a && matches!(op, BinOp::Add | BinOp::Mul | BinOp::Min | BinOp::Max | BinOp::Emax);
                let (a, b) = if turned { (b, a) } else { (a, b) };
                f.word(5).word(op as u64).key(a).key(b)
            }
            Node::Select(c, a, b) => f.word(6).key(h(c)).key(h(a)).key(h(b)),
            // Whether provenance stops at the name counts too: it changes which names a
            // face reports.
            Node::Tag(t, a) => f.word(7).str(&self.tag_names[t as usize]).word(self.opaque.contains(&t) as u64).key(h(a)),
            Node::Grid(g, m, c) => {
                self.grids[g as usize].fingerprint(f.word(8).word(m as u64));
                c.iter().for_each(|&n| _ = f.key(h(n)));
                &mut f
            }
            Node::Read(g, path, _, at) => {
                self.grids[g as usize].fingerprint(f.word(11));
                f.word(self.paths[path as usize].len() as u64);
                self.paths[path as usize].iter().for_each(|&k| _ = f.word(k as u64));
                f.key(h(at))
            }
            Node::Lipschitz(a, k, fr) => f.word(9).key(h(a)).key(h(k)).key(h(fr)),
            Node::Frame(c) => f.word(10).key(h(c[0])).key(h(c[1])).key(h(c[2])),
            Node::Deriv(a, fd, k) => f.word(12).word(k as u64).key(h(a)).key(h(fd)),
            Node::Real(a) => f.word(13).key(h(a)),
            Node::Within(l, hi, v, id) => f.word(14).word(id).key(h(l)).key(h(hi)).key(h(v)),
            Node::CornerReach(ci, r, g, at) => {
                let (a, b) = self.corners[ci as usize];
                f.word(15).key(h(a)).key(h(b)).key(h(r)).key(h(g)).key(h(at))
            }
        };
        f.value()
    }

    fn fingerprint_map(&self, ids: &[NodeId], params: &[f64], with_names: bool) -> HashMap<NodeId, u128> {
        let mut h: HashMap<NodeId, u128> = HashMap::with_capacity_and_hasher(ids.len(), Default::default());
        for &id in ids {
            let v = self.fingerprint_node(id, params, with_names, |c| h[&c]);
            h.insert(id, v);
        }
        h
    }
}

/// The splitmix64 finaliser: a bijective mix of 64 bits.
pub const fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}

/// A bijective mix of 128 bits, each output bit depending on every input bit:
/// spreads FNV's weak low bits.
const fn mix128(z: u128) -> u128 {
    let (lo, hi) = (z as u64, (z >> 64) as u64);
    let hi = mix64(hi ^ mix64(lo));
    let lo = mix64(lo ^ hi);
    (hi as u128) << 64 | lo as u128
}

/// FNV-1a over bytes, then a final mix: at 128 bits, two contents never share a
/// key by chance.
#[derive(Clone, Copy, Debug)]
pub struct Fingerprint(u128);

impl Default for Fingerprint {
    fn default() -> Self {
        Fingerprint(0x6c62272e07bb014262b821756295c58d)
    }
}

impl Fingerprint {
    pub fn word(&mut self, w: u64) -> &mut Self {
        self.raw(&w.to_le_bytes())
    }
    pub fn key(&mut self, k: u128) -> &mut Self {
        self.raw(&k.to_le_bytes())
    }
    pub fn f64(&mut self, v: f64) -> &mut Self {
        self.word(v.to_bits())
    }
    pub fn str(&mut self, s: &str) -> &mut Self {
        self.word(s.len() as u64).raw(s.as_bytes())
    }
    /// The caller frames them (a length before them).
    pub fn raw(&mut self, bytes: &[u8]) -> &mut Self {
        for b in bytes {
            self.0 = (self.0 ^ *b as u128).wrapping_mul(0x0000000001000000000000000000013b);
        }
        self
    }
    /// `raw` into this and `other` in one pass over the bytes.
    pub fn raw_with(&mut self, other: &mut Self, bytes: &[u8]) -> &mut Self {
        for b in bytes {
            self.0 = (self.0 ^ *b as u128).wrapping_mul(0x0000000001000000000000000000013b);
            other.0 = (other.0 ^ *b as u128).wrapping_mul(0x0000000001000000000000000000013b);
        }
        self
    }
    pub fn value(&self) -> u128 {
        mix128(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::BinOp;

    #[test]
    fn dense_and_sparse_fingerprint_paths_match() {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let y = g.var(Var::Y);
        let mut roots = Vec::new();
        let mut acc = x;
        for i in 1..64 {
            let c = g.constant(i as f64);
            let t = g.bin(BinOp::Add, acc, c);
            let m = g.bin(BinOp::Min, t, y);
            acc = g.tag("p", m);
            roots.push(acc);
        }
        // Dense path (all roots -> nearly all nodes reachable) vs sparse single-node reference.
        let dense = g.fingerprint_roots(&roots, &[], false);
        let map = g.fingerprints(&roots, &[], false);
        for (&r, &got) in roots.iter().zip(&dense) {
            assert_eq!(got, map[&r]);
        }
        let mut fp_all = Fingerprint::default();
        g.fingerprint(&roots, &[], true, &mut fp_all);
        let named = g.fingerprints(&roots, &[], true);
        let mut fp_ref = Fingerprint::default();
        for &r in &roots {
            fp_ref.key(named[&r]);
        }
        assert_eq!(fp_all.value(), fp_ref.value());
    }
}
