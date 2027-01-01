use super::*;
use crate::{
    GcodeFlavor, PathRole, PathSegment, PrintPlan, SdfField,
    nonplanar::{NonPlanarConfig, NonPlanarSkin, plan_nonplanar_skin, trim_planar_plan},
    ops::{self, Event, Feature, Geometry, Job, Operation, ProcessConstraints},
    program::{
        Instruction, MachineProgram,
        reader::{self, Program},
    },
    seam::{ScarfConfig, ScarfReport},
    toolhead::ToolheadEnvelope,
};

/// Geometry and independent replay obligations for a single print.
pub struct Manufacturing {
    pub program: MachineProgram,
    pub scarf: ScarfReport,
    pub finish: Option<(NonPlanarConfig, NonPlanarSkin)>,
    recipe: Recipe,
    masks: region::Masks,
    further: Vec<(NonPlanarConfig, NonPlanarSkin)>,
    head: ToolheadEnvelope,
    tools: Vec<usize>,
    second: Option<MaterialSpec>,
}
impl Manufacturing {
    /// All scheduled surfaces in print order, including the first (legacy finish).
    pub fn finishes(&self) -> impl Iterator<Item = &(NonPlanarConfig, NonPlanarSkin)> {
        self.finish.iter().chain(&self.further)
    }
    /// A multi-tool job can use different polymer densities even with the
    /// same filament diameter. Charge each decoded extrusion to its own spool.
    pub fn material_totals(&self, plan: &PrintPlan, evidence: &Evidence) -> (f64, f64) {
        let mut volume = 0.;
        let mut mass = 0.;
        for (mat, length) in std::iter::once(&plan.material)
            .chain(&self.second)
            .zip(evidence.filament_mm_by_tool)
        {
            let v = length * mat.filament_area_mm2();
            volume += v;
            mass += crate::risk::filament_mass_g(v, mat);
        }
        (volume, mass)
    }

    /// Remove fully verified out-and-back excursions from the planar/SDF
    /// measurement view. Execution accounting always consumes the full trace.
    pub fn geometry_trace(&self, trace: &Program) -> Result<Program> {
        self.program.reconcile(trace)?;
        let mut out = trace.clone();
        let mut ranges = Vec::new();
        let mut begin = None;
        for (n, c) in &trace.controls {
            let reader::Control::Comment(c) = c else {
                continue;
            };
            if c == "BEGIN_INSERT" || c.starts_with("BEGIN_CURVE ") {
                begin = Some(*n)
            }
            if (c == "END_INSERT" || c == "END_CURVE")
                && let Some(start) = begin.take()
            {
                ranges.push(start..=*n);
            }
        }
        let keep = |line: usize| {
            let i = ranges.partition_point(|r| *r.end() < line);
            ranges.get(i).is_none_or(|r| !r.contains(&line))
        };
        out.moves.retain(|m| keep(m.line));
        out.controls.retain(|(n, _)| keep(*n));
        Ok(out)
    }

    pub fn read_back(&self, plan: &PrintPlan, text: &str) -> Result<(Program, Evidence)> {
        let mut trace = reader::directed(text, &self.tools);
        let evidence = scene::replay(
            plan,
            &self.recipe,
            &self.masks,
            &self.head,
            &self.program,
            Some(&trace),
        )?;
        self.program.reconcile(&trace)?;
        if self.second.is_some() && evidence.filament_mm_by_tool[1] == 0. {
            return Err(invalid("second material has no emitted deposition"));
        }
        trace.skin_end = trace.controls.iter().find_map(|(n, c)| {
            matches!(c, reader::Control::Comment(v) if v == "END_SKIN").then_some(*n)
        });
        Ok((trace, evidence))
    }
}

