use super::linalg::{Lu, cholesky};
use super::types::Fail;

/// What is left of each row's drive at some accelerations, and the load on each lossy coupling's end there
/// (`Balance::loads`).
pub(super) type Read<'a> = dyn FnMut(&[f64]) -> Result<(Vec<f64>, Vec<f64>), Fail> + 'a;

/// Each lossy coupling's end, whether power enters it under these loads.
pub(super) fn ways(loads: &[f64]) -> Vec<bool> {
    loads.iter().map(|x| *x > 0.0).collect()
}

/// A load within this share of what a first probe changes it by is at its change of sign: nearer, a difference of
/// the efforts is their rounding (as a column's probes are taken no nearer).
const NEAR: f64 = 1e-6;

/// The most changes of sign at one point whose every side is read (2 to their number of sides).
const CHANGES: usize = 4;

/// Two loads whose ways are within this of one another, each entry, change sign across one plane: a coupling's two
/// ends, read from one tension. Measured 2026-12-05 over this crate's tests: of the 1087 pairs taken for one plane,
/// 1076 are alike to the bit and none is further apart than 1e-18.
const SAME: f64 = 16.0 * f64::EPSILON;

/// How what is left of the rows' drives changes with each acceleration, read on the ways power passes the couplings
/// at `acc`: the efforts are linear in the accelerations there, so a difference that stays on them is their
/// slope, and one that crosses to other ways (a nut's load changing sign under the probe) is not. Each column is
/// probed forward, then back, then nearer, until the probe keeps the ways.
///
/// Where a load is zero at `acc`, the ways change there, and there is a slope to each side of the change. Each is
/// read whole, from a point on its side, every column on that side's ways: a column from one side beside a column
/// from the other is the slope of neither. Which sides there are is not the probes' to say: with two
/// loads changing sign together, the probes along the accelerations' axes may all fall to the two sides on which the
/// loads take one sign, and none between the two changes. So the sides are found from the loads
/// themselves: each is linear in the accelerations, its change of sign a plane through the point, and every way of
/// signs the planes allow is a side, a point inside it found from the loads' slopes.
///
/// Two loads change sign across one plane only where their ways are the same to their rounding (`SAME`). Two planes
/// nearer one another than a probe resolves (`NEAR`) and not the same have a side between them, a wedge too thin for
/// a point inside it to be read from, and what an acceleration costs there is not known: the slope is then not read
/// to every side (such a pair was taken for one plane, and the wedge between them, where both couplings
/// are driven back and an acceleration costs less than nothing, was never asked).
pub(super) struct Slope {
    ways: Vec<bool>,
    /// The most a first probe changes each load by.
    most: Vec<f64>,
    /// On the ways at the point; where it is on their change, to its first side.
    pub(super) jac: Vec<Vec<f64>>,
    /// Where the point is on the change: to each other side of it.
    pub(super) beside: Vec<Vec<Vec<f64>>>,
    /// Whether the point is on the change.
    pub(super) edge: bool,
    /// Whether the slope was read to every side of the change.
    pub(super) whole: bool,
}

/// Columns and rows of a slope: what is left of the drives by each acceleration, and each load by each.
type Slopes = (Vec<Vec<f64>>, Vec<Vec<f64>>);

/// The least step with a + 1 along every one of `rows` (each a unit way), or none where no step is: the point
/// deepest inside the side of each row's plane it points to. It is the least step meeting those of the rows it
/// meets with no room to spare, so each set of them is tried.
fn inside(rows: &[Vec<f64>]) -> Option<Vec<f64>> {
    let n = rows.first()?.len();
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    let mut best: Option<(f64, Vec<f64>)> = None;
    for set in 1u32..1 << rows.len() {
        let met: Vec<&Vec<f64>> = rows.iter().enumerate().filter(|(h, _)| set >> h & 1 == 1).map(|(_, row)| row).collect();
        let Some(lu) = Lu::of(met.iter().map(|a| met.iter().map(|b| dot(a, b)).collect()).collect()) else { continue };
        let share = lu.solve(&vec![1.0; met.len()]);
        let step: Vec<f64> = (0..n).map(|j| met.iter().zip(&share).map(|(row, x)| x * row[j]).sum()).collect();
        let length = dot(&step, &step).sqrt();
        if length.is_finite() && rows.iter().all(|row| dot(row, &step) >= 1.0 - 1e-9) && best.as_ref().is_none_or(|b| length < b.0) {
            best = Some((length, step));
        }
    }
    best.map(|b| b.1)
}

