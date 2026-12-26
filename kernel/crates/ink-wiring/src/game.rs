//! Whether a machine comes to a fault whatever is so of all that nobody said, as a game on its states. Whoever looks for the fault presses and
//! asks what they like, and says which of what must move is first, to get to where it stays. Against them stands every way to say what nobody
//! said: in each state anew, what may move does or does not. Where the machine stays, going round or at rest, no one picks the order.

/// How it goes on from a state, to which others.
#[derive(Clone, Debug, Default)]
pub struct Ways {
    /// What must move, whichever of it is first. With nothing here it rests.
    pub must: Vec<usize>,
    /// What moves or stays, and nobody said which; and whether it then leaves what it started as.
    pub may: Vec<(usize, bool)>,
    /// What an output may ask, at any time.
    pub asks: Vec<usize>,
    /// What somebody may do where the machine stays.
    pub puts: Vec<usize>,
}

/// When a state counts, of those that the machine stays in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Counts {
    /// Whoever waits for it finds it: a moment to press in. It has to come up in some order.
    Once,
    /// A fault the moment it is there, a short or a stop that does not hold: no order may go on for ever without it.
    AtAMoment,
    /// A fault by lasting, amps through a wire: no order may bring the machine out of it again.
    Lasting,
}

/// The states from which the machine comes to one of `these` for good or again and again, of `from` at the least. What nobody looked at counts as
/// none.
pub fn forced(ways: &[Option<Ways>], from: &[usize], these: &[bool], counts: Counts) -> Vec<bool> {
    let mut won = vec![false; ways.len()];
    loop {
        let had = won.clone();
        leads(ways, &mut won);
        let press: Vec<bool> = ways.iter().map(|w| w.iter().any(|w| w.puts.iter().any(|&to| won[to]))).collect();
        won = stays(ways, &won, &press, Counts::Once, true);
        leads(ways, &mut won);
        // (Who goes round and may press on the way needs no fault there.)
        let these: Vec<bool> = these.iter().zip(&press).map(|(a, b)| *a || *b && counts != Counts::Lasting).collect();
        won = stays(ways, &won, &these, counts, true);
        leads(ways, &mut won);
        if from.iter().all(|&i| won[i]) || won == had {
            return won;
        }
    }
}

/// Adds to a set whatever `more` finds by those in it, till there is no more.
fn grow(set: &mut [bool], more: impl Fn(usize, &[bool]) -> bool) {
    let mut had = usize::MAX;
    while had > 0 {
        had = 0;
        for i in (0..set.len()).rev() {
            if !set[i] && more(i, set) {
                (set[i], had) = (true, had + 1);
            }
        }
    }
}

/// With `won` all that some order leads to it from.
fn leads(ways: &[Option<Ways>], won: &mut [bool]) {
    grow(won, |i, won| ways[i].iter().any(|w| w.must.iter().chain(&w.asks).any(|&to| won[to])));
}

/// All that these can be come to from, by whatever may happen.
pub fn before(ways: &[Option<Ways>], these: Vec<bool>) -> Vec<bool> {
    let mut all = these;
    grow(&mut all, |i, all| ways[i].iter().any(|w| w.must.iter().chain(&w.asks).chain(&w.puts).chain(w.may.iter().map(|m| &m.0)).any(|&to| all[to])));
    all
}

/// With `won` the states that the machine never leaves again but to `won`, whatever moves first, and in which `these` come as it `counts`: of
/// all states those are struck out that do not hold by the rest, till nothing changes. `sways`: with what may move, too.
pub fn stays(ways: &[Option<Ways>], won: &[bool], these: &[bool], counts: Counts, sways: bool) -> Vec<bool> {
    let on = |i: usize| ways[i].iter().flat_map(|w| w.must.iter().copied().chain(w.may.iter().filter(|_| sways).map(|m| m.0)));
    let moves = |i: usize| ways[i].as_ref().is_some_and(|w| !w.must.is_empty());
    let mut set: Vec<bool> = ways.iter().zip(won).map(|(w, won)| w.is_some() || *won).collect();
    loop {
        // Those that come to one of `these` in the set, in some order or in every one.
        let mut comes: Vec<bool> = (0..ways.len()).map(|i| won[i] || set[i] && these[i]).collect();
        grow(&mut comes, |i, comes| {
            let comes_on = match counts {
                Counts::Once => ways[i].iter().flat_map(|w| &w.must).any(|&to| comes[to]),
                Counts::AtAMoment => on(i).all(|to| comes[to]),
                Counts::Lasting => false,
            };
            set[i] && moves(i) && comes_on
        });
        let still: Vec<bool> = (0..ways.len()).map(|i| won[i] || comes[i] && on(i).all(|to| set[to])).collect();
        if still == set {
            return set;
        }
        set = still;
    }
}

