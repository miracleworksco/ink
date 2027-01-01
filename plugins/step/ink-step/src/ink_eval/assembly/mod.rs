//! Assemblies and export targets: instance trees, placements and mirrored prototypes,
//! and the scene each `--target` exports.

mod clauses;
mod drive;

use super::*;
use crate::math::sub3;

impl SceneProduct {
    pub(super) fn placed(name: String, child: usize, world: Mat4, instance: String) -> Self {
        Self { name, origin: String::new(), bodies: vec![], keep: None, children: vec![(child, world, instance)], provenance: vec![], pmi: ProductPmi::default() }
    }
}

impl EvaluatedBody {
    /// `body` as the store has it, named as this export names it.
    pub(super) fn kept(name: String, key: u128, body: KeptBody) -> Self {
        let solid = SolidVal::of(vec![], body.provenance.clone(), body.threads.iter().map(|t| t.0.clone()).collect());
        let frames = body.frames.iter().map(|(name, at)| (name.clone(), *at)).collect();
        Self { name, solid, color: body.color, frames, pmi: body.pmi.clone(), keep: Some(Keep { key, body: Arc::new(body) }) }
    }

    /// What it was built from, for `Keep`; not one whose `opening-2d` calls the check must see.
    pub(super) fn keep_under(&mut self, key: Option<u128>) {
        if self.keep.is_some() || self.solid.provenance.iter().any(|p| p == "opening-2d") {
            return;
        }
        self.keep = key.map(|key| {
            let body = KeptBody {
                color: self.color,
                frames: self.frames.iter().map(|(name, at)| (name.clone(), *at)).collect(),
                pmi: self.pmi.clone(),
                provenance: self.solid.provenance.clone(),
                threads: self.solid.threads.iter().map(|t| (t.clone(), t.source_file.clone())).collect(),
                solids: [None, None],
            };
            Keep { key, body: Arc::new(body) }
        });
    }

    /// Whether it came from the store without its solids of this hand.
    pub(super) fn lacks(&self, mirrored: bool) -> bool {
        self.solid.bodies.is_empty() && self.keep.as_ref().is_some_and(|k| k.body.solids[usize::from(mirrored)].is_none())
    }

    /// STEP assemblies use right-handed placements. Reflect the prototype
    /// itself once for every left-handed use of a given body.
    pub(super) fn product(&self, origin: String, reflection: Option<&Mat4>) -> Result<SceneProduct, EvalError> {
        let name = if reflection.is_some() { format!("{}_mirrored", self.name) } else { self.name.clone() };
        let mut bodies = Vec::new();
        let keep = self.keep.clone().map(|keep| (keep, reflection.is_some()));
        if let Some((keep, mirrored)) = &keep
            && self.solid.bodies.is_empty()
        {
            let solids = keep.body.solids[usize::from(*mirrored)].as_ref().ok_or_else(|| EvalError::Runtime(format!("'{name}' is not kept in this hand")))?;
            let label = |i| if solids.len() == 1 { name.clone() } else { format!("{name}_{i}") };
            bodies.extend(solids.iter().enumerate().map(|(i, rec)| (label(i), Shape::Kept(Arc::clone(rec)), self.color)));
        }
        for (i, b) in self.solid.bodies.iter().enumerate() {
            let label = if self.solid.bodies.len() == 1 { name.clone() } else { format!("{name}_{i}") };
            let body = if let Some(matrix) = reflection {
                let copy = b.copy().map_err(|e| EvalError::Runtime(e.to_string()))?;
                copy.transform(matrix).map_err(|e| EvalError::Runtime(e.to_string()))?;
                Rc::new(copy)
            } else {
                Rc::clone(b)
            };
            bodies.push((label, Shape::Built(body), self.color));
        }
        Ok(SceneProduct { origin, name, bodies, keep, children: vec![], provenance: self.solid.provenance.clone(), pmi: self.pmi.clone() })
    }
}

impl InkEvaluator {
    pub(super) fn build_single_body_scene(&self, eb: EvaluatedBody) -> Result<ExportScene, EvalError> {
        let mut bodies = Vec::new();
        for (i, b) in eb.solid.bodies.into_iter().enumerate() {
            let bname = if i == 0 { eb.name.clone() } else { format!("{}_{i}", eb.name) };
            bodies.push((bname, Shape::Built(b), eb.color));
        }
        Ok(ExportScene {
            root_name: eb.name.clone(),
            is_assembly: false,
            products: vec![SceneProduct { origin: String::new(), name: eb.name, bodies, keep: None, children: vec![], provenance: eb.solid.provenance.clone(), pmi: eb.pmi }],
            root_idx: 0,
            instance_targets: vec![],
            provenance: eb.solid.provenance,
            threads: eb.solid.threads,
            loaded_files: self.loaded_files.clone(),
            target: None,
            openings: self.opening_calls(),
        })
    }
}

