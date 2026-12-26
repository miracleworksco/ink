//! Which parts are shown, and how: solid, ghosted among the clear walls, or hidden.

use crate::lit::looks::NO_TREE;
use crate::scene::TNode;

/// A placed body's leaf of the scene's top tree (an empty one has `hi < lo`).
pub(super) fn is_leaf(n: &TNode) -> bool {
    n.b == u32::MAX && n.hi[0] >= n.lo[0]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InstanceMode {
    #[default]
    Solid,
    Ghost,
    Hidden,
}

pub fn shown_trees(tlas: &[TNode], irec: &[[u32; 4]], modes: &[InstanceMode]) -> (Vec<TNode>, [u32; 4]) {
    use InstanceMode::*;
    let mode = |i: u32| modes.get(i as usize).copied().unwrap_or_default();
    let clear = |i: u32| irec.get(i as usize).is_some_and(|r| r[0] & 1 == 1);
    let leaf: Vec<&TNode> = tlas.iter().filter(|n| is_leaf(n)).collect();
    let kinds: [&dyn Fn(u32) -> bool; 4] =
        [&|i| mode(i) == Solid, &|i| mode(i) == Solid && !clear(i), &|i| (mode(i) == Solid && clear(i)) || mode(i) == Ghost, &|i| mode(i) == Ghost];
    let mut trees = Vec::new();
    let mut roots = [NO_TREE; 4];
    for (k, keep) in kinds.into_iter().enumerate() {
        let mut ids: Vec<usize> = (0..leaf.len()).filter(|&i| keep(leaf[i].a)).collect();
        if k == 0 && ids.len() == leaf.len() && !tlas.is_empty() {
            (roots[0], trees) = (0, tlas.to_vec());
        } else if !ids.is_empty() {
            roots[k] = trees.len() as u32;
            trees.push(*leaf[0]);
            crate::lit::looks::split(&mut trees, roots[k] as usize, &mut ids, &leaf);
        }
    }
    (trees, roots)
}

/// Room for the trees of what `tlas` holds and `more` bodies that are nowhere yet, however they are shown.
pub fn shown_room(tlas: &[TNode], more: usize) -> usize {
    let n = tlas.iter().filter(|n| is_leaf(n)).count() + more;
    tlas.len().max(2 * n) + 3 * n
}

/// `Model::ghosts_alone_clear`: no clear instance shown solid is over half as long as all that is shown so. (A motor's lamp
/// is a ring about a third of it.)
pub(super) fn ghosts_alone_clear(tlas: &[TNode], irec: &[[u32; 4]], modes: &[InstanceMode]) -> bool {
    let long = |(lo, hi): ([f32; 3], [f32; 3])| (0..3).map(|k| (hi[k] - lo[k]).max(0.0).powi(2)).sum::<f32>().sqrt();
    let mut all = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    let mut clear = 0f32;
    for n in tlas.iter().filter(|n| is_leaf(n)) {
        let i = n.a as usize;
        if modes.get(i).copied().unwrap_or_default() != InstanceMode::Solid {
            continue;
        }
        (0..3).for_each(|k| (all.0[k], all.1[k]) = (all.0[k].min(n.lo[k]), all.1[k].max(n.hi[k])));
        if irec[i][0] & 1 != 0 {
            clear = clear.max(long((n.lo, n.hi)));
        }
    }
    modes.contains(&InstanceMode::Ghost) && clear <= 0.5 * long(all)
}

pub(super) fn shown_irec(irec: &[[u32; 4]], modes: &[InstanceMode], colors: &[Option<[f32; 3]>], base_count: usize) -> Vec<[u32; 4]> {
    let mut out = irec.to_vec();
    for (r, m) in out.iter_mut().zip(modes) {
        if *m == InstanceMode::Ghost {
            r[0] |= GHOSTED;
        }
    }
    for (i, (r, color)) in out.iter_mut().zip(colors).enumerate() {
        if color.is_some() {
            r[1] = (base_count + i) as u32;
        }
    }
    out
}

pub(super) fn effective_colors(colors: &[Option<[f32; 3]>], instances: usize) -> Vec<Option<[f32; 3]>> {
    let normalize = |color: [f32; 3]| color.iter().all(|v| v.is_finite()).then(|| color.map(|v| v.clamp(0.0, 1.0)));
    let mut colors: Vec<_> = colors.iter().take(instances).map(|color| color.and_then(normalize)).collect();
    while colors.last() == Some(&None) {
        colors.pop();
    }
    colors
}

pub const GHOSTED: u32 = 2;

#[cfg(test)]
mod tests {
    use super::*;

    fn held(trees: &[TNode], root: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            if n == NO_TREE {
                continue;
            }
            let nd = trees[n as usize];
            if nd.b == u32::MAX {
                out.push(nd.a);
                continue;
            }
            for c in [nd.a, nd.a + 1] {
                let k = trees[c as usize];
                assert!((0..3).all(|j| nd.lo[j] <= k.lo[j] && k.hi[j] <= nd.hi[j]), "a node holds its children");
                stack.push(c);
            }
        }
        out.sort();
        out
    }

    fn scene() -> (Vec<TNode>, Vec<[u32; 4]>) {
        let boxes: Vec<TNode> = (0..5).map(|i| TNode { lo: [i as f32 * 10.0, 0.0, 0.0], a: i, hi: [i as f32 * 10.0 + 5.0, 5.0, 5.0], b: u32::MAX }).collect();
        let leaf: Vec<&TNode> = boxes.iter().collect();
        let mut tlas = vec![boxes[0]];
        crate::lit::looks::split(&mut tlas, 0, &mut (0..5).collect::<Vec<_>>(), &leaf);
        let irec = (0..6).map(|i| [(i == 3) as u32, i, u32::MAX, 0]).collect();
        (tlas, irec)
    }

    #[test]
    fn every_part_solid_is_the_scenes_own_trees() {
        let (tlas, irec) = scene();
        let (trees, roots) = shown_trees(&tlas, &irec, &[]);
        assert_eq!(roots[0], 0);
        assert_eq!(bytemuck::cast_slice::<TNode, u8>(&trees[..tlas.len()]), bytemuck::cast_slice::<TNode, u8>(&tlas), "the plain look's tree is the scene's own");
        let held = |k: usize| held(&trees, roots[k]);
        assert_eq!([held(0), held(1), held(2), held(3)], [vec![0, 1, 2, 3, 4], vec![0, 1, 2, 4], vec![3], vec![]]);
        assert_eq!(roots[3], NO_TREE);
        assert!(trees.len() <= shown_room(&tlas, 0));
    }

    #[test]
    fn a_small_clear_part_is_traced_with_the_ghosts_and_one_looked_at_is_not() {
        // (The fourth of five in a row is clear.)
        let (tlas, irec) = scene();
        use InstanceMode::*;
        let alone = |modes: &[InstanceMode]| ghosts_alone_clear(&tlas, &irec, modes);
        assert!(alone(&[Solid, Solid, Solid, Ghost, Ghost]) && alone(&[Ghost]), "a ghost itself, or one of many");
        assert!(!alone(&[Ghost, Ghost, Ghost, Solid, Ghost]) && !alone(&[Ghost, Ghost, Solid, Solid, Ghost]), "what is looked at, or half of it");
        assert!(!alone(&[]) && !alone(&[Solid, Hidden]), "with no ghost there is nothing to gain");
    }

    #[test]
    fn a_ghost_is_among_the_clear_walls_and_a_hidden_part_in_none() {
        let (tlas, irec) = scene();
        use InstanceMode::*;
        let modes = [Ghost, Solid, Hidden, Solid, Ghost, Ghost];
        let (trees, roots) = shown_trees(&tlas, &irec, &modes);
        let held = |k: usize| held(&trees, roots[k]);
        assert_eq!([held(0), held(1), held(2), held(3)], [vec![1, 3], vec![1], vec![0, 3, 4], vec![0, 4]]);
        assert!(trees.len() <= shown_room(&tlas, 0));
        let shown = shown_irec(&irec, &modes, &[], 0);
        assert_eq!(shown.iter().map(|r| r[0]).collect::<Vec<_>>(), [GHOSTED, 0, 0, 1, GHOSTED, GHOSTED]);
        let (_, roots) = shown_trees(&tlas, &irec, &[Ghost; 6]);
        assert_eq!(roots[..2], [NO_TREE; 2]);
        assert!(roots[2] != NO_TREE && roots[3] != NO_TREE);
        let (trees, roots) = shown_trees(&tlas, &irec, &[Hidden; 6]);
        assert_eq!((roots, trees.len()), ([NO_TREE; 4], 0));
    }

    #[test]
    fn color_overrides_use_instance_slots_and_keep_visibility_bits() {
        let irec = [[0, 1, u32::MAX, 0], [0, 1, u32::MAX, 0], [1, 0, u32::MAX, 0], [0, 1, u32::MAX, 0]];
        let colors = [Some([-0.5, 0.25, 1.5]), Some([f32::NAN, 0.0, 0.0]), Some([1.0, 0.0, 0.0]), Some([0.0, f32::INFINITY, 0.0]), Some([1.0; 3])];
        let effective = effective_colors(&colors, irec.len());
        assert_eq!(effective, [Some([0.0, 0.25, 1.0]), None, colors[2]]);
        assert!(effective_colors(&[None, Some([0.0, 0.0, f32::NEG_INFINITY])], 2).is_empty());
        let shown = shown_irec(&irec, &[InstanceMode::Hidden, InstanceMode::Solid, InstanceMode::Ghost], &effective, 2);
        assert_eq!(shown, [[0, 2, u32::MAX, 0], irec[1], [1 | GHOSTED, 4, u32::MAX, 0], irec[3]]);
    }

    #[test]
    fn the_room_made_holds_the_largest_trees_shown() {
        let (tlas, irec) = scene();
        use InstanceMode::*;
        let room = shown_room(&tlas, 0);
        for k in 0..3usize.pow(5) {
            let modes: Vec<InstanceMode> = (0..5).map(|i| [Solid, Ghost, Hidden][k / 3usize.pow(i) % 3]).collect();
            let (trees, roots) = shown_trees(&tlas, &irec, &modes);
            assert!(trees.len() <= room, "{modes:?}: {} nodes over {room}", trees.len());
            let mut seen: Vec<u32> = roots[1..3].iter().flat_map(|&r| held(&trees, r)).collect();
            seen.sort();
            let shown: Vec<u32> = (0..5).filter(|&i| modes[i as usize] != Hidden).collect();
            assert_eq!(seen, shown, "{modes:?}");
        }
    }
}
