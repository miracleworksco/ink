//! Two parts riding one moving rigid carrier, and the frame that carries them.
//!
//! World placements W_a = S Q_a and W_b = S Q_b share S, the links both parts hang from, composed as the model
//! composes them. Where S keeps every distance at every moment of the span and neither Q nor either shape reads
//! the clock, a field placed by W reads the point p exactly as the same field placed by Q reads S^-1 p: a
//! placement pulls a point back through the transpose, and S^T S is the identity in real numbers. A fact about
//! where the two solids meet, shown once in the carrier's frame, is then that fact in the world at every moment,
//! to the same accuracy.
//!
//! A wrong "not riding" costs the caller a longer proof. A wrong "riding" would carry one pose's answer across
//! motion it never saw, so every condition below declines rather than estimates.
use super::*;
use crate::pairs::factors_over;
use crate::{Item, Link};
use ink_core::graph::Fingerprint;
use ink_kernel::rigid::Rigid;

/// A pair in the frame of the carrier it rides: see [`carried`].
pub struct Carried {
    /// Each part's field in the carrier's frame. Neither reads the clock or a ranged param.
    pub fields: [u32; 2],
    /// Each part's placement in the carrier, as the model composes it.
    pub at: [Xf; 2],
    /// The numbers of [`Carried::at`].
    pub poses: [Rigid; 2],
    /// The links the two share, composed.
    carrier: Xf,
    /// The links shared: more than none.
    links: usize,
    span: (f64, f64),
}

fn fold(doc: &mut crate::Doc, links: &[Link]) -> Xf {
    links.iter().fold(doc.identity(), |x, l| doc.compose(&l.at, &x))
}

/// The most rests followed up from an instance: `Doc::frame_offset` chains as many static steps.
const RESTS: usize = 16;

/// Two moving links can be the same instance, one resting on the other, or both resting on a third: each
/// directly or through instances that rest in turn (a screw on a plate on a sliding block, with the block).
/// The frame is the nearest instance both rest on. The path only selects a candidate.
/// Both offsets must still reconstruct the world placements in `carried`.
pub(crate) fn common_frame(doc: &mut crate::Doc, a: &Link, b: &Link) -> Option<Xf> {
    if a.path == b.path {
        return (a.at == b.at).then_some(a.at);
    }
    fn rest(on: &[crate::Rest]) -> Option<&str> {
        let [rest] = on else { return None };
        (rest.up == 0).then_some(&rest.path)
    }
    let (assembly, x) = a.path.rsplit_once('/')?;
    let (other, y) = b.path.rsplit_once('/')?;
    if assembly != other {
        return None;
    }
    match (rest(&a.on), rest(&b.on)) {
        (None, None) => return None,
        (Some(p), _) if p == y => return Some(b.at),
        (_, Some(q)) if q == x => return Some(a.at),
        _ => {}
    }
    let (_, def) = doc.placement(assembly)?;
    let instances = &doc.assembly(&def)?.instances;
    let find = |name: &str| instances.iter().find(|i| i.name == name);
    let up = |from: &str| std::iter::successors(find(from), |i| rest(&i.on).and_then(find)).take(RESTS);
    let above: Vec<&str> = up(x).map(|i| i.name.as_str()).collect();
    up(y).find(|i| above.contains(&i.name.as_str())).map(|i| i.at)
}

