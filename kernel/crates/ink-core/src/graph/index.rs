//! `Graph::index`: each interned node's id, found by its key. Open addressing over
//! one flat array of words, each an id with the top half of its hash: a probe
//! reads one word, touches a node only where those 32 bits already match, and a
//! growth moves the words without hashing a node again.

use super::NodeId;
use super::build::Key;
use super::fingerprint::mix64;

#[derive(Clone, Default)]
pub(super) struct NodeIndex {
    /// A power of two long (or empty). Per slot: 0 empty, else a non-zero 32-bit
    /// tag (`(h >> 32).max(1)`) above the raw `NodeId`, supporting the full `u32`
    /// range including `NodeId::MAX`. The tag also places it (`t & mask`).
    slots: Vec<u64>,
    len: usize,
}

/// The non-zero 32-bit tag from `h` that places a key and distinguishes occupied slots from 0.
#[inline(always)]
fn h32(h: u64) -> u64 {
    (h >> 32).max(1)
}

/// An occupied slot's word.
#[inline(always)]
pub(super) fn word(h: u64, id: NodeId) -> u64 {
    h32(h) << 32 | id as u64
}

/// The table that holds so many ids, in equal parts that are filled apart (`NodeIndex::of`).
pub(super) struct Slots {
    len: usize,
    each: usize,
}

impl Slots {
    pub(super) fn holding(ids: usize) -> Slots {
        let mut len = 16;
        while ids * 10 > len * 7 {
            len *= 2;
        }
        Slots { len, each: len / if len < 1 << 12 { 1 } else { 16 } }
    }

    pub(super) fn parts(&self) -> usize {
        self.len / self.each
    }

    #[inline]
    pub(super) fn part(&self, word: u64) -> usize {
        ((word >> 32) as usize & (self.len - 1)) / self.each
    }
}

/// `word` in the first empty slot from its own to the end: whether there was one.
#[inline]
fn put(slots: &mut [u64], from: usize, word: u64) -> bool {
    let at = slots[from..].iter_mut().find(|s| **s == 0);
    at.map(|s| *s = word).is_some()
}

impl NodeIndex {
    /// The index of these words, no two of one key, each in the list of its part. A search from a word's own slot
    /// finds it wherever others were put first, so the parts are filled at once, and what runs past the end of its
    /// own is put in the next after.
    pub(super) fn of(words: &[Vec<Vec<u64>>], to: &Slots) -> NodeIndex {
        let mut slots = vec![0; to.len];
        let next = std::sync::Mutex::new(slots.chunks_mut(to.each).enumerate());
        let past = crate::save::threads(to.parts(), || {
            let mut past = Vec::new();
            loop {
                let Some((k, part)) = next.lock().unwrap_or_else(|e| e.into_inner()).next() else { return past };
                let all = words.iter().flat_map(|of| &of[k]).copied();
                past.extend(all.filter(|&w| !put(part, (w >> 32) as usize & (to.each - 1), w)));
            }
        });
        for w in past.into_iter().flatten() {
            let _ = put(&mut slots, (w >> 32) as usize & (to.len - 1), w) || put(&mut slots, 0, w);
        }
        NodeIndex { slots, len: words.iter().flatten().map(Vec::len).sum() }
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    /// The id under hash `h` that `same` holds of.
    #[inline]
    pub(super) fn get(&self, h: u64, same: impl Fn(NodeId) -> bool) -> Option<NodeId> {
        if self.slots.is_empty() {
            return None;
        }
        let (mask, t) = (self.slots.len() - 1, h32(h));
        let mut i = t as usize & mask;
        loop {
            match self.slots[i] {
                0 => return None,
                w if w >> 32 == t && same(w as u32) => return Some(w as u32),
                _ => i = (i + 1) & mask,
            }
        }
    }

    /// The id under hash `h` that `same` holds of, or `id` put there (`None`).
    #[inline]
    pub(super) fn get_or_insert(&mut self, h: u64, id: NodeId, same: impl Fn(NodeId) -> bool) -> Option<NodeId> {
        if (self.len + 1) * 10 > self.slots.len() * 7 {
            self.grow();
        }
        let (mask, t) = (self.slots.len() - 1, h32(h));
        let mut i = t as usize & mask;
        loop {
            match self.slots[i] {
                0 => {
                    self.slots[i] = word(h, id);
                    self.len += 1;
                    return None;
                }
                w if w >> 32 == t && same(w as u32) => return Some(w as u32),
                _ => i = (i + 1) & mask,
            }
        }
    }

    #[cold]
    fn grow(&mut self) {
        let cap = (self.slots.len() * 2).max(16);
        let old = std::mem::replace(&mut self.slots, vec![0; cap]);
        let mask = cap - 1;
        for w in old.into_iter().filter(|&w| w != 0) {
            let mut i = (w >> 32) as usize & mask;
            while self.slots[i] != 0 {
                i = (i + 1) & mask;
            }
            self.slots[i] = w;
        }
    }
}

/// A key's hash: its upper 32 bits place the slot and tag the entry.
#[inline]
pub(super) fn hash(k: &Key) -> u64 {
    let ids = |a: NodeId, b: NodeId| (a as u64) << 32 | b as u64;
    let (w0, w1, w2): (u64, u64, u64) = match *k {
        Key::Const(bits) => (0, bits, 0),
        Key::Var(v) => {
            let (d, p): (u64, u32) = match v {
                super::Var::X => (0, 0),
                super::Var::Y => (1, 0),
                super::Var::Z => (2, 0),
                super::Var::T => (3, 0),
                super::Var::Param(p) => (4, p),
            };
            (1 | d << 8, p as u64, 0)
        }
        Key::Un(o, a) => (2 | (o.index() as u64) << 8, a as u64, 0),
        Key::Bin(o, a, b) => (3 | (o.index() as u64) << 8, ids(a, b), 0),
        Key::Select(c, a, b) => (4, ids(c, a), b as u64),
        Key::Tag(t, a) => (5 | (t as u64) << 8, a as u64, 0),
        Key::Grid(g, m, [a, b, c]) => (6 | (m as u64) << 8 | (g as u64) << 16, ids(a, b), c as u64),
        Key::Read(g, d, a, at) => (7 | (g as u64) << 8, ids(a, at), d as u64),
        Key::Lipschitz(a, k, f) => (8, ids(a, k), f as u64),
        Key::Frame([a, b, c]) => (9, ids(a, b), c as u64),
        Key::Deriv(a, f, k) => (10 | (k as u64) << 8, ids(a, f), 0),
        Key::Real(a) => (11, a as u64, 0),
        Key::Within(id) => (12, id, 0),
        Key::CornerReach(ci, r, g, at) => (13 | (ci as u64) << 8, ids(r, g), at as u64),
    };
    mix64(w0 ^ mix64(w1 ^ w2.wrapping_mul(0x9e37_79b9_7f4a_7c15)))
}
