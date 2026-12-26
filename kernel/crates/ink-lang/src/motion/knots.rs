use ink_core::eval::{Ctx, Inputs, eval_interval_scope_every};
use ink_core::graph::{BinOp, Graph, NodeId, UnOp};
use ink_core::interval::{I, div_o, sub_o};
use ink_core::tape::{Op, Tape};

/// Candidate playback keys. Use [`playback_events`] to keep the count of
/// windows left unchecked when the search hits its limit.
pub fn playback_knots(g: &Graph, roots: &[NodeId], params: &[f64], span: (f64, f64)) -> Vec<f64> {
    if roots.is_empty() {
        return vec![];
    }
    search(&Tape::from_roots(g, roots), params, span, ink_kernel::stop::reached, true).0
}

/// Isolate changes of branch and distance extrema on the placement tape.
/// The same range pass bounds every clock, including nonlinear clocks. A
/// nonzero second result counts windows left unsearched at the work limit.
pub fn playback_events(tape: &Tape, params: &[f64], span: (f64, f64), stopped: impl Fn() -> bool) -> (Vec<f64>, usize) {
    search(tape, params, span, stopped, false)
}

fn search(tape: &Tape, params: &[f64], (lo, hi): (f64, f64), stopped: impl Fn() -> bool, walk: bool) -> (Vec<f64>, usize) {
    let events: Vec<_> =
        tape.ssa.iter().filter(|i| matches!(i.op, Op::Bin(BinOp::Min | BinOp::Max) | Op::Un(UnOp::Abs | UnOp::Sqrt) | Op::Select) && !tape.fixed[i.out as usize]).collect();
    if events.is_empty() || !(lo < hi) {
        return (vec![], 0);
    }
    let mut ctx = Ctx::new(lo, params.to_vec());
    let clock = Inputs { t: true, params: vec![] };
    let zero = I::point(0.);
    // A joint eased up to a stop can leave thousands of possible crossings
    // of that limit within a few nanoseconds. For the wire walk visit each
    // level across the motion before refining any one of those windows.
    let mut todo = std::collections::VecDeque::from([(lo, hi)]);
    const LIMIT: usize = 256;
    let mut exact = std::collections::HashSet::new();
    let mut cuts: Vec<(f64, f64, bool)> = vec![];
    // Bound both the number of subdivisions and the total instructions
    // visited on large assemblies. An unresolved range is not a key.
    let steps = super::MAX_STEPS.min((1 << 20) / tape.ssa.len());
    for _ in 0..steps {
        if stopped() || cuts.len() >= LIMIT {
            break;
        }
        let Some((a, b)) = (if walk { todo.pop_front() } else { todo.pop_back() }) else { break };
        let m = a.midpoint(b);
        ctx.t = m;
        ctx.t_span = Some((a, b));
        let s = eval_interval_scope_every(tape, &ctx, &clock, [zero; 3], true);
        let rate = |k| s.rate(k, 1, 0);
        let (mut first, mut last, mut jump) = (b, a, false);
        for ins in &events {
            let (x, y) = (ins.a as usize, ins.b as usize);
            let (value, centre, slope) = match ins.op {
                Op::Bin(_) => (sub_o(s.v[x], s.v[y]), sub_o(s.m[x], s.m[y]), sub_o(rate(x), rate(y))),
                // Also keep closest approach when the distance never vanishes.
                Op::Un(UnOp::Sqrt) if rate(x).contains(0.) => (rate(x), zero, I::ENTIRE),
                _ => (s.v[x], s.m[x], rate(x)),
            };
            if !value.contains(0.) || value == zero || slope == zero {
                continue;
            }
            // Interval Newton: where the slope has one sign, the crossing
            // must lie in m - f(m)/f'([a,b]). Affine clocks take one step.
            let window = sub_o(I::point(m), div_o(centre, slope));
            let (l, h) = (a.max(window.lo), b.min(window.hi));
            if l <= h {
                // A single clock can be isolated even while another on
                // the same tape still needs the entire window.
                if walk && !slope.contains(0.) && window.lo == window.hi && exact.len() < LIMIT {
                    exact.insert(l.to_bits());
                }
                first = first.min(l);
                last = last.max(h);
                jump |= matches!(ins.op, Op::Select) && (s.j[ins.out as usize] > 0. || !sub_o(s.v[y], s.v[ins.c as usize]).contains(0.));
            }
        }
        if first > last {
            continue;
        }
        let mid = first.midpoint(last);
        if first < mid && mid < last && last - first > (hi - lo) * f64::EPSILON {
            todo.extend([(mid, last), (first, mid)]);
            continue;
        }
        // Adjacent leaves can arrive in either order and at different
        // levels. Keep their union, including any jump on either side.
        let i = cuts.partition_point(|&(_, end, _)| end < first);
        while i < cuts.len() && cuts[i].0 <= last {
            let (left, right, j) = cuts.remove(i);
            first = first.min(left);
            last = last.max(right);
            jump |= j;
        }
        cuts.insert(i, (first, last, jump));
    }
    // On exhaustion keep the exact joins alongside the isolated events.
    // These only divide the walk. Each stretch still needs its proof.
    let mut keys = Vec::new();
    if !todo.is_empty() {
        keys.extend(exact.into_iter().map(f64::from_bits));
    }
    for (a, b, jump) in cuts {
        let at = a.midpoint(b);
        keys.push(at);
        if jump {
            // Preserve both sides of a jump even on a relative f32 GLB clock.
            let tick = (at - lo) as f32;
            keys.extend([lo + tick.next_down() as f64, lo + tick.next_up() as f64]);
        }
    }
    keys.retain(|&t| lo < t && t < hi);
    keys.sort_unstable_by(f64::total_cmp);
    keys.dedup();
    (keys, todo.len())
}