impl Recipe {
    /// Lower the configured geometry into the common scheduler. Only publish
    /// the trimmed plan after a complete, collision-free schedule exists.
    pub fn compile(
        &self,
        sdf: &SdfField,
        plan: &mut PrintPlan,
        head: &ToolheadEnvelope,
        scarf: Option<&ScarfConfig>,
    ) -> Result<Manufacturing> {
        self.validate()?;
        crate::gcode::validate_plan(plan)?;
        head.validate()?;
        if let Some(c) = scarf {
            c.validate()?
        }
        let offset = plan.bed_offset_mm;
        let masks = self.masks(offset)?;
        let mut finishes = vec![];
        let mut second = None;
        let mut interface = false;
        let mut zones = vec![];
        let mut trimmed = None;
        for d in &self.directives {
            match d {
                Directive::Finish {
                    surface,
                    method:
                        Finish::Conformal {
                            passes,
                            grain_deg,
                            after_layer,
                        },
                } => {
                    if grain_deg.is_some_and(|a| !a.is_finite()) {
                        return Err(invalid("invalid grain direction"));
                    }
                    let mask = masks.get(surface);
                    let (min, max) = plan.bed_bounds_mm;
                    let scope = mask.map_or(Volume { min, max }, |m| m.bounds);
                    let mut cfg = NonPlanarConfig {
                        conformal_passes: *passes,
                        raster_angle_deg: *grain_deg,
                        surface: Some(scope),
                        surface_mask: mask.filter(|m| !m.is_box()).cloned(),
                        after_layer: *after_layer,
                        ..Default::default()
                    };
                    plan.motion_quality.apply_to_nonplanar(&mut cfg);
                    if after_layer.is_none()
                        && let Some(mask) = mask
                    {
                        cfg.after_layer = Some(finish_layer(sdf, plan, mask, cfg.sample_step_mm)?);
                    }
                    let skin = plan_nonplanar_skin(sdf, plan, head, &cfg)?;
                    if skin.paths.is_empty() || skin.toolhead_clamped_area_mm2 > 0. {
                        return Err(invalid(format!(
                            "empty or obstructed curved finish in {surface}"
                        )));
                    }
                    finishes.push((cfg, skin, after_layer.is_some()));
                }
                Directive::Support {
                    strategy: Strategy::Material { assignment: a },
                    ..
                }
                | Directive::Material { assignment: a, .. }
                    if a.tool != 0 =>
                {
                    if a.tool != 1
                        || a.material
                            .spec()
                            .name
                            .eq_ignore_ascii_case(plan.material.name.trim())
                        || plan.machine.flavor != GcodeFlavor::Klipper
                    {
                        return Err(invalid(
                            "requires independent Klipper tool 1 with a distinct material",
                        ));
                    }
                    if second
                        .replace(a.material.spec())
                        .is_some_and(|s| s != a.material.spec())
                    {
                        return Err(invalid("conflicting tool materials"));
                    }
                    match d {
                        Directive::Support { .. } if a.interface == Interface::Breakaway => {
                            interface = true
                        }
                        Directive::Material { region, .. }
                            if region != "part" && a.interface != Interface::Breakaway =>
                        {
                            zones.push((&masks[region], a.interface))
                        }
                        _ => return Err(invalid("unsupported material interface")),
                    }
                }
                Directive::Material {
                    region,
                    assignment: a,
                } if region != "part"
                    || a.interface != Interface::Bond
                    || a.material.spec().name != plan.material.name =>
                {
                    return Err(invalid("invalid tool 0 assignment"));
                }
                Directive::Support {
                    strategy: Strategy::Material { .. },
                    ..
                } => return Err(invalid("support needs a separate tool")),
                Directive::Insert { window: w, .. }
                    if !matches!(
                        (plan.machine.flavor, w.pause),
                        (GcodeFlavor::Bambu, Pause::Bambu)
                            | (GcodeFlavor::Prusa, Pause::Marlin)
                            | (GcodeFlavor::Klipper, Pause::Klipper)
                    ) || plan
                        .layers
                        .get(w.before_layer)
                        .is_none_or(|l| !l.has_deposition()) =>
                {
                    return Err(invalid("incompatible pause or invalid insertion window"));
                }
                _ => {}
            }
        }
        finishes.sort_by_key(|(cfg, _, _)| cfg.after_layer.unwrap_or(usize::MAX));
        for (_, skin, _) in &finishes {
            let old = trimmed.as_ref().unwrap_or(plan);
            let mut new = trim_planar_plan(old, sdf, skin)?.0;
            if trimmed.is_some() {
                for (a, b) in old.layers.iter().zip(&mut new.layers) {
                    // The most recent trim measures only newly removed walls.
                    b.trimmed_wall_samples
                        .extend_from_slice(&a.trimmed_wall_samples);
                }
            }
            trimmed = Some(new);
        }
        let p = trimmed.as_ref().unwrap_or(plan);
        if interface && !p.settings.requires_distinct_interface {
            return Err(invalid("missing zero-gap support geometry"));
        }
        crate::supports::check_interface_schedule(
            p.settings.requires_distinct_interface && !interface,
        )?;
        let layers: Vec<_> = p.layers.iter().filter(|l| l.has_deposition()).collect();
        let last = layers.last().ok_or_else(|| invalid("empty print"))?.index;
        for (cfg, _, pinned) in &mut finishes {
            if !*pinned && let Some(end) = cfg.after_layer {
                cfg.after_layer = Some(
                    layers
                        .iter()
                        .rev()
                        .find(|l| l.index <= end)
                        .ok_or_else(|| invalid("finish has no substrate"))?
                        .index,
                );
            }
        }
        let mut job = Job::new(p);
        if let Some(mat) = &second {
            job.materials
                .push((mat, p.machine.max_volumetric_flow_mm3_s));
        }
        let mut used = vec![false; self.directives.len()];
        let mut completed = 0;
        for (k, &l) in layers.iter().enumerate() {
            job.layer(l);
            job.paths(p, l, scarf);
            for (id, d) in self.directives.iter().enumerate() {
                match d {
                    Directive::Insert { window: w, .. } if w.after_layer == l.index => {
                        job.events.push(Event::Insert(id, w))
                    }
                    Directive::Reinforce {
                        region,
                        direction,
                        budget,
                        layer,
                    } if *layer == l.index => {
                        let b = &masks[region];
                        let width = p.settings.infill_width_mm;
                        let h = l.layer_height_mm;
                        let lines = strands(b, direction, *budget, width, l.z_gcode_mm, h, offset)?;
                        for points in lines {
                            curve(
                                &mut job,
                                id,
                                points,
                                ops::Section::Fused { width, height: h },
                                Feature::Reinforcement,
                                Backing::Continuous,
                                p,
                            );
                        }
                    }
                    Directive::CustomPath {
                        material,
                        section,
                        backing,
                        purpose,
                        after_layer,
                        points,
                        ..
                    } if *after_layer == l.index => {
                        if points.len() < 2
                            || points.iter().flatten().any(|v| !v.is_finite())
                            || purpose.trim().is_empty()
                            || material.spec().name != p.material.name
                        {
                            return Err(invalid("invalid custom path or material"));
                        }
                        let section = match *section {
                            Section::Fused { width, height }
                                if height > 0.
                                    && height <= width
                                    && *backing != Backing::Anchors =>
                            {
                                ops::Section::Fused { width, height }
                            }
                            Section::Suspended { diameter } if *backing == Backing::Anchors => {
                                ops::Section::Suspended { diameter }
                            }
                            _ => return Err(invalid("section incompatible with backing")),
                        };
                        let nozzle = p.machine.nozzle_diameter_mm;
                        if !(nozzle * 0.5..=nozzle * 2.).contains(&section.width()) {
                            return Err(invalid("unprintable curve width"));
                        }
                        let pts = points
                            .iter()
                            .map(|pt| std::array::from_fn(|i| pt[i] + offset[i]))
                            .collect();
                        curve(&mut job, id, pts, section, Feature::Custom, *backing, p);
                    }
                    _ => continue,
                }
                used[id] = true;
            }
            while let Some((cfg, skin, _)) = finishes.get(completed)
                && l.index == cfg.after_layer.unwrap_or(last)
            {
                job.skin(skin, p)?;
                if finishes
                    .get(completed + 1)
                    .is_some_and(|(cfg, _, _)| cfg.after_layer.unwrap_or(last) == l.index)
                {
                    job.events.push(Event::EndSkin(None));
                } else if let Some(next) = layers.get(k + 1) {
                    let start = next
                        .paths
                        .iter()
                        .flat_map(|p| &p.segments)
                        .find(|s| !matches!(s, PathSegment::Travel { .. }))
                        .ok_or_else(|| invalid("missing next layer entry"))?
                        .start();
                    job.events
                        .push(Event::EndSkin(Some(ops::xyz(start, next.z_gcode_mm))));
                }
                completed += 1;
            }
        }
        if completed != finishes.len()
            || self.directives.iter().enumerate().any(|(i, d)| {
                !used[i]
                    && matches!(
                        d,
                        Directive::Insert { .. }
                            | Directive::Reinforce { .. }
                            | Directive::CustomPath { .. }
                    )
            })
        {
            return Err(invalid("requested layer does not deposit"));
        }
        let mut tools = vec![];
        if second.is_some() {
            assign(&mut job, &zones, interface, &mut tools, p)?;
        }
        let (program, scarf) = ops::schedule(job, p, p)?;
        scene::replay(p, self, &masks, head, &program, None)?;
        let mut sorted = finishes.into_iter().map(|(cfg, skin, _)| (cfg, skin));
        if let Some(p) = trimmed {
            *plan = p;
        }
        Ok(Manufacturing {
            program,
            scarf,
            finish: sorted.next(),
            further: sorted.collect(),
            masks,
            recipe: self.clone(),
            head: head.clone(),
            tools,
            second,
        })
    }
}

