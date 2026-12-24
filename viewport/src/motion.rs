use crate::train::Trains;
use std::sync::Arc;

pub const IDENTITY: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

/// Moving instances that move as one rigid body: each member is its leader's transform times a
/// constant offset.
#[derive(Clone, Debug, PartialEq)]
pub struct RigidGroup {
    /// Placed instance indices in this rigid group; `members[0]` is the leader.
    pub members: Vec<usize>,
    /// Constant relative 3x4 row-major rigid transform from leader to each member:
    /// `world(members[j], t) = group_xf[t * n_groups + g] * rel[j]`.
    /// `rel[0]` is `IDENTITY`.
    pub rel: Vec<[f32; 12]>,
}

/// The placements of every instance at each moment, kept as rigid groups: still instances once in
/// `base`, each moving group as one leader transform per moment (a model of 1,155 instances and
/// 7,553 moments holds a few dozen leader tracks rather than 8.7 million transforms).
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub times: Vec<f64>,
    /// Moment-0 (and static) transforms for every placed instance (`len == n_instances`).
    pub base: Vec<[f32; 12]>,
    /// Moving instances factored into rigid kinematic groups (static instances omitted).
    pub groups: Vec<RigidGroup>,
    /// Flat `[frame * groups.len() + g]` leader transforms (`times.len() * groups.len()`).
    /// `Arc` makes `Table::clone()` O(1) with zero memory duplication.
    pub group_xf: Arc<[[f32; 12]]>,
    /// Pieces placed along a moving path, whose own frames follow the placed instances in `base` and the groups.
    pub trains: Arc<Trains>,
}

/// How far a member may stray from its leader times its offset and still ride with it: rotation
/// entries, then translation entries (mm).
const ROT_TOL: f32 = 1e-4;
const MOVE_TOL: f32 = 1e-3;

impl Table {
    pub fn n_instances(&self) -> usize {
        self.base.len() - self.trains.frames
    }

    pub fn n_frames(&self) -> usize {
        self.times.len()
    }

    pub fn from_rigid_groups(times: Vec<f64>, base: Vec<[f32; 12]>, groups: Vec<RigidGroup>, group_xf: Vec<[f32; 12]>) -> Self {
        debug_assert_eq!(group_xf.len(), times.len() * groups.len());
        Self { times, base, groups, group_xf: group_xf.into(), trains: Arc::default() }
    }

    /// A table of moving `tracks`, each instances sharing one transform per moment, factored into
    /// rigid groups: a track joins a group when its leader times one constant offset follows it
    /// at every moment.
    pub fn from_tracks(times: Vec<f64>, mut base: Vec<[f32; 12]>, tracks: Vec<(Vec<usize>, Vec<[f32; 12]>)>) -> Self {
        struct Building {
            lead: Vec<[f32; 12]>,
            inv0: Option<[f64; 12]>,
            members: Vec<usize>,
            rel: Vec<[f32; 12]>,
        }
        let nt = times.len();
        let samples = [nt / 4, nt / 2, (3 * nt) / 4, nt.saturating_sub(1)];
        let mut built: Vec<Building> = Vec::new();
        for (members, xf) in tracks {
            assert_eq!(xf.len(), nt, "a track of {} moments in a table of {nt}", xf.len());
            if members.is_empty() || nt == 0 {
                continue;
            }
            for &i in &members {
                base[i] = xf[0];
            }
            if xf.iter().all(|x| *x == xf[0]) {
                continue;
            }
            let mut rel_of = None;
            let mut into = None;
            for (g, b) in built.iter().enumerate() {
                let lead = &b.lead;
                if xf[0] == lead[0] && samples.iter().all(|&t| xf[t] == lead[t]) && xf == *lead {
                    (rel_of, into) = (Some(IDENTITY), Some(g));
                    break;
                }
                let Some(inv0) = &b.inv0 else { continue };
                let rel = mul34_f64_f32(inv0, &xf[0]);
                let close = |t: usize| {
                    let p = mul34_f32(&lead[t], &rel);
                    (0..12).all(|c| (p[c] - xf[t][c]).abs() <= if c % 4 < 3 { ROT_TOL } else { MOVE_TOL })
                };
                if samples.iter().all(|&t| close(t)) && (0..nt).all(close) {
                    (rel_of, into) = (Some(rel), Some(g));
                    break;
                }
            }
            match (into, rel_of) {
                (Some(g), Some(rel)) => {
                    built[g].rel.extend(std::iter::repeat_n(rel, members.len()));
                    built[g].members.extend(members);
                }
                _ => built.push(Building { inv0: inv34_f64(&xf[0]), rel: vec![IDENTITY; members.len()], members, lead: xf }),
            }
        }
        let ng = built.len();
        let mut group_xf = Vec::with_capacity(nt * ng);
        for t in 0..nt {
            group_xf.extend(built.iter().map(|b| b.lead[t]));
        }
        let groups = built.into_iter().map(|b| RigidGroup { members: b.members, rel: b.rel }).collect();
        Self::from_rigid_groups(times, base, groups, group_xf)
    }

