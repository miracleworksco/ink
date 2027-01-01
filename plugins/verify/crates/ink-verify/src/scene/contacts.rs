//! Declared `(contact A B ZONE)` relation indexing for `AssemblyScene`.

use super::{AssemblyScene, ContactPairTapes, PlacedPart, SweptZone};
use ink_core::eval::Ctx;
use ink_core::graph::{BinOp, NodeId, Var};
use ink_core::tape::{Names, Tape};
use ink_kernel::query::{Extent, extent};
use ink_lang::Doc;
use rustc_hash::FxHashMap;
use std::sync::{Arc, OnceLock};

/// True when `label` equals `end` or is a descendant path (`"{end}/..."`), matching `ink-lang`.
pub(super) fn path_covers(end: &str, label: &str) -> bool {
    label == end || (label.len() > end.len() && label.as_bytes()[end.len()] == b'/' && label.starts_with(end))
}

/// What relations say of screws' threads: [`AssemblyScene::stated_threads`].
pub(super) fn stated_threads(doc: &Doc, parts: &[PlacedPart], relations: &[ink_lang::PlacedRelation], ctx: &Ctx) -> FxHashMap<(usize, usize), (f64, f64, usize)> {
    let mut out = FxHashMap::default();
    for (n, rel) in relations.iter().enumerate() {
        let read = |key: &str| match rel.kind.as_ref()?.data.iter().find(|(k, _)| k == key)?.1 {
            ink_lang::Value::Field(node, _) => Some(doc.scalar(node, ctx)),
            _ => None,
        };
        let (Some(hole), Some(engaged)) = (read("thread-hole"), read("thread-engaged")) else { continue };
        let under = |end: &str| parts.iter().enumerate().filter(|(_, p)| path_covers(end, &p.name)).map(|(k, _)| k).collect::<Vec<_>>();
        let into = under(&rel.b);
        out.extend(under(&rel.a).into_iter().flat_map(|a| into.iter().map(move |&b| ((a, b), (hole, engaged, n)))));
    }
    out
}

/// The parts that each `(relate ...)` of the author's own hangs on a wire, and that wire: [`AssemblyScene::hanging`].
pub(super) fn hanging(parts: &[PlacedPart], relations: &[ink_lang::PlacedRelation]) -> Vec<(Vec<usize>, usize)> {
    let wire = |end: &str| parts.iter().position(|p| p.flexible_cable && p.name == end);
    let said = relations.iter().filter(|r| r.kind.as_ref().is_some_and(|k| !k.wiring));
    let on = said.flat_map(|r| [(&r.a, &r.b), (&r.b, &r.a)]).filter_map(|(end, on)| Some((end, wire(on)?)));
    on.map(|(end, w)| ((0..parts.len()).filter(|&k| path_covers(end, &parts[k].name)).collect(), w)).collect()
}

/// The zones each pair of parts may meet in on the way in or out (`crate::swept`). Where they stand still, or move as the
/// design does, `ink interfere` reads its own.
pub(super) fn build_contact_pairs(
    doc: &Doc,
    parts: &[PlacedPart],
    relations: &[ink_lang::PlacedRelation],
    ctx: &Ctx,
    time_solved_params: &[u32],
) -> FxHashMap<(usize, usize), ContactPairTapes> {
    let mut pairs: FxHashMap<(usize, usize), ContactPairTapes> = FxHashMap::default();
    let reads_t = |node: NodeId| {
        let t = Tape::new(&doc.g, node);
        let names = Names::of(&[&t], ctx);
        names.reads_t || names.params().iter().any(|k| time_solved_params.contains(k))
    };
    for rel in relations {
        let Some(zone) = rel.zone else { continue };
        let under = |end: &str| -> Vec<usize> { (0..parts.len()).filter(|&i| path_covers(end, &parts[i].name)).collect() };
        let (a_parts, b_parts) = (under(&rel.a), under(&rel.b));
        if a_parts.is_empty() || b_parts.is_empty() {
            continue;
        }
        let deforms = rel.local.map_or_else(|| reads_t(zone), |z| reads_t(z.a) || z.b.is_some_and(reads_t));
        for (&ia, &ib) in a_parts.iter().flat_map(|a| b_parts.iter().map(move |b| (a, b))).filter(|(a, b)| a != b) {
            let entry = pairs.entry((ia.min(ib), ia.max(ib))).or_insert_with(|| ContactPairTapes {
                sweep_terms: Vec::new(),
                swept_compiled: OnceLock::new(),
                released_compiled: OnceLock::new(),
                zone_deforms: false,
            });
            entry.zone_deforms |= deforms;
            // A screw's whole thread may be declared for static fit. Sweeping that zone
            // sideways with the screw would let the thread cut through the housing.
            // Leave catalog fasteners and threaded studs to their directional rules.
            let threaded = |i: usize| parts[i].fastener.is_some() || parts[i].thread_stud.is_some();
            // Independent withdrawal can split a subassembly. Only anchor to an actual
            // part, never infer that an ancestor moves with one of its descendants.
            if let Some(z) = rel.local
                && !threaded(ia)
                && !threaded(ib)
                && parts[ia].name == rel.a
                && (z.b.is_none() || parts[ib].name == rel.b)
            {
                entry.sweep_terms.push((ia, z.a, z.b));
            }
        }
    }
    pairs
}

