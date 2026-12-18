use super::OpenCtx;
use super::bodies::{Source, dummy_tape};
use super::cache::{self, Fitted, Keyed};
use super::cells::Made;
use super::program::{self, Program};
use crate::compiled::{Changing, Step};
use crate::grids::Grid;
use crate::shapes::{NATIVE_VARIANTS, Part};
use ink::grid::GridData;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

pub(super) struct LoweredParts {
    pub(super) parts: Vec<Part>,
    pub(super) grids: Arc<Vec<Grid>>,
    pub(super) cut_variants: Vec<u32>,
    pub(super) keys: cache::BodyKeys,
}

pub(super) fn lower_parts(
    bodies: &mut [Source],
    fitted: &[Option<Arc<Fitted>>],
    fit_keys: &[Option<cache::Key>],
    made_of: &[Option<Arc<Made>>],
    mut body_keys: Vec<Option<(cache::Key, bool)>>,
    cx: &OpenCtx,
) -> Result<LoweredParts, String> {
    let mut grids: Vec<Arc<GridData>> = Vec::new();
    let mut grid_list: Vec<Grid> = Vec::new();
    let mut pending = Vec::new();
    let mut seen_fitted_refused: std::collections::HashSet<*const Fitted> = std::collections::HashSet::new();
    for (k, m) in made_of.iter().enumerate() {
        cx.check()?;
        let Some(m) = m else {
            let b = &bodies[k];
            let refused = match fitted[k].as_deref() {
                Some(f @ Fitted::Fitted { formulas: Some(r), .. }) => seen_fitted_refused.insert(f as *const Fitted).then_some(r),
                _ => None,
            };
            if matches!(fitted[k].as_deref(), Some(Fitted::Fitted { .. })) && (refused.is_some() || !b.paint.is_empty()) {
                let paint = (!b.paint.is_empty()).then(|| {
                    let left: Vec<(usize, Program)> = b.paint.iter().map(|(c, t)| (*c, renamed(&Program::from_tape(t, &cx.all), &file_grids(&t.grids, &mut grids)))).collect();
                    let (p, roots) = merge(&left);
                    (steps(&p), roots)
                });
                let (shape, own) = match refused {
                    Some(r) => (steps(&r.whole), r.own.iter().map(steps).collect()),
                    None => (steps(&Program { code: vec![program::Node { op: 0, a: 0, b: 0, c: 0, v: 1.0 }] }), Vec::new()),
                };
                pending.push((k, shape, own, paint, Vec::new(), refused.map_or_else(Vec::new, |r| r.sets.clone())));
            }
            continue;
        };
        let map = file_grids(&m.grids, &mut grids);
        let shape = steps(&renamed(&m.whole, &map));
        let named: HashMap<u64, u32> = m.own.iter().enumerate().map(|(j, o)| (o.0, j as u32 + 1)).collect();
        let own: Vec<Vec<Step>> = m.own.iter().map(|o| if map.is_empty() { steps(&o.1) } else { steps(&renamed(&o.1, &map)) }).collect();
        let paint = m.paint.as_ref().map(|channels| {
            let left: Vec<(usize, Program)> = channels.iter().map(|(c, p, g)| (*c, renamed(p, &file_grids(g, &mut grids)))).collect();
            let (p, roots) = merge(&left);
            (steps(&p), roots)
        });
        let windows: Vec<Vec<_>> =
            m.leaves.iter().map(|w| w.iter().map(|l| (l.lo, l.hi, l.slope, l.mask, l.hash.and_then(|h| named.get(&h).copied()).unwrap_or(0))).collect()).collect();
        pending.push((k, shape, own, paint, windows, m.sets.clone()));
    }
    for g in &grids {
        let d = g.dims();
        grid_list.push(Grid::new(g.origin(), g.h(), [d[0] as u32, d[1] as u32, d[2] as u32], g.values().to_vec()));
    }
    let grid_list = Arc::new(grid_list);
    let (mut parts, paints): (Vec<Part>, Vec<_>) = pending
        .into_par_iter()
        .map(|(k, shape, own, paint, windows, sets)| {
            let read = |code| {
                cx.check()?;
                Changing::read(code, grid_list.clone())
            };
            let b = &bodies[k];
            let lo = b.lo.map(|v| v as f32);
            let hi = b.hi.map(|v| v as f32);
            let formula = read(shape)?;
            let paint = paint.map(|(p, roots)| read(p).map(|f| (f, roots, lo, hi, steps(&Program::from_tape(&b.tape, &cx.all))))).transpose()?;
            let own = own.into_par_iter().map(read).collect::<Result<Vec<_>, _>>()?;
            let named = windows.iter().map(|w| w.iter().map(|l| l.4).collect()).collect();
            let windows = windows.into_iter().map(|w| w.into_iter().map(|l| (l.0.map(|v| v as f32), l.1.map(|v| v as f32), l.2 as f32, l.3)).collect()).collect();
            Ok((Part { body: k as u32, name: b.name.clone(), lo, hi, formula, paint: None, own, named, windows, sets }, paint))
        })
        .collect::<Result<Vec<_>, String>>()?
        .into_iter()
        .unzip();
    cx.phase.mark("parts");
    let has_paint: Vec<bool> = bodies.iter().map(|b| !b.paint.is_empty()).collect();
    // All shape and paint tapes have now been lowered into `parts`/`paints`; drop them before
    // `paints_kept` allocates paint split trees so peak RSS stays bounded.
    let dummy = dummy_tape();
    for b in bodies.iter_mut() {
        b.tape = dummy.clone();
        b.paint.clear();
        b.paint.shrink_to_fit();
    }
    crate::load::release_freed();
    let (painted, paint_keys) = crate::paint::paints_kept(paints, cx.cache.zip(cx.generation));
    for (p, q) in parts.iter_mut().zip(painted) {
        p.paint = q;
    }
    cx.phase.mark("paint");
    let cut_variants = limit_variants(&mut parts, cx.o.own);
    cx.phase.mark("variants");
    let paint_key: HashMap<u32, Option<cache::Key>> = parts.iter().zip(paint_keys).filter(|(p, _)| p.paint.is_some()).map(|(p, k)| (p.body, k)).collect();
    for (k, &painted_body) in has_paint.iter().enumerate() {
        let (Some(Fitted::Fitted { refused, .. }), Some(key)) = (fitted[k].as_deref(), fit_keys[k]) else {
            continue;
        };
        body_keys[k] = match (!painted_body, paint_key.get(&(k as u32))) {
            (true, _) => Some((key, *refused == 0)),
            (false, Some(Some(paint))) => Some((Keyed::new("fitted-painted").bytes(&key).bytes(paint).done(), false)),
            (false, _) => None,
        };
    }
    let keys = cache::BodyKeys::of(body_keys, |h| {
        h.f64(cx.t0).f64(cx.t1).u64(cx.o.own as u64).f64(cx.o.grid).u64(cx.windows as u64);
        for &c in &cut_variants {
            h.u64(c as u64);
        }
        for p in &parts {
            h.bytes(p.name.as_bytes());
        }
    });
    Ok(LoweredParts { parts, grids: grid_list, cut_variants, keys })
}

