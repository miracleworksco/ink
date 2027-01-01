//! Chronological replay. Each strand and each rigid body is a box translated
//! along a segment. Intersecting two such sweeps is a linear feasibility
//! problem in two independent parameters. Eliminate the strand parameter,
//! retaining the entire interval along the move, including its interior.
use super::region::Masks;
use super::*;
use crate::ops::Feature;
use crate::program::{
    Instruction, Kind, MachineProgram,
    reader::{Control, Event, Program},
};
use crate::{PathRole, PrintPlan, toolhead::ToolheadEnvelope};

#[derive(Default, Debug, Serialize)]
pub struct Evidence {
    pub filament_mm_by_tool: [f64; 2],
    pub swept_moves: usize,
    pub inserted: usize,
    pub reinforcement_paths: usize,
    pub reinforcement_mm: f64,
    pub custom_segments: usize,
    pub interface_moves: usize,
    pub finish_moves: usize,
    pub planar_after_finish: usize,
    pub roof_moves: usize,
}

#[derive(Clone, Copy)]
struct Sweep {
    a: Point,
    b: Point,
    shape: Volume,
}
impl Sweep {
    fn fixed(shape: Volume) -> Self {
        Self {
            a: [0.; 3],
            b: [0.; 3],
            shape,
        }
    }
    fn top(self) -> f64 {
        self.a[2].max(self.b[2]) + self.shape.max[2]
    }
    fn bottom(self) -> f64 {
        self.a[2].min(self.b[2]) + self.shape.min[2]
    }
    fn range(self, other: Self) -> Option<[f64; 2]> {
        let mut lo: f64 = 0.;
        let mut hi: f64 = 1.;
        let mut lower = [(0., 0.); 4];
        let mut upper = [(0., 0.); 4];
        upper[0].1 = 1.;
        let mut n = 1;
        let mut constrain = |s: f64, c: f64| {
            if s > 0. {
                hi = hi.min(c / s)
            } else if s < 0. {
                lo = lo.max(c / s)
            } else if c < 0. {
                return false;
            }
            lo <= hi
        };
        for i in 0..3 {
            let d = self.b[i] - self.a[i];
            let e = other.b[i] - other.a[i];
            let l = self.a[i] - other.a[i] + self.shape.min[i] - other.shape.max[i];
            let h = self.a[i] - other.a[i] + self.shape.max[i] - other.shape.min[i];
            if l + d.min(0.) > e.max(0.) || h + d.max(0.) < e.min(0.) {
                return None;
            }
            if e == 0. {
                if !constrain(d, -l) || !constrain(-d, h) {
                    return None;
                }
            } else {
                lower[n] = (d / e, (l / e).min(h / e));
                upper[n] = (d / e, (l / e).max(h / e));
                n += 1;
            }
        }
        for &(a, b) in &lower[..n] {
            for &(c, d) in &upper[..n] {
                if !constrain(a - c, d - b) {
                    return None;
                }
            }
        }
        Some([lo, hi])
    }
    fn hits(self, b: Volume) -> bool {
        self.range(Self::fixed(b)).is_some()
    }
    fn bounds(self) -> Volume {
        Volume {
            min: std::array::from_fn(|i| self.a[i].min(self.b[i]) + self.shape.min[i]),
            max: std::array::from_fn(|i| self.a[i].max(self.b[i]) + self.shape.max[i]),
        }
    }
    fn touches(self, v: &Mask) -> bool {
        if !self.hits(v.bounds) {
            return false;
        }
        v.is_box()
            || !self.bounds().intersection(v.bounds).certify(|b| {
                if !self.hits(b) {
                    return Some(true);
                }
                let [lo, hi] = v.interval(b);
                if lo > 0. {
                    Some(true)
                } else if hi <= 0. {
                    Some(false)
                } else {
                    None
                }
            })
    }
    fn inside(self, v: &Mask) -> bool {
        let hull = self.bounds();
        if !v.bounds.contains(hull.min) || !v.bounds.contains(hull.max) {
            return false;
        }
        v.is_box()
            || hull.certify(|b| {
                if !self.hits(b) {
                    return Some(true);
                }
                let [lo, hi] = v.interval(b);
                if hi <= 0. {
                    Some(true)
                } else if lo > 0. {
                    Some(false)
                } else {
                    None
                }
            })
    }
}