/// Which states lead to each other, by the number of their set; and the sets, each before all that lead to it.
pub fn sets(on: &[Vec<usize>]) -> (Vec<usize>, Vec<Vec<usize>>) {
    let count = on.len();
    // Each in the order that all it leads to is done; and then against the ways, which finds what leads to each other.
    let (mut done, mut order) = (vec![false; count], vec![]);
    for first in 0..count {
        let mut next = vec![(first, 0)];
        while let Some((i, k)) = next.pop() {
            if k == 0 && std::mem::replace(&mut done[i], true) {
                continue;
            }
            match on[i].get(k) {
                Some(&to) => next.extend([(i, k + 1), (to, 0)]),
                None => order.push(i),
            }
        }
    }
    let mut back = vec![vec![]; count];
    on.iter().enumerate().for_each(|(i, to)| to.iter().for_each(|&t| back[t].push(i)));
    let (mut of, mut all) = (vec![usize::MAX; count], vec![]);
    for &first in order.iter().rev() {
        if of[first] != usize::MAX {
            continue;
        }
        let (mut these, mut next) = (vec![], vec![first]);
        while let Some(i) = next.pop() {
            if of[i] == usize::MAX {
                of[i] = all.len();
                these.push(i);
                next.extend(&back[i]);
            }
        }
        all.push(these);
    }
    (of, all)
}

