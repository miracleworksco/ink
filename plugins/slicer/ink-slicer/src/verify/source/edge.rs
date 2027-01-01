//! Distinguish an acute edge of a printed solid from a missing region.
//! A nearby trace is never enough by itself. Prove a solid path to a
//! real model extrusion in model coordinates, including between layers.
use super::{PrintPlan, Program, SdfField, model_move};
use ink_core::{V3, eval::eval_interval, interval::I};

pub(super) struct Edges<'a> {
    pub trace: &'a Program,
    pub plan: &'a PrintPlan,
    pub sdf: &'a SdfField,
    pub example: Option<V3>,
    pub undecided: usize,
}

/// A box enclosing each subsegment must be strictly solid. Any uncertainty
/// (including exhausting the work budget) leaves the witness uncovered.
fn connected(field: &SdfField, a: V3, b: V3, budget: &mut usize) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    let bounds = std::array::from_fn(|i| I::new(a[i].min(b[i]), a[i].max(b[i])));
    let range = eval_interval(field.tape(), field.ctx(), bounds, None);
    if range.hi < 0. {
        return true;
    }
    if range.lo >= 0. {
        return false;
    }
    let mid = std::array::from_fn(|i| a[i].midpoint(b[i]));
    mid != a && mid != b && connected(field, a, mid, budget) && connected(field, mid, b, budget)
}

// At a curved or concave edge the chord may enter air. Try the six
// axis-aligned routes inside the same local box. Every leg still has to
// lie strictly inside the source, including both of its endpoints.
fn linked(field: &SdfField, a: V3, b: V3) -> bool {
    if connected(field, a, b, &mut 64) {
        return true;
    }
    (0..3).any(|i| {
        let mut p = a;
        p[i] = b[i];
        connected(field, a, p, &mut 64)
            && (0..3).any(|j| {
                let mut q = b;
                q[j] = a[j];
                i != j && connected(field, p, q, &mut 64) && connected(field, q, b, &mut 64)
            })
    })
}

impl Edges<'_> {
    /// Search independent rows in parallel. Report only the prefix through
    /// the first missing point, including uncertainty and examples in row order.
    pub fn rows(
        &mut self,
        count: usize,
        search: impl Fn(&mut Self, usize) -> Option<V3> + Sync,
    ) -> Option<V3> {
        use rayon::prelude::*;
        let mut rows = vec![(0, None); count];
        let first = rows.par_iter_mut().enumerate().find_map_first(|(y, result)| {
            let mut row = Self {
                undecided: 0,
                example: None,
                ..*self
            };
            let missing = search(&mut row, y);
            *result = (row.undecided, row.example);
            missing.map(|point| (y, point))
        });
        for (undecided, example) in rows.into_iter().take(first.map_or(count, |(y, _)| y + 1)) {
            self.undecided += undecided;
            self.example = self.example.or(example);
        }
        first.map(|(_, point)| point)
    }

    /// The projection coalesces many adjacent cells for speed. One
    /// connected tip must not exempt another island in the same span.
    pub fn missing(&mut self, from: V3, to: V3) -> Option<V3> {
        self.inspect(from, to, None)
    }

    fn inspect(&mut self, from: V3, to: V3, root: Option<V3>) -> Option<V3> {
        let witness = super::solid_witness(
            self.sdf.tape(),
            self.sdf.ctx(),
            from,
            to,
            &mut self.undecided,
        )?;
        if !self.attached(witness, root) {
            return Some(witness);
        }
        let span = |k: usize| to[k] - from[k];
        let axis = (0..3).max_by(|&i, &j| span(i).total_cmp(&span(j))).unwrap();
        if span(axis) <= self.plan.settings.outer_wall_width_mm {
            return None;
        }
        let mid = from[axis].midpoint(to[axis]);
        let (mut left, mut right) = (to, from);
        left[axis] = mid;
        right[axis] = mid;
        let root = root.or(Some(witness));
        self.inspect(from, left, root)
            .or_else(|| self.inspect(right, to, root))
    }

    fn attached(&mut self, witness: V3, root: Option<V3>) -> bool {
        let plan = self.plan;
        let width = plan.settings.outer_wall_width_mm;
        // A full bead could belong at an interior witness. Only consider
        // tips where a nominal bead centered there would enter proven air.
        let air = |axis: usize, sign: f64| {
            let mut p = witness;
            p[axis] += sign * width / 2.;
            eval_interval(self.sdf.tape(), self.sdf.ctx(), p.map(I::point), None).lo > 0.
        };
        if !(0..2).any(|k| air(k, 1.) || air(k, -1.)) {
            return false;
        }
        // Subdivision may pick a different point on the very same tip.
        // Require a proven solid connection within one bead of the original
        // witness. Never chain exemptions down an unprinted edge.
        if let Some(first) = root
            && (0..3).map(|k| (first[k] - witness[k]).powi(2)).sum::<f64>() <= width * width
            && linked(self.sdf, first, witness)
        {
            return true;
        }
        // The projection already covers the occupied cell and one adjacent
        // cell. Use the same two-cell reach without depending on grid phase.
        let reach = 2. * width;
        let at: V3 = std::array::from_fn(|i| witness[i] + plan.bed_offset_mm[i]);
        for m in &self.trace.moves {
            if (m.to[2] - at[2]).abs() > reach + plan.machine.nozzle_diameter_mm
                || !model_move(m)
                || (m.arc.is_none()
                    && (0..2).any(|k| {
                        m.from[k].max(m.to[k]) < at[k] - reach
                            || m.from[k].min(m.to[k]) > at[k] + reach
                    }))
            {
                continue;
            }
            let i = plan
                .layers
                .partition_point(|l| l.z_gcode_mm < m.to[2] - 0.00051);
            let Some(layer) = plan.layers.get(i) else {
                continue;
            };
            if (layer.z_gcode_mm - m.to[2]).abs() > 0.00051 {
                continue;
            }
            for [x, y, _] in m.polyline(width / 2.) {
                let p = [
                    x - plan.bed_offset_mm[0],
                    y - plan.bed_offset_mm[1],
                    layer.z_sample_mm - plan.bed_offset_mm[2],
                ];
                if (0..3).all(|k| (p[k] - witness[k]).abs() <= reach)
                    && linked(self.sdf, witness, p)
                {
                    self.example.get_or_insert(witness);
                    return true;
                }
            }
        }
        false
    }
}

#[test]
fn a_thin_air_gap_breaks_a_short_connection() {
    let field = |gap: &str| {
        SdfField::from_ink_str(
            &format!(
                r#"(import "std")
        (body block (shape (subtract (box 4 4 4) (box {gap} 6 6))))"#
            ),
            "block",
            std::path::Path::new("."),
            None,
        )
        .unwrap()
    };
    let solid = field("0.001");
    assert!(linked(&solid, [-0.5, 0., 0.], [-0.1, 0.1, 0.]));
    assert!(!linked(&solid, [-0.5, 0., 0.], [0.1, 0.1, 0.]));
}
