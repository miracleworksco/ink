//! Bound a feature by the CSG that encloses it. An estimated field may
//! take either sign anywhere. A known intersection limits where it can
//! add material, and a known union limits where it can remove material.
use super::*;
use ink_core::graph::{BinOp, Node, UnOp};

/// None is unbounded below for the lower field and above for the upper.
/// Negative is inside, so the lower field encloses every possible solid.
/// A placed part is bounded where it is drawn, then placed again: a motion
/// is proven of a part known to turn or slide, not of a bare field.
fn bounds(doc: &mut crate::Doc, root: u32) -> (Option<u32>, Option<u32>) {
    // A shape is written before it is placed: one that is not is this same part, turned back.
    let drawn = |doc: &crate::Doc, n: u32| doc.placed.get(&n).copied().filter(|p| p.shape < n);
    let mut roots = std::collections::BTreeSet::from([root]);
    let nodes = loop {
        let nodes = doc.g.reachable(&roots.iter().copied().collect::<Vec<_>>());
        let known = roots.len();
        roots.extend(nodes.iter().filter_map(|&n| Some(drawn(doc, n)?.shape)));
        if roots.len() == known {
            break nodes;
        }
    };
    let mut changed = std::collections::HashMap::new();
    for n in nodes {
        let g = &mut doc.g;
        let get = |k| changed.get(&k).copied().unwrap_or((Some(k), Some(k)));
        let pair = match g.nodes[n as usize] {
            Node::Tag(t, _) if g.tag_names[t as usize].starts_with("estimated: feature ") => (None, None),
            Node::Tag(_, a) if changed.contains_key(&a) => get(a),
            Node::Un(UnOp::Neg, a) if changed.contains_key(&a) => {
                let (lo, hi) = get(a);
                (hi.map(|x| g.neg(x)), lo.map(|x| g.neg(x)))
            }
            Node::Bin(op @ (BinOp::Min | BinOp::Max), a, b) if changed.contains_key(&a) || changed.contains_key(&b) => {
                let ((al, ah), (bl, bh)) = (get(a), get(b));
                let mut combine = |x: Option<u32>, y: Option<u32>, lower| match (x, y) {
                    (Some(x), Some(y)) => Some(if op == BinOp::Min { g.min(x, y) } else { g.max(x, y) }),
                    _ if lower == (op == BinOp::Max) => x.or(y),
                    _ => None,
                };
                (combine(al, bl, true), combine(ah, bh, false))
            }
            _ => continue,
        };
        let pair = match drawn(doc, n) {
            Some(p) => {
                let (lo, hi) = changed.get(&p.shape).copied().unwrap_or((Some(p.shape), Some(p.shape)));
                (lo.map(|f| doc.warped(f, &p.at)), hi.map(|f| doc.warped(f, &p.at)))
            }
            None => pair,
        };
        changed.insert(n, pair);
    }
    changed.get(&root).copied().unwrap_or((Some(root), Some(root)))
}

/// A separate proof must cover every possible position of the feature.
/// Unsupported field operations keep their tags and cannot certify a yes.
pub(super) fn independent(v: &mut ModelView, claim: &Claim, opts: ClaimOptions) -> Option<Check> {
    let d = &mut v.doc;
    let strict = match *claim {
        Claim::Point { f, at, inside } => {
            let (lo, hi) = bounds(d, f);
            Claim::Point { f: if inside { hi? } else { lo? }, at, inside }
        }
        Claim::Empty(f) => Claim::Empty(bounds(d, f).0?),
        Claim::Overlaps(a, b) => Claim::Overlaps(bounds(d, a).1?, bounds(d, b).1?),
        Claim::Touches(a, b) => {
            // Even the largest solids must not penetrate, and even the
            // smallest must still make contact at the requested accuracy.
            let ((al, ah), (bl, bh)) = (bounds(d, a), bounds(d, b));
            guaranteed(v, Claim::Disjoint(al?, bl?), opts)?;
            Claim::Touches(ah?, bh?)
        }
        Claim::Disjoint(a, b) => Claim::Disjoint(bounds(d, a).0?, bounds(d, b).0?),
        Claim::Clearance(a, b, gap) => Claim::Clearance(bounds(d, a).0?, bounds(d, b).0?, gap),
        Claim::Subset(a, b) => Claim::Subset(bounds(d, a).0?, bounds(d, b).1?),
        _ => return None,
    };
    guaranteed(v, strict, opts)
}

fn guaranteed(v: &mut ModelView, strict: Claim, opts: ClaimOptions) -> Option<Check> {
    if v.inexact(&v.doc.claim_roots(&strict), &v.certified()).any() {
        return None;
    }
    let c = check(v, strict, None, ClaimOptions { beside: false, ..opts }).ok()?;
    (c.holds_guaranteed() && !c.unbounded).then_some(c)
}

/// For broad-phase clearance, bound the placed solid, not the nominal body
/// at the instance's transform. A placement inferred from a frame cannot
/// borrow a box from the nominal placement.
pub(crate) fn outer(v: &mut ModelView, item: &crate::Item) -> Option<crate::Item> {
    let reads = v.doc.placed_reads(std::slice::from_ref(item));
    let info = v.inexact(&reads, &v.certified());
    if !info.only_features() || v.refusal(&reads).is_some() {
        return None;
    }
    let f = v.doc.placed_field(item);
    let shape = bounds(&mut v.doc, f).0?;
    if v.inexact(&[shape], &v.certified()).any() {
        return None;
    }
    Some(crate::Item { shape, instance: None, ..item.clone() })
}

/// The material present even if all the uncertain solids disappear and
/// uncertain cuts remove their entire zones. For holding another part.
pub(crate) fn core(v: &mut ModelView, field: u32) -> Option<u32> {
    if !v.inexact(&[field], &v.certified()).only_features() {
        return None;
    }
    let inner = bounds(&mut v.doc, field).1?;
    (!v.inexact(&[inner], &v.certified()).any()).then_some(inner)
}