/// The frame both `a` and `b` ride over the motion asked, if every condition for answering in it holds:
///
/// - the same instance carries both, by assembly membership or an explicit frame reference;
/// - those links, composed, keep distances at every moment of the span, read no coordinate, no stepped solve
///   and nothing unsolved;
/// - past them each part's placement and shape read neither the clock nor a ranged param, and recompose to the
///   placement the model gives the part, node for node;
/// - the carrier itself reads nothing with an error band or an allowance: its frame is one frame, not a range
///   of them. A band a part's own shape or placement reads (a traced outline's, a toleranced bore's) stays in
///   the field handed back, where the claim checker ranges it as it does at rest. The fields are for that
///   checker only: a search that reads nominal numbers must not be given them.
///
/// None where any fails. The pair is then asked over the motion as it stands.
pub fn carried(v: &mut ModelView, a: &Item, b: &Item) -> Option<Carried> {
    let span = v.motion?;
    if [a, b].into_iter().any(|it| FieldMotion::of_item(v, it) == FieldMotion::UnboundedSpeed) {
        return None;
    }
    let (m, n) = (rigid_group(v, a, span)?, rigid_group(v, b, span)?);
    if m == 0 || m != n {
        return None;
    }
    let (left, above) = a.links[..m].split_last()?;
    let (right, other) = b.links[..m].split_last()?;
    if above.iter().zip(other).any(|(x, y)| x.path != y.path || x.at != y.at) {
        return None;
    }
    let last = common_frame(&mut v.doc, left, right)?;
    let mut local = [a, b].map(|it| fold(&mut v.doc, &it.links[m..]));
    for (q, link) in local.iter_mut().zip([left, right]) {
        if link.at != last {
            let offset = v.doc.frame_offset(&last, &link.at)?;
            *q = v.doc.compose(q, &offset);
        }
    }
    let prefix = fold(&mut v.doc, above);
    let carrier = v.doc.compose(&last, &prefix);
    let reads: Vec<u32> = v.doc.placed_reads(std::slice::from_ref(a)).into_iter().chain(v.doc.placed_reads(std::slice::from_ref(b))).collect();
    if v.refusal(&reads).is_some() {
        return None;
    }
    let over = crate::validity::scope(v);
    let of = carrier.entries();
    if of.iter().any(|&n| v.doc.g.depends_on_spatial(n))
        || v.doc.solves_read(&of).iter().any(|&i| v.doc.solves[i].on_t)
        || v.refusal(&of).is_some()
        || ((!v.doc.allowances.is_empty() || !v.doc.solves.is_empty()) && !claims::banded_reads(v, &of).is_empty())
        || carrier.motion_sensitive_fractions(&v.doc)
        || !v.doc.isometry_over(&carrier, &over)
    {
        return None;
    }
    // A ranged param varies whether or not this session has scoped its range yet.
    let varies = |v: &ModelView, roots: &[u32]| {
        claims::reads_t(v, roots) || !v.ranged_reads(roots).is_empty() || v.doc.params_read(roots).iter().any(|k| v.doc.ranged.iter().any(|r| r.0 == *k))
    };
    let (mut fields, mut poses) = ([0; 2], [Rigid::IDENTITY; 2]);
    for (k, it) in [a, b].into_iter().enumerate() {
        let (_, world) = it.instance.as_ref()?;
        let q = local[k];
        let entries = q.entries();
        if varies(v, &[it.shape])
            || varies(v, &entries)
            || entries.iter().any(|&n| v.doc.g.depends_on_spatial(n))
            || !factors_over(&mut v.doc, it.shape, &q, &carrier, *world, &over)
        {
            return None;
        }
        fields[k] = v.doc.warped(it.shape, &q);
        if varies(v, &[fields[k]]) {
            return None;
        }
        poses[k] = v.numbers(&q)?;
    }
    Some(Carried { fields, at: local, poses, carrier, links: m, span })
}