fn fail(s: impl Into<String>) -> SlicerError {
    SlicerError::VerificationFailed(s.into())
}

struct Scene<'a> {
    plan: &'a PrintPlan,
    recipe: &'a Recipe,
    masks: &'a Masks,
    bodies: Vec<(Volume, bool, bool)>,
    beads: Vec<Sweep>,
    bounds: Vec<Volume>,
    top: f64,
    hardware: Vec<&'a Mask>,
    keep_out: Vec<&'a Mask>,
    in_skin: bool,
    seals: Vec<(&'a Mask, Vec<Sweep>)>,
    layer: usize,
    at: Point,
    curve: Option<usize>,
    chord: usize,
    active: usize,
    report: Evidence,
}

impl Scene<'_> {
    fn heads(&self, to: Point) -> impl Iterator<Item = (Sweep, bool)> + '_ {
        self.bodies.iter().map(move |&(shape, follows, wet)| {
            let mut a = self.at;
            let mut b = to;
            if !follows {
                a[0] = 0.;
                b[0] = 0.;
            }
            (Sweep { a, b, shape }, wet)
        })
    }
    fn workspace(&self) -> Volume {
        let m = &self.plan.machine;
        let (lo, hi) = m.bed_xy_bounds();
        Volume {
            min: [lo[0], lo[1], 0.],
            max: [hi[0], hi[1], m.bed_size_mm[2]],
        }
    }
    fn insert(&mut self, id: usize) -> Result<()> {
        let Some(Directive::Insert { window: w, .. }) = self.recipe.directives.get(id) else {
            return Err(fail("unknown insertion"));
        };
        let body = &self.masks[&w.envelope];
        let access = &self.masks[&w.access];
        // Prove the full vertical insertion sweep fits, not merely its final pose.
        let open = body.bounds.certify(|b| {
            let [lo, hi] = body.interval(b);
            if lo > 0. {
                return Some(true);
            }
            let mut rise = b;
            rise.max[2] = rise.max[2].max(self.top);
            let [min, max] = access.interval(rise);
            if max <= 0. {
                Some(true)
            } else if min > 0. && hi <= 0. {
                Some(false)
            } else {
                None
            }
        });
        if self.at != w.park_mm.map(crate::program::round4)
            || !self.workspace().contains(body.bounds.min)
            || !self.workspace().contains(body.bounds.max)
            || !open
            || access.bounds.max[2] <= self.top
            || self.heads(self.at).any(|(h, _)| h.touches(access))
        {
            return Err(fail(
                "placement or parked toolhead obstructs insertion corridor",
            ));
        }
        if self.beads.iter().any(|b| b.touches(access))
            || self.hardware.iter().any(|b| b.overlaps(access))
        {
            return Err(fail("blocked insertion corridor at pause"));
        }
        if self.layer != w.after_layer {
            return Err(fail("insertion outside window"));
        }
        self.hardware.push(body);
        if w.closure == Closure::Seal {
            self.seals.push((access, vec![]))
        }
        self.report.inserted += 1;
        Ok(())
    }

    fn motion(
        &mut self,
        to: Point,
        deposit: Option<(Feature, f64, f64)>,
        wipe: bool,
    ) -> Result<()> {
        if !self.workspace().contains(to) {
            return Err(fail("move outside bed"));
        }
        let from = self.at;
        if from == to {
            return Ok(());
        }
        self.report.swept_moves += 1;
        let skin = matches!(deposit, Some((Feature::Leveling | Feature::Finish, ..)));
        let contact = skin || wipe || (self.in_skin && from[..2] == to[..2]);
        for (head, wet) in self.heads(to) {
            if self.keep_out.iter().any(|&v| head.touches(v)) {
                return Err(fail("toolhead enters keep-out"));
            }
            if self.hardware.iter().any(|&v| head.touches(v)) {
                return Err(fail(format!(
                    "swept toolhead hits inserted hardware {from:?} -> {to:?}"
                )));
            }
            // Same-height planar beads may touch the flat face. The wetted
            // zone can iron a conformal crest, never inserted hardware.
            if head.bottom() + 1e-8 >= self.top || (wet && contact) {
                continue;
            }
            // Chunks are in execution order. Their bounds only grow as
            // deposits commit, including within a conformal pass.
            if let Some(b) = self
                .bounds
                .iter()
                .zip(self.beads.chunks(CHUNK))
                .rev()
                .filter(|(b, _)| b.max[2] > head.bottom() + 1e-8 && head.hits(**b))
                .flat_map(|(_, beads)| beads)
                .find(|b| b.top() > head.bottom() + 1e-8 && head.range(**b).is_some())
            {
                return Err(fail(format!(
                    "toolhead intersects prior deposit {:?} -> {:?} on {from:?} -> {to:?}",
                    b.a, b.b
                )));
            }
        }
        self.at = to;
        let Some((feature, width, height)) = deposit else {
            return Ok(());
        };
        let r = width / 2.;
        let bead = Sweep {
            a: from,
            b: to,
            shape: Volume {
                min: [-r, -r, -height],
                max: [r, r, 0.],
            },
        };
        let support = matches!(
            feature,
            Feature::Planar(PathRole::Support | PathRole::SupportInterface)
        );
        if self.hardware.iter().any(|&v| bead.touches(v)) {
            return Err(fail("deposition into hardware"));
        }
        for d in &self.recipe.directives {
            match d {
                Directive::Reserve { volume, purpose } => {
                    let v = &self.masks[volume];
                    if *purpose == Purpose::Corridor && self.recipe.directives.iter().any(|i| {
                        matches!(i, Directive::Insert { window, .. } if window.access == *volume && self.layer > window.after_layer)
                    }) {
                        continue;
                    }
                    if bead.touches(v) {
                        return Err(fail(format!("deposition in reserved {volume}")));
                    }
                }
                Directive::Material { region, assignment }
                    if self.curve.is_some()
                        && assignment.tool != self.active
                        && bead.touches(&self.masks[region]) =>
                {
                    return Err(fail("curve conflicts with material assignment"));
                }
                Directive::Support {
                    region,
                    strategy: Strategy::Forbidden,
                } if support && (region == "part" || bead.touches(&self.masks[region])) => {
                    return Err(fail("forbidden support"));
                }
                _ => {}
            }
        }
        for (v, roof) in &mut self.seals {
            if bead.touches(v) {
                if support {
                    return Err(fail("support in sealed insertion corridor"));
                }
                roof.push(bead);
                self.report.roof_moves += 1;
            }
        }
        if support && self.plan.settings.requires_distinct_interface {
            if self.active == 0 {
                return Err(fail("zero-gap support on model tool"));
            }
            if feature == Feature::Planar(PathRole::SupportInterface) {
                self.report.interface_moves += 1;
            }
        }
        if skin {
            self.report.finish_moves += 1;
        } else if self.report.finish_moves > 0 {
            self.report.planar_after_finish += 1;
        }
        if let Some(id) = self.curve {
            let (backing, region) = match &self.recipe.directives[id] {
                Directive::Reinforce {
                    region, direction, ..
                } => {
                    let [dx, dy] = match direction {
                        Direction::Constant(v) => *v,
                        Direction::Tangent(s) => {
                            let ab = s
                                .spine
                                .get(self.chord..=self.chord + 1)
                                .ok_or_else(|| fail("unexpected reinforcement chord"))?;
                            [ab[1][0] - ab[0][0], ab[1][1] - ab[0][1]]
                        }
                    };
                    // Each endpoint rounds to 0.0001 mm. Bound the resulting
                    // cross product against the declared tangent independently.
                    let (x, y) = (to[0] - from[0], to[1] - from[1]);
                    if from[2] != to[2]
                        || dx * x + dy * y <= 0.
                        || (dx * y - dy * x).abs() > 0.0001 * (dx.abs() + dy.abs())
                    {
                        return Err(fail("reinforcement leaves direction field"));
                    }
                    self.chord += 1;
                    self.report.reinforcement_mm += x.hypot(y);
                    (Backing::Continuous, region)
                }
                Directive::CustomPath {
                    backing, region, ..
                } => {
                    self.report.custom_segments += 1;
                    (*backing, region)
                }
                _ => return Err(fail("invalid curve source")),
            };
            if !bead.inside(&self.masks[region]) {
                return Err(fail("curve leaves declared region"));
            }
            // Adjacent beads may fuse at their edges. A new curve may not
            // send its centre through plastic already occupying that layer.
            let axis = Sweep {
                shape: Volume {
                    min: [0., 0., -height / 2.],
                    max: [0., 0., -height / 2.],
                },
                ..bead
            };
            if self
                .beads
                .iter()
                .filter(|p| p.top() >= axis.bottom())
                .any(|p| {
                    let Some([_, end]) = axis.range(*p) else {
                        return false;
                    };
                    // A connected chord shares the preceding end cap. Any
                    // overlap beyond that cap would double-print the path.
                    p.b != from
                        || (0..2).any(|i| (to[i] - from[i]).abs() * end > p.shape.max[i] + 1e-9)
                })
            {
                return Err(fail("curve overlaps existing deposition"));
            }
            if !self.backed(bead, backing) {
                return Err(fail("curve lacks required prior backing"));
            }
        }
        self.top = self.top.max(bead.top());
        if self.beads.len().is_multiple_of(CHUNK) {
            self.bounds.push(Volume {
                min: [f64::INFINITY; 3],
                max: [f64::NEG_INFINITY; 3],
            });
        }
        let bounds = self.bounds.last_mut().unwrap();
        for i in 0..3 {
            bounds.min[i] = bounds.min[i].min(from[i].min(to[i]) + bead.shape.min[i]);
            bounds.max[i] = bounds.max[i].max(from[i].max(to[i]) + bead.shape.max[i]);
        }
        self.beads.push(bead);
        Ok(())
    }
    fn backed(&self, b: Sweep, backing: Backing) -> bool {
        let h = -b.shape.min[2];
        if backing == Backing::Bed {
            return (b.a[2] - h).abs() < 1e-4 && (b.b[2] - h).abs() < 1e-4;
        }
        // Cover the underside with the union of prior crest intervals. The
        // inscribed square fits within the strand radius. Z uncertainty is
        // one output coordinate unit, not a fraction of a layer.
        let bottom = Sweep {
            shape: Volume {
                min: [0., 0., -h - 0.0001],
                max: [0., 0., -h + 0.0001],
            },
            ..b
        };
        let mut intervals: Vec<_> = self
            .beads
            .iter()
            .filter_map(|p| {
                let r = p.shape.max[0] * std::f64::consts::FRAC_1_SQRT_2;
                bottom.range(Sweep {
                    shape: Volume {
                        min: [-r, -r, 0.],
                        max: [r, r, 0.],
                    },
                    ..*p
                })
            })
            .collect();
        intervals.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
        if backing == Backing::Anchors {
            return intervals.first().is_some_and(|v| v[0] == 0.)
                && intervals.iter().any(|v| v[1] == 1.);
        }
        let mut end: f64 = 0.;
        for [lo, hi] in intervals {
            if lo > end {
                return false;
            }
            end = end.max(hi)
        }
        end == 1.
    }
}

