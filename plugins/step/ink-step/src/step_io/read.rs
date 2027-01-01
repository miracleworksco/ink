//! Reading STEP: Part 21 to placed SolidCore solids, with checks on each solid and the assembly tree.

use super::par_read::{self, ReadParts, analyzed_from_record, bounds_turned, completed, mat_key, read_parts};
use super::*;
use crate::kept::Fingerprint;
use solidcore_step::p21::Param;

/// Production-style Trims implementation backed by `solidcore_ops::Body::from_record_bare`
/// so spline/freeform pcurves are synthesized by SMLib rather than rejected.
pub struct OpsTrims;

impl Trims for OpsTrims {
    fn trims(&self, face: &TrimFace<'_>) -> Result<Vec<Vec<Curve2>>, String> {
        let vertices: Vec<Vertex> = face
            .vertices
            .iter()
            .enumerate()
            .map(|(i, &pt)| Vertex { point: pt, tolerance: face.vertex_tolerances.get(i).copied().unwrap_or(face.tolerance).max(face.tolerance) })
            .collect();
        let mut edges: Vec<b::Edge> = face
            .edges
            .iter()
            .map(|e| b::Edge {
                curve: e.curve.clone(),
                nurbs: e.nurbs.cloned().map(Into::into),
                interval: e.interval,
                vertices: e.vertices,
                tolerance: e.tolerance.max(face.tolerance),
                uses: Vec::new(),
            })
            .collect();
        let mut bare = Vec::new();
        let mut loops = Vec::with_capacity(face.loops.len());
        for (li, lp) in face.loops.iter().enumerate() {
            let mut oedges = Vec::with_capacity(lp.len());
            for (ei, u) in lp.iter().enumerate() {
                let edge = edges.get_mut(u.edge as usize).ok_or("edge reference")?;
                edge.uses.push(EdgeUseRef { face: 0, r#loop: li as u32, position: ei as u32, upper: !u.forward });
                let pc = match &u.pcurve {
                    Some(pc) => pc.clone(),
                    None => {
                        bare.push((0u32, li as u32, ei as u32));
                        Curve2::Spline { knots: vec![edge.interval[0], edge.interval[0], edge.interval[1], edge.interval[1]], points: vec![[0.0; 2]; 2] }
                    }
                };
                oedges.push(OrientedEdge { edge: u.edge, forward: u.forward, pcurve: pc.into() });
            }
            loops.push(Loop::Edges { edges: oedges });
        }
        let rec_face = b::Face { surface: face.surface.clone(), nurbs: face.nurbs.cloned().map(Into::into), domain: face.domain, loops };
        let record = Brep {
            version: b::VERSION,
            tolerance: face.tolerance,
            vertices,
            edges,
            faces: vec![rec_face],
            shells: vec![Shell::Faces { faces: vec![OrientedFace { face: 0, forward: true }], wires: vec![] }],
            regions: vec![Region { shells: vec![0], void: false }],
        };

        let (body, _) = Body::from_record_bare(&record, false, &bare).map_err(|e| format!("from_record_bare: {e}"))?;
        let (out, _) = body.to_record().map_err(|e| format!("to_record: {e}"))?;
        let Some(made) = out.faces.first() else {
            return Err("SMLib made 0 faces".into());
        };
        if made.loops.len() == face.loops.len() {
            let mut result = Vec::with_capacity(face.loops.len());
            let mut matched = true;
            for (li, lp) in face.loops.iter().enumerate() {
                if let Loop::Edges { edges: es } = &made.loops[li] {
                    if es.len() == lp.len() {
                        let pcs = es.iter().zip(lp).map(|(oe, u)| on_interval(oe.pcurve.clone().into_inner(), &record.edges[u.edge as usize], &record.vertices));
                        result.push(pcs.collect());
                    } else {
                        matched = false;
                        break;
                    }
                } else {
                    matched = false;
                    break;
                }
            }
            if matched {
                return Ok(result);
            }
        }
        Err(format!("OpsTrims loop structure mismatch ({} vs {})", made.loops.len(), face.loops.len()))
    }
}

/// `pc` on the edge's own interval. SMLib trims a spline edge back to its knots or its vertices,
/// so the pcurve it makes can end a few 1e-6 of the parameter short of the edge, which SolidCore's
/// record refuses past 1e-9. Stretched over the edge it moves by the gap's share of the edge's
/// length: done where that is within the edge's tolerance (the kernel checks the trim against it), or 1e-4 of an edge of any length.
/// A larger gap is a real mismatch and stays refused.
fn on_interval(mut pc: Curve2, edge: &b::Edge, vertices: &[Vertex]) -> Curve2 {
    let [t0, t1] = edge.interval;
    let Some([a, b]) = pc.interval() else { return pc };
    let share = (a - t0).abs().max((b - t1).abs()) / (t1 - t0);
    let [v0, v1] = edge.vertices.map(|v| vertices[v as usize].point);
    let chord = norm3(sub3(v1, v0));
    if share > 0.0 && b > a && (share <= 1e-4 || (chord > 0.0 && share <= 0.05 && share * chord <= edge.tolerance)) {
        let (Curve2::Spline { knots, .. } | Curve2::RationalSpline { knots, .. }) = &mut pc;
        for k in knots.iter_mut() {
            *k = if *k <= a {
                t0
            } else if *k >= b {
                t1
            } else {
                t0 + (*k - a) * (t1 - t0) / (b - a)
            };
        }
    }
    pc
}

/// Load a STEP file via pure-Rust SolidCore, placing every (possibly mirrored) instance exactly.
pub fn read_step(path: &Path, solid_filter: Option<usize>, deflection_mm: f64) -> Result<LoadedStep, StepReadError> {
    load_step(parse_step(path)?, solid_filter, deflection_mm)
}

/// A single snapshot of the input. Assembly verification checks the occurrence list
/// before spending time replaying the model or tessellating any STEP geometry.
pub(crate) struct ParsedStep {
    pub(crate) path: String,
    pub(crate) sha256: String,
    declared_unit: String,
    is_occt: bool,
    ex: p21::Exchange,
    placed_raw: Vec<PlacedInstance>,
    /// Only the solids still placed are read (`of`).
    part: bool,
    pub(crate) assembly_tree: Vec<AssemblyTreeNode>,
    pub(crate) leaves: Vec<(String, usize)>,
}

pub(crate) fn parse_step(path: &Path) -> Result<ParsedStep, StepReadError> {
    let raw_bytes = fs::read(path).map_err(|e| StepReadError::Failed(format!("read {}: {e}", path.display())))?;
    let sha256 = sha256_bytes(&raw_bytes);
    let text = decode_step_bytes(raw_bytes);
    let declared_unit = detect_step_units(&text);

    let ex = p21::parse(&text).map_err(|e| StepReadError::Failed(format!("STEP Part 21 parse failed: {e}")))?;

    let is_occt_step = is_occt_step_header(&text);
    let ps = match product::read(&ex) {
        Ok(s) => Some(s),
        // Bodies the file places (assemblies, mapped items, transformation operators) must not
        // silently fall back to unplaced when their placements cannot be read.
        Err(e)
            if ["NEXT_ASSEMBLY_USAGE_OCCURRENCE", "MAPPED_ITEM", "ITEM_DEFINED_TRANSFORMATION", "CARTESIAN_TRANSFORMATION_OPERATOR"]
                .iter()
                .any(|k| ex.entities.values().any(|ent| ent.records.iter().any(|r| r.name.starts_with(k)))) =>
        {
            return Err(StepReadError::Failed(format!("STEP assembly placements are unreadable: {e}")));
        }
        Err(_) => None,
    };

    let (placed_raw, assembly_tree, leaves) = match ps.as_ref() {
        Some(s) => {
            let adj = build_untransformed_adj(s);
            let mut children = vec![Vec::new(); s.definitions.len()];
            for (i, occ) in s.occurrences.iter().enumerate() {
                if let Some(list) = children.get_mut(occ.parent) {
                    list.push(i);
                }
            }
            let closure: Vec<Vec<usize>> = (0..s.definitions.len()).map(|d| representation_closure_with_adj(s, d, &adj)).collect();
            let (placed, leaves) = resolve_placed_instances(s, is_occt_step, &adj, &closure, &children)
                .map_err(|e| StepReadError::Failed(format!("STEP assembly placement evaluation failed: {e}")))?;
            let cmap = extract_color_map(s);
            let tree: Vec<AssemblyTreeNode> = s.roots.iter().filter_map(|&r| build_asm_node(s, r, None, [0.0; 3], &cmap, &children, &closure, 0, is_occt_step)).collect();
            (placed, tree, leaves)
        }
        None => (Vec::new(), Vec::new(), Vec::new()),
    };

    Ok(ParsedStep { path: path.display().to_string(), sha256, declared_unit, is_occt: is_occt_step, ex, placed_raw, part: false, assembly_tree, leaves })
}

impl ParsedStep {
    /// Of each placed solid, in the order they are read in, all the file says of it: as one number, every entity it is
    /// made of and its units, whatever they are numbered, with what of the whole file its reading depends on; and where
    /// it stands. No number where it shares an edge or a corner with what is not of it, which its reading looks at.
    pub(crate) fn said(&self) -> Vec<(Option<u128>, [[f64; 4]; 4])> {
        let items: Vec<u64> = self.placed_raw.iter().map(|p| p.entity).collect::<HashSet<_>>().into_iter().collect();
        let context = par_read::contexts(&self.ex);
        let mut users: HashMap<u64, Vec<u64>> = HashMap::new();
        for (&id, e) in &self.ex.entities {
            // Its two corners, or its edge: a curve is only a value, and written once for every edge along one like it.
            let of = match e.name() {
                "EDGE_CURVE" => e.params().get(1..3),
                "ORIENTED_EDGE" => e.params().get(3..4),
                _ => None,
            };
            of.into_iter().flatten().filter_map(Param::as_ref_id).for_each(|of| users.entry(of).or_default().push(id));
        }
        let orphans = orphan_shells(&self.ex);
        let (found, _) = par_then(&items, |&item| (self.solid_said(item, context.get(&item).copied(), &users, orphans), Vec::<()>::new()), |()| ());
        let of: HashMap<u64, Option<u128>> = items.into_iter().zip(found).collect();
        self.placed_raw.iter().map(|p| (of[&p.entity], p.transform)).collect()
    }

    fn solid_said(&self, item: u64, context: Option<u64>, users: &HashMap<u64, Vec<u64>>, orphans: usize) -> Option<u128> {
        // Numbered as first met from the solid down, so neither the file's numbers nor which part first wrote a point or a
        // direction they share is said.
        struct Met {
            place: HashMap<u64, u64>,
            order: Vec<u64>,
        }
        impl Met {
            fn at(&mut self, id: u64) -> u64 {
                *self.place.entry(id).or_insert_with(|| {
                    self.order.push(id);
                    self.order.len() as u64
                })
            }

            fn say(&mut self, ps: &[Param], to: &mut Fingerprint) {
                to.word(ps.len() as u64);
                for p in ps {
                    match p {
                        Param::Int(i) => _ = to.word(1).word(*i as u64),
                        Param::Real(x) => _ = to.word(2).f64(*x),
                        Param::Str(s) => _ = to.word(3).str(s),
                        Param::Enum(s) => _ = to.word(4).str(s),
                        Param::Ref(id) => _ = to.word(5).word(self.at(*id)),
                        Param::List(l) => self.say(l, to.word(6)),
                        Param::Typed(name, l) => self.say(l, to.word(7).str(name)),
                        Param::Binary(s) => _ = to.word(8).str(s),
                        Param::Null => _ = to.word(9),
                        Param::Derived => _ = to.word(10),
                    }
                }
            }
        }
        let mut met = Met { place: HashMap::new(), order: Vec::new() };
        let mut to = Fingerprint::default();
        to.str(&self.declared_unit).word(u64::from(self.is_occt)).word(orphans as u64);
        to.word(met.at(item)).word(context.map_or(0, |c| met.at(c)));
        // The reader takes edges, corners and faces that could go either way in the order of their numbers.
        let ordered = |name: &str| ["EDGE", "VERTEX", "LOOP", "BOUND", "FACE", "SHELL", "BREP"].iter().any(|k| name.contains(k));
        let (mut next, mut named) = (0, BTreeMap::new());
        while let Some(&id) = met.order.get(next) {
            next += 1;
            let e = self.ex.get(id)?;
            to.word(e.records.len() as u64);
            for r in &e.records {
                // What the solid is called is no part of it.
                let said = if id == item && matches!(r.params.first(), Some(Param::Str(_))) { &r.params[1..] } else { &r.params[..] };
                met.say(said, to.str(&r.name));
            }
            if e.records.iter().any(|r| ordered(&r.name)) {
                named.insert(id, next as u64);
            }
        }
        named.values().for_each(|place| _ = to.word(*place));
        let alone = |id: &u64| users.get(id).is_none_or(|all| all.iter().all(|user| met.place.contains_key(user)));
        met.order.iter().all(alone).then(|| to.value())
    }

    /// This file with only the placed solids `wanted`, each as it is read from the whole.
    pub(crate) fn of(mut self, wanted: &[bool]) -> Self {
        let mut flags = wanted.iter();
        self.placed_raw.retain(|_| flags.next().copied().unwrap_or(false));
        self.part = true;
        self
    }

    pub(crate) fn check_assembly(&self, targets: &[&str]) -> Result<(), String> {
        // Joined paths must identify actual occurrences. Two parents named "left" may
        // otherwise masquerade as one, or a name containing "/" as several levels.
        fn check_siblings(nodes: &[AssemblyTreeNode]) -> Result<(), String> {
            let mut names = HashSet::new();
            for node in nodes {
                if node.name.contains('/') || !names.insert(&node.name) {
                    return Err(format!("ambiguous STEP instance name {:?}", node.name));
                }
                check_siblings(&node.children)?;
            }
            Ok(())
        }
        check_siblings(&self.assembly_tree)?;
        let mut wanted: HashSet<_> = targets.iter().copied().collect();
        if wanted.len() != targets.len() {
            return Err("duplicate Ink instance path".into());
        }
        for (path, count) in &self.leaves {
            if !wanted.remove(path.as_str()) {
                return Err(format!("unexpected or duplicate STEP instance {path}"));
            }
            if *count == 0 {
                return Err(format!("STEP instance {path} has no solids"));
            }
        }
        if let Some(path) = wanted.into_iter().min() {
            return Err(format!("missing STEP instance {path}"));
        }
        let placed: HashSet<_> = self.placed_raw.iter().map(|p| p.entity).collect();
        for (id, entity) in &self.ex.entities {
            if solidcore_step::topology::is_solid_item(entity.name()) && !placed.contains(id) {
                return Err(format!("STEP solid #{id} is outside the assembly"));
            }
        }
        Ok(())
    }
}

/// How much of a surface is analytic, as a report says it.
pub(crate) fn analytic_fraction(analytic: f64, all: f64) -> f64 {
    round6(if all > 0.0 { (analytic / all).min(1.0) } else { 0.0 })
}

fn orphan_shells(ex: &p21::Exchange) -> usize {
    ex.entities.values().filter(|e| e.records.iter().any(|r| r.name == "OPEN_SHELL" || r.name == "SHELL_BASED_SURFACE_MODEL")).count()
}

pub(crate) fn load_step(parsed: ParsedStep, solid_filter: Option<usize>, deflection_mm: f64) -> Result<LoadedStep, StepReadError> {
    let ParsedStep { path, sha256, declared_unit, ex, placed_raw, part, assembly_tree, .. } = parsed;
    let pmi = pmi::parse_step_pmi(&ex);
    // Count open shells and surface models outside manifold solids.
    let orphan_shells = orphan_shells(&ex);

    // What reading each solid leads to: its part analyzed where a rigid placement reads it (with
    // no placements, as it is), and each copy a turning placement makes of it bounded. One solid
    // (`--solid`) builds only what it reads, below.
    let wants = |item: u64| -> (bool, Vec<[[f64; 4]; 4]>) {
        if solid_filter.is_some() {
            return (false, Vec::new());
        }
        if placed_raw.is_empty() {
            return (true, Vec::new());
        }
        let (mut analyze, mut turns) = (false, Vec::new());
        for t in placed_raw.iter().filter(|pb| pb.entity == item).map(|pb| &pb.transform) {
            if *t == IDENTITY4 || is_rigid_isometry(t) {
                analyze = true;
                if *t != IDENTITY4 && !is_axis_aligned_rigid(t) && !turns.contains(t) {
                    turns.push(*t);
                }
            }
        }
        (analyze, turns)
    };
    let only: Option<HashSet<u64>> = part.then(|| placed_raw.iter().map(|p| p.entity).collect());
    let ReadParts { solids: solids_read, mut protos, turned, aliases } = read_parts(&ex, deflection_mm, only.as_ref(), wants);
    if solids_read.solids.is_empty() {
        let why = solids_read.failures.first().map(|f| format!("#{}: {}", f.item, f.message)).unwrap_or_else(|| "no solids found in STEP file".into());
        return Err(StepReadError::Failed(format!("STEP contains no readable solids ({why})")));
    }

    let mut solid_by_item: HashMap<u64, usize> = HashMap::with_capacity(solids_read.solids.len());
    for (idx, s) in solids_read.solids.iter().enumerate() {
        solid_by_item.insert(s.item, idx);
    }

    struct InstancePlan {
        read_idx: usize,
        name_idx: usize,
        trsf: [[f64; 4]; 4],
        occ_name: Option<String>,
        prod_name: Option<String>,
    }

    let resolve_alias = |s_idx: usize, trsf: [[f64; 4]; 4]| -> (usize, [[f64; 4]; 4]) {
        if solid_filter.is_none()
            && (trsf == IDENTITY4 || is_rigid_isometry(&trsf))
            && let Some(&(canon_item, d)) = aliases.get(&solids_read.solids[s_idx].item)
            && let Some(&canon_idx) = solid_by_item.get(&canon_item)
        {
            let shift = crate::brep_ops::mat_translate(d[0], d[1], d[2]);
            let eff = if trsf == IDENTITY4 { shift } else { crate::brep_ops::mat_mul(&shift, &trsf) };
            (canon_idx, eff)
        } else {
            (s_idx, trsf)
        }
    };

    let mut instances: Vec<InstancePlan> = Vec::new();
    if !placed_raw.is_empty() {
        for pb in placed_raw {
            if let Some(&s_idx) = solid_by_item.get(&pb.entity) {
                let (read_idx, trsf) = resolve_alias(s_idx, pb.transform);
                instances.push(InstancePlan { read_idx, name_idx: s_idx, trsf, occ_name: pb.occ_name, prod_name: pb.prod_name });
            }
        }
    }
    if instances.is_empty() {
        for idx in 0..solids_read.solids.len() {
            let (read_idx, trsf) = resolve_alias(idx, IDENTITY4);
            instances.push(InstancePlan { read_idx, name_idx: idx, trsf, occ_name: None, prod_name: None });
        }
    }

    if let Some(sel) = solid_filter {
        if sel >= instances.len() {
            return Err(StepReadError::Failed(format!("--solid {sel} out of range (file has {} solid(s))", instances.len())));
        }
        let chosen = instances.swap_remove(sel);
        instances = vec![chosen];
    }

    let n_inst = instances.len();
    let mut bodies = Vec::with_capacity(n_inst);
    let mut solid_summaries = Vec::with_capacity(n_inst);
    let mut face_meshes = Vec::new();
    let mut face_types: BTreeMap<String, usize> = BTreeMap::new();
    let mut face_type_areas: BTreeMap<String, f64> = BTreeMap::new();
    let mut raw_cyls: Vec<RawCyl> = Vec::new();
    let mut planes: Vec<PlaneFeature> = Vec::new();
    let mut cones: Vec<ConeFeature> = Vec::new();
    let mut spheres: Vec<SphereFeature> = Vec::new();
    let mut tori: Vec<TorusFeature> = Vec::new();

    let mut solid_volumes = Vec::with_capacity(n_inst);
    let mut solid_areas = Vec::with_capacity(n_inst);
    let mut solid_analytic_areas = Vec::with_capacity(n_inst);
    let mut solid_bounds = Vec::with_capacity(n_inst);
    let mut solid_tols = Vec::with_capacity(n_inst);
    let mut solid_untessellated = Vec::with_capacity(n_inst);
    let mut solid_faceted_warnings = Vec::with_capacity(n_inst);

    let mut total_vol = 0.0;
    let mut total_area = 0.0;
    let mut total_analytic_area = 0.0;
    let mut max_tol = 1e-7f64;
    let mut gmin = [f64::INFINITY; 3];
    let mut gmax = [f64::NEG_INFINITY; 3];
    let read_failures: Vec<String> = solids_read.failures.iter().map(|f| format!("#{}: {}", f.item, f.message)).collect();
    let mut all_valid = read_failures.is_empty();
    let mut all_closed = true;
    let mut untessellated_faces = 0usize;
    let mut faceted_warning: Option<String> = None;

    // `read_parts` builds, checks, tessellates and analyzes each distinct rigidly placed part
    // once, in parallel. Process any remaining parts here.
    let mut proto_cache: HashMap<usize, Result<Rc<ProtoData>, StepReadError>> = HashMap::new();
    let mut completed_cache: HashMap<usize, Brep> = HashMap::new();
    for inst in &instances {
        if !(inst.trsf == IDENTITY4 || is_rigid_isometry(&inst.trsf)) || proto_cache.contains_key(&inst.read_idx) {
            continue;
        }
        let s = &solids_read.solids[inst.read_idx];
        let res = protos.remove(&s.item).unwrap_or_else(|| {
            let rec = completed(s);
            analyzed_from_record(&rec, s.item, deflection_mm).map(|proto| (rec, proto))
        });
        let res = res.map(|(rec, proto)| {
            completed_cache.insert(inst.read_idx, rec);
            Rc::new(proto)
        });
        proto_cache.insert(inst.read_idx, res);
    }
    // The exact bounds of each instance a rigid but not axis-aligned placement turns (its
    // curved faces' extremes move): `read_parts`', else from a transformed copy of its part.
    let turned_bounds: HashMap<usize, Option<([f64; 3], [f64; 3])>> = instances
        .iter()
        .enumerate()
        .filter(|(_, inst)| inst.trsf != IDENTITY4 && is_rigid_isometry(&inst.trsf) && !is_axis_aligned_rigid(&inst.trsf))
        .filter_map(|(i, inst)| match proto_cache.get(&inst.read_idx) {
            Some(Ok(p)) => {
                let key = (solids_read.solids[inst.read_idx].item, mat_key(&inst.trsf));
                let b = turned.get(&key).copied().unwrap_or_else(|| p.body.copy().ok().and_then(|cp| bounds_turned(&cp, &inst.trsf)));
                Some((i, b))
            }
            _ => None,
        })
        .collect();

    for (out_idx, inst) in instances.iter().enumerate() {
        let read_idx = inst.read_idx;
        let trsf = inst.trsf;
        let s = &solids_read.solids[read_idx];
        let name_solid = &solids_read.solids[inst.name_idx];

        let resolved_name = if let Some(on) = inst.occ_name.as_deref().filter(|n| !n.is_empty()) {
            on.to_string()
        } else if !name_solid.name.is_empty() && !name_solid.name.eq_ignore_ascii_case("none") {
            name_solid.name.clone()
        } else if let Some(pn) = inst.prod_name.as_deref().filter(|n| !n.is_empty()) {
            pn.to_string()
        } else {
            name_solid.name.clone()
        };

        let is_id = trsf == IDENTITY4;
        let rigid = is_id || is_rigid_isometry(&trsf);

        let (proto, eff_trsf, eff_is_id) = if rigid {
            let p = match proto_cache.get(&read_idx) {
                Some(Ok(p)) => Rc::clone(p),
                Some(Err(e)) => return Err(e.clone()),
                None => unreachable!("every rigid placement's part is analyzed"),
            };
            (p, trsf, is_id)
        } else {
            // Non-rigid (scaled / sheared) transform: transform body directly in SolidCore.
            let rec = completed_cache.entry(read_idx).or_insert_with(|| completed(s));
            let (body, _) = Body::from_record(rec, false).map_err(|e| StepReadError::Failed(format!("solid #{}: Body::from_record: {e}", s.item)))?;
            body.transform(&trsf).map_err(|e| StepReadError::Failed(format!("solid #{}: transform: {e}", s.item)))?;
            let analyzed = Rc::new(analyze_body_proto(body, None, s.item, deflection_mm)?);
            (analyzed, IDENTITY4, true)
        };

        let (bmin, bmax) = if eff_is_id {
            (proto.bmin, proto.bmax)
        } else if is_axis_aligned_rigid(&eff_trsf) {
            transform_aabb_corners(&eff_trsf, proto.bmin, proto.bmax)
        } else {
            // Exact AABB for non-cardinal rotations (curved cylinders/spheres/fillets).
            turned_bounds.get(&out_idx).copied().flatten().unwrap_or_else(|| transform_aabb_corners(&eff_trsf, proto.bmin, proto.bmax))
        };

        if !proto.geom_valid {
            all_valid = false;
        }
        if !proto.closed {
            all_closed = false;
        }
        max_tol = max_tol.max(proto.tol);
        total_vol += proto.vol;
        total_area += proto.area;
        total_analytic_area += proto.analytic_area;
        untessellated_faces += proto.untessellated_faces;
        for k in 0..3 {
            gmin[k] = gmin[k].min(bmin[k]);
            gmax[k] = gmax[k].max(bmax[k]);
        }
        for (k, &cnt) in &proto.face_types {
            *face_types.entry(k.clone()).or_insert(0) += cnt;
        }
        for (k, &a) in &proto.face_type_areas {
            *face_type_areas.entry(k.clone()).or_insert(0.0) += a;
        }
        if faceted_warning.is_none() {
            faceted_warning = proto.faceted_warning.clone();
        }

        let reflected = !eff_is_id && det3(&eff_trsf) < 0.0;
        let mesh_base = face_meshes.len();
        face_meshes.reserve(proto.face_meshes.len());
        for pfm in &proto.face_meshes {
            let (tris, normals) = if eff_is_id {
                (pfm.tris.clone(), pfm.normals.clone())
            } else {
                let mut t_out = Vec::with_capacity(pfm.tris.len());
                let mut n_out = Vec::with_capacity(pfm.normals.len());
                for (tri, nrm) in pfm.tris.iter().zip(pfm.normals.iter()) {
                    let ta = apply_point(&eff_trsf, tri[0]);
                    let tb = apply_point(&eff_trsf, tri[1]);
                    let tc = apply_point(&eff_trsf, tri[2]);
                    if reflected {
                        t_out.push([ta, tc, tb]);
                    } else {
                        t_out.push([ta, tb, tc]);
                    }
                    n_out.push(normalize3(apply_dir(&eff_trsf, *nrm)));
                }
                (t_out, n_out)
            };
            face_meshes.push(FaceMesh { solid_idx: out_idx, face_idx: pfm.face_idx, stype: pfm.stype.into(), area_mm2: pfm.area_mm2, tris, normals });
        }

        let xpt = |p: [f64; 3]| if eff_is_id { p } else { apply_point(&eff_trsf, p) };
        let xdir = |d: [f64; 3]| if eff_is_id { d } else { normalize3(apply_dir(&eff_trsf, d)) };

        for rc in &proto.raw_cyls {
            raw_cyls.push(RawCyl {
                solid_idx: out_idx,
                kind: rc.kind.clone(),
                radius: rc.radius,
                axis: xdir(rc.axis),
                origin: xpt(rc.origin),
                s_min: rc.s_min,
                s_max: rc.s_max,
                area: rc.area,
            });
        }
        for pl in &proto.planes {
            let (out_n, origin, centroid, probe) = (xdir(pl.normal), xpt(pl.origin), xpt(pl.centroid), xpt(pl.probe));
            let ftris = &face_meshes[mesh_base + pl.face_idx].tris;
            let (fbmin, fbmax) = tri_bounds(ftris, (bmin, bmax));
            planes.push(PlaneFeature {
                solid_idx: out_idx,
                normal: out_n.map(round6),
                offset_mm: round5(dot3(centroid, out_n)),
                origin_mm: origin.map(round5),
                centroid_mm: centroid.map(round5),
                bounds_min_mm: fbmin.map(round5),
                bounds_max_mm: fbmax.map(round5),
                area_mm2: round4(pl.area),
                face_idx: pl.face_idx,
                probe_mm: probe,
            });
        }
        for cn in &proto.cones {
            cones.push(ConeFeature {
                solid_idx: out_idx,
                axis: xdir(cn.axis).map(round6),
                origin_mm: xpt(cn.origin).map(round5),
                radius_at_origin_mm: round5(cn.radius_at_origin),
                half_angle_deg: round4(cn.half_angle_deg),
                area_mm2: round4(cn.area),
            });
        }
        for sp in &proto.spheres {
            spheres.push(SphereFeature { solid_idx: out_idx, center_mm: xpt(sp.center).map(round5), radius_mm: round5(sp.radius), area_mm2: round4(sp.area) });
        }
        for tr in &proto.tori {
            tori.push(TorusFeature {
                solid_idx: out_idx,
                center_mm: xpt(tr.center).map(round5),
                axis: xdir(tr.axis).map(round6),
                major_radius_mm: round5(tr.major_radius),
                minor_radius_mm: round5(tr.minor_radius),
                area_mm2: round4(tr.area),
            });
        }

        solid_summaries.push(SolidSummary {
            solid_idx: out_idx,
            name: resolved_name,
            valid: proto.geom_valid,
            closed: proto.closed,
            n_faces: proto.counts[0],
            n_edges: proto.counts[1],
            n_vertices: proto.counts[2],
            volume_mm3: round4(proto.vol),
            area_mm2: round4(proto.area),
            bounds_min_mm: [round4(bmin[0]), round4(bmin[1]), round4(bmin[2])],
            bounds_max_mm: [round4(bmax[0]), round4(bmax[1]), round4(bmax[2])],
        });
        solid_volumes.push(proto.vol);
        solid_areas.push(proto.area);
        solid_analytic_areas.push(proto.analytic_area);
        solid_bounds.push((bmin, bmax));
        solid_tols.push(proto.tol);
        solid_untessellated.push(proto.untessellated_faces);
        solid_faceted_warnings.push(proto.faceted_warning.clone());

        bodies.push(PlacedSolid {
            body: Arc::clone(&proto.body),
            order: Arc::clone(&proto.order),
            face_oracles: Arc::clone(&proto.face_oracles),
            from_proto: eff_trsf,
            to_proto: if eff_is_id { IDENTITY4 } else { inv_rigid(&eff_trsf) },
            is_identity: eff_is_id,
        });
    }

    if !gmin[0].is_finite() {
        gmin = [0.0; 3];
        gmax = [0.0; 3];
    }
    let analytic_area_fraction = analytic_fraction(total_analytic_area, total_area);
    let cylinders = merge_coaxial_cylinders(raw_cyls);

    Ok(LoadedStep {
        path,
        sha256,
        declared_unit,
        valid: all_valid,
        all_closed,
        orphan_shells,
        max_brep_tol_mm: max_tol,
        volume_mm3: total_vol,
        area_mm2: round4(total_area),
        bounds_min_mm: [round4(gmin[0]), round4(gmin[1]), round4(gmin[2])],
        bounds_max_mm: [round4(gmax[0]), round4(gmax[1]), round4(gmax[2])],
        face_types,
        face_type_areas_mm2: face_type_areas.into_iter().map(|(k, v)| (k, round4(v))).collect(),
        analytic_area_fraction,
        untessellated_faces,
        faceted_warning,
        solid_summaries,
        features: FeatureInventory { cylinders, planes, cones, spheres, tori },
        assembly_tree,
        pmi,
        bodies,
        face_meshes,
        read_failures,
        solid_volumes,
        solid_areas,
        solid_analytic_areas,
        solid_bounds,
        solid_tols,
        solid_untessellated,
        solid_faceted_warnings,
    })
}

/// Exact interior closest-point oracle for a trimmed planar `FaceMesh`.
///
/// For any planar face whose tessellation vertices all lie within `1e-6 mm` of its plane, the
/// orthogonal projection `q` of `pt` onto the plane is mathematically guaranteed to be the exact
/// B-rep closest point whenever `q` lies inside a triangle of the tessellation and strictly
/// farther than `rim_margin` (`> max tessellation chord 0.1 mm`) from every boundary rim edge.
/// Avoids SMLib's O(E²) boundary search on planar faces with thousands of loop edges (such as
/// timing belt top/bottom faces).
pub(crate) struct PlanarFaceOracle {
    origin: [f64; 3],
    normal: [f64; 3],
    tris: Vec<[[f64; 3]; 3]>,
    tri_boxes: Vec<([f64; 3], [f64; 3])>,
    rim: Vec<([f64; 3], [f64; 3])>,
}

impl PlanarFaceOracle {
    pub(crate) fn from_mesh(fm: &FaceMesh) -> Option<Self> {
        if fm.stype != "plane" || fm.tris.is_empty() {
            return None;
        }
        let mut best_area = 0.0f64;
        let mut origin = [0.0; 3];
        let mut normal = [0.0, 0.0, 1.0];
        for t in &fm.tris {
            let c = cross3(sub3(t[1], t[0]), sub3(t[2], t[0]));
            let a = norm3(c);
            if a > best_area {
                best_area = a;
                origin = t[0];
                normal = [c[0] / a, c[1] / a, c[2] / a];
            }
        }
        if best_area <= 1e-12 {
            return None;
        }
        let key = |p: [f64; 3]| p.map(f64::to_bits);
        let mut uses: HashMap<([u64; 3], [u64; 3]), (usize, [f64; 3], [f64; 3])> = HashMap::with_capacity(fm.tris.len() * 2);
        let mut tri_boxes = Vec::with_capacity(fm.tris.len());
        for t in &fm.tris {
            let mut lo = [f64::INFINITY; 3];
            let mut hi = [f64::NEG_INFINITY; 3];
            for &v in t {
                if dot3(sub3(v, origin), normal).abs() > 1e-6 {
                    return None;
                }
                for c in 0..3 {
                    lo[c] = lo[c].min(v[c]);
                    hi[c] = hi[c].max(v[c]);
                }
            }
            tri_boxes.push((lo, hi));
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                let (ka, kb) = (key(a), key(b));
                let e = if ka <= kb { (ka, kb) } else { (kb, ka) };
                uses.entry(e).or_insert((0, a, b)).0 += 1;
            }
        }
        let rim: Vec<([f64; 3], [f64; 3])> = uses.into_values().filter(|(n, ..)| *n == 1).map(|(_, a, b)| (a, b)).collect();
        if rim.is_empty() {
            return None;
        }
        Some(Self { origin, normal, tris: fm.tris.clone(), tri_boxes, rim })
    }

    /// If the orthogonal projection `q` of `pt` onto this plane lies inside the face's
    /// tessellation and strictly farther than `rim_margin` from every boundary rim edge, return
    /// `Some((q, |pt - q|))`. Returns `None` near rims or outside the face so callers fall back
    /// to exact SolidCore `closest_to_point`.
    pub(crate) fn project_interior(&self, pt: [f64; 3], rim_margin: f64) -> Option<([f64; 3], f64)> {
        let signed = dot3(sub3(pt, self.origin), self.normal);
        let q = sub3(pt, scale3(self.normal, signed));
        let mut inside = false;
        for (t, &(lo, hi)) in self.tris.iter().zip(&self.tri_boxes) {
            if q[0] < lo[0] - 1e-7 || q[0] > hi[0] + 1e-7 || q[1] < lo[1] - 1e-7 || q[1] > hi[1] + 1e-7 || q[2] < lo[2] - 1e-7 || q[2] > hi[2] + 1e-7 {
                continue;
            }
            let v0 = sub3(t[1], t[0]);
            let v1 = sub3(t[2], t[0]);
            let v2 = sub3(q, t[0]);
            let d00 = dot3(v0, v0);
            let d01 = dot3(v0, v1);
            let d11 = dot3(v1, v1);
            let denom = d00 * d11 - d01 * d01;
            if denom.abs() <= 1e-24 {
                continue;
            }
            let d20 = dot3(v2, v0);
            let d21 = dot3(v2, v1);
            let u = (d11 * d20 - d01 * d21) / denom;
            let v = (d00 * d21 - d01 * d20) / denom;
            if u >= -1e-7 && v >= -1e-7 && u + v <= 1.0 + 1e-7 {
                inside = true;
                break;
            }
        }
        if !inside {
            return None;
        }
        let m2 = rim_margin * rim_margin;
        for &(a, b) in &self.rim {
            let min_x = a[0].min(b[0]) - rim_margin;
            let max_x = a[0].max(b[0]) + rim_margin;
            if q[0] < min_x || q[0] > max_x {
                continue;
            }
            let min_y = a[1].min(b[1]) - rim_margin;
            let max_y = a[1].max(b[1]) + rim_margin;
            if q[1] < min_y || q[1] > max_y {
                continue;
            }
            let min_z = a[2].min(b[2]) - rim_margin;
            let max_z = a[2].max(b[2]) + rim_margin;
            if q[2] < min_z || q[2] > max_z {
                continue;
            }
            let ab = sub3(b, a);
            let l2 = dot3(ab, ab);
            let t = if l2 > 0.0 { (dot3(sub3(q, a), ab) / l2).clamp(0.0, 1.0) } else { 0.0 };
            let diff = [q[0] - (a[0] + t * ab[0]), q[1] - (a[1] + t * ab[1]), q[2] - (a[2] + t * ab[2])];
            if dot3(diff, diff) <= m2 {
                return None;
            }
        }
        Some((q, signed.abs()))
    }
}

/// Among the 64 largest triangles of a face, pick an interior point
/// farthest from its boundary (edges belonging to just one triangle).
pub(crate) fn deepest_point(tris: &[[[f64; 3]; 3]], chord: f64) -> Option<[f64; 3]> {
    let key = |p: [f64; 3]| p.map(f64::to_bits);
    let mut uses: std::collections::HashMap<([u64; 3], [u64; 3]), (usize, [f64; 3], [f64; 3])> = std::collections::HashMap::new();
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let (ka, kb) = (key(a), key(b));
            let e = if ka <= kb { (ka, kb) } else { (kb, ka) };
            uses.entry(e).or_insert((0, a, b)).0 += 1;
        }
    }
    let rim: Vec<([f64; 3], [f64; 3])> = uses.into_values().filter(|(n, ..)| *n == 1).map(|(_, a, b)| (a, b)).collect();
    let seg_dist = |p: [f64; 3], a: [f64; 3], b: [f64; 3]| {
        let ab = sub3(b, a);
        let l2 = dot3(ab, ab);
        let t = if l2 > 0.0 { (dot3(sub3(p, a), ab) / l2).clamp(0.0, 1.0) } else { 0.0 };
        norm3(sub3(p, [a[0] + t * ab[0], a[1] + t * ab[1], a[2] + t * ab[2]]))
    };
    let area = |t: &[[f64; 3]; 3]| norm3(cross3(sub3(t[1], t[0]), sub3(t[2], t[0])));
    let mut big: Vec<&[[f64; 3]; 3]> = tris.iter().collect();
    if big.len() > 64 {
        big.select_nth_unstable_by(63, |a, b| area(b).total_cmp(&area(a)));
        big.truncate(64);
    }
    let clearance = |c| (rim.iter().map(|&(a, b)| seg_dist(c, a, b)).fold(f64::INFINITY, f64::min), c);
    let best = big.iter().map(|t| clearance(std::array::from_fn(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.0))).max_by(|a, b| a.0.total_cmp(&b.0))?;
    // Prefer triangle interiors to edges, which can coincide with a seam.
    // On a thin annulus a centroid within one chord error of the rim can
    // lie inside the true circular hole. Try the middle of the strip too.
    if best.0 > chord {
        return Some(best.1);
    }
    big.into_iter()
        .flat_map(|t| (0..3).map(move |i| std::array::from_fn(|k| (t[i][k] + t[(i + 1) % 3][k]) * 0.5)))
        .map(clearance)
        .chain([best])
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pcurve_a_hair_short_of_its_edge_is_stretched_and_a_real_gap_is_not() {
        let line = b::Curve::Line { start: [0.0; 3], end: [1.0, 0.0, 0.0] };
        let edge = |interval: [f64; 2]| b::Edge { curve: line.clone(), nurbs: None, interval, vertices: [0, 1], tolerance: 1e-3, uses: Vec::new() };
        let at = |x: f64| Vertex { point: [x, 0.0, 0.0], tolerance: 1e-3 };
        let pc = |a: f64, b: f64| Curve2::Spline { knots: vec![a, a, 0.5 * (a + b), b, b], points: vec![[0.0; 2], [1.0; 2], [2.0; 2]] };
        let of = |a: f64, b: f64, e: [f64; 2], long: f64| on_interval(pc(a, b), &edge(e), &[at(0.0), at(long)]).interval();
        // Rounding, at any length.
        assert_eq!(of(3.0, 4.0, [3.0, 4.000_000_033_945_19], 500.0), Some([3.0, 4.000_000_033_945_19]));
        // 2e-3 of an edge 0.2 mm long: 0.5 um, inside a tolerance of 1.
        assert_eq!(of(3.985_32, 4.0, [3.985_32, 4.000_033_2], 0.23), Some([3.985_32, 4.000_033_2]));
        // The same share of a 20 mm edge is 45 um: left as it is, for the record to refuse.
        assert_eq!(of(3.985_32, 4.0, [3.985_32, 4.000_033_2], 20.0), Some([3.985_32, 4.0]));
        assert_eq!(of(0.0, 1.0, [0.0, 2.0], 1e-6), Some([0.0, 1.0]));
    }
}