impl ContactPairTapes {
    /// Compile on the first sweep that reaches this pair. Static world fields lose the
    /// anchor identity when parts move independently, even for coincident initial poses.
    pub(crate) fn swept_zones(&self, scene: &AssemblyScene) -> &[SweptZone] {
        // Compute outside `OnceLock::get_or_init`: `extent` invokes Rayon internally on union
        // zones, and callers (`sequence`, `tool_access`) enter `swept_zones` from Rayon `par_iter`.
        ink_kernel::once::get_or_compute(&self.swept_compiled, || {
            let Some(fields) = &scene.fields else { return Vec::new() };
            let graph = fields.graph.lock().unwrap_or_else(|e| e.into_inner());
            let tape = |node| Arc::new(Tape::new(&graph, node));
            let zones: Vec<_> = self.sweep_terms.iter().map(|&(anchor, a, b)| SweptZone { anchor, a: tape(a), b: b.map(tape) }).collect();
            drop(graph);
            // As in the language, a two-sided intersection needs one bounded side.
            let bounded = |t: &Arc<Tape>| matches!(extent(t, &scene.ctx, ([-500.0; 3], [500.0; 3])), Extent::Bounded(..) | Extent::Empty);
            zones.into_iter().filter(|z| bounded(&z.a) || z.b.as_ref().is_some_and(bounded)).collect()
        })
        .as_slice()
    }

    /// [`Self::swept_zones`] for the pair `(lo, hi)` a retention lift leaves: a face modelled a
    /// hair into its mate under a zone unbounded on its own (a slab), which the swept prover
    /// cannot take. A one-sided zone is taken within the other part's box grown by a millimetre,
    /// where any overlap of the two lies anyway: the same overlap is allowed, and the zone is
    /// bounded, its new faces clear of the overlap.
    pub(crate) fn released_swept_zones(&self, scene: &AssemblyScene, (lo, hi): (usize, usize)) -> &[SweptZone] {
        ink_kernel::once::get_or_compute(&self.released_compiled, || {
            let Some(fields) = &scene.fields else { return Vec::new() };
            let mut graph = fields.graph.lock().unwrap_or_else(|e| e.into_inner());
            let terms: Vec<(usize, NodeId, NodeId)> = self
                .sweep_terms
                .iter()
                .map(|&(anchor, a, b)| {
                    let other = if anchor == lo { hi } else { lo };
                    let b = b.unwrap_or_else(|| {
                        let reach = scene.shapes[scene.parts[other].shape_id].local_aabb.expand(1.0);
                        let sides: Vec<NodeId> = [Var::X, Var::Y, Var::Z]
                            .into_iter()
                            .enumerate()
                            .map(|(c, v)| {
                                let (x, l, h) = (graph.var(v), graph.constant(reach.lo[c]), graph.constant(reach.hi[c]));
                                let (below, above) = (graph.bin(BinOp::Sub, l, x), graph.bin(BinOp::Sub, x, h));
                                graph.max(below, above)
                            })
                            .collect();
                        let xy = graph.max(sides[0], sides[1]);
                        graph.max(xy, sides[2])
                    });
                    (anchor, a, b)
                })
                .collect();
            let zones: Vec<SweptZone> =
                terms.into_iter().map(|(anchor, a, b)| SweptZone { anchor, a: Arc::new(Tape::new(&graph, a)), b: Some(Arc::new(Tape::new(&graph, b))) }).collect();
            drop(graph);
            let bounded = |t: &Arc<Tape>| matches!(extent(t, &scene.ctx, ([-500.0; 3], [500.0; 3])), Extent::Bounded(..) | Extent::Empty);
            zones.into_iter().filter(|z| bounded(&z.a) || z.b.as_ref().is_some_and(bounded)).collect()
        })
        .as_slice()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayon::prelude::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn swept_zones_in_rayon_does_not_deadlock() {
        // A multi-member union zone exercises `extent`'s internal `par_iter_mut`.
        let src = r#"(import "std")
            (body a (shape (box 20 20 20)))
            (body b (shape (box 20 20 20)))
            (assembly root
              (instance p_a a)
              (instance p_b b)
              (contact p_a p_b (min (box 4 4 4) (move (box 4 4 4) 5 0 0) (move (box 4 4 4) 0 5 0) (move (box 4 4 4) 5 5 0)
                                    (move (box 4 4 4) -5 0 0) (move (box 4 4 4) 0 -5 0) (move (box 4 4 4) -5 -5 0) (move (box 4 4 4) 5 -5 0))))"#;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(16).build().unwrap();
            let mut counts = Vec::new();
            for _ in 0..8 {
                let scene = AssemblyScene::load_str(src, "swept_zones_rayon.ink", std::path::Path::new("."), Some(0.0)).unwrap();
                let i = scene.find_part("p_a").unwrap();
                let j = scene.find_part("p_b").unwrap();
                let contact = scene.swept_contact_pair(i, j).expect("declared contact pair");
                counts = pool.install(|| {
                    let (_, res) =
                        rayon::join(|| contact.swept_zones(&scene).len(), || (0..128).into_par_iter().map(|_| contact.swept_zones(&scene).len()).collect::<Vec<usize>>());
                    res
                });
            }
            _ = tx.send(counts);
        });
        let counts = rx.recv_timeout(Duration::from_secs(60)).expect("ContactPairTapes::swept_zones deadlocked inside 16-thread Rayon par_iter");
        assert!(counts.iter().all(|&n| n == 1), "expected 1 bounded swept zone, got {counts:?}");
    }
}