/// Replay the scheduled stream before release and then the independently
/// decoded artifact. Section widths are the operation contract, coordinates,
/// extrusion, tool and transaction order come from the stream under test.
pub(super) fn replay(
    plan: &PrintPlan,
    recipe: &Recipe,
    masks: &Masks,
    head: &ToolheadEnvelope,
    program: &MachineProgram,
    read: Option<&Program>,
) -> Result<Evidence> {
    let mut s = Scene {
        plan,
        recipe,
        masks,
        bodies: crate::toolhead::sweep_boxes(head, true),
        beads: vec![],
        hardware: vec![],
        in_skin: false,
        keep_out: recipe
            .directives
            .iter()
            .filter_map(|d| match d {
                Directive::Reserve {
                    volume,
                    purpose: Purpose::KeepOut,
                } => Some(&masks[volume]),
                _ => None,
            })
            .collect(),
        seals: vec![],
        layer: 0,
        active: 0,
        bounds: vec![],
        top: 0.,
        at: [0.; 3],
        curve: None,
        chord: 0,
        report: Evidence::default(),
    };
    let mut sections = program.instructions().iter().filter_map(|op| match op {
        Instruction::Motion(m) if m.kind == Kind::Deposit && m.e > 0. => Some(m),
        _ => None,
    });
    let mut step =
        |s: &mut Scene, to: Point, extrudes: bool, wipe: bool, arc: bool| -> Result<()> {
            if arc {
                return Err(fail("directed motion requires linear chords"));
            }
            let deposit = if extrudes {
                let m = sections
                    .next()
                    .ok_or_else(|| fail("unexpected deposition"))?;
                if m.material != s.active {
                    return Err(fail("wrong active material"));
                }
                let feature = m.feature.unwrap();
                let height = match feature {
                    Feature::Planar(PathRole::Bridge) => m.width_mm,
                    Feature::Planar(_) => plan.layers[s.layer].layer_height_mm,
                    _ => crate::nonplanar::bead_height_from_area(m.width_mm, m.section_mm2),
                };
                Some((feature, m.width_mm, height))
            } else {
                None
            };
            s.motion(to, deposit, wipe)
        };
    let marker = |s: &mut Scene, c: &str| -> Result<()> {
        if c.starts_with("NONPLANAR_SKIN") {
            s.in_skin = true;
        } else if c == "END_SKIN" {
            s.in_skin = false;
        } else if let Some(text) = c.strip_prefix("BEGIN_CURVE ") {
            let id = text.parse().map_err(|_| fail("bad curve id"))?;
            if matches!(recipe.directives.get(id), Some(Directive::Reinforce { .. })) {
                s.report.reinforcement_paths += 1
            }
            if id >= recipe.directives.len() {
                return Err(fail("unknown curve"));
            }
            s.chord = 0;
            s.curve = Some(id);
        } else if c == "END_CURVE" {
            if let Some(Directive::Reinforce { direction, .. }) =
                s.curve.and_then(|id| recipe.directives.get(id))
            {
                let expected = match direction {
                    Direction::Constant(_) => 1,
                    Direction::Tangent(s) => s.spine.len() - 1,
                };
                if s.chord != expected {
                    return Err(fail("incomplete reinforcement"));
                }
            }
            s.curve = None
        }
        Ok(())
    };
    if let Some(trace) = read {
        if let Some(e) = trace.rejection() {
            return Err(fail(e));
        }
        for (_, e) in trace.events() {
            match e {
                Event::Motion(m) => {
                    step(&mut s, m.to, m.extrudes(), m.wipe, m.arc.is_some())?;
                    if m.extrudes() {
                        s.report.filament_mm_by_tool[s.active] += m.e;
                    }
                }
                Event::Control(Control::ConfirmInsertion(i)) => s.insert(*i)?,
                Event::Control(Control::Tool(t)) => s.active = *t,
                Event::Control(Control::Comment(c)) => {
                    if let Some(l) = c.strip_prefix("LAYER:") {
                        s.layer = l
                            .split_whitespace()
                            .next()
                            .and_then(|v| v.parse().ok())
                            .filter(|&n| n < plan.layers.len())
                            .ok_or_else(|| fail("bad layer"))?;
                    }
                    marker(&mut s, c)?
                }
                _ => {}
            }
        }
    } else {
        for op in program.instructions() {
            match op {
                Instruction::Motion(m) => step(
                    &mut s,
                    m.to,
                    m.kind == Kind::Deposit && m.e > 0.,
                    m.kind == Kind::Wipe,
                    m.arc.is_some(),
                )?,
                Instruction::ConfirmInsertion(i) => s.insert(*i)?,
                Instruction::ChangeTool(t) => s.active = *t,
                Instruction::LayerChange(i, _) => s.layer = *i,
                Instruction::Skin(c) | Instruction::Firmware(c) => {
                    marker(&mut s, c.trim_start_matches("; "))?
                }
                _ => {}
            }
        }
    }
    if s.seals.iter().any(|(access, roof)| !sealed(access, roof)) {
        return Err(fail("missing closure above insertion"));
    }
    if plan.settings.requires_distinct_interface && s.report.interface_moves == 0 {
        return Err(fail("missing distinct interface deposition"));
    }
    Ok(s.report)
}

