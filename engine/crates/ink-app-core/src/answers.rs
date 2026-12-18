use std::collections::{HashMap, HashSet};

use ink_agent::viewer_mcp::{
    BuildStatus, CameraPose, CameraRequest, InspectRequest, MassSummary, OpenRequest, PlaybackAction, Product, Projection, Selection, SlicePlane, Snapshot, SnapshotRequest,
    ViewPreset, ViewerState,
};
use ink_viewport::{CameraPose as VpCameraPose, SlicePlane as VpSlicePlane, ViewPreset as VpViewPreset};

use crate::assembly::{Assembly, Product as ProductRef};
use crate::core::{AppCore, LoadStatus};
use crate::live_agent::ViewerCall;
use crate::state::{CheckRun, CheckStatus, MassStatus, PartMass, Scope};

fn to_vp_preset(v: ViewPreset) -> VpViewPreset {
    match v {
        ViewPreset::Front => VpViewPreset::Front,
        ViewPreset::Back => VpViewPreset::Back,
        ViewPreset::Left => VpViewPreset::Left,
        ViewPreset::Right => VpViewPreset::Right,
        ViewPreset::Top => VpViewPreset::Top,
        ViewPreset::Bottom => VpViewPreset::Bottom,
        ViewPreset::Iso => VpViewPreset::Iso,
    }
}

fn from_vp_camera(c: VpCameraPose) -> CameraPose {
    CameraPose { eye: c.eye(), target: c.target, up: [0.0, 0.0, 1.0], projection: Projection::Perspective, fov_deg: Some(c.fov) }
}

fn to_vp_camera(c: &CameraPose) -> VpCameraPose {
    let dx = c.eye[0] - c.target[0];
    let dy = c.eye[1] - c.target[1];
    let dz = c.eye[2] - c.target[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);
    let horiz = (dx * dx + dy * dy).sqrt();
    VpCameraPose { target: c.target, yaw: dy.atan2(dx).to_degrees(), pitch: dz.atan2(horiz).to_degrees(), distance: dist, fov: c.fov_deg.unwrap_or(30.0) }
}

/// Resolved `(part_id, [r, g, b])` override list in application order.
pub type PartColorList = Vec<(String, [f64; 3])>;

/// Resolve a complete replacement in application order, with narrower selectors last.
/// None leaves the current colours alone. Both viewers validate before changing the view.
pub fn inspect_colors(req: &InspectRequest, shown: Option<&crate::assembly::Assembly>) -> anyhow::Result<Option<PartColorList>> {
    if req.clear_colors == Some(true) {
        anyhow::ensure!(req.part_colors.is_none(), "cannot set part_colors and clear_colors in the same viewer_inspect call");
        return Ok(Some(Vec::new()));
    }
    let Some(colors) = &req.part_colors else { return Ok(None) };
    let assembly = shown.ok_or_else(|| anyhow::anyhow!("no model is shown yet; open a model before colouring parts"))?;
    struct MatchedColor<'a> {
        count: usize,
        specificity: u8,
        norm: &'a str,
        query: &'a str,
        ids: Vec<String>,
        rgb: [f64; 3],
    }
    let mut matched: Vec<MatchedColor<'_>> = Vec::with_capacity(colors.len());
    for (query, &rgb) in colors {
        anyhow::ensure!(rgb.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)), "part_colors for '{query}' must be finite sRGB values in 0.0..=1.0");
        let found = assembly.find(query).filter(|f| !f.ids.is_empty()).ok_or_else(|| anyhow::anyhow!("no part or assembly matched '{query}'"))?;
        let trimmed = query.trim();
        let norm = trimmed.trim_matches(['/', ' ']);
        let specificity = if assembly.part(query).is_some() || assembly.part(trimmed).is_some() || assembly.part(norm).is_some() {
            2u8
        } else if norm.contains('/') {
            1
        } else {
            0
        };
        matched.push(MatchedColor { count: found.ids.len(), specificity, norm, query: query.as_str(), ids: found.ids, rgb });
    }
    // Broadest count then least-specific query first so exact part ids win over group tints.
    matched.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.specificity.cmp(&b.specificity))
            .then_with(|| a.norm.len().cmp(&b.norm.len()))
            .then_with(|| a.norm.cmp(b.norm))
            .then_with(|| a.query.cmp(b.query))
    });
    let mut resolved = Vec::new();
    for m in matched {
        for id in m.ids {
            resolved.push((id, m.rgb));
        }
    }
    Ok(Some(resolved))
}