/// The states where something must move that the machine comes back to for ever, all being said or by some way to say what is not: they lead to
/// each other by what must move and what may, and to nothing else by what must.
pub fn come_back(ways: &[Option<Ways>]) -> Vec<bool> {
    let mut set: Vec<bool> = ways.iter().map(Option::is_some).collect();
    loop {
        let on = |i: usize| ways[i].iter().filter(|_| set[i]).flat_map(|w| w.must.iter().chain(w.may.iter().map(|m| &m.0))).copied().filter(|&to| set[to]).collect();
        let of = sets(&(0..ways.len()).map(on).collect::<Vec<_>>()).0;
        let still: Vec<bool> = (0..ways.len()).map(|i| set[i] && ways[i].iter().flat_map(|w| &w.must).all(|&to| set[to] && of[to] == of[i])).collect();
        if still == set {
            return (0..ways.len()).map(|i| set[i] && ways[i].as_ref().is_some_and(|w| !w.must.is_empty())).collect();
        }
        set = still;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Of a machine of which all is said, by its definition: whether some order of moves and presses gets it to stay where `these` come. It
    /// stays in a rest, and in states that all lead to each other and to nothing else; and only there does anybody press.
    fn comes(must: &[Vec<usize>], ways: &[Ways], these: &[bool], counts: Counts) -> bool {
        let count = must.len();
        let from = |on: &dyn Fn(usize) -> Vec<usize>, start: usize| {
            let (mut seen, mut next) = (vec![false; count], on(start));
            while let Some(i) = next.pop() {
                if !std::mem::replace(&mut seen[i], true) {
                    next.extend(on(i));
                }
            }
            seen
        };
        let after: Vec<Vec<bool>> = (0..count).map(|i| from(&|i| must[i].clone(), i)).collect();
        let stays: Vec<bool> = (0..count).map(|i| (0..count).all(|to| !after[i][to] || after[to][i])).collect();
        let on = |i: usize| must[i].iter().chain(&ways[i].asks).chain(ways[i].puts.iter().filter(|_| stays[i])).copied().collect::<Vec<_>>();
        let mut reached = from(&on, 0);
        reached[0] = true;
        (0..count).filter(|&i| reached[i] && stays[i]).any(|i| {
            let round: Vec<usize> = (0..count).filter(|&to| after[i][to]).collect();
            // Without `these`, a way that goes on for ever: from some state as many steps as there are states.
            let mut misses: Vec<bool> = (0..count).map(|to| after[i][to] && !these[to]).collect();
            for _ in 0..count {
                misses = (0..count).map(|to| misses[to] && must[to].iter().any(|&on| misses[on])).collect();
            }
            match counts {
                _ if round.is_empty() => these[i],
                Counts::Once => round.iter().any(|&to| these[to]),
                Counts::AtAMoment => !misses.contains(&true),
                Counts::Lasting => round.iter().all(|&to| these[to]),
            }
        })
    }

    /// Small random games against every way of saying what nobody said, in each state by itself.
    #[test]
    fn forced_is_whatever_is_said() {
        let env = |name: &str, or: u64| std::env::var(name).map_or(or, |s| s.parse().unwrap());
        let mut seed = env("SEED", 7).wrapping_mul(0x9e3779b97f4a7c15) | 1;
        let mut roll = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 20) as usize % n
        };
        let (mut sure, mut could) = ([0; 3], [0; 3]);
        for round in 0..env("MACHINES", 60000) {
            let count = 2 + roll(5);
            let mut some = |most: usize, i: usize| {
                let mut to: Vec<usize> = (0..roll(most + 1)).map(|_| roll(count)).filter(|&to| to != i).collect();
                to.sort_unstable();
                to.dedup();
                to
            };
            let ways: Vec<Ways> = (0..count)
                .map(|i| {
                    let (must, asks, puts) = (some(2, i), some(1, i), some(1, i));
                    let may = some(2, i).into_iter().filter(|to| !must.contains(to)).map(|to| (to, true)).collect();
                    Ways { must, may, asks, puts }
                })
                .collect();
            let these: Vec<bool> = (0..count).map(|_| roll(3) == 0).collect();
            let may: Vec<(usize, usize)> = ways.iter().enumerate().flat_map(|(i, w)| w.may.iter().map(move |m| (i, m.0))).collect();
            if may.len() > 9 {
                continue;
            }
            let each = |counts: Counts| {
                (0..1usize << may.len()).all(|so| {
                    let mut must: Vec<Vec<usize>> = ways.iter().map(|w| w.must.clone()).collect();
                    may.iter().enumerate().filter(|(k, _)| so >> k & 1 == 1).for_each(|(_, &(i, to))| must[i].push(to));
                    comes(&must, &ways, &these, counts)
                })
            };
            let some: Vec<Option<Ways>> = ways.iter().cloned().map(Some).collect();
            for (k, counts) in [Counts::Once, Counts::AtAMoment, Counts::Lasting].into_iter().enumerate() {
                let (is, all) = (forced(&some, &[0], &these, counts)[0], each(counts));
                assert!(!is || all, "game {round}, {counts:?}: proven, and there is a way without\n{ways:#?}\n{these:?}");
                assert!(!all || is || !may.is_empty(), "game {round}, {counts:?}: all is said, and it is not found\n{ways:#?}\n{these:?}");
                (sure[k], could[k]) = (sure[k] + is as usize, could[k] + all as usize);
            }
            // From wherever it is, what may come back is found by brute force too.
            let open: Vec<Option<Ways>> = ways.iter().map(|w| Some(Ways { asks: (0..count).collect(), puts: vec![], ..w.clone() })).collect();
            let back = come_back(&some);
            for this in (0..count).filter(|&i| !ways[i].must.is_empty()) {
                let only: Vec<bool> = (0..count).map(|i| i == this).collect();
                let open: Vec<Ways> = open.iter().flatten().cloned().collect();
                let ever = (0..1usize << may.len()).any(|so| {
                    let mut must: Vec<Vec<usize>> = ways.iter().map(|w| w.must.clone()).collect();
                    may.iter().enumerate().filter(|(k, _)| so >> k & 1 == 1).for_each(|(_, &(i, to))| must[i].push(to));
                    comes(&must, &open, &only, Counts::Once)
                });
                assert_eq!(back[this], ever, "game {round}: whether it may come back to {this}\n{ways:#?}");
            }
        }
        println!("proven {sure:?} of {could:?} that are so whatever is said");
    }
}