#[cfg(test)]
use ink_core::graph::Var;

#[test]
fn a_brief_step_has_keys_on_both_sides_of_each_switch() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let peak = g.var(Var::Param(0));
    let delta = g.bin(BinOp::Sub, t, peak);
    let d = g.un(UnOp::Abs, delta);
    let width = g.constant(0.001);
    let inside = g.bin(BinOp::Sub, d, width);
    let high = g.constant(3.);
    let low = g.constant(0.);
    let pulse = g.select(inside, high, low);
    let tape = Tape::new(&g, pulse);
    assert_eq!(playback_events(&tape, &[37.5625], (0., 150.), || true), (vec![], 1));
    let (keys, unchecked) = playback_events(&tape, &[37.5625], (0., 150.), || false);
    assert_eq!(unchecked, 0);
    for edge in [37.5615, 37.5635] {
        let tick = edge as f32;
        assert!(keys.contains(&(tick.next_down() as f64)));
        assert!(keys.contains(&(tick.next_up() as f64)));
    }
}

#[test]
fn brief_lift_keeps_the_peak_and_both_edges_for_equivalent_distances() {
    static CORE: crate::Registry = crate::Registry::new(&[]);
    for distance in ["(abs d)", "(sqrt (* d d))", "(len2 d 0)", "(len2 0 d)", "(select d (- 0 d) d)", "(len2 (* 0.6 d) (* 0.8 d))", "(sqrt (+ (* 0.4 (* d d)) (* 0.6 (* d d))))"] {
        let src = format!(
            r#"(import "std")
            (t-span 0 150s)
            (def d (- (/ t 1s) 37.5625))
            (def r (max 0 (- 1 (/ {distance} 0.060))))
            (body tip (shape (box 2 2 2)))
            (assembly root (instance pen tip (at (move 0 0 (* 3 r r (- 3 (* 2 r)))))))"#
        );
        let doc = crate::Doc::load_str_in(&CORE, &src, "lift", std::path::Path::new("."), &[]).unwrap();
        let z = doc.assemblies.last().unwrap().instances[0].at.t[2];
        let keys = playback_knots(&doc.g, &[z], &[], (0., 150.));
        assert_eq!(keys.len(), 3, "{distance}: {keys:?}");
        for t in [37.5025, 37.5625, 37.6225] {
            assert!(keys.iter().any(|k| (k - t).abs() < 1e-12), "{distance}: {keys:?}");
        }
        assert_eq!(doc.scalar(z, &doc.ctx(&[], 37.5625).unwrap()), 3.);
    }
}

#[test]
fn norm_keys_include_closest_approach_on_each_linear_piece() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let one = g.constant(1.);
    let three = g.constant(3.);
    let x = g.sub(t, one);
    let y = g.sub(t, three);
    let x2 = g.un(UnOp::Square, x);
    let y2 = g.un(UnOp::Square, y);
    let sum = g.add(x2, y2);
    let norm = g.un(UnOp::Sqrt, sum);
    let offset = g.add(x2, one);
    let shifted = g.un(UnOp::Sqrt, offset);
    assert_eq!(playback_knots(&g, &[norm], &[], (0., 4.)), [2.]);
    assert_eq!(playback_knots(&g, &[shifted], &[], (0., 4.)), [1.]);
}

#[test]
fn an_eased_joint_touching_its_limits_keeps_the_later_turns() {
    static CORE: crate::Registry = crate::Registry::new(&[]);
    let src = r#"(import "std")
        (t-span 0 24s)
        (fn ease (v) (let ((w (clamp v 0 1))) (* w w (- 3 (* 2 w)))))
        (fn turn (k) (let ((u (- (/ t 4s) k)))
            (clamp (+ 15 (* 95 (ease (* 4 u))) (* -220 (ease (- (* 2 u) 0.5))) (* 125 (ease (- (* 4 u) 3)))) -110 110)))
        (body tip (shape (box 2 2 2)))
        (assembly root (instance pen tip (at (move (+ (turn 0) (turn 1) (turn 2) (turn 3) (turn 4)) 0 0))))"#;
    let doc = crate::Doc::load_str_in(&CORE, src, "turns", std::path::Path::new("."), &[]).unwrap();
    let x = doc.assemblies.last().unwrap().instances[0].at.t[0];
    assert_eq!(playback_knots(&doc.g, &[x], &[], (0., 24.)), [1., 3., 4., 5., 7., 8., 9., 11., 12., 13., 15., 16., 17., 19., 20.]);
}
