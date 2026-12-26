//! Where wires lie in a cable chain's window (docs/IR.md, Wiring), as those who make the chains advise.
//!
//! Air round each: a tenth of a cable's diameter and 1 mm at least, 15% and 2 mm round an air tube (Tsubaki Kabelschlepp,
//! Technical Handbook 2.04, https://www.ustsubaki.com/wp-content/uploads/kabelschlepp-02-technical_handbook.pdf; igus asks
//! the same tenth, https://www.igus.eu/energy-chain/wiki/filling-rule). Side by side where they fit, their weight even
//! about the middle, the heavy ones outside. Where dividers and shelves part the window, the thickest go first, each in the
//! smallest of the rooms it fits in. Where there is not that much room, each has the same share of the air.
use crate::model::ChainRoom;

/// Air round a line, of its diameter and mm at least: a cable's, and a tube's.
const CABLE: (f64, f64) = (0.10, 1.0);
const TUBE: (f64, f64) = (0.15, 2.0);
/// The least of that air wires are still laid with, for none to touch another: under it the window is full.
const LEAST: f64 = 0.02;

#[derive(Clone, Debug)]
pub(super) struct Lies {
    pub(super) name: String,
    pub(super) radius: f64,
    pub(super) weight: f64,
    pub(super) tube: bool,
    /// Wires of one kind are as good in each other's places.
    pub(super) kind: usize,
    /// Where it comes from and goes on to, across the chain.
    pub(super) side: f64,
}

impl Lies {
    /// The air its maker would have round it.
    pub(super) fn air(&self) -> f64 {
        let (of, least) = if self.tube { TUBE } else { CABLE };
        (of * 2.0 * self.radius).max(least)
    }

    fn cell(&self, share: f64) -> f64 {
        2.0 * self.radius + share * self.air()
    }
}

/// Each wire's place, across and toward the inside of the bend.
#[derive(Debug)]
pub(super) struct Seats {
    pub(super) at: Vec<[f64; 2]>,
}

/// Rows of wires, each left to right, from the wall outside the bend in.
type Rows = Vec<Vec<usize>>;

/// The rows and seats said, or Ink's own.
pub(super) fn seat(rooms: &[ChainRoom], wires: &[Lies], rows: &Rows, seats: &[(usize, [f64; 2])]) -> Result<Seats, String> {
    let free: Vec<usize> = (0..wires.len()).filter(|w| !seats.iter().any(|s| s.0 == *w)).collect();
    let mut at = vec![[0.0; 2]; wires.len()];
    for &(w, p) in seats {
        at[w] = p;
    }
    if free.is_empty() {
        return Ok(Seats { at });
    }
    if !rows.is_empty() {
        if let Some(&left) = free.iter().find(|w| !rows.iter().flatten().any(|r| r == *w)) {
            return Err(format!("its rows leave out wire '{}'", wires[left].name));
        }
        if rooms.len() > 1 {
            return Err(format!("its links part it into {} rooms, and rows are of one: put its wires with (seat WIRE X Y)", rooms.len()));
        }
    }
    let tries = |share: f64| if rows.is_empty() { packed(rooms, wires, &free, share) } else { Some(vec![rows.clone()]).filter(|r| fits(&rooms[0], wires, &r[0], share)) };
    if tries(LEAST).is_none() {
        let area: f64 = free.iter().map(|&w| std::f64::consts::PI * wires[w].radius * wires[w].radius).sum();
        let sizes = rooms.iter().map(|r| format!("{:.1} x {:.1}", r.right - r.left, r.high - r.low)).collect::<Vec<_>>().join(", ");
        return Err(format!("its wires do not fit side by side and over each other in it: {area:.0} mm2 of wire in {sizes} mm. Take a wider chain, or fewer wires"));
    }
    let (mut share, mut over) = (LEAST, 1.0);
    if tries(1.0).is_some() {
        share = 1.0;
    } else {
        for _ in 0..40 {
            let mid = 0.5 * (share + over);
            if tries(mid).is_some() { share = mid } else { over = mid }
        }
    }
    let own = rows.is_empty();
    for (room, laid) in rooms.iter().zip(tries(share).expect("it was tried")) {
        let laid = if own { balanced(wires, laid) } else { laid };
        place(room, wires, &laid, share, &mut at);
    }
    if own {
        uncrossed(rooms, wires, &free, &mut at);
    }
    Ok(Seats { at })
}

/// The thickest first, each in the smallest room it fits in beside those there, row on row.
fn packed(rooms: &[ChainRoom], wires: &[Lies], free: &[usize], share: f64) -> Option<Vec<Rows>> {
    let mut order = free.to_vec();
    order.sort_by(|&a, &b| wires[b].cell(share).total_cmp(&wires[a].cell(share)).then(a.cmp(&b)));
    let mut small: Vec<usize> = (0..rooms.len()).collect();
    let area = |r: &ChainRoom| (r.right - r.left) * (r.high - r.low);
    small.sort_by(|&a, &b| area(&rooms[a]).total_cmp(&area(&rooms[b])).then(a.cmp(&b)));
    let mut out: Vec<Rows> = vec![Vec::new(); rooms.len()];
    for w in order {
        let with = |k: usize| {
            let mut rows = out[k].clone();
            let used = |row: &Vec<usize>| row.iter().map(|&o| wires[o].cell(share)).sum::<f64>();
            match rows.last_mut() {
                Some(row) if used(row) + wires[w].cell(share) <= rooms[k].right - rooms[k].left + 1e-9 => row.push(w),
                _ => rows.push(vec![w]),
            }
            Some((k, rows)).filter(|(k, r)| fits(&rooms[*k], wires, r, share))
        };
        let (k, rows) = small.iter().find_map(|&k| with(k))?;
        out[k] = rows;
    }
    Some(out)
}