pub(super) fn clip(a: Point, b: Point, v: Volume) -> Option<[f64; 2]> {
    Sweep {
        a,
        b,
        shape: Volume {
            min: [0.; 3],
            max: [0.; 3],
        },
    }
    .range(Sweep::fixed(v))
}

const CHUNK: usize = 64;

/// Prove that every vertical ray through the access opening meets roof
/// material. A strand's projected rectangle is convex. The intersection
/// of its intervals on both edges of a band covers the whole intervening
/// strip. Finer bands only reduce false negatives. No centre samples.
fn sealed(access: &Mask, roof: &[Sweep]) -> bool {
    let [x, y, _] = access.bounds.min;
    let [right, back, _] = access.bounds.max;
    let bands = ((back - y) / 0.01).ceil().clamp(1., 100_000.) as usize;
    let dy = (back - y) / bands as f64;
    (0..bands).all(|i| {
        let bottom = y + i as f64 * dy;
        let mut intervals = vec![];
        for b in roof {
            let d = [b.b[0] - b.a[0], b.b[1] - b.a[1]];
            let len = d[0].hypot(d[1]);
            if len == 0. {
                continue;
            }
            let [u, v] = [d[0] / len, d[1] / len];
            let r = b.shape.max[0];
            let mut lo = x;
            let mut hi = right;
            for (a, c, l, h) in [(u, v, 0., len), (-v, u, -r, r)] {
                let q = c * (bottom - b.a[1]);
                let min = l - q - (c * dy).min(0.);
                let max = h - q - (c * dy).max(0.);
                if a == 0. {
                    if min > 0. || max < 0. {
                        hi = x;
                        break;
                    }
                } else if min <= max {
                    lo = lo.max(b.a[0] + (min / a).min(max / a));
                    hi = hi.min(b.a[0] + (min / a).max(max / a));
                } else {
                    hi = x;
                    break;
                }
            }
            if hi > lo {
                intervals.push([lo, hi]);
            }
        }
        intervals.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
        let clear = |l: f64, h: f64| {
            let band = Volume {
                min: [l, bottom, access.bounds.min[2]],
                max: [h, bottom + dy, access.bounds.max[2]],
            };
            l >= h || !Sweep::fixed(band).touches(access)
        };
        let mut end = x;
        for [lo, hi] in intervals {
            if !clear(end, lo) {
                return false;
            }
            end = end.max(hi);
        }
        clear(end, right)
    })
}