    /// A table of every instance's transform at every moment (`xf[moment][instance]`).
    pub fn made(times: Vec<f64>, xf: Vec<Vec<[f32; 12]>>) -> Self {
        let base = xf.first().cloned().unwrap_or_default();
        let tracks = (0..base.len()).filter(|&i| xf.iter().any(|row| row[i] != base[i])).map(|i| (vec![i], xf.iter().map(|row| row[i]).collect())).collect();
        Self::from_tracks(times, base, tracks)
    }

    fn place(out: &mut [[f32; 12]], g: &RigidGroup, lead: &[f32; 12]) {
        for (&i, rel) in g.members.iter().zip(&g.rel) {
            out[i] = if *rel == IDENTITY { *lead } else { mul34_f32(lead, rel) };
        }
    }

    /// `trains` placed too: a table made of the instances and then their frames, as they are first placed.
    pub fn with_trains(mut self, trains: Arc<Trains>) -> Self {
        self.trains = trains;
        let n = self.n_instances();
        self.trains.place(&mut self.base, n);
        self
    }

    /// The trains' members where the frames now in `out` put them, and the frames dropped.
    fn ride(&self, mut out: Vec<[f32; 12]>) -> Vec<[f32; 12]> {
        self.trains.place(&mut out, self.n_instances());
        out.truncate(self.n_instances());
        out
    }

    /// Every instance's transform at moment `frame`.
    pub fn frame_xf(&self, frame: usize) -> Vec<[f32; 12]> {
        let ng = self.groups.len();
        let mut out = self.base.clone();
        for (g, grp) in self.groups.iter().enumerate() {
            Self::place(&mut out, grp, &self.group_xf[frame * ng + g]);
        }
        self.ride(out)
    }

    pub fn at(&self, t: f64) -> (usize, Vec<[f32; 12]>) {
        let m = self.times.len();
        let k = self.times.partition_point(|&x| x <= t).saturating_sub(1).min(m - 1);
        if k + 1 == m || t <= self.times[k] {
            return (k, self.frame_xf(k));
        }
        let (t0, t1) = (self.times[k], self.times[k + 1]);
        let s = (t - t0) / (t1 - t0);
        let wide = |x: &[f32; 12]| x.map(|v| v as f64);
        let ng = self.groups.len();
        let mut out = self.base.clone();
        for (g, grp) in self.groups.iter().enumerate() {
            let (a, b) = (&self.group_xf[k * ng + g], &self.group_xf[(k + 1) * ng + g]);
            let lead = if a == b { *a } else { crate::blend::blend(&wide(a), &wide(b), s).0.map(|v| v as f32) };
            Self::place(&mut out, grp, &lead);
        }
        (k, self.ride(out))
    }

    /// The instances that move, ascending.
    pub fn moving(&self) -> Vec<usize> {
        let n = self.n_instances();
        let mut out: Vec<usize> = self.groups.iter().flat_map(|g| g.members.iter().copied()).filter(|&i| i < n).collect();
        out.extend(self.trains.trains.iter().flat_map(|t| t.members.iter().map(|m| m.0)));
        out.sort_unstable();
        out
    }

    pub fn check_count(&self, placed: usize) -> Result<(), String> {
        if self.times.is_empty() {
            return Err("a table of no moments".into());
        }
        match self.n_instances() {
            n if n == placed => Ok(()),
            n => Err(format!("a table of {n} placed bodies for a dump of {placed}: made from another model, or another revision of it")),
        }
    }

    /// About how many bytes the table holds on the heap.
    pub fn heap_bytes(&self) -> usize {
        let xf = size_of::<[f32; 12]>();
        self.times.len() * size_of::<f64>()
            + self.base.len() * xf
            + self.groups.iter().map(|g| size_of::<RigidGroup>() + g.members.len() * size_of::<usize>() + g.rel.len() * xf).sum::<usize>()
            + self.group_xf.len() * xf
    }
}