fn tall(wires: &[Lies], row: &[usize], share: f64) -> f64 {
    row.iter().map(|&w| wires[w].cell(share)).fold(0.0, f64::max)
}

fn fits(room: &ChainRoom, wires: &[Lies], rows: &Rows, share: f64) -> bool {
    let wide = |row: &Vec<usize>| row.iter().map(|&w| wires[w].cell(share)).sum::<f64>() <= room.right - room.left + 1e-9;
    rows.iter().all(wide) && rows.iter().map(|r| tall(wires, r, share)).sum::<f64>() <= room.high - room.low + 1e-9
}

/// Each row's weight even about the middle, its heavy wires outside, and the heaviest row in the middle of them.
fn balanced(wires: &[Lies], rows: Rows) -> Rows {
    let mut rows: Vec<(f64, Vec<usize>)> = rows
        .into_iter()
        .map(|mut row| {
            row.sort_by(|&a, &b| wires[b].weight.total_cmp(&wires[a].weight).then(a.cmp(&b)));
            let (mut left, mut right, mut sums) = (Vec::new(), Vec::new(), [0.0; 2]);
            for w in row {
                let to = usize::from(sums[1] < sums[0]);
                sums[to] += wires[w].weight;
                if to == 0 { left.push(w) } else { right.push(w) }
            }
            right.reverse();
            left.extend(right);
            (sums[0] + sums[1], left)
        })
        .collect();
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: std::collections::VecDeque<Vec<usize>> = Default::default();
    for (k, (_, row)) in rows.into_iter().enumerate() {
        if k % 2 == 0 { out.push_back(row) } else { out.push_front(row) }
    }
    out.into()
}

/// Rows about the line of the hinges, which bends neither tighter nor wider than the chain, as near as the walls let
/// them; the room a row has left over between its wires.
fn place(room: &ChainRoom, wires: &[Lies], rows: &Rows, share: f64, at: &mut [[f64; 2]]) {
    let height: f64 = rows.iter().map(|r| tall(wires, r, share)).sum();
    let mut floor = (-0.5 * height).clamp(room.low, (room.high - height).max(room.low));
    for row in rows {
        let (used, high) = (row.iter().map(|&w| wires[w].cell(share)).sum::<f64>(), tall(wires, row, share));
        let more = (room.right - room.left - used).max(0.0) / row.len().max(1) as f64;
        let mut left = room.left;
        for &w in row {
            let cell = wires[w].cell(share) + more;
            at[w] = [left + 0.5 * cell, floor + 0.5 * high];
            left += cell;
        }
        floor += high;
    }
}

/// The places as they are, or left for right where one room has them all, whichever wires come to crossing fewer of the
/// others; and among wires of one kind, each the place on its own side.
fn uncrossed(rooms: &[ChainRoom], wires: &[Lies], free: &[usize], at: &mut [[f64; 2]]) {
    let crossed = |at: &[[f64; 2]]| {
        let pair = |(k, &a): (usize, &usize)| free[k + 1..].iter().filter(|&&b| (wires[a].side - wires[b].side) * (at[a][0] - at[b][0]) < -1e-9).count();
        free.iter().enumerate().map(pair).sum::<usize>()
    };
    let sided = |mut at: Vec<[f64; 2]>| {
        let mut kinds: Vec<usize> = free.iter().map(|&w| wires[w].kind).collect();
        kinds.sort_unstable();
        kinds.dedup();
        for kind in kinds {
            let mut of: Vec<usize> = free.iter().copied().filter(|&w| wires[w].kind == kind).collect();
            let mut places: Vec<[f64; 2]> = of.iter().map(|&w| at[w]).collect();
            places.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
            of.sort_by(|&a, &b| wires[a].side.total_cmp(&wires[b].side).then(a.cmp(&b)));
            of.into_iter().zip(places).for_each(|(w, p)| at[w] = p);
        }
        at
    };
    let straight = sided(at.to_vec());
    let [room] = rooms else { return at.copy_from_slice(&straight) };
    let mut other = at.to_vec();
    free.iter().for_each(|&w| other[w][0] = room.left + room.right - other[w][0]);
    let other = sided(other);
    at.copy_from_slice(if crossed(&other) < crossed(&straight) { &other } else { &straight });
}

