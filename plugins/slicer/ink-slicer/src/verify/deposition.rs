//! A connected part stays connected in both XZ and YZ projection. Project
//! nominal bead envelopes, merging every possible contact. A split surviving
//! either projection is evidence of separate deposits. Overlap proves nothing.
//! Separately modelled bodies on one plate are meant to stand apart, so each
//! body's deposits are projected on their own.
use super::bed::arc_extrema;
use crate::plan::PrintPlan;
use crate::profile::bead_width_from_area;
use crate::program::reader::{MoveRole, Program};
use crate::sdf::SdfField;
use ink_kernel::mesh::find;

#[derive(Default)]
struct Projection {
    spans: Vec<(f64, f64, usize)>,
    below: Vec<(f64, f64, u32)>,
    parent: Vec<u32>,
    lines: Vec<usize>,
}

impl Projection {
    fn finish_layer(&mut self) {
        self.spans.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut current = Vec::new();
        let mut previous = self.below.iter().peekable();
        let mut spans = self.spans.drain(..).peekable();
        while let Some((lo, mut hi, line)) = spans.next() {
            while let Some((_, end, _)) = spans.next_if(|s| s.0 <= hi) {
                hi = hi.max(end);
            }
            let id = self.lines.len() as u32;
            self.lines.push(line);
            self.parent.push(id);
            // One lower span may join several upper ones and vice versa.
            while previous.next_if(|s| s.1 < lo).is_some() {}
            for &(_, _, j) in previous.clone().take_while(|s| s.0 <= hi) {
                let a = find(&mut self.parent, id);
                let b = find(&mut self.parent, j);
                self.parent[a.max(b) as usize] = a.min(b);
            }
            current.push((lo, hi, id));
        }
        self.below = current;
    }

    fn split(&self) -> Option<[usize; 2]> {
        let mut roots = self
            .parent
            .iter()
            .enumerate()
            .filter(|&(i, &r)| i == r as usize);
        Some([self.lines[roots.next()?.0], self.lines[roots.next()?.0]])
    }
}

/// Witness lines in different components of one body, excluding removable support.
/// `placed` assigns each deposit to its nearest body when the plate holds several.
pub(super) fn separate_lines(
    trace: &Program,
    plan: &PrintPlan,
    placed: &SdfField,
) -> Option<[usize; 2]> {
    if trace.skin_line.is_some() || !trace.rejected.is_empty() {
        return None;
    }
    let area = plan.material.filament_area_mm2() / plan.motion_quality.filament_flow_ratio;
    let part: Vec<_> = trace
        .moves
        .iter()
        .filter(|m| m.role == MoveRole::Other && m.extrudes())
        .collect();
    // A move starts on its own bead, so its start point names the body it deposits on.
    let starts: Vec<_> = part.iter().map(|m| m.from).collect();
    let body = placed.nearest_body(&starts);
    let bodies = body
        .as_ref()
        .map_or(1, |b| b.iter().max().map_or(1, |&i| i + 1));
    let mut views: Vec<[Projection; 2]> = (0..bodies).map(|_| Default::default()).collect();
    let mut moves = part.iter().copied().enumerate().peekable();
    // Keep empty layers. A layer with support alone cannot join part beads.
    let mut previous = 0.;
    for layer in &plan.layers {
        let z = (layer.z_gcode_mm * 10000.).round();
        let height = (z - previous) / 10000.;
        previous = z;
        while let Some((i, m)) = moves.next_if(|(_, m)| (m.to[2] * 10000.).round() == z) {
            if m.from[2] != m.to[2] || m.scarf_ramp {
                return None;
            }
            let mut radius = 0.5 * bead_width_from_area(height, m.e * area / m.length());
            if !radius.is_finite() || radius <= 0.0 {
                return None;
            }
            let (a, b) = ([m.from[0], m.from[1]], [m.to[0], m.to[1]]);
            let mut lo = [a[0].min(b[0]), a[1].min(b[1])];
            let mut hi = [a[0].max(b[0]), a[1].max(b[1])];
            if let Some(ccw) = m.arc {
                let distance = |p: [f64; 2]| (p[0] - m.center[0]).hypot(p[1] - m.center[1]);
                let r = distance(a);
                // Cover the radial discrepancy of a rounded arc endpoint.
                radius += (r - distance(b)).abs();
                for p in arc_extrema(a, b, m.center, r, ccw) {
                    for k in 0..2 {
                        lo[k] = lo[k].min(p[k]);
                        hi[k] = hi[k].max(p[k]);
                    }
                }
            }
            let view = &mut views[body.as_ref().map_or(0, |b| b[i])];
            for k in 0..2 {
                view[k]
                    .spans
                    .push((lo[k] - radius, hi[k] + radius, m.line + 1));
            }
        }
        for view in views.iter_mut().flatten() {
            view.finish_layer();
        }
    }
    if moves.next().is_some() {
        return None;
    }
    views.iter().flatten().find_map(Projection::split)
}

#[test]
fn only_part_extrusion_joins_pieces_even_on_a_later_layer() {
    use crate::program::reader::parse_program;
    use crate::{
        MachineSpec, MaterialSpec, PrintIntent, SdfField, SliceConfig, compile_gcode, plan_print,
        verify_gcode,
    };
    let sdf = SdfField::from_ink_str(
        r#"(import "std") (body b (shape (min (box 12 10 4) (move (box 6 6 4) 9.1 0 0))))"#,
        "split.ink",
        std::path::Path::new("."),
        None,
    )
    .unwrap();
    let slice = plan_print(
        &sdf,
        &SliceConfig {
            machine: MachineSpec::prusa_core_one(),
            material: MaterialSpec::petg(),
            intent: PrintIntent::Strong,
            ..Default::default()
        },
    )
    .unwrap();
    let plan = &slice.plan;
    let gcode = compile_gcode(plan).unwrap();
    let report =
        verify_gcode(&gcode, &sdf, plan, slice.report.summary.filament_volume_mm3).unwrap();
    assert!(
        report.passed && report.separate_part_lines.is_some(),
        "{report:?}"
    );
    assert!(
        super::fixed_width_gate(&report)
            .advisories
            .iter()
            .any(|a| a.contains("Disconnected"))
    );

    // The upper arc bulges right into the other extrusion only when counterclockwise.
    let mut plan = slice.plan;
    plan.layers.truncate(2);
    plan.layers[0].z_gcode_mm = 0.2;
    plan.layers[1].z_gcode_mm = 0.4;
    let split = |role, arc| {
        let text = format!(
            "G90\nM83\nG0 Z0.2\nG0 X2 Y1\nG1 Y3 E0.06\nG0 X3 Y1\nG1 Y3 E0.06\nG0 Z0.4\nG0 X2 Y1\n; ROLE:{role}\n{arc} X2 Y3 I0 J1 E0.10\n"
        );
        separate_lines(&parse_program(&text), &plan, &sdf)
    };
    assert_eq!(split("OuterWall", "G2"), Some([5, 7]));
    assert_eq!(split("SupportInterface", "G3"), Some([5, 7]));
    assert_eq!(split("OuterWall", "G3"), None);
}