fn curve(
    job: &mut Job,
    id: usize,
    points: Vec<Point>,
    section: ops::Section,
    feature: Feature,
    backing: Backing,
    p: &PrintPlan,
) {
    let mut source = job.source;
    source.region = id;
    source.feature = feature;
    source.backing = match backing {
        Backing::Anchors => ops::Backing::Anchors,
        Backing::Bed => ops::Backing::Bed,
        Backing::Continuous => job.source.backing,
    };
    job.events.push(Event::Curve(Operation {
        source,
        geometry: Geometry::Polyline3(points.into_boxed_slice()),
        section,
        process: ProcessConstraints {
            speed_mm_s: p.settings.skin_speed_mm_s,
            fan_min: 0,
            overhang_band: None,
            flow_ratio: job.flow_ratio,
        },
    }));
}

/// Select the first layer reaching the highest scoped top-surface root.
fn finish_layer(sdf: &SdfField, p: &PrintPlan, mask: &Mask, step: f64) -> Result<usize> {
    let field = sdf.placed_on_bed(&p.machine)?;
    let (min, max) = p.bed_bounds_mm;
    let v = Volume { min, max }.intersection(mask.bounds);
    if !v.valid() {
        return Err(invalid("finish outside print"));
    }
    let n = |i: usize| ((v.max[i] - v.min[i]) / step).ceil() as usize;
    let mut peak = 0f64;
    for i in 0..=n(0) {
        let x = v.min[0] + i as f64 * step;
        for j in 0..=n(1) {
            let y = v.min[1] + j as f64 * step;
            if let Some(z) = crate::nonplanar::top_surface_z(&field, x, y, max[2] + 0.05)
                && mask.on_surface([x, y, z])
            {
                peak = peak.max(z)
            }
        }
    }
    if peak == 0. {
        return Err(invalid("no top surface in region"));
    }
    Ok(p.layers
        .iter()
        .find(|l| l.z_gcode_mm >= peak)
        .map_or(p.layers.len() - 1, |l| l.index))
}