/// How far a wire's jacket is from the nearest wall of the room it is in, and two jackets from each other.
pub(super) fn to_wall(rooms: &[ChainRoom], radius: f64, at: [f64; 2]) -> f64 {
    let off = |r: &ChainRoom| (at[0] - r.left).min(r.right - at[0]).min(at[1] - r.low).min(r.high - at[1]) - radius;
    rooms.iter().map(off).fold(f64::NEG_INFINITY, f64::max)
}

pub(super) fn between(a: &Lies, p: [f64; 2], b: &Lies, q: [f64; 2]) -> f64 {
    (p[0] - q[0]).hypot(p[1] - q[1]) - a.radius - b.radius
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: ChainRoom = ChainRoom { left: -10.0, right: 10.0, low: -5.0, high: 5.0 };

    fn wire(name: &str, d: f64, weight: f64, side: f64) -> Lies {
        Lies { name: name.into(), radius: 0.5 * d, weight, tube: false, kind: (d * 100.0) as usize, side }
    }

    /// The least any wire is off a wall or another, by the air it is to have there: 1 is what the makers advise.
    fn share(rooms: &[ChainRoom], wires: &[Lies], s: &Seats) -> f64 {
        let mut least = f64::INFINITY;
        for (i, a) in wires.iter().enumerate() {
            least = least.min(to_wall(rooms, a.radius, s.at[i]) / (0.5 * a.air()));
            for (j, b) in wires.iter().enumerate().skip(i + 1) {
                least = least.min(between(a, s.at[i], b, s.at[j]) / (0.5 * (a.air() + b.air())));
            }
        }
        least
    }

    #[test]
    fn a_few_lie_side_by_side_with_their_makers_air_the_heavy_ones_outside() {
        let mut wires = vec![wire("signal", 3.0, 15.0, -1.0), wire("power", 6.0, 90.0, 2.0), wire("air", 4.0, 12.0, 0.0)];
        wires[2].tube = true;
        let s = seat(&[ROOM], &wires, &vec![], &[]).unwrap();
        assert!(s.at.iter().all(|p| p[1] == 0.0) && share(&[ROOM], &wires, &s) >= 1.0 - 1e-9, "{s:?}");
        // The power cable comes from the right, and lies there; the two light ones share the other side.
        assert!(s.at[1][0] > s.at[0][0] && s.at[1][0] > s.at[2][0], "{s:?}");
    }

    #[test]
    fn many_lie_in_rows_none_touching() {
        let wires: Vec<Lies> = (0..18).map(|k| wire(&format!("w{k}"), 1.3, 4.0, k as f64)).collect();
        let room = ChainRoom { left: -5.0, right: 5.0, low: -4.0, high: 4.0 };
        let s = seat(&[room], &wires, &vec![], &[]).unwrap();
        assert!((0.2..1.0).contains(&share(&[room], &wires, &s)), "{s:?}");
        // Alike, they keep the order they come in.
        assert!((1..18).all(|k| s.at[k][0] >= s.at[k - 1][0]), "{s:?}");
        let e = seat(&[ChainRoom { left: -2.0, right: 2.0, low: -2.0, high: 2.0 }], &wires, &vec![], &[]).unwrap_err();
        assert!(e.contains("24 mm2 of wire in 4.0 x 4.0 mm"), "{e}");
    }

    /// A lane for the thick one, and a shelf between two layers of thin ones.
    #[test]
    fn dividers_and_a_shelf_are_rooms_of_their_own() {
        let room = |left: f64, right: f64, low: f64, high: f64| ChainRoom { left, right, low, high };
        let rooms = [room(-23.6, -10.4, -7.0, 8.0), room(-8.4, 23.6, -7.0, -0.2), room(-8.4, 23.6, 1.8, 8.0)];
        let wires = vec![wire("signal", 4.5, 30.0, 0.0), wire("x", 6.0, 60.0, 0.0), wire("spindle", 10.0, 180.0, 0.0), wire("z", 6.0, 60.0, 0.0), wire("probe", 4.5, 30.0, 0.0)];
        let s = seat(&rooms, &wires, &vec![], &[]).unwrap();
        assert!(share(&rooms, &wires, &s) > 0.2 && s.at[2][0] < -10.4 && [0, 1, 3, 4].iter().all(|&w| s.at[w][0] > -8.4), "{s:?}");
        assert!(seat(&rooms, &wires, &vec![vec![0, 1, 2, 3, 4]], &[]).unwrap_err().contains("3 rooms"));
    }

    #[test]
    fn rows_and_seats_are_kept_as_said() {
        let wires = vec![wire("a", 3.0, 15.0, 0.0), wire("b", 3.0, 15.0, 0.0), wire("c", 3.0, 15.0, 0.0)];
        let s = seat(&[ROOM], &wires, &vec![vec![2, 0], vec![1]], &[]).unwrap();
        assert!(s.at[2][0] < s.at[0][0] && s.at[1][1] > s.at[0][1], "{s:?}");
        let s = seat(&[ROOM], &wires, &vec![vec![0, 2]], &[(1, [0.0, 3.0])]).unwrap();
        assert_eq!(s.at[1], [0.0, 3.0]);
        assert!(seat(&[ROOM], &wires, &vec![vec![0, 2]], &[]).unwrap_err().contains("leave out wire 'b'"));
    }
}