impl Slope {
    /// What is left of the drives and the loads with the acceleration `j` moved by `by`.
    fn probe(read: &mut Read, acc: &[f64], j: usize, by: f64, fixed: &[usize]) -> Result<(Vec<f64>, Vec<f64>), Fail> {
        let mut moved = acc.to_vec();
        moved[j] += by;
        let (mut r, loads) = read(&moved)?;
        fixed.iter().for_each(|&i| r[i] = 0.0);
        Ok((r, loads))
    }

    /// The slope's columns at `acc` on the ways there, each from the first probe to keep them (of sizes from `reach`
    /// down; `first` each column's probe by its `reach`, where read already), and with them the loads' own slopes:
    /// none where a column has no such probe.
    fn columns(
        read: &mut Read,
        acc: &[f64],
        r: &[f64],
        loads: &[f64],
        reach: &[f64],
        fixed: &[usize],
        mut first: Vec<Option<(Vec<f64>, Vec<f64>)>>,
    ) -> Result<Option<Slopes>, Fail> {
        let (n, here) = (acc.len(), ways(loads));
        let (mut jac, mut lean) = (vec![vec![0.0; n]; n], vec![vec![0.0; n]; loads.len()]);
        for j in 0..n {
            if fixed.contains(&j) {
                jac[j][j] = -1.0;
                continue;
            }
            let mut column = |by: f64, known: Option<(Vec<f64>, Vec<f64>)>| -> Result<bool, Fail> {
                let (rj, at) = match known {
                    Some(known) => known,
                    None => Slope::probe(read, acc, j, by, fixed)?,
                };
                if ways(&at) != here {
                    return Ok(false);
                }
                (0..n).for_each(|i| jac[i][j] = (rj[i] - r[i]) / by);
                (0..loads.len()).for_each(|k| lean[k][j] = (at[k] - loads[k]) / by);
                Ok(true)
            };
            let mut found = column(reach[j], first.get_mut(j).and_then(Option::take))?;
            let mut by = reach[j];
            // Down to 1e-6 of the first probe: nearer, the difference is the efforts' rounding.
            while !found && by >= NEAR * reach[j] {
                found = column(-by, None)?;
                if !found {
                    by *= 0.125;
                    found = column(by, None)?;
                }
            }
            if !found {
                return Ok(None);
            }
        }
        Ok(Some((jac, lean)))
    }

