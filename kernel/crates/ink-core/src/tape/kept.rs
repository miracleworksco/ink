//! Tapes derived from tapes, kept while they fit: a query reaches the same few
//! again and again, and building one costs more than evaluating it. Keyed by the
//! source tape's allocation, held weakly so the address is not reused while the
//! entry lives. A clock evicts past `BYTES`. Entries, eviction queues, and
//! content deduplication are all sharded across `SHARDS` independent locks so
//! parallel queries never serialize on a single global store lock.

use super::Tape;
use rustc_hash::FxHashMap;
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock, Weak};

const BYTES: usize = 16 << 20;

const SHARDS: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Ask {
    Narrowed,
    Cone,
}

struct Entry {
    from: Weak<Tape>,
    ask: Ask,
    args: Box<[u8]>,
    content: u64,
    tape: Arc<Tape>,
    charged: usize,
    reached: AtomicBool,
    id: u64,
}

impl Entry {
    fn bytes(&self) -> usize {
        size_of::<Entry>() + size_of::<Tape>() + self.args.len()
    }
}

struct Held {
    tape: Arc<Tape>,
    entries: usize,
}

type Entries = FxHashMap<u64, Vec<Entry>>;

fn find<'a>(entries: &'a Entries, h: u64, from: &Arc<Tape>, ask: Ask, args: &[u8]) -> Option<&'a Entry> {
    entries.get(&h)?.iter().find(|e| e.from.as_ptr() == Arc::as_ptr(from) && e.ask == ask && *e.args == *args)
}

#[derive(Default)]
struct ShardQueue {
    order: VecDeque<(u64, u64)>,
    next: u64,
    bytes: usize,
}

#[derive(Default)]
struct EntryShard {
    entries: RwLock<Entries>,
    queue: Mutex<ShardQueue>,
}

#[derive(Default)]
struct ContentShard {
    tapes: FxHashMap<u64, Vec<Held>>,
}

pub(super) struct Kept {
    shards: Box<[EntryShard]>,
    contents: Box<[Mutex<ContentShard>]>,
    total_bytes: AtomicUsize,
    cap: usize,
    shard_cap: usize,
    shift: u32,
}

impl Kept {
    pub(super) fn new(cap: usize) -> Kept {
        let n = if cap >= 1 << 20 { SHARDS } else { 1 };
        let shift = if n == 1 { 0 } else { 64 - n.trailing_zeros() };
        Kept {
            shards: (0..n).map(|_| EntryShard::default()).collect(),
            contents: (0..n).map(|_| Mutex::default()).collect(),
            total_bytes: AtomicUsize::new(0),
            cap,
            shard_cap: cap / n,
            shift,
        }
    }

