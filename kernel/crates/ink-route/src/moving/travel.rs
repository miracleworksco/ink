//! What the clamps alone can tell us, whichever way the sliders got there.
//! All bounds here are outward. A failure names a pose, never just a box
//! whose ends might be too far apart at different moments.
use super::*;
use interval::un;

#[derive(Debug)]
pub enum Reach {
    /// Length covers the distance between the lead tips over the whole
    /// travel. Obstacles and bending can still consume the spare length.
    Covers,
    /// Its lead tips are farther apart than all of it, by this many
    /// mm at the worst pose met.
    Short {
        wire: usize,
        at: Ctx,
        by: f64,
    },
    Unknown,
}

#[derive(Debug)]
pub struct Travel {
    pub reach: Reach,
    /// A wire and a pose at which it reaches by distance alone, yet
    /// cannot keep the given bend radius. None means not settled.
    pub tight_bend: Option<(usize, Ctx)>,
}

type Vector = [I; 3];

fn size(v: Vector) -> I {
    let [x, y, z] = v.map(|a| un(UnOp::Square, a));
    un(UnOp::Sqrt, add_o(add_o(x, y), z))
}

fn difference(a: Vector, b: Vector) -> Vector {
    std::array::from_fn(|i| sub_o(a[i], b[i]))
}

// Every point of the wire is within length L by way of its two pins.
// Enclose that ellipsoid throughout the gap. Even inside this box an
// obstacle can be too far from the two pins taken together.
pub(super) struct Possible {
    pins: [[I; 3]; 2],
    length: I,
    pub(super) room: [I; 3],
}

impl Possible {
    pub(super) fn of(line: &Line, over: &Ctx, gap: f64) -> Self {
        let pins: [[I; 3]; 2] = line.ends.map(|e| std::array::from_fn(|i| eval::eval_interval(&e.tapes[i], over, [I::point(0.); 3], None)));
        let length = add_o(I::point(line.length), I::point(OFF));
        let pad = add_o(I::point(line.radius), I::point(gap));
        let half = I::point(0.5);
        let [a, b] = pins;
        // Along x the half-width is sqrt(L² - dy² - dz²)/2. Reflect
        // one pin in a plane of constant x and use the triangle inequality.
        let sq = |v| un(UnOp::Square, v);
        let room = std::array::from_fn(|i| {
            let delta = |k: usize| sq(sub_o(a[k], b[k]));
            let width = sub_o(sq(length), add_o(delta((i + 1) % 3), delta((i + 2) % 3)));
            let span = if width.is_finite() && width.hi >= 0. { un(UnOp::Sqrt, I::new(0., width.hi)) } else { length };
            let r = add_o(mul_o(half, span), pad).hi;
            add_o(mul_o(half, add_o(a[i], b[i])), I::new(-r, r))
        });
        Self { pins, room, length: add_o(length, add_o(pad, pad)) }
    }

    // A point within pad of the wire may be farther by pad from each
    // pin. Discard a cell only if the sum is too large or it is empty.
    pub(super) fn clear(&self, field: &Tape, ctx: &Ctx) -> bool {
        let mut stack = vec![self.room];
        for _ in 0..256 {
            let Some(cell) = stack.pop() else { return true };
            let [a, b] = self.pins.map(|p| size(difference(p, cell)));
            if add_o(a, b).lo > self.length.hi || eval::eval_interval(field, ctx, cell, None).lo > 0. {
                continue;
            }
            let k = (0..3).max_by(|&i, &j| (cell[i].hi - cell[i].lo).total_cmp(&(cell[j].hi - cell[j].lo))).unwrap();
            let (lo, hi) = (cell[k].lo, cell[k].hi);
            let (mid, _, more) = halved(lo, hi);
            if !more {
                return false;
            }
            let (mut left, mut right) = (cell, cell);
            left[k].hi = mid;
            right[k].lo = mid;
            stack.extend([left, right]);
        }
        stack.is_empty()
    }
}

fn normalized(v: Vector) -> Option<Vector> {
    let n = size(v);
    (n.lo > 0. && n.is_finite()).then(|| v.map(|x| div_o(x, n)))
}

/// At radius >= R, a unit tangent can change by at most s/R in distance
/// s. With d its initial distance from the unit chord, the loss of reach
/// per mm is half the squared tangent-to-chord distance, hence at least
/// max(0,d-s/R)^2 / 2. Integrate over the nearer half from each end.
fn lost(d: I, length: I, r: I) -> I {
    let end = sub_o(d, div_o(length, mul_o(I::point(2.), r)));
    let end = I::new(end.lo.max(0.), end.hi.max(0.));
    let cube = |x| mul_o(un(UnOp::Square, x), x);
    div_o(mul_o(r, sub_o(cube(d), cube(end))), I::point(6.))
}

struct Clamp {
    tip: Vector,
    exit: Vector,
    row: Vector,
}

impl Clamp {
    fn over(e: &End, lead: f64, ctx: &Ctx) -> Option<Self> {
        let [point, exit, row]: [Vector; 3] = std::array::from_fn(|i| std::array::from_fn(|j| eval::eval_interval(&e.tapes[i * 3 + j], ctx, [I::point(0.); 3], None)));
        let (exit, row) = (normalized(exit)?, normalized(row)?);
        let tip = std::array::from_fn(|i| add_o(point[i], mul_o(exit[i], I::point(lead))));
        Some(Self { tip, exit, row })
    }

    fn pin(&self, offset: I) -> Vector {
        std::array::from_fn(|i| add_o(self.tip[i], mul_o(self.row[i], offset)))
    }
}