/// A model that built, with how many of its checks pass and fail.
pub fn built(checks: &[CheckRun]) -> BuildStatus {
    let count = |s| checks.iter().filter(|c| c.status == s).count() as u32;
    BuildStatus::Ok { checks_passed: count(CheckStatus::Pass), checks_failed: count(CheckStatus::Fail) }
}

/// A catalog product drawn as several bodies or with bodies the view does not draw, with its mass.
pub fn product(a: &Assembly, masses: &HashMap<String, PartMass>, id: &str) -> Option<Product> {
    product_of(a, masses, a.part(id)?.product.as_ref()?, a.unit(id))
}

/// `parts` are every body of `pr`, in drawing order.
fn product_of(a: &Assembly, masses: &HashMap<String, PartMass>, pr: &ProductRef, parts: Vec<String>) -> Option<Product> {
    if parts.len() < 2 && pr.undrawn.is_empty() {
        return None;
    }
    let c = &pr.catalog;
    // A product with a body the view does not draw has no whole mass.
    let drawn_whole = a.undrawn.is_empty() || pr.undrawn.is_empty();
    Some(Product {
        id: pr.id.clone(),
        mass_g: if drawn_whole { parts.iter().map(|id| masses.get(id).map(|m| m.mass_g)).sum() } else { None },
        parts,
        undrawn: pr.undrawn.clone(),
        mpn: c.mpn.clone(),
        manufacturer: c.manufacturer.clone(),
        catalog_name: c.name.clone(),
        supplier_part: c.supplier.clone(),
    })
}

/// Each product with a body in focus, once, in drawing order, with all its bodies.
pub fn products(a: &Assembly, focus: Option<&str>, masses: &HashMap<String, PartMass>) -> Vec<Product> {
    let mut bodies: HashMap<&str, Vec<String>> = HashMap::new();
    let mut order: Vec<&ProductRef> = Vec::new();
    let mut seen = HashSet::new();
    for p in &a.parts {
        let Some(pr) = &p.product else { continue };
        if focus.is_none_or(|f| f == p.subsystem) && seen.insert(pr.id.as_str()) {
            order.push(pr);
        }
        bodies.entry(pr.id.as_str()).or_default().push(p.id.clone());
    }
    order.into_iter().filter_map(|pr| product_of(a, masses, pr, bodies.remove(pr.id.as_str())?)).collect()
}

/// What a selected part is. The shell says where it was hit.
pub fn selected(a: &Assembly, masses: &HashMap<String, PartMass>, id: &str) -> Selection {
    let part = a.part(id);
    let catalog = part.and_then(|p| p.catalog.as_ref());
    Selection {
        part: id.to_owned(),
        subsystem: part.map(|p| p.subsystem.clone()),
        point: None,
        normal: None,
        material: part.and_then(|p| p.material.clone()),
        density_kg_m3: part.and_then(|p| p.density_kg_m3),
        mass_g: masses.get(id).map(|m| m.mass_g),
        mpn: catalog.and_then(|c| c.mpn.clone()),
        manufacturer: catalog.and_then(|c| c.manufacturer.clone()),
        catalog_name: catalog.and_then(|c| c.name.clone()),
        supplier_part: catalog.and_then(|c| c.supplier.clone()),
        frames: part.map(|p| p.frames.clone()).unwrap_or_default(),
        placed_on: part.map(|p| p.placed_on.clone()).unwrap_or_default(),
        product: product(a, masses, id),
    }
}

