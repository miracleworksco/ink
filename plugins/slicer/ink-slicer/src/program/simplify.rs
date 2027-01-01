//! Simplify the actual rounded stream, after scarf splitting and fan scheduling.
use super::*;

// Budget 5 µm for chord replacement, reserving the rest for the source
// contour's own interpolation error. Check an inferred circular crest too:
// uneven sampling can put the worst deviation between two source vertices.
const DEVIATION_MM: f64 = 0.005;
const CREST_MM: f64 = 0.008;
fn xy(p: [f64; 3]) -> [f64; 2] {
    [p[0], p[1]]
}

impl MachineProgram {
    pub(crate) fn simplify(&mut self) {
        let mut at = [0.; 3];
        let mut wall = false;
        let mut ramp = false;
        let mut run: Vec<Motion> = Vec::new();
        let ops = std::mem::take(&mut self.ops);
        self.ops.reserve(ops.len() / 2);
        for op in ops {
            if let Instruction::Motion(m) = op
                && wall
                && !ramp
                && m.kind == Kind::Deposit
                && m.arc.is_none()
                && m.axes == Axes::Xy
                && matches!(m.feature, Some(crate::ops::Feature::Planar(_)))
                && m.e > 0.
            {
                if let Some(last) = run.last().copied() {
                    let prev = if run.len() == 1 {
                        at
                    } else {
                        run[run.len() - 2].to
                    };
                    let a = xy(prev);
                    let b = xy(last.to);
                    let c = xy(m.to);
                    // Preserve the two incident tangents as well as the vertex. Extending
                    // a short facet into a long miter changes the apparent corner.
                    if crate::contour::turn_angle_rad(a, b, c) > 15_f64.to_radians() {
                        run.pop();
                        self.flush(&mut run, &mut at);
                        self.push(Instruction::Motion(last));
                        self.push(Instruction::Motion(m));
                        at = m.to;
                        continue;
                    }
                    if last.band != m.band
                        || last.fan_min != m.fan_min
                        || last.material != m.material
                        || last.requested != m.requested
                        || ((last.width_mm != m.width_mm || last.section_mm2 != m.section_mm2)
                            && !matches!(
                                m.feature,
                                Some(crate::ops::Feature::Planar(
                                    PathRole::InnerWall | PathRole::HoleInnerWall
                                ))
                            ))
                    {
                        self.flush(&mut run, &mut at);
                    }
                }
                run.push(m);
                continue;
            }
            self.flush(&mut run, &mut at);
            match &op {
                Instruction::Feature(role, _) => {
                    wall = matches!(
                        role,
                        Some(
                            PathRole::OuterWall
                                | PathRole::InnerWall
                                | PathRole::HoleOuterWall
                                | PathRole::HoleInnerWall
                        )
                    )
                }
                Instruction::Scarf(phase) => {
                    ramp = matches!(phase, ScarfPhase::Up { .. } | ScarfPhase::Down)
                }
                Instruction::Motion(m) => at = m.to,
                _ => {}
            }
            self.push(op);
        }
        self.flush(&mut run, &mut at);
    }

    fn flush(&mut self, run: &mut Vec<Motion>, at: &mut [f64; 3]) {
        if run.is_empty() {
            return;
        }
        // Iterative Douglas-Peucker, with monotone projections so the error bound holds
        // both ways and a fold cannot be replaced by one over-extruded short chord.
        let mut stack = vec![(0, run.len())];
        while let Some((lo, hi)) = stack.pop() {
            let mut m = run[hi - 1];
            if hi - lo > 1 {
                let a = xy(*at);
                let b = xy(m.to);
                let mut split = None;
                let mut worst = DEVIATION_MM;
                let mut projection = 0.;
                let dx = b[0] - a[0];
                let dy = b[1] - a[1];
                let chord = dx.hypot(dy);
                let mut total = m.e;
                let (mut narrow, mut wide) = (m.width_mm, m.width_mm);
                let mut deviation = 0_f64;
                for i in lo..hi - 1 {
                    let p = xy(run[i].to);
                    let along = (p[0] - a[0]) * dx + (p[1] - a[1]) * dy;
                    if along <= projection || along >= dx * dx + dy * dy {
                        split = Some((lo + hi) / 2);
                        break;
                    }
                    projection = along;
                    let d = crate::contour::point_to_segment_distance(p, a, b);

                    // The two flanks, not just the centreline, must fit the
                    // same error budget. The mean width lies in [narrow, wide].
                    deviation = deviation.max(d);
                    narrow = narrow.min(run[i].width_mm);
                    wide = wide.max(run[i].width_mm);
                    if wide > narrow && deviation + 0.5 * (wide - narrow) > DEVIATION_MM {
                        split = Some((lo + hi) / 2);
                        break;
                    }
                    if d > 0. && chord > 2. * CREST_MM {
                        // Circumradius of (a,p,b) = |ap| |pb| / (2 d).
                        let diameter =
                            crate::contour::hypot2(a, p) * crate::contour::hypot2(p, b) / d;
                        if diameter < chord * chord / (4. * CREST_MM) + CREST_MM {
                            split = Some((lo + hi) / 2);
                            break;
                        }
                    }
                    if d > worst {
                        worst = d;
                        split = Some(i + 1);
                    }
                    total += run[i].e;
                }
                if let Some(mid) = split {
                    stack.push((mid, hi));
                    stack.push((lo, mid));
                    continue;
                }
                // E is in integer 10^-5 mm units on the wire. Recheck Q using the
                // shorter chord and the sum of all original quantized deposits.
                if wide > narrow {
                    let mut length = 0.;
                    let mut prev = *at;
                    let mut width = 0.;
                    let mut section = 0.;
                    for step in &run[lo..hi] {
                        let l = step.length(prev);
                        length += l;
                        width += step.width_mm * l;
                        section += step.section_mm2 * l;
                        prev = step.to;
                    }
                    m.width_mm = width / length;
                    m.section_mm2 = section / chord;
                }
                m.e = round5(total);
            }
            *at = m.to;
            self.push(Instruction::Motion(m));
        }
        run.clear();
    }
}