impl Free {
    /// Length against clamp separation over every combination of sliders.
    /// Supply both ends in the frame of their nearest common part before
    /// compiling the two [End]s. Rigid motion of that part cannot change
    /// reach or bend, but consumes subdivisions in world coordinates.
    /// Use world coordinates for settling under gravity.
    /// Check poses individually for impossible bends. A path or a single
    /// pose and its actual rest are needed for anything more.
    pub fn travel(&self, ends: [&End; 2], ctx: &Ctx) -> Travel {
        let mut answer = Travel { reach: Reach::Unknown, tight_bend: None };
        if !self.valid() || !free::supplied(ends, ctx) || self.count > loose::MAX_WIRES || !ends.iter().all(|e| e.lead.is_finite()) {
            return answer;
        }
        // (As they are given: one that is rounded up proves too much.)
        let leads = ends.map(|e| e.lead);
        let length = sub_o(sub_o(I::point(self.length), I::point(leads[0])), I::point(leads[1]));
        let r = I::point(self.kind.bend);
        // Distance is convex along the row, so either outside wire
        // reaches at least as far as any inside.
        let offset = mul_o(I::point(self.pitch), I::point((self.count - 1) as f64 / 2.));
        let check = |c: &Ctx, witness: bool, answer: &mut Travel| {
            let Some(a) = Clamp::over(ends[0], leads[0], c) else { return false };
            let Some(b) = Clamp::over(ends[1], leads[1], c) else { return false };
            let mut covers = true;
            for wire in [0, self.count - 1] {
                let off = if wire == 0 { -offset } else { offset };
                let delta = difference(b.pin(off), a.pin(off));
                let spare = sub_o(length, size(delta));
                covers &= spare.lo >= 0.;
                // (Leads that overlap here are not gone straight for in full: then it is held to how far its pins are apart.)
                let pins = |k: usize| Clamp::over(ends[k], 0., c).map(|p| p.pin(off));
                let far = size(difference(pins(1).unwrap_or([I::ENTIRE; 3]), pins(0).unwrap_or([I::ENTIRE; 3])));
                let overlap = witness && !(far.lo >= add_o(I::point(leads[0]), I::point(leads[1])).hi);
                if overlap {
                    let by = -sub_o(I::point(self.length), far).hi;
                    if by > 0. && !matches!(answer.reach, Reach::Short { by: worst, .. } if worst >= by) {
                        answer.reach = Reach::Short { wire, at: c.clone(), by };
                    }
                } else if witness {
                    if spare.hi < 0. {
                        let by = -spare.hi;
                        if !matches!(answer.reach, Reach::Short { by: worst, .. } if worst >= by) {
                            answer.reach = Reach::Short { wire, at: c.clone(), by };
                        }
                        return false;
                    }
                    let out = b.exit.map(|x| -x);
                    let turn = size(difference(a.exit, out));
                    if spare.lo >= 0.
                        && (turn.lo > div_o(length, r).hi
                            || normalized(delta).is_some_and(|along| {
                                let loss = |t| lost(size(difference(t, along)), length, r);
                                add_o(loss(a.exit), loss(out)).lo > spare.hi
                            }))
                    {
                        answer.tight_bend = Some((wire, c.clone()));
                    }
                }
                if self.count == 1 {
                    break;
                }
            }
            covers
        };
        let inputs = eval::Inputs::of(ends.iter().flat_map(|e| &e.tapes), ctx);
        let axes: Vec<_> = inputs
            .params
            .into_iter()
            .filter(|&k| !ctx.p_spans.is_derived(k) && ctx.p_spans.get(k).is_some_and(|(a, b)| a < b))
            .map(Var::Param)
            .chain(inputs.t.then_some(Var::T))
            .collect();
        let range = |c: &Ctx, axis| match axis {
            Var::Param(k) => c.p_spans.get(k).unwrap(),
            _ => c.t_span.unwrap(),
        };
        let ctx = ctx.into_scope();
        check(&ctx.point(), true, &mut answer);
        // Try corners first for witnesses. Cap their number independently
        // of the number of sliders. Only the interval test can say yes.
        for mask in 0..1usize << axes.len().min(6) {
            let mut c = ctx.clone();
            for (i, &axis) in axes.iter().enumerate() {
                let (lo, hi) = range(&ctx, axis);
                let v = if mask & (1 << i) == 0 { lo } else { hi };
                match axis {
                    Var::Param(k) => c.params[k as usize] = v,
                    _ => c.t = v,
                }
            }
            check(&c.point(), true, &mut answer);
        }
        let mut todo = std::collections::VecDeque::from([(ctx, 0)]);
        for _ in 0..512 {
            let Some((c, depth)) = todo.pop_front() else {
                if !matches!(answer.reach, Reach::Short { .. }) {
                    answer.reach = Reach::Covers;
                }
                break;
            };
            if check(&c, false, &mut answer) {
                continue;
            }
            if axes.is_empty() {
                break;
            }
            let axis = axes[depth % axes.len()];
            let (lo, hi) = range(&c, axis);
            let mid = span_mid((lo, hi));
            if !(lo < mid && mid < hi) {
                break;
            }
            for span in [(lo, mid), (mid, hi)] {
                let part = match axis {
                    Var::Param(k) => c.with_param(k, span),
                    _ => Ctx { t: span_mid(span), t_span: Some(span), ..c.clone() }.into_scope(),
                };
                check(&part.point(), true, &mut answer);
                todo.push_back((part, depth + 1));
            }
        }
        answer
    }
}