/// Notes on colour overrides and what the shown parts declare.
pub fn model_notes(a: &Assembly, colored_parts: usize) -> Vec<String> {
    let mut notes = Vec::new();
    if colored_parts > 0 {
        notes.push(format!("Per-part colour overrides are active on {colored_parts} parts (pass clear_colors: true in viewer_inspect to restore original materials)."));
    }
    if !a.parts.is_empty() {
        let has_meta = a.parts.iter().any(|p| p.material.is_some() || p.density_kg_m3.is_some());
        if has_meta {
            notes.push("Parts are named by their instance paths; declared materials and static densities are shown where set.".into());
        } else {
            notes.push("Parts are named by their instance paths; this model declares no materials or static densities.".into());
        }
        let catalog = a.parts.iter().filter(|p| p.catalog.is_some()).count();
        if catalog > 0 {
            notes.push(format!(
                "{catalog} of {} parts are catalog parts: the selection gives a selected one's mpn, manufacturer and catalog_name (or supplier_part), its frames (interfaces) and what it is placed_on.",
                a.parts.len()
            ));
        }
        let mut per_product: HashMap<&str, usize> = HashMap::new();
        for pr in a.parts.iter().filter_map(|p| p.product.as_ref()) {
            *per_product.entry(pr.id.as_str()).or_default() += 1;
        }
        let bodies: usize = per_product.into_values().filter(|&n| n > 1).sum();
        if bodies > 0 {
            notes.push(format!(
                "{bodies} parts are bodies of catalog products (a stepper's housing and rotor are one motor): products lists each placed once, with its bodies, and the selection's product says which one a selected body is of. Parts and mass.parts count bodies; the parts list counts products."
            ));
        }
    }
    notes
}

/// The mass summary of the bodies in focus and the note that explains it.
pub fn mass_answer(status: &MassStatus, sum: crate::state::MassSummary, a: &Assembly) -> (Option<MassSummary>, Option<String>) {
    let first = |e: &str| e.lines().next().unwrap_or("").to_owned();
    let label = match status {
        MassStatus::Nothing => return (None, a.what.starts_with("definition ").then(|| format!("The view draws a {}, not bodies: nothing is weighed.", a.what))),
        MassStatus::NoCli => return (None, Some("Part masses are integrated by the ink CLI, which was not found: none are given.".into())),
        MassStatus::Moving => "moving",
        MassStatus::Weighing => "weighing",
        MassStatus::Done(_) => "done",
        MassStatus::Failed(_) => "failed",
    };
    let note = match status {
        MassStatus::Moving => Some("Masses are paused while the model plays; pause playback or call viewer_inspect with `t` to weigh at a specific moment.".into()),
        MassStatus::Weighing => Some("ink mass is integrating each part's mass in the background (a large model takes minutes); mass is filled in when it finishes.".into()),
        MassStatus::Failed(e) => Some(format!("ink mass could not weigh the parts: {}", first(e))),
        _ if sum.weighed < sum.parts => {
            let missing = sum.parts - sum.weighed;
            let no_density = missing.saturating_sub(sum.unbounded + sum.undrawn);
            let subtotal = if sum.weighed > 0 { format!(" and mass.weighed_g is the other {} alone", sum.weighed) } else { String::new() };
            Some(match (no_density, sum.unbounded, sum.undrawn) {
                (0, u, 0) => format!("{u} of {} parts in focus are unbounded (not proven bounded, so no finite mass), so mass.total_g is null{subtotal}.", sum.parts),
                (d, 0, 0) => format!(
                    "{d} of {} parts in focus have no density (no material or density of their own, no published mass), so mass.total_g is null{subtotal}. `ink mass` lists them under without_mass.",
                    sum.parts
                ),
                (0, 0, n) => format!("{n} of {} parts in focus are not drawn by the view, so their masses are not counted and mass.total_g is null{subtotal}.", sum.parts),
                (d, u, n) => {
                    let why = [(d, "have no density, listed by `ink mass` under without_mass"), (u, "are unbounded"), (n, "are not drawn, so not counted")];
                    let why: Vec<String> = why.iter().filter(|w| w.0 > 0).map(|(k, w)| format!("{k} {w}")).collect();
                    format!("{missing} of {} parts in focus were not weighed ({}), so mass.total_g is null{subtotal}.", sum.parts, why.join("; "))
                }
            })
        }
        MassStatus::Done(Some(t)) if a.time_span.1 > a.time_span.0 => {
            Some(format!("Masses and centre of mass are in grams and mm at t = {t} s, integrated by ink mass from each body's density."))
        }
        _ => Some("Masses are in grams, integrated by ink mass from each body's density.".into()),
    };
    let done = matches!(status, MassStatus::Done(_));
    // A subtotal of a moving model is of a moment too: the one its parts were weighed at.
    let note = match (note, status) {
        (Some(n), MassStatus::Done(Some(t))) if sum.weighed > 0 && sum.weighed < sum.parts && a.time_span.1 > a.time_span.0 => {
            Some(format!("{n} The parts weighed were weighed at t = {t} s."))
        }
        (n, _) => n,
    };
    let note = match note {
        Some(n) if done && sum.rough > 0 => {
            Some(format!("{n} {} of the masses are estimates that did not settle to the kernel's accuracy; `ink mass` gives their proven bounds.", sum.rough))
        }
        n => n,
    };
    let summary = MassSummary {
        status: label.into(),
        parts: sum.parts,
        weighed_parts: sum.weighed,
        total_g: sum.total_g(),
        weighed_g: (done && sum.weighed > 0 && sum.weighed < sum.parts).then_some(sum.weighed_g),
        center_of_mass_mm: sum.center_mm,
    };
    (Some(summary), note)
}