/// Cut each part to its `NATIVE_VARIANTS` most used variants where the model
/// then upgrades to native shaders, and where the boxes of the variants cut
/// fall back on a whole formula one shader holds. Elsewhere boxes keep their
/// variants, and the interpreter runs those past the native ones
/// (`Moving::interpreted`): on a 1,155-body robot a saddle mount's boxes fell back
/// from variants of 300-680 steps onto a whole of 5,963, past what a shader
/// holds, which took every formula of the robot onto the interpreter. The
/// bodies cut.
pub(super) fn limit_variants(parts: &mut [Part], own: usize) -> Vec<u32> {
    if own != usize::MAX || !crate::shapes::can_speed_up(parts.iter().flat_map(|p| std::iter::once(&p.formula).chain(p.own.iter().take(NATIVE_VARIANTS)))) {
        return Vec::new();
    }
    let mut cut = Vec::new();
    for p in parts.iter_mut().filter(|p| p.own.len() > NATIVE_VARIANTS && p.formula.emitted_steps() <= crate::shapes::SHADER_STEPS) {
        p.own.truncate(NATIVE_VARIANTS);
        for j in p.named.iter_mut().flatten() {
            if *j as usize > NATIVE_VARIANTS {
                *j = 0;
            }
        }
        cut.push(p.body);
    }
    cut
}

fn file_grids(tape_grids: &[Arc<GridData>], list: &mut Vec<Arc<GridData>>) -> Vec<u32> {
    tape_grids
        .iter()
        .map(|g| match list.iter().position(|h| Arc::ptr_eq(h, g)) {
            Some(i) => i as u32,
            None => {
                list.push(g.clone());
                list.len() as u32 - 1
            }
        })
        .collect()
}

fn renamed(p: &Program, map: &[u32]) -> Program {
    let mut q = p.clone();
    for n in &mut q.code {
        if n.op == 25 {
            let (g, m) = program::grid_of(n.v);
            n.v = program::grid_step(map[g as usize], m);
        }
    }
    q
}

fn merge(left: &[(usize, Program)]) -> (Program, [i32; 6]) {
    let mut out = Program { code: vec![] };
    let mut seen: HashMap<(u8, usize, usize, usize, u64), usize> = HashMap::new();
    let mut roots = [-1i32; 6];
    for (k, p) in left {
        let mut map: Vec<usize> = Vec::with_capacity(p.code.len());
        for n in &p.code {
            let (args, used) = n.args();
            let mut m = *n;
            let mut a = [0usize; 3];
            for z in 0..used {
                a[z] = map[args[z]];
            }
            (m.a, m.b, m.c) = (a[0], a[1], a[2]);
            let v = if m.op == 0 || m.op == 25 { m.v.to_bits() } else { 0 };
            let id = *seen.entry((m.op, m.a, m.b, m.c, v)).or_insert_with(|| {
                out.code.push(m);
                out.code.len() - 1
            });
            map.push(id);
        }
        roots[*k] = *map.last().unwrap() as i32;
    }
    (out, roots)
}

fn steps(p: &Program) -> Vec<Step> {
    p.code.iter().map(|n| Step { op: n.op as u32, a: n.a as u32, b: n.b as u32, c: n.c as u32, v: n.v }).collect()
}