/// The inverse of a 3x4 row-major affine transform, in f64; none where it is singular.
pub fn inv34_f64(m: &[f32; 12]) -> Option<[f64; 12]> {
    let f = |i: usize| m[i] as f64;
    let det = f(0) * (f(5) * f(10) - f(6) * f(9)) - f(1) * (f(4) * f(10) - f(6) * f(8)) + f(2) * (f(4) * f(9) - f(5) * f(8));
    if det.abs() < 1e-12 {
        return None;
    }
    let r = [
        [(f(5) * f(10) - f(6) * f(9)) / det, (f(2) * f(9) - f(1) * f(10)) / det, (f(1) * f(6) - f(2) * f(5)) / det],
        [(f(6) * f(8) - f(4) * f(10)) / det, (f(0) * f(10) - f(2) * f(8)) / det, (f(2) * f(4) - f(0) * f(6)) / det],
        [(f(4) * f(9) - f(5) * f(8)) / det, (f(1) * f(8) - f(0) * f(9)) / det, (f(0) * f(5) - f(1) * f(4)) / det],
    ];
    Some(std::array::from_fn(|k| {
        let (row, c) = (k / 4, k % 4);
        if c < 3 { r[row][c] } else { -(r[row][0] * f(3) + r[row][1] * f(7) + r[row][2] * f(11)) }
    }))
}

/// `a * b` for 3x4 row-major affine transforms, `a` in f64, rounded to f32.
fn mul34_f64_f32(a: &[f64; 12], b: &[f32; 12]) -> [f32; 12] {
    std::array::from_fn(|k| {
        let (r, c) = (k / 4, k % 4);
        let t = if c == 3 { a[r * 4 + 3] } else { 0.0 };
        (a[r * 4] * b[c] as f64 + a[r * 4 + 1] * b[4 + c] as f64 + a[r * 4 + 2] * b[8 + c] as f64 + t) as f32
    })
}

/// `a * b` for 3x4 row-major affine transforms.
pub(crate) fn mul34_f32(a: &[f32; 12], b: &[f32; 12]) -> [f32; 12] {
    std::array::from_fn(|k| {
        let (r, c) = (k / 4, k % 4);
        let t = if c == 3 { a[r * 4 + 3] } else { 0.0 };
        a[r * 4] * b[c] + a[r * 4 + 1] * b[4 + c] + a[r * 4 + 2] * b[8 + c] + t
    })
}

pub fn play(time: f64, dt: f64, (t0, t1): (f64, f64)) -> f64 {
    t0 + (time + dt - t0).rem_euclid((t1 - t0).max(1e-9))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playing_runs_on_the_clock_not_the_frames() {
        let span = (0.0, 2.0);
        let run = |dts: &[f64]| dts.iter().fold(0.25, |t, &dt| play(t, dt, span));
        let a = run(&[1.0 / 60.0; 60]);
        let b = run(&[1.0 / 120.0; 120]);
        let c = run(&[0.35, 0.4, 0.25]);
        for x in [a, b, c] {
            assert!((x - 1.25).abs() < 1e-9, "{x}");
        }
        assert!((run(&[1.0, 1.0]) - 0.25).abs() < 1e-9);
    }

    #[test]
    fn between_moments_a_body_moves_on() {
        let (c, s) = (std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2);
        let still = [1.0, 0.0, 0.0, 5.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let table = Table::made(
            vec![0.0, 1.0],
            vec![vec![[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0], still], vec![[0.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0], still]],
        );
        let (k, x) = table.at(0.5);
        assert_eq!(k, 0);
        let eighth = [c, -s, 0.0, 0.0, s, c, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        assert!(x[0].iter().zip(&eighth).all(|(a, b)| (a - b).abs() < 1e-6), "{:?}", x[0]);
        assert_eq!(x[1], still);
        assert_eq!(table.at(-1.0).1, table.frame_xf(0));
        assert_eq!(table.at(7.0).1, table.frame_xf(1));
        assert_eq!(table.moving(), [0]);
    }

    #[test]
    fn narrow_and_non_binary_time_spans_keep_f64_precision() {
        let a = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let b = [1.0, 0.0, 0.0, 10.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let t_end = 0.00005_f64;
        assert_ne!(f64::from(t_end as f32), t_end);
        let micro = Table::made(vec![0.0, t_end], vec![vec![a], vec![b]]);
        assert_eq!(*micro.times.last().unwrap(), t_end);
        assert_eq!(micro.at(t_end).1, vec![b]);

        let narrow = Table::made(vec![1.0, 1.0000002], vec![vec![a], vec![b]]);
        assert_eq!(narrow.times, vec![1.0, 1.0000002]);
        let mid = narrow.at(1.0000001).1[0][3];
        assert!((mid - 5.0).abs() < 1e-3, "mid x = {mid}");
    }
}