impl AppCore {
    pub fn answer(&mut self, call: ViewerCall) {
        self.viewer_queue.push_back((call, false));
        self.serve_queue();
    }

    pub(crate) fn count_served(&mut self, tool: &'static str, counted: bool) {
        if counted {
            *self.served.entry(tool).or_default() += 1;
        }
    }

    pub(crate) fn answer_now(&mut self, call: ViewerCall, counted: bool) {
        match call {
            ViewerCall::State(tx) => drop(tx.send(self.viewer_state())),
            ViewerCall::Snapshot(req, tx) => match self.agent_snapshot(&req) {
                Ok(None) => self.begin_agent_snapshot(req, tx, counted),
                answer => {
                    self.count_served("viewer_snapshot", counted);
                    drop(tx.send(answer.map(|snap| snap.expect("answered at once"))));
                }
            },
            ViewerCall::Camera(req, tx) => drop(tx.send(self.agent_camera(&req))),
            ViewerCall::Playback(action, tx) => drop(tx.send(self.agent_playback(action))),
            ViewerCall::Inspect(req, tx) => drop(tx.send(self.agent_inspect(&req))),
            ViewerCall::Open(req, tx) => drop(tx.send(self.agent_open(&req))),
        }
    }

    pub fn viewer_state(&self) -> ViewerState {
        let s = &self.state;
        let file = self.backend.file().map(|f| {
            let abs_project = std::path::absolute(&self.project).ok();
            let real_project = self.project.canonicalize().ok();
            let rel = if ink_agent::acp::is_inside(&self.project, &f) {
                f.strip_prefix(&self.project)
                    .ok()
                    .or_else(|| abs_project.as_deref().and_then(|ap| f.strip_prefix(ap).ok()))
                    .or_else(|| real_project.as_deref().and_then(|rp| f.strip_prefix(rp).ok()))
                    .map(std::path::Path::to_path_buf)
            } else {
                None
            }
            .or_else(|| {
                let rp = real_project.as_deref()?;
                // Canonicalize parent first so an in-project .ink symlink keeps its .ink filename.
                if let (Some(parent), Some(name)) = (f.parent(), f.file_name())
                    && let Ok(real_parent) = parent.canonicalize()
                    && let Ok(rel_parent) = real_parent.strip_prefix(rp)
                {
                    let candidate = rel_parent.join(name);
                    if ink_agent::acp::is_inside(&self.project, &candidate) {
                        return Some(candidate);
                    }
                }
                let real_file = f.canonicalize().ok()?;
                real_file.strip_prefix(rp).ok().map(std::path::Path::to_path_buf)
            });
            rel.map_or_else(|| f.display().to_string(), |r| r.display().to_string())
        });
        let build = match &self.load {
            LoadStatus::Opening => BuildStatus::Building,
            LoadStatus::Failed(e) => BuildStatus::Failed { message: format!("Would not open: {e}") },
            LoadStatus::Empty | LoadStatus::Shown if s.assembly.parts.is_empty() => BuildStatus::Empty,
            LoadStatus::Empty | LoadStatus::Shown => built(&s.checks),
        };
        let mut notes = self.backend.notices();
        if !self.has_model() {
            notes.push("Nothing is open: open a .ink of the project with viewer_open.".into());
        }
        if self.markup.has_strokes() {
            notes.push("The user has drawn visual markup on the 3D view; call viewer_snapshot to see it.".into());
        }
        let force_overlay = self.force_overlay();
        {
            use ink_agent::viewer_mcp::ForceStatus;
            match force_overlay.as_ref().map(|o| o.status) {
                Some(ForceStatus::Shown) => notes.push("Force arrows are drawn over the 3D view and on snapshots: amber, each load pushing at its tip; green, each support's reaction (forces.arrows has them).".into()),
                Some(ForceStatus::LoadsOnly) => notes.push("Only the applied loads' force arrows are drawn yet (amber, each pushing at its tip; forces.arrows has them): the support reactions are still being solved, so they are not yet known. Ask viewer_state again for them.".into()),
                Some(ForceStatus::ReactionsFailed) => notes.push("Only the applied loads' force arrows are drawn (amber; forces.arrows has them): the support reactions are unavailable (forces.notes says why), which does not make them zero.".into()),
                _ => {}
            }
        }
        notes.extend(model_notes(&s.assembly, self.colored_part_count()));
        let (mass, mass_note) = mass_answer(&s.mass_status, s.mass_summary(), &s.assembly);
        notes.extend(mass_note);
        ViewerState {
            file,
            target: self.has_model().then(|| s.assembly.name.clone()),
            focus: match &s.scope {
                Scope::Project => None,
                Scope::Subsystem(id) => Some(id.clone()),
            },
            subsystems: s.subsystems.iter().map(|x| x.id.clone()).collect(),
            camera: self.backend.camera().map(from_vp_camera),
            playing: None,
            t: s.time,
            time_span: self.model_shown().then(|| s.assembly.playback_span()).flatten(),
            slice: self.model_shown().then(|| self.slice_plane()).flatten().map(|p| SlicePlane { origin: p.origin, normal: p.normal }),
            forces_shown: !self.force_arrows().is_empty(),
            forces: force_overlay,
            ghosting: s.scope != Scope::Project || self.solo.is_some(),
            colored_parts: self.colored_part_count(),
            build,
            selection: s.selection.as_ref().map(|x| Selection {
                subsystem: Some(x.subsystem.clone()),
                point: x.point.map(|p| p.map(f64::from)),
                ..selected(&s.assembly, &s.masses, &x.part_id)
            }),
            products: products(&s.assembly, s.scope_id(), &s.masses),
            mass,
            overlays: Vec::new(),
            notes,
        }
    }