/// Carrier-local fields `(a, b, zone)` for two parts riding one rigid moving carrier
/// alongside optional local contact zones attached at or below that same carrier.
/// Every soundness condition of [`carried`] holds for the carrier, both parts, and every zone;
/// allowances on the parts' own shapes/local placements/zones remain in the returned fields
/// for the ordinary claim checker to range. Returns `None` if any condition declines.
pub(crate) fn carried_with_zones(v: &mut ModelView, a: &Item, b: &Item, zones: &[(u32, &str)]) -> Option<(u32, u32, Option<u32>)> {
    let c = carried(v, a, b)?;
    if zones.is_empty() {
        return Some((c.fields[0], c.fields[1], None));
    }
    let m = c.links;
    let (left, _) = a.links[..m].split_last()?;
    let (right, _) = b.links[..m].split_last()?;
    let last = common_frame(&mut v.doc, left, right)?;
    let over = crate::validity::scope(v);
    let varies = |v: &ModelView, roots: &[u32]| {
        claims::reads_t(v, roots) || !v.ranged_reads(roots).is_empty() || v.doc.params_read(roots).iter().any(|k| v.doc.ranged.iter().any(|r| r.0 == *k))
    };
    let mut zone: Option<u32> = None;
    for &(z_shape, end) in zones {
        if v.refusal(&[z_shape]).is_some() || varies(v, &[z_shape]) {
            return None;
        }
        let (it, link, m_z) = [(a, left), (b, right)].into_iter().find_map(|(it, link)| it.links.iter().position(|l| l.path == end).map(|idx| (it, link, idx + 1)))?;
        if m_z < m {
            return None;
        }
        let mut q = fold(&mut v.doc, &it.links[m..m_z]);
        if link.at != last {
            let offset = v.doc.frame_offset(&last, &link.at)?;
            q = v.doc.compose(&q, &offset);
        }
        let w = fold(&mut v.doc, &it.links[..m_z]);
        let entries = q.entries();
        if varies(v, &entries) || entries.iter().any(|&n| v.doc.g.depends_on_spatial(n)) || !factors_over(&mut v.doc, z_shape, &q, &c.carrier, w, &over) {
            return None;
        }
        let local = v.doc.warped(z_shape, &q);
        if varies(v, &[local]) {
            return None;
        }
        zone = Some(zone.map_or(local, |u| v.doc.g.min(u, local)));
    }
    Some((c.fields[0], c.fields[1], zone))
}

impl Carried {
    /// How many links the two share.
    pub fn links(&self) -> usize {
        self.links
    }

    /// Where the world point `p` at moment `t` sits in the carrier, by the carrier's numbers at that moment: a
    /// hint for where to look, never part of a proof. None where the carrier there is no finite rigid placement.
    pub fn local(&self, v: &ModelView, p: V3, t: f64) -> Option<V3> {
        let at = Ctx { t, t_span: None, ..v.ctx.clone() };
        let s = Rigid::from_entries(self.carrier.entries().map(|n| v.doc.scalar(n, &at)));
        let d: V3 = std::array::from_fn(|i| p[i] - s.t[i]);
        let x: V3 = std::array::from_fn(|i| (0..3).map(|j| s.r[j][i] * d[j]).sum());
        x.iter().all(|c| c.is_finite()).then_some(x)
    }

    /// What an answer in this frame depends on, short of which pair asked: the build, the shapes and placements
    /// in the carrier and every number they read, the carrier's own expressions, the span, the moment and ranges
    /// in scope, the allowances in force, and `asked`, the caller's own terms (its zone, policy and accuracy).
    /// Any change to model, drive, zone, tolerance or scope is another key. It names a proof for whoever keeps
    /// one; it is no licence to reuse an answer between pairs, since a param is hashed as its number.
    pub fn key(&self, v: &ModelView, asked: &mut Fingerprint) -> u128 {
        let mut fp = *asked;
        fp.str("rigid carrier 1").key(ink_kernel::cache::program().unwrap_or(0));
        let roots: Vec<u32> = self.fields.into_iter().chain(self.at.iter().flat_map(Xf::entries)).chain(self.carrier.entries()).collect();
        v.doc.g.fingerprint(&roots, &v.ctx.params, false, &mut fp);
        fp.f64(self.span.0).f64(self.span.1).f64(v.ctx.t).word(self.links as u64);
        for s in v.ctx.p_spans.iter() {
            fp.word(u64::from(s.k)).f64(s.span.0).f64(s.span.1).f64(s.band.0).f64(s.band.1).word(u64::from(s.derived));
        }
        for &(k, w) in &v.doc.allowances {
            fp.word(k as u64).f64(w);
        }
        fp.value()
    }

    /// [`Carried::key`] for the pair `labels`: the same question asked of two pairs is two certificates.
    pub fn certificate(key: u128, labels: [&str; 2]) -> u128 {
        let mut fp = Fingerprint::default();
        fp.key(key).str(labels[0]).str(labels[1]);
        fp.value()
    }
}
