//! Many STEP slices verified against one Ink model (every instance of an assembly) as one graph
//! of jobs (`jobs::run_jobs`): each item's next step starts as soon as its own inputs are ready,
//! never waiting for the other items to reach it. An item runs:
//!
//! 1. `Prepare`: STEP sampling and probe collection.
//! 2. Wave 1, side by side: Ink's bounds and mass (of every target at once where the items
//!    share a model, else its own), its `ink mesh`, and one batched `ink eval` (+ the STEP BVH).
//! 3. `S2i`: exact STEP -> Ink projections, and wave 2's rays and points.
//! 4. Wave 2 (`Rays`): rays, Newton projection and bisection, the STEP side's reads of Ink's
//!    field riding along with the first projection.
//! 5. `Score`: exact Ink -> STEP refinement and the verdict.
//!
//! Each step reads only its own item's state, so the results are the same in any order.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use serde_json::Value;

use crate::brep_ops::{Mat4, mat_det3, mat_mul};
use crate::bvh::TriBvh;
use crate::ink_cli::{InkBoundsInfo, InkCtx, InkEvalResult, InkMassInfo, InkMesh, assembly_of, ink_bounds, ink_bounds_all, ink_eval, ink_mass_all, ink_mesh_stl};
use crate::jobs::run_jobs;
use crate::step_io::{ClosestPool, LoadedStep, StepReadError};

use super::VerifyOptions;
use super::prepare::{PreparedItem, Wave1In, mesh_res, prepare_item, step_diag};
use super::refine::{RayAndProjOut, Wave1Out, Wave2In, build_wave2_input, run_wave2_rays_and_proj};
use super::sampling::default_worker_budget;
use super::verdict::{ProtoWitness, score_item, verify_replica_from_witness};
use super::volume::{Volume, run_ink_mass_adaptive};

#[derive(Clone, Copy)]
enum Job {
    BoundsAll,
    MassAll,
    Prepare(usize),
    Bounds(usize),
    Mass(usize),
    Mesh(usize),
    Eval(usize),
    S2i(usize),
    Rays(usize),
    Score(usize),
    ReplicaMesh(usize),
    Replica(usize),
}

/// Wave 1's parts an item waits for: bounds, mass, mesh, eval.
const WAVE1: usize = 4;

type Slot<T> = Mutex<Option<T>>;

#[derive(Default)]
struct Item<'a> {
    prepared: Slot<PreparedItem<'a>>,
    w1_in: OnceLock<Wave1In>,
    bounds: Slot<Result<InkBoundsInfo, String>>,
    mass: Slot<Result<Volume, String>>,
    mesh: Slot<Result<InkMesh, String>>,
    eval: Slot<Result<Option<InkEvalResult>, String>>,
    bvh: Slot<TriBvh>,
    wave1_left: AtomicUsize,
    replica_left: AtomicUsize,
    wave1: OnceLock<Wave1Out>,
    s2i_dists: Slot<Vec<f64>>,
    w2_in: OnceLock<Wave2In>,
    rays: Slot<RayAndProjOut>,
    witness: OnceLock<ProtoWitness>,
    result: Slot<Result<Value, StepReadError>>,
}

fn is_proper_rigid_isometry(m: &Mat4) -> bool {
    if !m.iter().flatten().all(|v| v.is_finite()) {
        return false;
    }
    if m[0][3].abs() > 1e-9 || m[1][3].abs() > 1e-9 || m[2][3].abs() > 1e-9 || (m[3][3] - 1.0).abs() > 1e-9 {
        return false;
    }
    for i in 0..3 {
        for j in 0..3 {
            let dot = m[i][0] * m[j][0] + m[i][1] * m[j][1] + m[i][2] * m[j][2];
            let want = if i == j { 1.0 } else { 0.0 };
            if (dot - want).abs() > 1e-8 {
                return false;
            }
        }
    }
    (mat_det3(m) - 1.0).abs() <= 1e-8
}

