//! Reduce a full-width brake operation to its section. A bounding box
//! alone cannot establish this: it would silently fill reliefs and steps.
use super::*;

pub(super) fn number(g: &Graph, ctx: &Ctx, value: &Value) -> Option<f64> {
    let Value::Field(id, _) = value else { return None };
    crate::reach::fixed_number(g, ctx, *id)
}

pub(super) fn bends(g: &Graph, ctx: &Ctx, rows: &[Value]) -> Option<Vec<Bend>> {
    let point = |v: &Value| {
        let Value::Vec(p) = v else { return None };
        Some([number(g, ctx, p.first()?)?, number(g, ctx, p.get(1)?)?])
    };
    rows.iter()
        .enumerate()
        .map(|(i, row)| {
            let Value::Vec(r) = row else { return None };
            let angle = number(g, ctx, r.get(2)?)?;
            Some(Bend {
                bend: i + 1,
                from: point(r.first()?)?,
                to: point(r.get(1)?)?,
                angle_deg: angle.abs(),
                direction: if angle > 0. { "UP" } else { "DOWN" },
                inside_radius_mm: number(g, ctx, r.get(3)?)?,
                allowance_mm: number(g, ctx, r.get(7)?)?,
                k_factor: number(g, ctx, r.get(12)?)?,
                tab: number(g, ctx, r.get(13)?)? != 0. || number(g, ctx, r.get(14)?)? != 0.,
            })
        })
        .collect()
}

pub(super) fn strip(g: &Graph, ctx: &Ctx, sheet: &[Value], report: &Report, outline: &tree::Outline) -> Option<Strip> {
    let (bounds, corner) = outline.strip?;
    let first = report.bends.first()?;
    let axis = usize::from(first.from[0] != first.to[0]);
    let [start, end] = bounds[axis];
    let [lo, hi] = bounds[1 - axis];
    // A round recovers the original extent by adding its radius back.
    let snap = if corner > 0. { tree::SNAP } else { 0. };
    // Full-width tooling sees a solid strip envelope. A positive overlap
    // of those envelopes is a real collision only if there is a common
    // section of material from end to end. Prove one using Ink intervals.
    let Value::Vec(holes) = sheet.get(1)? else { return None };
    let mut stations = [(lo + corner).next_up(), (lo + hi) / 2., (hi - corner).next_down()].map(Some);
    if hi - lo <= 2. * corner {
        return None;
    }
    for hole in holes.iter() {
        use ink_core::interval::I;
        let Value::Field(id, _) = hole else { return None };
        let tape = crate::Tape::new(g, *id);
        for slot in &mut stations {
            if let Some(z) = *slot {
                let mut region = [I::point(z), I::point(z), I::new(0., report.thickness_mm)];
                region[axis] = I::new(start, end);
                if !(ink_core::eval::eval_interval(&tape, ctx, region, None).lo > 0.) {
                    *slot = None;
                }
            }
        }
        if stations.iter().all(Option::is_none) {
            return None;
        }
    }
    let mut bends = Vec::new();
    for b in &report.bends {
        let (a, z) = (b.from[1 - axis], b.to[1 - axis]);
        if b.from[axis] != b.to[axis] || a.min(z) > lo + snap || a.max(z) < hi - snap || b.tab {
            return None;
        }
        let angle = if b.direction == "UP" { b.angle_deg } else { -b.angle_deg };
        bends.push(Fold { id: b.bend, x: b.from[axis] - start, angle, radius: b.inside_radius_mm, allowance: b.allowance_mm });
    }
    bends.sort_by(|a, b| a.x.total_cmp(&b.x));
    let length = end - start;
    let mut edge = corner;
    for b in &bends {
        if b.x - b.allowance / 2. < edge || b.x + b.allowance / 2. > length - corner || b.allowance <= 0. {
            return None;
        }
        edge = b.x + b.allowance / 2.;
    }
    Some(Strip { thickness: report.thickness_mm, opening: report.opening_mm, length, corner, bends, named_radius: false })
}
