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
    pub(super) paint_keys: Vec<Option<cache::Key>>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn lower_parts(
    bodies: &mut [Source],
    fitted: &[Option<Arc<Fitted>>],
    fit_keys: &[Option<cache::Key>],
    made_of: &[Option<Arc<Made>>],
    mut body_keys: Vec<Option<(cache::Key, bool)>>,
    mut lowered_still: Vec<Option<Arc<Vec<crate::fit::Step>>>>,
    paints_in: crate::paint::Detail,
    cx: &OpenCtx,
) -> Result<LoweredParts, String> {
    enum Pending<'a> {
        Fitted { k: usize, refused: Option<&'a cache::Refused>, paint_maps: Vec<Vec<u32>> },
        Made { k: usize, m: &'a Made, map: Vec<u32>, paint_maps: Option<Vec<Vec<u32>>> },
    }
    let mut grids: Vec<Arc<GridData>> = Vec::new();
    let mut pending = Vec::new();
    let mut seen_fitted_refused: std::collections::HashSet<*const Fitted> = std::collections::HashSet::new();
    // Collect grids sequentially first to preserve exact grid index assignment, then perform all
    // tape lowering, paint merging, and leaf conversion in parallel.
    for (k, m) in made_of.iter().enumerate() {
        cx.check()?;
        let Some(m) = m else {
            let b = &bodies[k];
            let refused = match fitted[k].as_deref() {
                Some(f @ Fitted { formulas: Some(r), .. }) => seen_fitted_refused.insert(f as *const Fitted).then_some(r),
                _ => None,
            };
            if fitted[k].is_some() && (refused.is_some() || !b.paint.is_empty()) {
                let paint_maps = b.paint.iter().map(|(_, t)| file_grids(&t.grids, &mut grids)).collect();
                pending.push(Pending::Fitted { k, refused, paint_maps });
            }
            continue;
        };
        let map = file_grids(&m.grids, &mut grids);
        let paint_maps = m.paint.as_ref().map(|channels| channels.iter().map(|(_, _, g)| file_grids(g, &mut grids)).collect());
        pending.push(Pending::Made { k, m, map, paint_maps });
    }
    let mut grid_list: Vec<Grid> = Vec::with_capacity(grids.len());
    for g in &grids {
        let d = g.dims();
        grid_list.push(Grid::new(g.origin(), g.h(), [d[0] as u32, d[1] as u32, d[2] as u32], g.values().to_vec()));
    }
    let grid_list = Arc::new(grid_list);
    let shape_steps_for = |k: usize, b: &Source| -> Vec<Step> {
        if let Some(pre) = lowered_still.get(k).and_then(|o| o.as_deref()) {
            pre.iter().map(|s| Step { op: s.op as u32, a: s.a, b: s.b, c: s.c, v: s.v }).collect()
        } else {
            steps(&Program::from_tape(&b.tape, &cx.all))
        }
    };
    let (mut parts, paints): (Vec<Part>, Vec<_>) = pending
        .into_par_iter()
        .map(|item| {
            let read = |code| {
                cx.check()?;
                Changing::read(code, grid_list.clone())
            };
            match item {
                Pending::Fitted { k, refused, paint_maps } => {
                    let b = &bodies[k];
                    let lo = b.lo.map(|v| v as f32);
                    let hi = b.hi.map(|v| v as f32);
                    let paint = (!b.paint.is_empty())
                        .then(|| {
                            let left: Vec<(usize, Program)> = b.paint.iter().zip(&paint_maps).map(|((c, t), gm)| (*c, renamed_owned(Program::from_tape(t, &cx.all), gm))).collect();
                            let (p, roots) = merge(&left);
                            read(steps(&p)).map(|f| (f, roots, lo, hi, shape_steps_for(k, b)))
                        })
                        .transpose()?;
                    let (shape, own_progs) = match refused {
                        Some(r) => (steps(&r.whole), r.own.iter().map(steps).collect()),
                        None => (vec![Step { op: 0, a: 0, b: 0, c: 0, v: 1.0 }], Vec::new()),
                    };
                    let formula = read(shape)?;
                    let own = own_progs.into_par_iter().map(read).collect::<Result<Vec<_>, _>>()?;
                    let sets = refused.map_or_else(Vec::new, |r| r.sets.clone());
                    Ok((Part { body: k as u32, name: b.name.clone(), lo, hi, formula, paint: None, own, named: Vec::new(), windows: Vec::new(), sets }, paint))
                }
                Pending::Made { k, m, map, paint_maps } => {
                    let b = &bodies[k];
                    let lo = b.lo.map(|v| v as f32);
                    let hi = b.hi.map(|v| v as f32);
                    let shape = if map.is_empty() { steps(&m.whole) } else { steps(&renamed(&m.whole, &map)) };
                    let formula = read(shape)?;
                    let paint = m
                        .paint
                        .as_ref()
                        .zip(paint_maps.as_ref())
                        .map(|(channels, gms)| {
                            let left: Vec<(usize, Program)> =
                                channels.iter().zip(gms).map(|((c, p, _), gm)| (*c, if gm.is_empty() { p.clone() } else { renamed(p, gm) })).collect();
                            let (p, roots) = merge(&left);
                            read(steps(&p)).map(|f| (f, roots, lo, hi, shape_steps_for(k, b)))
                        })
                        .transpose()?;
                    let own = m.own.par_iter().map(|o| read(if map.is_empty() { steps(&o.1) } else { steps(&renamed(&o.1, &map)) })).collect::<Result<Vec<_>, _>>()?;
                    let mut named_map: HashMap<u64, u32, ink_core::hash::MixHash> = HashMap::with_capacity_and_hasher(m.own.len(), ink_core::hash::MixHash::default());
                    for (j, o) in m.own.iter().enumerate() {
                        named_map.insert(o.0, j as u32 + 1);
                    }
                    let convert_win = |w: &Vec<super::Leaf>| {
                        let mut wn = Vec::with_capacity(w.len());
                        let mut wb = Vec::with_capacity(w.len());
                        for l in w {
                            wn.push(l.hash.and_then(|h| named_map.get(&h).copied()).unwrap_or(0));
                            wb.push((l.lo.map(|v| v as f32), l.hi.map(|v| v as f32), l.slope as f32, l.mask));
                        }
                        (wn, wb)
                    };
                    let (named, windows): (Vec<_>, Vec<_>) =
                        if m.leaves.len() >= 16 { m.leaves.par_iter().map(convert_win).unzip() } else { m.leaves.iter().map(convert_win).unzip() };
                    Ok((Part { body: k as u32, name: b.name.clone(), lo, hi, formula, paint: None, own, named, windows, sets: m.sets.clone() }, paint))
                }
            }
        })
        .collect::<Result<Vec<_>, String>>()?
        .into_iter()
        .unzip();
    cx.phase.mark("parts");
    let has_paint: Vec<bool> = bodies.iter().map(|b| !b.paint.is_empty()).collect();
    // All shape and paint tapes have now been lowered into `parts`/`paints`; drop them before
    // `paints_kept` allocates paint split trees so peak RSS stays bounded.
    lowered_still.clear();
    let dummy = dummy_tape();
    for b in bodies.iter_mut() {
        b.tape = dummy.clone();
        b.paint.clear();
        b.paint.shrink_to_fit();
    }
    crate::load::release_freed();
    let clear = |i: usize| crate::lit::looks::is_clear(&bodies[parts[i].body as usize].look);
    let (painted, paint_keys) = crate::paint::paints_kept(paints, cx.cache.zip(cx.generation), paints_in, clear);
    for (p, q) in parts.iter_mut().zip(painted) {
        p.paint = q;
    }
    cx.phase.mark("paint");
    let cut_variants = limit_variants(&mut parts, cx.o.own);
    cx.phase.mark("variants");
    let paint_key: HashMap<u32, Option<cache::Key>> = parts.iter().zip(paint_keys.iter().copied()).filter(|(p, _)| p.paint.is_some()).map(|(p, k)| (p.body, k)).collect();
    for (k, &painted_body) in has_paint.iter().enumerate() {
        let (Some(Fitted { refused, .. }), Some(key)) = (fitted[k].as_deref(), fit_keys[k]) else {
            // (A paint cut only for now is not the model's.)
            if painted_body && matches!(paint_key.get(&(k as u32)), Some(None)) {
                body_keys[k] = None;
            }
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
    Ok(LoweredParts { parts, grids: grid_list, cut_variants, keys, paint_keys })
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
    renamed_owned(p.clone(), map)
}

fn renamed_owned(mut q: Program, map: &[u32]) -> Program {
    if map.is_empty() {
        return q;
    }
    for n in &mut q.code {
        if n.op == 25 {
            let (g, m) = program::grid_of(n.v);
            n.v = program::grid_step(map[g as usize], m);
        }
    }
    q
}

fn merge(left: &[(usize, Program)]) -> (Program, [i32; 6]) {
    let cap: usize = left.iter().map(|(_, p)| p.code.len()).sum();
    let mut out = Program { code: Vec::with_capacity(cap) };
    let mut seen: HashMap<(u8, usize, usize, usize, u64), usize, ink_core::hash::MixHash> = HashMap::with_capacity_and_hasher(cap, ink_core::hash::MixHash::default());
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