fn strands(
    mask: &Mask,
    direction: &Direction,
    n: usize,
    width: f64,
    z: f64,
    height: f64,
    offset: Point,
) -> Result<Vec<Vec<Point>>> {
    let b = mask.bounds;
    let Direction::Constant([x, y]) = *direction else {
        let Direction::Tangent(s) = direction else {
            unreachable!()
        };
        let normals = s
            .spine
            .windows(2)
            .map(|ab| {
                let (x, y) = (ab[1][0] - ab[0][0], ab[1][1] - ab[0][1]);
                [-y / x.hypot(y), x / x.hypot(y)]
            })
            .collect::<Vec<_>>();
        return (0..n)
            .map(|j| {
                let shift =
                    s.offset_mm + (j as f64 - 0.5 * (n - 1) as f64) * s.spacing_mm.unwrap_or(width);
                // Intersect the two offset lines at each joint (miter join).
                s.spine
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let (a, b) = (
                            normals[i.saturating_sub(1)],
                            normals[i.min(normals.len() - 1)],
                        );
                        let denom = 1. + a[0] * b[0] + a[1] * b[1];
                        if denom <= f64::EPSILON {
                            return Err(invalid("reversing reinforcement spine"));
                        }
                        let xy = |k: usize| p[k] + offset[k] + shift * (a[k] + b[k]) / denom;
                        Ok([xy(0), xy(1), z])
                    })
                    .collect()
            })
            .collect();
    };
    let norm = x.hypot(y);
    if !norm.is_finite() || norm == 0. {
        return Err(invalid("invalid reinforcement field or budget"));
    }
    let d = [x / norm, y / norm];
    let normal = [-d[1], d[0]];
    (0..n)
        .map(|j| {
            let shift = (j as f64 - 0.5 * (n - 1) as f64) * width;
            let mut a = f64::NEG_INFINITY;
            let mut end = f64::INFINITY;
            let mut c = [0.; 2];
            for i in 0..2 {
                c[i] = (b.min[i] + b.max[i]) * 0.5 + shift * normal[i];
                // Inset by half a coordinate unit for final XY rounding.
                let h = (b.max[i] - b.min[i] - width - 0.0001) * 0.5;
                let center = (b.min[i] + b.max[i]) * 0.5;
                if d[i] == 0. {
                    if (c[i] - center).abs() > h {
                        return Err(invalid("reinforcement exceeds region"));
                    }
                } else {
                    let mid = (center - c[i]) / d[i];
                    a = a.max(mid - h / d[i].abs());
                    end = end.min(mid + h / d[i].abs());
                }
            }
            if end - a < width {
                return Err(invalid("reinforcement too short"));
            }
            let point = |t: f64| [c[0] + d[0] * t, c[1] + d[1] * t, z];
            if !mask.is_box() {
                let mid = |t: f64| {
                    let mut p = point(t);
                    p[2] = z - height * 0.5;
                    p
                };
                let [l, h] = mask
                    .spans(
                        mid(a),
                        mid(end),
                        width * std::f64::consts::FRAC_1_SQRT_2 + 0.0001,
                    )?
                    .into_iter()
                    .max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0])))
                    .ok_or_else(|| invalid("no continuous reinforcement chord"))?;
                (a, end) = (a + l * (end - a), a + h * (end - a));
            }
            Ok(vec![point(a), point(end)])
        })
        .collect()
}