    pub(super) fn at(read: &mut Read, acc: &[f64], last: &[f64], r: &[f64], loads: &[f64], fixed: &[usize]) -> Result<Slope, Fail> {
        let n = acc.len();
        let reach: Vec<f64> = acc.iter().zip(last).map(|(a, l)| 1e-4 * a.abs().max(l.abs()).max(1.0)).collect();
        // Each column's first probe, and by it how far that probe moves each load.
        let (mut first, mut moves) = (vec![None; n], vec![vec![0.0; n]; loads.len()]);
        for j in (0..n).filter(|j| !fixed.contains(j)) {
            let (rj, at) = Slope::probe(read, acc, j, reach[j], fixed)?;
            (0..loads.len()).for_each(|k| moves[k][j] = at[k] - loads[k]);
            first[j] = Some((rj, at));
        }
        let most: Vec<f64> = moves.iter().map(|by| by.iter().fold(0.0f64, |m, x| m.max(x.abs()))).collect();
        let on = Slope::changing(loads, &most);
        let none = || Fail::Unbalanced {
            locked: false,
            why: "the ways power passes their couplings change there with every acceleration tried: how the efforts change with them is not found".into(),
        };
        let here = ways(loads);
        if on.is_empty() {
            let (jac, _) = Slope::columns(read, acc, r, loads, &reach, fixed, first)?.ok_or_else(none)?;
            return Ok(Slope { ways: here, most, jac, beside: Vec::new(), edge: false, whole: true });
        }
        // The planes those loads change sign across, in the probes' own measure (a step of 1 along an acceleration
        // its first probe): each its unit way, and the loads that change sign across it with the side each enters to.
        // The two ends of one coupling change together, each to its own side of one plane.
        let mut planes: Vec<(Vec<f64>, Vec<(usize, f64)>)> = Vec::new();
        // Whether two planes not the same are nearer than a probe resolves: the side between them is not read.
        let mut narrow = false;
        for &k in &on {
            let length = moves[k].iter().map(|x| x * x).sum::<f64>().sqrt();
            let way: Vec<f64> = moves[k].iter().map(|x| x / length).collect();
            let along = |plane: &[f64]| plane.iter().zip(&way).map(|(a, b)| a * b).sum::<f64>().signum();
            // The plane nearest this load's way, and how far from it, the most of any entry.
            let apart = |plane: &[f64]| plane.iter().zip(&way).map(|(a, b)| (along(plane) * a - b).abs()).fold(0.0, f64::max);
            match planes.iter_mut().map(|p| (apart(&p.0), p)).min_by(|a, b| a.0.total_cmp(&b.0)).filter(|p| p.0 <= NEAR) {
                // With the nearest where they are not the same, for a slope to step by: no probe tells them apart.
                Some((gap, plane)) => {
                    narrow |= gap > SAME;
                    let side = along(&plane.0);
                    plane.1.push((k, side));
                }
                None => planes.push((way, vec![(k, 1.0)])),
            }
        }
        let mut sides: Vec<(Vec<bool>, Vec<Vec<f64>>)> = Vec::new();
        // More changes at one point than are tried every way of: the slope is not known to every side.
        let mut whole = planes.len() <= CHANGES;
        for signs in 0u32..if whole { 1 << planes.len() } else { 0 } {
            let side = |h: usize| if signs >> h & 1 == 0 { 1.0 } else { -1.0 };
            let rows: Vec<Vec<f64>> = planes.iter().enumerate().map(|(h, p)| p.0.iter().map(|x| side(h) * x).collect()).collect();
            // No point is to this side of them all: the planes leave no such side.
            let Some(step) = inside(&rows) else { continue };
            // A point there, its largest move one probe.
            let far = step.iter().fold(0.0f64, |m, x| m.max(x.abs()));
            let at: Vec<f64> = (0..n).map(|j| acc[j] + reach[j] * step[j] / far).collect();
            let (mut r_at, loads_at) = read(&at)?;
            fixed.iter().for_each(|&i| r_at[i] = 0.0);
            let mut want = here.clone();
            for (h, plane) in planes.iter().enumerate() {
                plane.1.iter().for_each(|&(k, enters)| want[k] = side(h) * enters > 0.0);
            }
            // Probes that stay inside: the point is 1 / far of a probe from the nearest plane.
            let inner: Vec<f64> = reach.iter().map(|x| 0.3 * x / far).collect();
            let read_there = if ways(&loads_at) == want { Slope::columns(read, &at, &r_at, &loads_at, &inner, fixed, Vec::new())? } else { None };
            // The side is as the loads' slopes at the point say only where the loads have those slopes on it too: a
            // load another coupling's loss feeds changes its slope across that coupling's change, and the sides are
            // then not these.
            let agrees = |lean: &[Vec<f64>]| on.iter().all(|&k| (0..n).all(|j| (lean[k][j] * reach[j] - moves[k][j]).abs() <= 1e-4 * most[k]));
            match read_there {
                Some((jac, lean)) if agrees(&lean) => sides.push((want, jac)),
                _ => whole = false,
            }
        }
        // First the side the point's own ways are of, where it is one.
        if let Some(own) = sides.iter().position(|s| s.0 == here) {
            sides.swap(0, own);
        }
        let mut sides = sides.into_iter().map(|s| s.1);
        let jac = match sides.next() {
            Some(jac) => jac,
            None => Slope::columns(read, acc, r, loads, &reach, fixed, first)?.ok_or_else(none)?.0,
        };
        Ok(Slope { ways: here, most, jac, beside: sides.collect(), edge: true, whole: whole && !narrow })
    }

