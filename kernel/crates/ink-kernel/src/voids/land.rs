#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Lands {
    Group(usize),
    Groups(usize),
    None,
    Open,
    Thin,
}

impl Lands {
    pub(super) fn through(self) -> Lands {
        match self {
            Lands::Thin => Lands::Open,
            l => l,
        }
    }

    fn join(self, other: Lands, sets: &mut Vec<Vec<usize>>) -> Lands {
        let cells = |l| match l {
            Lands::Group(a) => Some(vec![a]),
            Lands::Groups(s) => Some(sets[s].clone()),
            _ => None,
        };
        match (self, other) {
            (a, Lands::None) | (Lands::None, a) => a,
            (Lands::Group(a), Lands::Group(b)) if a == b => self,
            _ => {
                let (Some(mut a), Some(b)) = (cells(self), cells(other)) else { return Lands::Open };
                a.extend(b);
                a.sort_unstable();
                a.dedup();
                sets.push(a);
                Lands::Groups(sets.len() - 1)
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Step {
    Lands(Lands),
    Go(usize),
}

/// A cell on the path is provisionally open, so an edge back to it leaves the air's destination unknown.
pub(super) fn land(landed: &mut [Option<Lands>], sets: &mut Vec<Vec<usize>>, roots: impl IntoIterator<Item = usize>, step: impl Fn(usize, usize) -> Option<Step>) {
    let mut path = Vec::new();
    for root in roots {
        if landed[root].is_some() {
            continue;
        }
        path.push((root, 0, Lands::None));
        landed[root] = Some(Lands::Open);
        while let Some((i, edge, acc)) = path.last_mut() {
            let next = if *acc == Lands::Open { None } else { step(*i, *edge) };
            let to = match next {
                Some(Step::Lands(l)) => l,
                Some(Step::Go(j)) => match landed[j] {
                    Some(l) => l.through(),
                    None => {
                        landed[j] = Some(Lands::Open);
                        path.push((j, 0, Lands::None));
                        continue;
                    }
                },
                None => {
                    landed[*i] = Some(*acc);
                    let landed = *acc;
                    path.pop();
                    if let Some((_, edge, acc)) = path.last_mut() {
                        (*edge, *acc) = (*edge + 1, acc.join(landed, sets));
                    }
                    continue;
                }
            };
            (*edge, *acc) = (*edge + 1, acc.join(to, sets));
        }
    }
}

pub(super) fn find(p: &mut [usize], mut x: usize) -> usize {
    while p[x] != x {
        p[x] = p[p[x]];
        x = p[x];
    }
    x
}

pub(super) fn union(p: &mut [usize], a: usize, b: usize) {
    let (a, b) = (find(p, a), find(p, b));
    p[a] = b;
}

pub(super) fn ways(n: usize, faces: &[(usize, usize, bool)], owner: &[Option<usize>], passes: &dyn Fn(usize) -> bool, from: &[usize]) -> Vec<usize> {
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(i, j, _) in faces {
        adj[i].push(j);
        adj[j].push(i);
    }
    const NONE: usize = usize::MAX;
    let mut by: Vec<usize> = vec![NONE; n];
    let mut prev: Vec<usize> = vec![NONE; n];
    let mut queue = std::collections::VecDeque::new();
    for i in 0..n {
        if let Some(g) = owner[i].filter(|g| from.contains(g)) {
            by[i] = g;
            queue.push_back(i);
        }
    }
    let mut done: Vec<usize> = Vec::new();
    let mut out: Vec<usize> = Vec::new();
    fn back(mut i: usize, prev: &[usize], owner: &[Option<usize>], out: &mut Vec<usize>) {
        while i != usize::MAX && owner[i].is_none() {
            out.push(i);
            i = prev[i];
        }
    }
    while let Some(i) = queue.pop_front() {
        let g = by[i];
        if done.contains(&g) {
            continue;
        }
        for &j in &adj[i] {
            if done.contains(&g) {
                break;
            }
            match owner[j] {
                Some(o) if o != g => {
                    back(i, &prev, owner, &mut out);
                    done.push(g);
                }
                Some(_) => {}
                None if !passes(j) => {}
                None if by[j] == NONE => {
                    by[j] = g;
                    prev[j] = i;
                    queue.push_back(j);
                }
                None if by[j] != g => {
                    back(i, &prev, owner, &mut out);
                    back(j, &prev, owner, &mut out);
                    done.extend([g, by[j]]);
                }
                None => {}
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}