fn assign(
    job: &mut Job,
    zones: &[(&Mask, Interface)],
    interface: bool,
    tools: &mut Vec<usize>,
    p: &PrintPlan,
) -> Result<()> {
    let mut layer = 0;
    let mut active = 0;
    let mut used = vec![false; zones.len()];
    let mut select = |job: &mut Job, t: usize| {
        if active != t {
            job.events.push(Event::Retract);
            job.control(Instruction::ChangeTool(t));
            job.on_tool_switch(t, true);
            job.control(Instruction::SetTemperature {
                command: "M109",
                degrees: job.materials[t].0.nozzle_temp_c.round(),
                suffix: "",
            });
            tools.push(t);
            active = t;
        }
    };
    for event in std::mem::take(&mut job.events) {
        if let Event::Layer(l) = event {
            layer = l.index
        }
        if matches!(
            event,
            Event::Layer(_) | Event::Curve(_) | Event::Insert(..) | Event::Skin(_)
        ) {
            select(job, 0)
        }
        let Event::Deposit(op) = event else {
            job.events.push(event);
            continue;
        };
        let support = matches!(
            op.source.feature,
            Feature::Planar(PathRole::Support | PathRole::SupportInterface)
        );
        let mut pieces = vec![(op, usize::from(support && interface))];
        if !support {
            for (idx, &(v, mode)) in zones.iter().enumerate() {
                let inset = if mode == Interface::Interlock && layer % 2 == 1 {
                    p.machine.nozzle_diameter_mm
                } else {
                    0.
                };
                let mut out = vec![];
                for (op, t) in pieces {
                    let Geometry::Line3(a, b) = op.geometry else {
                        return Err(invalid("material zones need straight paths"));
                    };
                    let mut rest = op;
                    let mut cursor = 0.;
                    // A layer is owned at its sample plane, not at the
                    // shared zero face of two coplanar Boolean operands.
                    // Legacy boxes retain their nozzle-height convention.
                    let sample = |pt: Point| {
                        let mut q = pt.map(crate::program::round4);
                        if !v.is_box() && matches!(rest.source.feature, Feature::Planar(_)) {
                            q[2] = p.layers[layer].z_sample_mm;
                        }
                        q
                    };
                    for [l, h] in v.spans(sample(a), sample(b), inset)? {
                        if !matches!(rest.source.feature, Feature::Planar(_))
                            || matches!(rest.section, ops::Section::ComplementaryRamp { .. })
                        {
                            return Err(invalid("material boundary crosses a finish or scarf"));
                        }
                        if l > cursor {
                            let [before, after] = rest
                                .split_line((l - cursor) / (1. - cursor))
                                .ok_or_else(|| invalid("degenerate material split"))?;
                            out.push((before, t));
                            rest = after;
                        }
                        used[idx] = true;
                        cursor = h;
                        if h == 1. {
                            break;
                        }
                        let [inside, after] = rest
                            .split_line((h - l) / (1. - l))
                            .ok_or_else(|| invalid("degenerate material boundary"))?;
                        out.push((inside, 1));
                        rest = after;
                    }
                    out.push((rest, if cursor == 1. { 1 } else { t }));
                }
                pieces = out;
            }
        }
        for (mut op, t) in pieces {
            select(job, t);
            op.source.material = t;
            op.source.tool = t;
            job.events.push(Event::Deposit(op));
        }
    }
    select(job, 0);
    if used.contains(&false) {
        return Err(invalid("material assignment has no deposition"));
    }
    Ok(())
}