pub(super) fn resolve_target(ev: &mut InkEvaluator, env: &Env, default_asm: Option<&str>, asked: &str) -> Result<String, EvalError> {
    match ev.lookup(env, asked) {
        Some(Val::AssemblyDef(_) | Val::BodyDef(_)) => return Ok(asked.to_string()),
        Some(Val::Opaque(r)) => return Err(opaque_error(r)),
        _ if asked.contains('/') => return Ok(asked.to_string()),
        _ => {}
    }
    let is_part = |v: Option<&Val>| matches!(v, Some(Val::BodyDef(_) | Val::AssemblyDef(_)));
    let mut names: Vec<_> = env.bindings.iter().map(|(name, _)| name).collect();
    names.sort();
    let mut found = Vec::new();
    let mut known = Vec::new();
    for k in &names {
        match env.bindings.get(k) {
            Some(Val::Module(m)) => {
                if is_part(m.bindings.get(asked).map(|v| ev.force(v.clone())).as_ref()) {
                    found.push(format!("{k}.{asked}"));
                }
                let mut inner: Vec<_> = m.bindings.iter().filter(|(_, v)| is_part(Some(v))).map(|(n, _)| n).collect();
                inner.sort();
                known.extend(inner.into_iter().map(|n| format!("{k}.{n}")));
            }
            v if is_part(v) => known.push((*k).to_owned()),
            _ => {}
        }
    }
    if let Some(an) = default_asm {
        if let Some(Val::AssemblyDef(ad)) = env.get(an) {
            for clause in &ad.clauses {
                if let SExpr::List(items) = clause {
                    if let [SExpr::Sym(h), SExpr::Sym(inst), ..] = items.as_slice() {
                        if h == "instance" {
                            if inst == asked {
                                found.push(format!("{an}/{asked}"));
                            }
                            known.push(format!("{an}/{inst}"));
                        }
                    }
                }
            }
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => {
            let shown: Vec<&str> = known.iter().take(40).map(String::as_str).collect();
            Err(EvalError::Runtime(format!(
                "target '{asked}' not found: no body, assembly or instance has that name. Targets: {}{}",
                shown.join(", "),
                if known.len() > shown.len() { ", ..." } else { "" }
            )))
        }
        _ => Err(EvalError::Runtime(format!("target '{asked}' is ambiguous: {}; name one", found.join(", ")))),
    }
}

/// Split an Ink placement `local` (in a parent whose STEP product is reflected by `s` when
/// `parent_mirrored`) into `(child_mirrored, right_handed_placement)`.
pub(super) fn split_handedness(local: &Mat4, parent_mirrored: bool, s: &Mat4) -> (bool, Mat4) {
    let eff = if parent_mirrored { ops::mat_mul(local, s) } else { *local };
    let child_mirrored = ops::mat_det3(&eff) < 0.0;
    let placement = if child_mirrored { ops::mat_mul(s, &eff) } else { eff };
    (child_mirrored, placement)
}

/// std's `(right-handed F)`: the right-handed frame with F's origin, x and z (x made square
/// to z, y = z × x), for mounting un-mirrored parts on a frame a mirror reflected.
pub(super) fn right_handed_frame(m: &Mat4) -> Result<Mat4, EvalError> {
    let zr = [m[2][0], m[2][1], m[2][2]];
    let xr = [m[0][0], m[0][1], m[0][2]];
    let zl = norm3(zr);
    if !(zl > 1e-12) {
        return Err(EvalError::Runtime("right-handed: frame z axis is degenerate".into()));
    }
    let z = [zr[0] / zl, zr[1] / zl, zr[2] / zl];
    let xp = sub3(xr, scale3(z, dot3(xr, z)));
    let xl = norm3(xp);
    if !(xl > 1e-12) {
        return Err(EvalError::Runtime("right-handed: frame x is along z".into()));
    }
    let x = [xp[0] / xl, xp[1] / xl, xp[2] / xl];
    let y = cross3(z, x);
    Ok([[x[0], x[1], x[2], 0.0], [y[0], y[1], y[2], 0.0], [z[0], z[1], z[2], 0.0], [m[3][0], m[3][1], m[3][2], 1.0]])
}
