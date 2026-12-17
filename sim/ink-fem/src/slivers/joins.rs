//! Whether the material a walk found changes how the cells' material connects.

use ink_core::V3;
use std::collections::{HashMap, HashSet};

const TIP: i64 = 4;

pub(crate) fn changes_connection(found: Vec<([i64; 3], V3)>, seen: &dyn Fn([i64; 3]) -> bool) -> Option<([i64; 3], V3, String)> {
    joins(found, seen, &|_| false)
}

pub(crate) fn joins(found: Vec<([i64; 3], V3)>, seen: &dyn Fn([i64; 3]) -> bool, skin: &dyn Fn([i64; 3]) -> bool) -> Option<([i64; 3], V3, String)> {
    joins_with(found, seen, skin, |_, _| false)
}

/// Like `joins`, but `defer(cluster, places)` can take a "places apart" cluster away for Follow to
/// verify (returning `true` skips it); "no material" and "runs beside" clusters still report here.
pub(crate) fn joins_with(
    found: Vec<([i64; 3], V3)>,
    seen: &dyn Fn([i64; 3]) -> bool,
    skin: &dyn Fn([i64; 3]) -> bool,
    mut defer: impl FnMut(&[[i64; 3]], usize) -> bool,
) -> Option<([i64; 3], V3, String)> {
    let at: HashMap<[i64; 3], V3> = found.into_iter().collect();
    let nb = |i: [i64; 3]| (0..27).filter(|&n| n != 13).map(move |n| [i[0] + (n % 3 - 1), i[1] + (n / 3 % 3 - 1), i[2] + (n / 9 - 1)]);
    let mut done: HashSet<[i64; 3]> = HashSet::new();
    let mut keys: Vec<[i64; 3]> = at.keys().copied().collect();
    keys.sort();
    for f in keys {
        if !done.insert(f) {
            continue;
        }
        let (mut cluster, mut stack) = (vec![f], vec![f]);
        while let Some(c) = stack.pop() {
            for n in nb(c) {
                if at.contains_key(&n) && done.insert(n) {
                    cluster.push(n);
                    stack.push(n);
                }
            }
        }
        let touch: HashSet<[i64; 3]> = cluster.iter().flat_map(|&c| nb(c).filter(|n| !at.contains_key(n)).chain([c])).filter(|&n| seen(n)).collect();
        let mut grouped: HashSet<[i64; 3]> = HashSet::new();
        let mut groups = 0;
        for &t in &touch {
            if !grouped.insert(t) {
                continue;
            }
            groups += 1;
            let mut st = vec![t];
            while let Some(c) = st.pop() {
                for n in nb(c) {
                    if touch.contains(&n) && grouped.insert(n) {
                        st.push(n);
                    }
                }
            }
        }
        let span = (0..3).map(|a| touch.iter().map(|t| t[a]).max().unwrap_or(0) - touch.iter().map(|t| t[a]).min().unwrap_or(0) + 1).max().unwrap_or(0);
        if groups == 1 && (span <= TIP || cluster.iter().all(|&c| skin(c))) {
            continue;
        }
        if groups > 1 && defer(&cluster, groups) {
            continue;
        }
        let what = match groups {
            0 => "joins no material the cells hold".to_string(),
            1 => format!("runs beside the material the cells hold over {span} cells, more than a tip's"),
            _ => format!("joins the material the cells hold in {groups} places apart"),
        };
        return Some((f, at[&f], what));
    }
    None
}
