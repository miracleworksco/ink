//! Rigid pieces placed along a moving path: a belt's teeth and the slabs and sectors of its band, a chain's links.
//!
//! The motion table (motion.rs) stores where the path's own pieces are, a frame each: a run's, its x along it from its
//! start, and a wrap's, about its centre, its x to where the wrap starts. A piece of the belt is worked out from those
//! for each picture, so its places cost nothing to keep and are exact on a wrap, however far apart the moments stored.

type M = [f64; 12];
type V = [f64; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Line,
    /// Radius, mm of path a radian, and the way round z (1 counter-clockwise, -1 clockwise).
    Arc {
        r: f64,
        rho: f64,
        way: f64,
    },
}

/// Where along the path a piece is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum At {
    /// `u` mm of material from the path's start, where the shift is 0. `chord`: a link's middle, half this much
    /// material to each of its ends.
    Material { u: f64, chord: Option<f64> },
    /// One of `n` alike that cover path piece `seg` from end to end, each `size` of it: mm of a run, radians of a wrap.
    Cover { seg: usize, k: usize, n: usize, size: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Train {
    /// The first of its frames among the table's (`Trains::frames` counts them all): one a path piece, then an open
    /// path's end, then the shift, along x.
    pub first: usize,
    pub segs: Vec<Seg>,
    /// Stations along each path piece a mm of material.
    pub stretch: Vec<f64>,
    pub closed: bool,
    /// Placed instance, and where it is.
    pub members: Vec<(usize, At)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trains {
    pub trains: Vec<Train>,
    /// How many frames they have, after the placed instances in the table.
    pub frames: usize,
}

fn col(m: &M, k: usize) -> V {
    [m[k], m[4 + k], m[8 + k]]
}
fn add(a: V, b: V, s: f64) -> V {
    std::array::from_fn(|k| a[k] + b[k] * s)
}
fn dot(a: V, b: V) -> f64 {
    (0..3).map(|k| a[k] * b[k]).sum()
}

/// `m` about its own z by `th`, then moved (x, y) in the turned axes.
fn turned(m: &M, th: f64, x: f64, y: f64) -> M {
    let (ax, ay, az, o) = (col(m, 0), col(m, 1), col(m, 2), col(m, 3));
    let (s, c) = th.sin_cos();
    let bx: V = std::array::from_fn(|k| ax[k] * c + ay[k] * s);
    let by: V = std::array::from_fn(|k| ay[k] * c - ax[k] * s);
    let o = add(add(o, bx, x), by, y);
    std::array::from_fn(|i| [bx, by, az, o][i % 4][i / 4])
}

/// The path as it is at a moment: each piece's frame, its length along the path (its turn, for a wrap), and the
/// material before it.
pub struct Path<'a> {
    train: &'a Train,
    frames: Vec<M>,
    sizes: Vec<f64>,
    pub(crate) before: Vec<f64>,
    shift: f64,
}

impl Train {
    /// How many frames it reads from the table.
    pub fn n_frames(&self) -> usize {
        self.segs.len() + usize::from(!self.closed) + 1
    }

    pub fn path(&self, frames: &[[f32; 12]]) -> Path<'_> {
        let n = self.segs.len();
        let wide = |k: usize| frames[k].map(f64::from);
        let own: Vec<M> = (0..n).map(wide).collect();
        let shift = wide(self.n_frames() - 1)[3];
        // Where piece k starts: a run's frame's origin, a wrap's first point.
        let start = |k: usize| match self.segs.get(k) {
            Some(Seg::Line) => col(&own[k], 3),
            Some(Seg::Arc { r, .. }) => add(col(&own[k], 3), col(&own[k], 0), *r),
            None if self.closed => match self.segs[0] {
                Seg::Line => col(&own[0], 3),
                Seg::Arc { r, .. } => add(col(&own[0], 3), col(&own[0], 0), r),
            },
            None => col(&wide(n), 3),
        };
        let (mut sizes, mut before) = (Vec::with_capacity(n), vec![0.0]);
        for (k, seg) in self.segs.iter().enumerate() {
            let to = add(start(k + 1), col(&own[k], 3), -1.0);
            let (size, stations) = match seg {
                Seg::Line => {
                    let l = dot(to, col(&own[k], 0));
                    (l, l)
                }
                Seg::Arc { rho, way, .. } => {
                    let turn = (way * dot(to, col(&own[k], 1)).atan2(dot(to, col(&own[k], 0)))).rem_euclid(std::f64::consts::TAU);
                    // (A wheel the belt only touches: no turn, not a whole one.)
                    let turn = if turn > std::f64::consts::TAU - 1e-4 { 0.0 } else { turn };
                    (turn, turn * rho)
                }
            };
            sizes.push(size);
            before.push(before[k] + stations / self.stretch[k]);
        }
        Path { train: self, frames: own, sizes, before, shift }
    }

    /// The material the whole path holds.
    pub fn material(&self, frames: &[[f32; 12]]) -> f64 {
        *self.path(frames).before.last().unwrap()
    }
}

impl Path<'_> {
    /// Each path piece's length, mm, or its turn, radians.
    pub fn sizes(&self) -> &[f64] {
        &self.sizes
    }

    pub fn place(&self, at: &At) -> M {
        let t = self.train;
        match *at {
            At::Material { u, chord } => {
                let whole = *self.before.last().unwrap();
                let u = if t.closed { (u + self.shift).rem_euclid(whole) } else { u + self.shift };
                let k = self.before[1..].partition_point(|&b| b <= u).min(t.segs.len() - 1);
                let s = (u - self.before[k]) * t.stretch[k];
                match t.segs[k] {
                    Seg::Line => turned(&self.frames[k], 0.0, s, 0.0),
                    Seg::Arc { r, rho, way } => {
                        // At the wrap's point, x along travel: a quarter turn on from the radius.
                        let sag = chord.map_or(0.0, |half| r * (1.0 - (half * t.stretch[k] / rho).cos()));
                        let quarter = way * std::f64::consts::FRAC_PI_2;
                        turned(&self.frames[k], way * s / rho + quarter, 0.0, way * (sag - r))
                    }
                }
            }
            At::Cover { seg, k, n, size } => {
                let step = if n > 1 { k as f64 * (self.sizes[seg] - size) / (n - 1) as f64 } else { 0.0 };
                match t.segs[seg] {
                    Seg::Line => turned(&self.frames[seg], 0.0, step, 0.0),
                    Seg::Arc { way, .. } => turned(&self.frames[seg], way * step, 0.0, 0.0),
                }
            }
        }
    }
}

impl Trains {
    /// Each member placed in `out`, whose tail (from `n`) is the frames.
    pub fn place(&self, out: &mut [[f32; 12]], n: usize) {
        let (instances, frames) = out.split_at_mut(n);
        for t in &self.trains {
            let path = t.path(&frames[t.first..]);
            for (i, at) in &t.members {
                instances[*i] = path.place(at).map(|v| v as f32);
            }
        }
    }
}