    fn agent_snapshot(&mut self, req: &SnapshotRequest) -> anyhow::Result<Option<Snapshot>> {
        let asked = crate::live_agent::view_args(req);
        anyhow::ensure!(
            asked.is_empty(),
            "viewer_snapshot can only draw what the user sees right now; {} cannot be drawn off screen yet. Call it with no arguments (or move the time or set a slice with viewer_inspect first).",
            asked.join(", ")
        );
        match req.markup_id {
            Some(id) => self.markup_store.resolve_blocking(id, req.width, req.height).map(Some),
            None => Ok(None),
        }
    }

    fn agent_camera(&mut self, req: &CameraRequest) -> anyhow::Result<CameraPose> {
        if let Some(pose) = &req.pose {
            self.backend.fly_camera(to_vp_camera(pose));
            self.view = None;
            self.clear_markup_strokes();
        } else {
            if let Some(focus) = &req.focus {
                anyhow::ensure!(self.backend.focus_part(focus), "no part or subsystem matched '{focus}'");
                self.view = None;
                self.clear_markup_strokes();
            }
            if let Some(view) = req.view {
                self.view_preset(to_vp_preset(view));
            }
        }
        self.bump_scene();
        let Some(c) = self.backend.camera() else { anyhow::bail!("no camera pose is available yet (no model loaded)") };
        Ok(from_vp_camera(c))
    }

    fn agent_playback(&mut self, action: PlaybackAction) -> anyhow::Result<()> {
        anyhow::ensure!(self.model_shown(), "no model is ready for playback; check viewer_state");
        let [start, _] = self.state.assembly.playback_span().ok_or_else(|| anyhow::anyhow!("the open model has no motion study"))?;
        if action == PlaybackAction::Restart && self.state.time != start {
            // Scrub would pause and launch a mass calculation just to cancel it on play.
            let change = self.state.set_time(start);
            self.clear_markup_strokes();
            self.apply_view(change);
            if self.state.playing {
                self.sync_forces();
            }
        }
        let should_play = action != PlaybackAction::Pause;
        if self.state.playing != should_play {
            self.toggle_play();
        }
        Ok(())
    }