    pub(super) fn global() -> &'static Kept {
        static KEPT: std::sync::OnceLock<Kept> = std::sync::OnceLock::new();
        KEPT.get_or_init(|| Kept::new(BYTES))
    }

    #[inline]
    fn idx(&self, h: u64) -> usize {
        if self.shards.len() == 1 { 0 } else { (h >> self.shift) as usize }
    }

    fn hold(&self, c: u64, tape: Arc<Tape>) -> (Arc<Tape>, usize) {
        let mut cs = self.contents[self.idx(c)].lock().unwrap_or_else(|e| e.into_inner());
        let list = cs.tapes.entry(c).or_default();
        if let Some(h) = list.iter_mut().find(|h| h.tape.same(&tape)) {
            h.entries += 1;
            return (h.tape.clone(), 0);
        }
        let added = tape.bytes();
        if self.shards.len() == 1 {
            self.total_bytes.fetch_add(added, Relaxed);
        }
        list.push(Held { tape: tape.clone(), entries: 1 });
        (tape, added)
    }

    fn release(&self, c: u64, tape: &Arc<Tape>, gone: &mut Vec<Arc<Tape>>) {
        let mut cs = self.contents[self.idx(c)].lock().unwrap_or_else(|e| e.into_inner());
        let Some(list) = cs.tapes.get_mut(&c) else { return };
        let Some(at) = list.iter().position(|h| Arc::ptr_eq(&h.tape, tape)) else { return };
        list[at].entries -= 1;
        if list[at].entries == 0 {
            if self.shards.len() == 1 {
                self.total_bytes.fetch_sub(list[at].tape.bytes(), Relaxed);
            }
            gone.push(list.swap_remove(at).tape);
            if list.is_empty() {
                cs.tapes.remove(&c);
            }
        }
    }

    pub(super) fn get(&self, from: &Arc<Tape>, ask: Ask, args: &[u8], build: impl FnOnce() -> Tape) -> Arc<Tape> {
        let mut hasher = rustc_hash::FxHasher::default();
        (Arc::as_ptr(from) as usize, ask, args).hash(&mut hasher);
        let h = hasher.finish();
        let shard = &self.shards[self.idx(h)];
        if let Some(e) = find(&shard.entries.read().unwrap_or_else(|e| e.into_inner()), h, from, ask, args) {
            if !e.reached.load(Relaxed) {
                e.reached.store(true, Relaxed);
            }
            return e.tape.clone();
        }
        let tape = Arc::new(build());
        // One an eighth of the cap would drop most of the rest for itself.
        if tape.bytes() + args.len() > self.cap / 8 {
            return tape;
        }
        let c = tape.content();
        let (tape, added_tape) = self.hold(c, tape);
        let single = self.shards.len() == 1;
        let mut released: Vec<(u64, Arc<Tape>)> = Vec::new();
        {
            let mut q = shard.queue.lock().unwrap_or_else(|e| e.into_inner());
            let mut entries = shard.entries.write().unwrap_or_else(|e| e.into_inner());
            if let Some(e) = find(&entries, h, from, ask, args) {
                let existing = e.tape.clone();
                drop(entries);
                drop(q);
                let mut gone = Vec::new();
                self.release(c, &tape, &mut gone);
                drop(gone);
                return existing;
            }
            let id = q.next;
            q.next += 1;
            let mut e = Entry { from: Arc::downgrade(from), ask, args: args.into(), content: c, tape: tape.clone(), charged: 0, reached: AtomicBool::new(false), id };
            let eb = e.bytes();
            e.charged = eb + added_tape;
            q.bytes += e.charged;
            if single {
                self.total_bytes.fetch_add(eb, Relaxed);
            }
            entries.entry(h).or_default().push(e);
            q.order.push_back((h, id));
            if !single {
                while q.bytes > self.shard_cap {
                    let Some((eh, eid)) = q.order.pop_front() else { break };
                    let Some(list) = entries.get_mut(&eh) else { continue };
                    let Some(at) = list.iter().position(|e| e.id == eid) else { continue };
                    if list[at].reached.swap(false, Relaxed) && list[at].from.strong_count() > 0 {
                        q.order.push_back((eh, eid));
                        continue;
                    }
                    let e = list.swap_remove(at);
                    if list.is_empty() {
                        entries.remove(&eh);
                    }
                    q.bytes = q.bytes.saturating_sub(e.charged);
                    released.push((e.content, e.tape));
                }
            }
        }
        if !released.is_empty() {
            let mut gone = Vec::new();
            for (ec, etape) in released {
                self.release(ec, &etape, &mut gone);
                drop(etape);
            }
            drop(gone);
        }
        if single {
            while self.total_bytes.load(Relaxed) > self.cap {
                let popped = {
                    let mut q = shard.queue.lock().unwrap();
                    let mut entries = shard.entries.write().unwrap();
                    let mut found = None;
                    while let Some((eh, eid)) = q.order.pop_front() {
                        let Some(list) = entries.get_mut(&eh) else { continue };
                        let Some(at) = list.iter().position(|e| e.id == eid) else { continue };
                        if list[at].reached.swap(false, Relaxed) && list[at].from.strong_count() > 0 {
                            q.order.push_back((eh, eid));
                            continue;
                        }
                        let e = list.swap_remove(at);
                        if list.is_empty() {
                            entries.remove(&eh);
                        }
                        let eb = e.bytes();
                        q.bytes = q.bytes.saturating_sub(e.charged);
                        self.total_bytes.fetch_sub(eb, Relaxed);
                        found = Some((e.content, e.tape));
                        break;
                    }
                    found
                };
                let Some((ec, etape)) = popped else { break };
                let mut gone = Vec::new();
                self.release(ec, &etape, &mut gone);
                drop(etape);
                drop(gone);
            }
        }
        tape
    }

    #[cfg(test)]
    fn bytes(&self) -> usize {
        self.total_bytes.load(Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{BinOp, Graph, UnOp, Var};

    fn tape(n: usize) -> Arc<Tape> {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let mut f = x;
        for k in 1..n {
            let c = g.constant(k as f64);
            let t = g.bin(BinOp::Add, x, c);
            f = g.bin(BinOp::Max, f, t);
        }
        let f = g.un(UnOp::Neg, f);
        Arc::new(Tape::new(&g, f))
    }

    #[test]
    fn kept_tapes_stay_within_the_cap_and_the_reached_stay() {
        let root = tape(64);
        let top = root.len() - 2;
        let one = root.cone(top).bytes() + 512;
        let kept = Kept::new(8 * one);
        let ask = |i: usize| kept.get(&root, Ask::Cone, &(i as u32).to_le_bytes(), || root.cone(i));
        let hot = ask(top);
        for i in 0..top {
            assert!(Arc::ptr_eq(&ask(top), &hot), "the one reached again is kept");
            ask(i);
            assert!(kept.bytes() <= 8 * one, "{} bytes held, at most {}", kept.bytes(), 8 * one);
        }
        let twin = Arc::new((*root).clone());
        let other = kept.get(&twin, Ask::Cone, &(top as u32).to_le_bytes(), || twin.cone(top));
        assert!(Arc::ptr_eq(&other, &hot), "alike from a tape alike: the one kept");
    }

    #[test]
    fn a_tape_too_large_is_not_kept() {
        let (small, large) = (tape(16), tape(4096));
        let one = small.cone(small.len() - 2).bytes() + 512;
        let kept = Kept::new(64 * one);
        let hot: Vec<_> = (0..8).map(|i| kept.get(&small, Ask::Cone, &[i, 0, 0, 0], || small.cone(i as usize))).collect();
        let held = kept.bytes();
        let top = large.len() - 2;
        assert!(large.cone(top).bytes() > 64 * one, "the large one is larger than the cap");
        kept.get(&large, Ask::Cone, &(top as u32).to_le_bytes(), || large.cone(top));
        assert_eq!(kept.bytes(), held, "nothing kept or dropped");
        for (i, t) in hot.iter().enumerate() {
            assert!(Arc::ptr_eq(&kept.get(&small, Ask::Cone, &[i as u8, 0, 0, 0], || small.cone(i)), t));
        }
    }

    #[test]
    fn asked_from_many_threads_each_gets_the_tape_and_the_cap_holds() {
        let root = tape(64);
        let keys = root.len() - 1;
        let built: Vec<Tape> = (0..keys).map(|i| root.cone(i)).collect();
        let one = built.iter().map(|t| t.bytes()).max().unwrap() + 512;
        for (cap, all_fit) in [(4 * keys * one, true), (6 * one, false)] {
            let kept = Kept::new(cap);
            let got: Vec<Vec<Arc<Tape>>> = std::thread::scope(|s| {
                let workers: Vec<_> = (0..8)
                    .map(|w| {
                        let (kept, root) = (&kept, &root);
                        s.spawn(move || {
                            (0..20 * keys).map(|n| (n * 7 + w * 13) % keys).map(|i| (i, kept.get(root, Ask::Cone, &(i as u32).to_le_bytes(), || root.cone(i)))).collect::<Vec<_>>()
                        })
                    })
                    .collect();
                let mut by_key = vec![Vec::new(); keys];
                for w in workers {
                    for (i, t) in w.join().unwrap() {
                        assert!(t.same(&built[i]), "key {i}: the tape that would be built");
                        by_key[i].push(t);
                    }
                }
                by_key
            });
            assert!(kept.bytes() <= cap, "{} bytes held, at most {cap}", kept.bytes());
            if all_fit {
                for (i, ts) in got.iter().enumerate() {
                    assert!(ts.iter().all(|t| Arc::ptr_eq(t, &ts[0])), "key {i}: one tape kept, shared");
                }
            }
        }
    }

    #[test]
    fn nothing_is_held_at_a_cap_of_none() {
        let kept = Kept::new(0);
        let root = tape(16);
        let a = kept.get(&root, Ask::Cone, &[3, 0, 0, 0], || root.cone(3));
        assert_eq!(kept.bytes(), 0);
        let b = kept.get(&root, Ask::Cone, &[3, 0, 0, 0], || root.cone(3));
        assert!(!Arc::ptr_eq(&a, &b) && a.same(&b));
    }
}
