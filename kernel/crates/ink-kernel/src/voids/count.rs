use super::ask::Ask;
use super::bridges::{bridges, centre};
use super::land::{Lands, Step, find, land, union, ways};
use super::reach::{OUTSIDE, settle_by_reach};
use super::sort::Term;
use super::{Face, Kind, Leaf, Voids};
use crate::octree::{Cell, Grid};
use ink_core::eval::Ctx;
use ink_core::hash::MixHash;
use ink_core::interval::I;
use rayon::prelude::*;
use std::collections::HashMap;

pub(super) fn count(ask: &Ask, ctx: &Ctx, grid: &Grid, root: Cell, leaves: &[Leaf]) -> (Voids, Vec<usize>, bool) {
    let n = leaves.len();
    let mut index: HashMap<([i64; 3], i64), usize, MixHash> = HashMap::with_capacity_and_hasher(n, MixHash::default());
    index.extend(leaves.iter().enumerate().map(|(i, l)| ((l.cell.i, l.cell.size), i)));
    let at_least = |p: [i64; 3], from: i64| -> Option<usize> {
        if p.iter().any(|&x| x < 0 || x >= root.size) {
            return None;
        }
        let mut s = from;
        while s <= root.size {
            if let Some(&i) = index.get(&(p.map(|x| x.div_euclid(s) * s), s)) {
                return Some(i);
            }
            s *= 2;
        }
        None
    };
    let at = |p: [i64; 3]| at_least(p, 1);
    let across = |c: Cell, k: usize, s: i64| {
        let mut p = c.i;
        p[k] = if s > 0 { p[k] + c.size } else { p[k] - 1 };
        p
    };
    let beyond = |c: Cell, k: usize, s: i64| -> Option<Vec<usize>> {
        let p = across(c, k, s);
        if p.iter().any(|&x| x < 0 || x >= root.size) {
            // The root is padded beyond the whole shape. No material path
            // exits it, even from a large leaf touching its boundary.
            return Some(if ask.material { Vec::new() } else { vec![OUTSIDE] });
        }
        if let Some(i) = at_least(p, c.size) {
            return Some(vec![i]);
        }
        let (mut out, mut beside) = (Vec::new(), c);
        beside.i[k] += s * c.size;
        let mut cells = vec![beside];
        while let Some(c) = cells.pop() {
            if let Some(&i) = index.get(&(c.i, c.size)) {
                out.push(i);
                continue;
            }
            if c.size == 1 {
                return None;
            }
            let half = c.size / 2;
            for o in 0..8i64 {
                if (o >> k & 1) != (s < 0) as i64 {
                    continue;
                }
                cells.push(Cell { i: std::array::from_fn(|a| c.i[a] + half * (o >> a & 1)), size: half });
            }
        }
        Some(out)
    };
    let through = |c: Cell, ways: u8| -> Option<Vec<usize>> {
        let mut out = Vec::new();
        for w in (0..6).filter(|w| ways >> w & 1 == 1) {
            out.extend(beyond(c, w / 2, if w % 2 == 1 { 1 } else { -1 })?);
        }
        out.sort_unstable();
        out.dedup();
        Some(out)
    };
    let next: Vec<Option<Vec<usize>>> = leaves.par_iter().map(|l| if let Kind::Slope(ways) = l.kind { through(l.cell, ways) } else { None }).collect();
    let mut lands: Vec<Option<Lands>> = leaves
        .iter()
        .zip(&next)
        .enumerate()
        .map(|(i, (l, next))| match l.kind {
            Kind::Air => Some(Lands::Group(i)),
            Kind::Airless => Some(Lands::None),
            Kind::Thin => Some(Lands::Thin),
            Kind::Open => Some(Lands::Open),
            Kind::Slope(_) => next.is_none().then_some(Lands::Open),
        })
        .collect();
    let mut sets = Vec::new();
    land(&mut lands, &mut sets, 0..n, |i, edge| {
        next[i].as_ref().expect("unresolved slope").get(edge).map(|&j| if j == OUTSIDE { Step::Lands(Lands::Group(n)) } else { Step::Go(j) })
    });
    let again: Vec<usize> = (0..n).filter(|&i| lands[i] == Some(Lands::Open) && next[i].is_some()).collect();
    if !again.is_empty() {
        let terms: Vec<Option<&[Term]>> = again.par_iter().map(|&i| leaves[i].terms(ask, ctx, grid)).collect();
        let mut slot = vec![u32::MAX; n];
        again.iter().enumerate().for_each(|(k, &i)| slot[i] = k as u32);
        let mut base = Vec::with_capacity(again.len() + 1);
        base.push(0);
        terms.iter().for_each(|t| base.push(base.last().unwrap() + 1 + t.map_or(0, |t| t.len())));
        let into = |j: usize, term: Option<&Term>| match j {
            OUTSIDE => Step::Lands(Lands::Group(n)),
            j if slot[j] == u32::MAX => Step::Lands(lands[j].expect("landed").through()),
            j => {
                let k = slot[j] as usize;
                Step::Go(base[k] + term.and_then(|t| terms[k]?.iter().position(|u| u.is(t))).map_or(0, |t| t + 1))
            }
        };
        let steps = |at: usize| -> Vec<Step> {
            let k = base.partition_point(|&b| b <= at) - 1;
            let (i, term) = (again[k], at - base[k]);
            match (term, terms[k]) {
                (0, Some(ts)) => (0..ts.len()).map(|t| Step::Go(base[k] + 1 + t)).collect(),
                (0, None) => next[i].as_ref().unwrap().iter().map(|&j| into(j, None)).collect(),
                (t, Some(ts)) => match through(leaves[i].cell, ts[t - 1].ways) {
                    Some(v) => v.into_iter().map(|j| into(j, Some(&ts[t - 1]))).collect(),
                    None => vec![Step::Lands(Lands::Open)],
                },
                (_, None) => unreachable!(),
            }
        };
        let all: Vec<Vec<Step>> = (0..*base.last().unwrap()).into_par_iter().map(steps).collect();
        let mut landed: Vec<Option<Lands>> = vec![None; all.len()];
        land(&mut landed, &mut sets, base[..again.len()].iter().copied(), |i, edge| all[i].get(edge).copied());
        for (k, &i) in again.iter().enumerate() {
            lands[i] = landed[base[k]];
        }
    }
    let mut lands: Vec<Lands> = lands
        .into_par_iter()
        .enumerate()
        .map(|(i, l)| match l.expect("every leaf resolved") {
            Lands::Open if leaves[i].thin(ask, ctx, grid) => Lands::Thin,
            l => l,
        })
        .collect();
    let carry: Vec<bool> = lands.iter().map(|&l| l != Lands::None).collect();
    let carries = |i: usize| carry[i];
    let faces: Vec<(usize, usize, bool)> = (0..n)
        .into_par_iter()
        .filter(|&i| carries(i))
        .flat_map_iter(|i| {
            let l = &leaves[i];
            (0..6).filter_map(move |w| {
                let (k, s) = (w / 2, if w % 2 == 1 { 1 } else { -1 });
                let j = at_least(across(l.cell, k, s), l.cell.size)?;
                let m = &leaves[j];
                if !carries(j) || (m.cell.size == l.cell.size && s < 0) {
                    return None;
                }
                // Two cells all air share their face's air, its 0s too.
                match if l.kind == Kind::Air && m.kind == Kind::Air { Face::Air } else { l.face(k, s, ctx, grid) } {
                    Face::Airless => None,
                    face => Some((i, j, face == Face::Air)),
                }
            })
        })
        .collect();
    let mut group: Vec<usize> = (0..=n).collect();
    let mut joined: Vec<usize> = (0..=n).collect();
    let edge = |c: Cell| !ask.material && (0..3).any(|k| c.i[k] == 0 || c.i[k] + c.size == root.size);
    for (i, l) in leaves.iter().enumerate() {
        if edge(l.cell) && carries(i) {
            union(&mut joined, i, n);
        }
    }
    for &(i, j, _) in &faces {
        union(&mut joined, i, j);
    }
    let mut several: Vec<usize> = (0..n).filter(|&i| matches!(lands[i], Lands::Groups(_))).collect();
    for i in (0..n).filter(|&i| edge(leaves[i].cell)) {
        if let Lands::Group(g) = lands[i] {
            union(&mut group, g, n);
        }
    }
    let mut air: Vec<(usize, usize)> = Vec::new();
    for &(i, j, _) in faces.iter().filter(|f| f.2) {
        match (lands[i], lands[j]) {
            (Lands::Group(a), Lands::Group(b)) => union(&mut group, a, b),
            (Lands::Group(_) | Lands::Groups(_), Lands::Group(_) | Lands::Groups(_)) => air.push((i, j)),
            _ => {}
        }
    }
    let edges: Vec<usize> = several.iter().copied().filter(|&i| edge(leaves[i].cell)).collect();
    let mut bridged = false;
    loop {
        loop {
            for &i in &edges {
                if let Lands::Group(g) = lands[i] {
                    union(&mut group, g, n);
                }
            }
            for &(i, j) in &air {
                if let (Lands::Group(a), Lands::Group(b)) = (lands[i], lands[j]) {
                    union(&mut group, a, b);
                }
            }
            let before = several.len();
            several.retain(|&i| {
                let Lands::Groups(s) = lands[i] else { unreachable!() };
                let r = find(&mut group, sets[s][0]);
                let one = sets[s].iter().all(|&a| find(&mut group, a) == r);
                if one {
                    lands[i] = Lands::Group(r);
                }
                !one
            });
            if several.len() == before {
                break;
            }
        }
        if bridged {
            break;
        }
        bridged = true;
        let set_of: Vec<usize> = (0..=n).map(|i| find(&mut joined, i)).collect();
        let between: Vec<_> = several
            .iter()
            .map(|&i| match lands[i] {
                Lands::Groups(k) => (i, sets[k].as_slice()),
                _ => unreachable!(),
            })
            .collect();
        let joins = bridges(ask, ctx, grid, leaves, &mut group, &set_of, &at, &between, &next);
        if joins.is_empty() {
            break;
        }
        joins.into_iter().for_each(|(a, b)| union(&mut group, a, b));
    }
    let mut apart: Vec<usize> = several.clone();
    for &(i, j, _) in &faces {
        if let (Lands::Group(a), Lands::Group(b)) = (lands[i], lands[j])
            && find(&mut group, a) != find(&mut group, b)
        {
            apart.extend([i, j]);
        }
    }
    let outside = find(&mut group, n);
    let group_root: Vec<usize> = (0..=n).map(|i| find(&mut group, i)).collect();
    let beside = settle_by_reach(grid, root, leaves, &lands, &sets, &group_root, outside, ask.cover.tol, &at, &beyond);
    for (i, _) in &beside {
        lands[*i] = Lands::Thin;
    }
    let root_of: Vec<Option<usize>> = (0..n)
        .map(|i| match lands[i] {
            Lands::Group(a) => Some(group_root[a]).filter(|&g| g != outside),
            _ => None,
        })
        .collect();
    let mut wide = vec![false; n + 1];
    for (_, near) in &beside {
        for &g in near {
            if g != outside {
                wide[g] = true;
            }
        }
    }
    let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        if let Some(g) = root_of[i].filter(|&g| !wide[g]) {
            members.entry(g).or_default().push(i);
        }
    }
    for &i in &several {
        let Lands::Groups(s) = lands[i] else { unreachable!() };
        let mut roots: Vec<usize> = sets[s].iter().map(|&a| find(&mut group, a)).filter(|&g| g != outside && !wide[g]).collect();
        roots.sort_unstable();
        roots.dedup();
        roots.into_iter().for_each(|g| members.entry(g).or_default().push(i));
    }
    let mut members: Vec<(usize, Vec<usize>)> = members.into_iter().collect();
    members.par_iter_mut().for_each(|(_, m)| m.sort_by_key(|&i| (std::cmp::Reverse(leaves[i].cell.size), i)));
    let found: Vec<(usize, bool)> = members.par_iter().map(|(g, m)| (*g, m.iter().any(|&i| !leaves[i].thin(ask, ctx, grid)))).collect();
    found.iter().for_each(|&(g, w)| wide[g] |= w);
    let thin_groups: Vec<usize> = members.iter().filter(|(g, _)| !wide[*g]).flat_map(|(_, m)| m.iter().copied()).collect();
    let mut groups: Vec<usize> = root_of.iter().flatten().copied().filter(|&g| wide[g]).collect();
    groups.sort_unstable();
    groups.dedup();
    let sealed = find(&mut joined, n);
    let mut holding: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in (0..n).filter(|&i| leaves[i].kind == Kind::Air) {
        let s = find(&mut joined, i);
        if s != sealed {
            holding.entry(s).or_default().push(i);
        }
    }
    let mut unshown: Vec<usize> = Vec::new();
    let mut at_least = 0;
    let mut piece: Option<Cell> = None;
    let mut sets: Vec<(usize, Vec<usize>)> = holding.into_iter().collect();
    sets.sort_unstable_by_key(|s| s.0);
    for (_, mut air) in sets {
        air.sort_by_key(|&i| (std::cmp::Reverse(leaves[i].cell.size), i));
        let climbed = || {
            let i = air[0];
            let p = ask.climb(ctx, centre(grid, leaves[i].cell), grid.h * leaves[i].cell.size as f64);
            let cube: [I; 3] = p.map(|x| I::new(x - ask.cover.tol, x + ask.cover.tol));
            air.iter().any(|&i| grid.cell_box(leaves[i].cell).iter().zip(cube).all(|(b, c)| b.lo <= c.hi && c.lo <= b.hi)) && ask.deep_at(ctx, p)
        };
        if ask.cover.tol == 0.0 || air.iter().take(8).any(|&i| ask.deep(ctx, grid.cell_box(leaves[i].cell))) || climbed() {
            at_least += 1;
            // Prefer a point on a small piece over an undecided cell
            // elsewhere when a split is already certain.
            let cell = leaves[air[0]].cell;
            if ask.material && piece.is_none_or(|c| cell.size < c.size) {
                piece = Some(cell);
            }
        } else {
            unshown.extend(air);
        }
    }
    let open: Vec<usize> = (0..n).filter(|&i| lands[i] == Lands::Open).collect();
    let mut thin: Vec<usize> = (0..n).filter(|&i| lands[i] == Lands::Thin).chain(thin_groups).collect();
    thin.sort_unstable();
    thin.dedup();
    let at_most = open.is_empty().then_some(groups.len());
    let decided = at_most == Some(at_least);
    let mut halve: Vec<usize> = apart.iter().chain(&open).copied().filter(|&i| leaves[i].cell.size > 1).collect();
    let settles = !halve.is_empty() || decided || !open.is_empty();
    if !settles {
        let owner: Vec<Option<usize>> = (0..n)
            .map(|i| match lands[i] {
                _ if edge(leaves[i].cell) && carries(i) => Some(outside),
                Lands::Group(a) => Some(group_root[a]).filter(|&g| wide[g] || g == outside),
                _ => None,
            })
            .collect();
        let passes = |i: usize| owner[i].is_none() && carries(i);
        halve = ways(n, &faces, &owner, &passes, &groups).into_iter().filter(|&i| leaves[i].cell.size > 1).collect();
        if halve.is_empty() {
            halve = (0..n).filter(|&i| lands[i] == Lands::Thin && leaves[i].cell.size > 1).collect();
        }
    }
    halve.sort_unstable();
    halve.dedup();
    let void_at = (0..n).find(|&i| leaves[i].kind == Kind::Air && root_of[i].is_some_and(|g| wide[g])).map(|i| centre(grid, leaves[i].cell));
    let mut undecided = None;
    let mut stuck: Vec<usize> = Vec::new();
    if !decided {
        stuck = open.iter().chain(&apart).copied().collect();
        if stuck.is_empty() {
            stuck = thin.iter().chain(&unshown).copied().collect();
        }
        let side = |i: usize| grid.h * leaves[i].cell.size as f64;
        undecided = stuck.iter().map(|&i| side(i)).fold(None, |m: Option<(f64, f64)>, s| Some(m.map_or((s, s), |(a, b)| (a.min(s), b.max(s)))));
    }
    let at = if ask.material && at_least > 1 { piece.map(|c| centre(grid, c)) } else { stuck.first().map(|&i| centre(grid, leaves[i].cell)).or(void_at) };
    let thin_at = thin.first().map(|&i| centre(grid, leaves[i].cell));
    let found = Voids { at_least, at_most, at, cells: n, finest: grid.h, undecided, ended: None, accuracy: ask.cover.tol, thin: thin.len(), thin_at };
    (found, halve, settles)
}