    fn agent_inspect(&mut self, req: &InspectRequest) -> anyhow::Result<ViewerState> {
        match (req.ghost, req.keep.as_deref()) {
            (Some(false), _) => {}
            (Some(true) | None, Some([one])) => {
                anyhow::ensure!(
                    self.state.subsystem(one).is_some(),
                    "no subsystem {one}; the subsystems are {:?}",
                    self.state.subsystems.iter().map(|s| &s.id).collect::<Vec<_>>()
                );
            }
            (_, Some(_)) => anyhow::bail!("keep takes one subsystem for now"),
            _ => {}
        }
        anyhow::ensure!(!(req.slice.is_some() && req.clear_slice == Some(true)), "cannot set slice and clear_slice in the same viewer_inspect call");
        let validated_slice = if let Some(s) = &req.slice {
            anyhow::ensure!(self.model_shown(), "no model is shown yet; open a model before slicing");
            anyhow::ensure!(s.origin.iter().chain(&s.normal).all(|v| v.is_finite()), "slice plane requires a finite origin and a finite non-zero normal");
            anyhow::ensure!(s.origin.iter().all(|v| v.abs() <= 1e20), "slice plane origin is too large to represent accurately");
            let max_abs = s.normal.map(f64::abs).into_iter().fold(0.0, f64::max);
            anyhow::ensure!(max_abs > 0.0, "slice plane requires a finite origin and a finite non-zero normal");
            Some(VpSlicePlane { origin: s.origin, normal: s.normal })
        } else {
            None
        };

        let validated_colors = inspect_colors(req, self.model_shown().then_some(&self.state.assembly))?;

        anyhow::ensure!(!(req.force_study.is_some() && req.forces == Some(false)), "cannot pick force_study and hide forces in the same viewer_inspect call");
        if req.forces == Some(true) || req.force_study.is_some() {
            anyhow::ensure!(self.model_shown(), "no model is shown yet; open a model before drawing forces");
        }
        if let Some(study) = &req.force_study {
            self.forces.has_study(study).map_err(anyhow::Error::msg)?;
        }

        if let Some(t) = req.t {
            self.scrub(t);
        }
        match (req.ghost, req.keep.as_deref()) {
            (Some(false), _) => {
                self.set_solo(None);
                self.focus(None);
            }
            (Some(true) | None, Some([one])) if self.state.scope != Scope::Subsystem(one.clone()) => {
                self.focus(Some(one));
            }
            _ => {}
        }
        if let Some(plane) = validated_slice {
            self.set_slice_plane(Some(plane));
        } else if req.clear_slice == Some(true) {
            self.set_slice_plane(None);
        }
        if let Some(colors) = validated_colors {
            if colors.is_empty() {
                self.clear_part_colors();
            } else {
                self.set_part_colors(colors.into_iter().map(|(id, rgb)| (id, rgb.map(|v| v as f32))).collect());
            }
        }
        if let Some(study) = &req.force_study {
            self.forces.choose(study).map_err(anyhow::Error::msg)?;
            self.set_forces(true);
        }
        if let Some(on) = req.forces {
            self.set_forces(on);
        }
        if req.forces.is_some() || req.force_study.is_some() {
            self.sync_forces();
        }
        Ok(self.viewer_state())
    }

    fn agent_open(&mut self, req: &OpenRequest) -> anyhow::Result<ViewerState> {
        anyhow::ensure!(
            ink_agent::acp::is_inside(&self.project, std::path::Path::new(&req.file)),
            "{} is outside the project ({}): viewer_open opens the project's own .ink files",
            req.file,
            self.project.display()
        );
        let path = self.project.join(&req.file);
        anyhow::ensure!(path.extension().is_some_and(|e| e == "ink"), "{} is not a .ink file", req.file);
        anyhow::ensure!(path.is_file(), "no file {} in the project ({})", req.file, self.project.display());
        self.open_path(&path);
        let mut state = self.viewer_state();
        if req.target.is_some() {
            state.notes.push("target is not used yet: the file's own root, assembly or bodies are shown.".into());
        }
        Ok(state)
    }
}