/// If `b` shares the exact same prototype `Arc<Body>` pointers as `a` mapped by one common
/// proper rigid isometry `M` (`p_B = p_A * M`), return `Some(M)`.
fn rigid_replica_transform(a: &LoadedStep, b: &LoadedStep) -> Option<Mat4> {
    if a.bodies.is_empty() || a.bodies.len() != b.bodies.len() {
        return None;
    }
    for (ba, bb) in a.bodies.iter().zip(&b.bodies) {
        if !Arc::ptr_eq(&ba.body, &bb.body) {
            return None;
        }
    }
    let m = mat_mul(&a.bodies[0].to_proto, &b.bodies[0].from_proto);
    if !is_proper_rigid_isometry(&m) {
        return None;
    }
    for k in 1..a.bodies.len() {
        let mk = mat_mul(&a.bodies[k].to_proto, &b.bodies[k].from_proto);
        for r in 0..4 {
            for c in 0..4 {
                if (mk[r][c] - m[r][c]).abs() > 1e-8 {
                    return None;
                }
            }
        }
    }
    Some(m)
}

fn put<T>(slot: &Slot<T>, v: T) {
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
}

fn take<T>(slot: &Slot<T>) -> Option<T> {
    slot.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// One part of a wave done: the item's next step once it was the last.
fn done(left: &AtomicUsize, next: Job) -> Vec<Job> {
    if left.fetch_sub(1, Ordering::AcqRel) == 1 { vec![next] } else { Vec::new() }
}

/// Optional pre-fetched `ink bounds` and `ink mass` maps across all targets of an assembly
/// (computed in parallel with STEP readback so `verify_items` can start immediately).
pub struct PrefetchedInk {
    pub bounds: Option<HashMap<String, InkBoundsInfo>>,
    /// Sent when read: only an item's volume gate waits for it.
    pub mass: Mutex<Receiver<Option<HashMap<String, InkMassInfo>>>>,
}

/// Verifies each `(slice, options)` of `items` against `ink_path`, each item's directory under
/// `root` (`root` itself for one item). Results in item order.
pub(super) fn verify_items(
    ctx: &InkCtx,
    ink_path: &Path,
    items: &[(&LoadedStep, VerifyOptions)],
    root: &Path,
    t0: Instant,
    prefetched: Option<PrefetchedInk>,
) -> Vec<Result<Value, StepReadError>> {
    let n = items.len();
    // Exact closest-point refinements, measured side by side on per-thread copies of the bodies.
    let pool = ClosestPool::default();
    let dirs: Vec<PathBuf> = (0..n)
        .map(|i| {
            if n == 1 {
                return root.to_path_buf();
            }
            let d = root.join(format!("item_{i}"));
            let _ = fs::create_dir_all(&d);
            d
        })
        .collect();
    // Items of one model at one set of params, each a target: Ink's bounds and mass of every
    // target, read once for all.
    let shared = n > 1 && items.iter().all(|(_, o)| o.target.is_some() && o.mass_res_mm.is_none() && o.params == items[0].1.params);
    let params = &items[0].1.params;
    let pre_bounds: OnceLock<Option<HashMap<String, InkBoundsInfo>>> = OnceLock::new();
    let pre_mass: OnceLock<Option<HashMap<String, InkMassInfo>>> = OnceLock::new();
    let assembly = assembly_of(items.iter().filter_map(|(_, o)| o.target.as_deref()));
    let mut need_bounds_all = shared;
    let mut coming_mass = None;
    if shared && let Some(pf) = prefetched {
        if pf.bounds.is_some() {
            let _ = pre_bounds.set(pf.bounds);
            need_bounds_all = false;
        }
        coming_mass = Some(pf.mass);
    }

    // The biggest items first (by their STEP meshes), so the last to finish is a small one.
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(items[i].0.face_meshes.iter().map(|m| m.tris.len()).sum::<usize>()));

    // Detect rigid-isometry prototype replicas sharing exact `Arc<Body>` pointers (e.g. 260
    // repeated fasteners/bearings/brackets in CoreXY). Canonical items run the full 5-gate
    // pipeline and capture a `ProtoWitness`; replicas check all 5 gates against their own Ink
    // target with the rigidly mapped witness plus samples of their own Ink surface, falling back
    // to the full pipeline on ANY discrepancy.
    let mut replica_of: Vec<Option<(usize, Mat4)>> = vec![None; n];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); n];
    if n > 1 {
        #[derive(Hash, PartialEq, Eq)]
        struct GroupKey {
            tol_bits: u64,
            vol_tol_bits: u64,
            samples: usize,
            per_face_min: usize,
            mesh_res_bits: Option<u64>,
            mass_res_bits: Option<u64>,
            require_analytic: bool,
            allow_untessellated: bool,
            seed: u64,
            params: Vec<String>,
            body_ptrs: Vec<usize>,
        }
        let mut groups: HashMap<GroupKey, Vec<usize>> = HashMap::new();
        for &i in &order {
            let (step, opts) = &items[i];
            if opts.freeform || opts.target.is_none() || step.bodies.is_empty() {
                continue;
            }
            let key = GroupKey {
                tol_bits: opts.tol_mm.to_bits(),
                vol_tol_bits: opts.vol_tol_pct.to_bits(),
                samples: opts.samples,
                per_face_min: opts.per_face_min,
                mesh_res_bits: opts.mesh_res_mm.map(f64::to_bits),
                mass_res_bits: opts.mass_res_mm.map(f64::to_bits),
                require_analytic: opts.require_analytic,
                allow_untessellated: opts.allow_untessellated,
                seed: opts.seed,
                params: opts.params.clone(),
                body_ptrs: step.bodies.iter().map(|b| Arc::as_ptr(&b.body) as usize).collect(),
            };
            let canon_list = groups.entry(key).or_default();
            let mut matched = None;
            for &ci in canon_list.iter() {
                if let Some(m) = rigid_replica_transform(items[ci].0, step) {
                    matched = Some((ci, m));
                    break;
                }
            }
            if let Some((ci, m)) = matched {
                replica_of[i] = Some((ci, m));
                dependents[ci].push(i);
            } else {
                canon_list.push(i);
            }
        }
    }

    let state: Vec<Item<'_>> = (0..n).map(|_| Item::default()).collect();
    // Each replica waits on: canonical finished (1) + its own `ReplicaMesh` (1) + any pending
    // `BoundsAll`/`MassAll` jobs.
    let pending_shared = usize::from(need_bounds_all) + usize::from(shared);
    let replica_deps = 2 + pending_shared;
    let canon_deps = WAVE1 - (if shared { 2 - pending_shared } else { 0 });
    for (i, it) in state.iter().enumerate() {
        if replica_of[i].is_some() {
            it.replica_left.store(replica_deps, Ordering::Relaxed);
        } else {
            it.wave1_left.store(canon_deps, Ordering::Relaxed);
        }
    }

    let mut first = Vec::new();
    if need_bounds_all {
        first.push(Job::BoundsAll);
    }
    if shared {
        first.push(Job::MassAll);
    }
    first.extend(order.iter().copied().filter(|&i| replica_of[i].is_none()).map(Job::Prepare));
    // Queue replica Ink-surface meshes behind canonical `Prepare` jobs so canonicals start first,
    // while idle workers pre-mesh replicas instead of waiting for canonical `Score`.
    first.extend(order.into_iter().filter(|&i| replica_of[i].is_some()).map(Job::ReplicaMesh));

    // A shared wave 1 read (every target's bounds or mass) is done: each item's next job.
    let shared_done = || -> Vec<Job> {
        state
            .iter()
            .enumerate()
            .flat_map(|(i, it)| match replica_of[i] {
                Some(_) => done(&it.replica_left, Job::Replica(i)),
                None => done(&it.wave1_left, Job::S2i(i)),
            })
            .collect()
    };
    // Canonical item `i` has its result (or failed): each of its replicas' next job.
    let release_replicas = |i: usize| -> Vec<Job> { dependents[i].iter().flat_map(|&dep| done(&state[dep].replica_left, Job::Replica(dep))).collect() };

    run_jobs(default_worker_budget(), first, |job| match job {
        // The bounds and mass of every target: each item's part of wave 1, once read.
        Job::BoundsAll => {
            let _ = pre_bounds.set(ink_bounds_all(ctx, ink_path, assembly, params).ok());
            shared_done()
        }
        Job::MassAll => {
            let coming = coming_mass.as_ref().and_then(|m| m.lock().unwrap_or_else(|e| e.into_inner()).recv().ok().flatten());
            let _ = pre_mass.set(coming.or_else(|| ink_mass_all(ctx, ink_path, assembly, params).ok()));
            shared_done()
        }
        Job::Prepare(i) => {
            let (step, opts) = &items[i];
            let (prep, w1_in) = prepare_item(step, opts, dirs[i].clone(), &pool);
            put(&state[i].prepared, prep);
            let _ = state[i].w1_in.set(w1_in);
            let mut next = vec![Job::Mesh(i), Job::Eval(i)];
            if !shared {
                next.extend([Job::Bounds(i), Job::Mass(i)]);
            }
            next
        }
        Job::Bounds(i) => {
            let p = &state[i].w1_in.get().expect("prepared");
            put(&state[i].bounds, ink_bounds(ctx, ink_path, p.opts.target.as_deref(), &p.opts.params));
            done(&state[i].wave1_left, Job::S2i(i))
        }
        Job::Mass(i) => {
            let p = &state[i].w1_in.get().expect("prepared");
            put(&state[i].mass, run_ink_mass_adaptive(ctx, ink_path, p.step_volume_mm3, p.diag, &p.opts, None));
            done(&state[i].wave1_left, Job::S2i(i))
        }
        Job::Mesh(i) => {
            let p = &state[i].w1_in.get().expect("prepared");
            let stl = p.item_dir.join("ink_mesh.stl");
            put(&state[i].mesh, ink_mesh_stl(ctx, ink_path, &stl, Some(p.auto_res), p.opts.target.as_deref(), &p.opts.params));
            done(&state[i].wave1_left, Job::S2i(i))
        }
        Job::Eval(i) => {
            let p = &state[i].w1_in.get().expect("prepared");
            let ev = if p.batch_pts.is_empty() {
                Ok(None)
            } else {
                ink_eval(ctx, ink_path, &p.batch_pts, &p.item_dir, "verify_batch", p.opts.target.as_deref(), &p.opts.params).map(Some)
            };
            put(&state[i].eval, ev);
            put(&state[i].bvh, TriBvh::build(p.all_step_tris.clone()));
            done(&state[i].wave1_left, Job::S2i(i))
        }
        Job::S2i(i) => {
            let it = &state[i];
            let p = it.w1_in.get().expect("prepared");
            let target = p.opts.target.as_deref();
            // Shared: each target's own from the reads of all of them, else its own read.
            let b_info = take(&it.bounds).unwrap_or_else(|| match pre_bounds.get().and_then(Option::as_ref).and_then(|m| target.and_then(|t| m.get(t).cloned())) {
                Some(v) => Ok(v),
                None => ink_bounds(ctx, ink_path, target, &p.opts.params),
            });
            let m_info = take(&it.mass).unwrap_or_else(|| {
                let cached = pre_mass.get().and_then(Option::as_ref).and_then(|m| target.and_then(|t| m.get(t).cloned()));
                run_ink_mass_adaptive(ctx, ink_path, p.step_volume_mm3, p.diag, &p.opts, cached)
            });
            let mesh = take(&it.mesh).expect("wave 1 mesh");
            let wave1 = Wave1Out { b_info, m_info, mesh, batch_ev: take(&it.eval).expect("wave 1 eval"), bvh: Arc::new(take(&it.bvh).expect("wave 1 bvh")) };
            let wave1 = it.wave1.get_or_init(|| wave1);
            let mut guard = it.prepared.lock().unwrap_or_else(|e| e.into_inner());
            let prepared = guard.as_mut().expect("prepared");
            match build_wave2_input(ctx, ink_path, prepared, wave1, &pool) {
                Ok((dists, w2_in)) => {
                    put(&it.s2i_dists, dists);
                    let _ = it.w2_in.set(w2_in);
                    vec![Job::Rays(i)]
                }
                Err(e) => {
                    put(&it.result, Err(StepReadError::Failed(e)));
                    release_replicas(i)
                }
            }
        }
        Job::Rays(i) => {
            let it = &state[i];
            let w2 = it.w2_in.get().expect("wave 2 input");
            let wave1 = it.wave1.get().expect("wave 1");
            put(&it.rays, run_wave2_rays_and_proj(ctx, ink_path, w2, &wave1.bvh, wave1.mesh.as_ref().unwrap()));
            vec![Job::Score(i)]
        }
        Job::Score(i) => {
            let it = &state[i];
            let mut prepared = take(&it.prepared).expect("prepared");
            let mut dists = take(&it.s2i_dists).expect("s2i distances");
            let capture = !dependents[i].is_empty();
            let res = score_item(
                ctx,
                ink_path,
                &mut prepared,
                it.wave1.get().expect("wave 1"),
                it.w2_in.get().expect("wave 2 input"),
                &mut dists,
                take(&it.rays).expect("wave 2 rays"),
                &pool,
                t0,
                capture,
            );
            match res {
                Ok((val, witness)) => {
                    if let Some(w) = witness {
                        let _ = it.witness.set(w);
                    }
                    put(&it.result, Ok(val));
                }
                Err(e) => put(&it.result, Err(e)),
            }
            release_replicas(i)
        }
        Job::ReplicaMesh(j) => {
            let (step_b, opts_b) = &items[j];
            let diag = step_diag(step_b);
            let auto_res = mesh_res(opts_b, diag);
            let own_tris = ink_mesh_stl(ctx, ink_path, &dirs[j].join("replica_mesh.stl"), Some(auto_res), opts_b.target.as_deref(), &opts_b.params);
            put(&state[j].mesh, own_tris);
            done(&state[j].replica_left, Job::Replica(j))
        }
        Job::Replica(j) => {
            let (canon_i, m) = replica_of[j].expect("replica");
            let (step_b, opts_b) = &items[j];
            let diag = step_diag(step_b);
            let auto_res = mesh_res(opts_b, diag);
            let own_tris =
                take(&state[j].mesh).unwrap_or_else(|| ink_mesh_stl(ctx, ink_path, &dirs[j].join("replica_mesh.stl"), Some(auto_res), opts_b.target.as_deref(), &opts_b.params));
            let fast_ok = if let Some(witness) = state[canon_i].witness.get() {
                let target = opts_b.target.as_deref();
                let b_info = match pre_bounds.get().and_then(Option::as_ref).and_then(|map| target.and_then(|t| map.get(t).cloned())) {
                    Some(v) => Ok(v),
                    None => ink_bounds(ctx, ink_path, target, &opts_b.params),
                };
                let cached_mass = pre_mass.get().and_then(Option::as_ref).and_then(|map| target.and_then(|t| map.get(t).cloned()));
                let m_info = run_ink_mass_adaptive(ctx, ink_path, step_b.volume_mm3, diag, opts_b, cached_mass);
                if let (Ok(b_info), Ok(m_info), Ok(own)) = (b_info, m_info, own_tris.as_ref()) {
                    verify_replica_from_witness(
                        ctx,
                        ink_path,
                        step_b,
                        opts_b,
                        &dirs[j],
                        witness,
                        &m,
                        &b_info,
                        &m_info,
                        own,
                        auto_res,
                        items[canon_i].1.target.as_deref(),
                        &pool,
                        t0,
                    )
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(report) = fast_ok {
                put(&state[j].result, Ok(report));
                Vec::new()
            } else {
                // Any discrepancy or canonical failure: run full independent verification for B,
                // reusing `own_tris` if it already succeeded so B never meshes twice.
                let reuse_mesh = own_tris.is_ok();
                if reuse_mesh {
                    put(&state[j].mesh, own_tris);
                }
                let need = if shared { WAVE1 - 2 } else { WAVE1 } - usize::from(reuse_mesh);
                state[j].wave1_left.store(need, Ordering::Release);
                if reuse_mesh {
                    let (step, opts) = &items[j];
                    let (prep, w1_in) = prepare_item(step, opts, dirs[j].clone(), &pool);
                    put(&state[j].prepared, prep);
                    let _ = state[j].w1_in.set(w1_in);
                    let mut next = vec![Job::Eval(j)];
                    if !shared {
                        next.extend([Job::Bounds(j), Job::Mass(j)]);
                    }
                    next
                } else {
                    vec![Job::Prepare(j)]
                }
            }
        }
    });
    state.into_iter().map(|it| take(&it.result).unwrap_or_else(|| Err(StepReadError::Failed("verification did not finish".into())))).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use crate::export::{ExportOptions, export_step};
    use crate::ink_cli::InkCtx;
    use crate::step_io::{LoadedStep, StepReadError, read_step};
    use crate::verify::{TempDir, VerifyOptions, verify_many_loaded_step_ink};

    const PLATE_SRC: &str = r#"(import "std")
(body plate
  (shape (subtract (extrude-z (rounded-rect-2d 20 14 2) 0 4)
                   (extrude-z (circle-2d 2.5) -1 5))))
(assembly root
  (instance p0 plate (at (move 0 0 0)))
  (instance p1 plate (at (move 30 0 0) (rot-z 90)))
  (instance p2 plate (at (move 0 30 0) (rot-z 180)))
  (instance p3 plate (at (move 30 30 0) (rot-x 90))))
"#;

    /// The wires of a `(wiring ...)` are drawn by Ink alone: an export of what they join says it has none.
    #[test]
    fn an_export_says_whose_wires_it_leaves_out() {
        let dir = TempDir::new("ink-step-wires-").unwrap();
        let ink = dir.path.join("wired.ink");
        let post = |name: &str, x: &str, turn: &str| format!("(body {name} (shape (box-bounds {x} -8 8 -8 8)) (port p (at (rot-y {turn})) (pins a)))");
        let unit = "(assembly unit (instance l left) (instance r right (at (move 100 0 0))) (wiring loom (wire one l/p r/p (wire-make 1 6 9 105 300) (length 140))))";
        std::fs::write(&ink, format!("(import \"std\") {} {} {unit} (assembly root (instance u unit))", post("left", "-8 0", "90"), post("right", "0 8", "-90"))).unwrap();
        let made = export_step(&ink, &dir.path.join("wired.step"), &ExportOptions { schema: "AP242DIS".into(), no_verify: true, ..ExportOptions::default() });
        assert!(made["ok"] == true && made["verification_note"].as_str().is_some_and(|n| n.contains("Not in this STEP: the wires of root/u/loom.")), "{made}");
    }

    /// Export four placements of one plate (one shared STEP prototype), then verify each
    /// instance's STEP against `edit(PLATE_SRC)`'s instance of the same name.
    fn verify_plates_against(edit: impl Fn(&str) -> String) -> Vec<Result<Value, StepReadError>> {
        verify_against(PLATE_SRC, &["root/p0", "root/p1", "root/p2", "root/p3"], edit)
    }

    fn verify_against(src: &str, names: &[&str], edit: impl Fn(&str) -> String) -> Vec<Result<Value, StepReadError>> {
        let dir = TempDir::new("ink-step-replica-soundness-").unwrap();
        let good_ink = dir.path.join("good.ink");
        let out_step = dir.path.join("good.step");
        std::fs::write(&good_ink, src).unwrap();
        let opts = ExportOptions { schema: "AP242DIS".into(), ..ExportOptions::default() };
        let exp = export_step(&good_ink, &out_step, &opts);
        assert_eq!(exp["ok"], true, "export failed: {exp}");
        assert_eq!(exp["verified"], true, "export not verified: {exp}");

        let edited_ink = dir.path.join("edited.ink");
        std::fs::write(&edited_ink, edit(src)).unwrap();
        let loaded = read_step(&out_step, None, 0.005).unwrap();
        assert_eq!(loaded.bodies.len(), names.len());
        let slices: Vec<LoadedStep> = (0..names.len()).map(|i| loaded.slice_solids(i..i + 1)).collect();
        let items: Vec<(&LoadedStep, VerifyOptions)> =
            slices.iter().zip(names).map(|(s, t)| (s, VerifyOptions { target: Some(t.to_string()), tol_mm: 0.05, require_analytic: true, ..VerifyOptions::default() })).collect();
        verify_many_loaded_step_ink(&InkCtx::default(), &edited_ink, &items)
    }

    fn oks(results: &[Result<Value, StepReadError>]) -> Vec<bool> {
        results.iter().map(|r| r.as_ref().ok().and_then(|v| v["ok"].as_bool()).unwrap_or(false)).collect()
    }

    #[test]
    fn replica_verification_passes_identical_and_catches_shifted_instance() {
        let results = verify_plates_against(|s| s.replace("(move 0 30 0)", "(move 0.5 30 0)"));
        assert_eq!(oks(&results), vec![true, true, false, true], "replica verifier must pass p0/p1/p3 and reject shifted p2: {results:?}");
    }

    /// A replica whose Ink gains boundary its shared STEP prototype lacks, away from every
    /// point of the canonical's witness: an internal void (0.4% of the volume, under the 0.5%
    /// gate) and a loose sphere floating in the bore. Only Ink->STEP samples of the replica's own
    /// surface see either.
    #[test]
    fn replica_verification_samples_the_replicas_own_ink_surface() {
        const EXTRA: &str = r#"(body plate-void
  (shape (subtract (subtract (extrude-z (rounded-rect-2d 20 14 2) 0 4)
                             (extrude-z (circle-2d 2.5) -1 5))
                   (move (sphere 1) 6 0 2))))
(body plate-island
  (shape (min (subtract (extrude-z (rounded-rect-2d 20 14 2) 0 4)
                        (extrude-z (circle-2d 2.5) -1 5))
              (move (sphere 0.8) 0 0 2))))
"#;
        let results = verify_plates_against(|s| {
            s.replace("(assembly root", &format!("{EXTRA}(assembly root"))
                .replace("(instance p2 plate ", "(instance p2 plate-void ")
                .replace("(instance p3 plate ", "(instance p3 plate-island ")
        });
        assert_eq!(oks(&results), vec![true, true, false, false], "replica verifier must reject the voided p2 and the islanded p3: {results:?}");
        let p1 = results[1].as_ref().unwrap();
        assert_eq!(p1["replica_of"], "root/p0", "p1 must pass through the replica path: {p1}");
    }

    /// A file exported before one of two copies was given a ball on a thin neck. It has as many solids as before, and as
    /// good as the same volume, it touches the old surface nowhere it is read, and stands within the old bounds among
    /// bosses finer than Ink's mesh, where both copies may miss features: only the copy's own rays meet it.
    #[test]
    fn a_copy_is_looked_over_from_outside_as_the_first_was() {
        let bosses: String = (0..25).map(|k| format!("(move (cylinder-z 0.25 1.5) {} {} 2.75)", 12 * (k % 5) - 24, 12 * (k / 5) - 24)).collect();
        let src = format!(
            "(import \"std\")\n(def plate (min (box 80 80 4) (move (box 4 4 10) 38 38 5) {bosses}))\n(body p (shape plate))\n(body more (shape (min plate (move (sphere 0.4) 6.6667 6.6667 2.9) (move (cylinder-z 0.04 1.2) 6.6667 6.6667 2.4))))\n\
             (assembly root (instance a p) (instance b p (at (move 100 0 0))))"
        );
        let names = ["root/a", "root/b"];
        let same = verify_against(&src, &names, |s| s.to_owned());
        assert_eq!(oks(&same), [true, true], "{same:?}");
        let [a, b] = [0, 1].map(|i| &same[i].as_ref().unwrap()["surface"]["ink_to_step"]);
        assert_eq!(same[1].as_ref().unwrap()["replica_of"], "root/a");
        // Its report is of its own surface: as many samples, the rays' among them.
        assert!(a["samples"] == b["samples"] && b["samples"].as_u64().unwrap() > 2500, "{a} {b}");
        let changed = verify_against(&src, &names, |s| s.replace("(instance b p", "(instance b more"));
        assert_eq!(oks(&changed), [true, false], "{changed:?}");
        let b = changed[1].as_ref().unwrap();
        assert!(b["target"] == "root/b" && b["reasons"].to_string().contains("Ink->STEP max distance"), "{b}");
    }
}