    /// The loads that change sign at a point, each changed by at most `most` by a first probe: zero there to what
    /// the probes resolve, and not zero whatever the accelerations (a coupling that carries nothing loses nothing
    /// either way).
    fn changing(loads: &[f64], most: &[f64]) -> Vec<usize> {
        (0..loads.len()).filter(|&k| most[k] > 0.0 && loads[k].abs() <= NEAR * most[k]).collect()
    }

    /// Whether this slope, read at a point beside, is the slope at a point of these loads: on the same ways, none
    /// of them at its change of sign.
    pub(super) fn holds_at(&self, loads: &[f64]) -> bool {
        !self.edge && self.ways == ways(loads) && Slope::changing(loads, &self.most).is_empty()
    }

    /// Whether an acceleration costs effort along every motion (the slope's symmetric part), to each side of the
    /// point where the ways change there: the balance found is then the only one. Not known where the slope to one
    /// of them was not read.
    pub(super) fn positive(&self) -> bool {
        let n = self.jac.len();
        self.whole && std::iter::once(&self.jac).chain(&self.beside).all(|jac| cholesky(n, |i, j| -0.5 * (jac[i][j] + jac[j][i]), 0.0).is_some())
    }

    /// The inertia the losses leave, as `mss` is the inertia with none.
    pub(super) fn inertia(&self, fixed: &[usize]) -> Vec<Vec<f64>> {
        let n = self.jac.len();
        (0..n).map(|i| (0..n).map(|j| if fixed.contains(&i) || fixed.contains(&j) { f64::from(u8::from(i == j)) } else { -1e6 * self.jac[i][j] }).collect()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Fail, Slope};

    /// The slope at (3, 3) of what is left of two drives, -M (acc - (3, 3)), M = [[1 + c, -c], [-1, 2]] with c the
    /// one of `sides` for the side of the change, along (1, -1) through the point, that `acc` is on: a screw on a
    /// carriage, its rotor's inertia its load's m r^2 and all it carries twice its load, where the nut's load is zero.
    fn slope(sides: [f64; 2]) -> Slope {
        let cost = |c: f64| [[1.0 + c, -c], [-1.0, 2.0]];
        // The loads on the coupling's two ends: power enters one to one side of the change, the other to the other.
        let mut read = |acc: &[f64]| -> Result<(Vec<f64>, Vec<f64>), Fail> {
            let (by, side) = ([acc[0] - 3.0, acc[1] - 3.0], acc[0] - acc[1]);
            let m = cost(if side > 0.0 { sides[0] } else { sides[1] });
            Ok(((0..2).map(|i| -(m[i][0] * by[0] + m[i][1] * by[1])).collect(), vec![side, -side]))
        };
        let slope = Slope::at(&mut read, &[3.0, 3.0], &[0.0, 0.0], &[0.0, 0.0], &[0.0, 0.0], &[]).unwrap_or_else(|_| panic!("no slope"));
        assert!(slope.edge && slope.whole && slope.beside.len() == 1, "the point is on the change, a slope to either side");
        for (jac, c) in [(&slope.jac, sides[0]), (&slope.beside[0], sides[1])] {
            let m = cost(c);
            assert!((0..2).all(|i| (0..2).all(|j| (jac[i][j] + m[i][j]).abs() < 1e-9)), "each side's slope is its own, whole: {jac:?} against {m:?}");
        }
        slope
    }

    /// Driven back the screw's loss leaves c = EB = -0.5 of its load's inertia, driving 1 / E = 2.5: an
    /// acceleration costs effort along every motion on either side. The forward probes of the two columns land on
    /// opposite sides of the change, and a column from each is [[0.5, -2.5], [-1, 2]], whose symmetric part's
    /// determinant is 0.5 * 2 - 1.75^2 = -2.0625: the slope of neither side, and no reason to refuse the motion.
    #[test]
    fn the_slope_where_the_ways_power_passes_change_is_read_whole_to_either_side() {
        assert!(slope([-0.5, 2.5]).positive());
        // A side on which an acceleration does cost nothing along some motion still says so: with c = -1.5 the
        // screw's own row is -0.5.
        assert!(!slope([-1.5, 2.5]).positive() && !slope([2.5, -1.5]).positive());
    }
}
