use super::*;

/// Steps written as made, each its place.
struct Code(Vec<Step>);

impl Code {
    fn at(&mut self, op: u32, a: u32, b: u32, c: u32, v: f64) -> u32 {
        self.0.push(Step { op, a, b, c, v });
        self.0.len() as u32 - 1
    }
    fn k(&mut self, v: f64) -> u32 {
        self.at(0, 0, 0, 0, v)
    }
    fn ball(&mut self, p: [u32; 3], c: [f64; 3], r: f64) -> u32 {
        let d = [0, 1, 2].map(|i| {
            let k = self.k(c[i]);
            let d = self.at(16, p[i], k, 0, 0.0);
            self.at(8, d, 0, 0, 0.0)
        });
        let s = self.at(15, d[0], d[1], 0, 0.0);
        let s = self.at(15, s, d[2], 0, 0.0);
        let l = self.at(7, s, 0, 0, 0.0);
        let r = self.k(r);
        self.at(16, l, r, 0, 0.0)
    }
}

/// Two balls, at the origin and at x = 10, each its colour and metal,
/// `paint`'s way (std.ink: the nearer's); on the first a label, a
/// twelve-sided polygon's half-planes, its own colour. And the balls'
/// union.
fn two_balls(t: bool) -> (Changing, [i32; 6], Vec<Step>) {
    let mut c = Code(Vec::new());
    let p = [c.at(1, 0, 0, 0, 0.0), c.at(2, 0, 0, 0, 0.0), c.at(if t { 4 } else { 3 }, 0, 0, 0, 0.0)];
    let a = c.ball(p, [0.0; 3], 1.0);
    let b = c.ball(p, [10.0, 0.0, 0.0], 1.0);
    let mut label = u32::MAX;
    for i in 0..12 {
        let w = i as f64 * std::f64::consts::TAU / 12.0;
        let (kx, ky, k0) = (c.k(w.cos()), c.k(w.sin()), c.k(-0.4));
        let (x, y) = (c.at(17, p[0], kx, 0, 0.0), c.at(17, p[1], ky, 0, 0.0));
        let h = c.at(15, x, y, 0, 0.0);
        let h = c.at(15, h, k0, 0, 0.0);
        label = if label == u32::MAX { h } else { c.at(20, label, h, 0, 0.0) };
    }
    let (blue, white, red) = (c.k(0.25), c.k(0.75), c.k(0.5));
    let first = c.at(24, label, blue, white, 0.0);
    let cond = c.at(16, b, a, 0, 0.0);
    let colour = c.at(24, cond, red, first, 0.0);
    let (m0, m1) = (c.k(0.9), c.k(0.1));
    let metal = c.at(24, cond, m0, m1, 0.0);
    let mut shape = c.0.clone();
    shape.push(Step { op: 19, a, b, c: 0, v: 0.0 });
    (Changing::new(c.0), [colour as i32, -1, -1, metal as i32, -1, -1], shape)
}

#[test]
fn a_split_paint_gives_the_whole_paints_numbers() {
    let (f, roots, shape) = two_balls(false);
    let (lo, hi) = ([-1.5f32, -1.5, -1.5], [11.5f32, 1.5, 1.5]);
    let p = paints(vec![Some((f.clone(), roots, lo, hi, shape))]).pop().unwrap().unwrap();
    let cells = p.cells.as_ref().expect("split");
    assert!(cells.leaves.len() > 2, "{cells:?}");
    assert!(cells.leaves.iter().any(|(l, _)| l.paint_steps() == 0), "some cell's paint is a constant");
    assert!(cells.leaves.iter().map(|(l, _)| l.paint_steps()).max() < Some(f.paint_steps()), "every cell's paint shorter");
    let mut s = 0x9e3779b9u32;
    let mut r = || {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        s as f64 / u32::MAX as f64
    };
    for _ in 0..20000 {
        let q = [lo[0] as f64 + 13.0 * r(), -1.5 + 3.0 * r(), -1.5 + 3.0 * r()].map(|v| v as f32 as f64);
        let (leaf, lr) = &cells.leaves[leaf_of(cells, q) as usize];
        let (whole, part) = (f.values(0.0, q), leaf.values(0.0, q));
        for c in 0..6 {
            if roots[c] >= 0 {
                assert_eq!(whole[roots[c] as usize], part[lr[c] as usize], "channel {c} at {q:?}");
            }
        }
    }
}

#[test]
fn alike_paints_share_their_cells_and_a_timed_paint_is_whole() {
    let (f, roots, shape) = two_balls(false);
    let (lo, hi) = ([-1.5f32; 3], [11.5f32, 1.5, 1.5]);
    let ps = paints(vec![Some((f.clone(), roots, lo, hi, shape.clone())), None, Some((f, roots, lo, hi, shape))]);
    let (a, b) = (ps[0].as_ref().unwrap(), ps[2].as_ref().unwrap());
    assert!(Arc::ptr_eq(a.cells.as_ref().unwrap(), b.cells.as_ref().unwrap()));
    let (f, roots, shape) = two_balls(true);
    assert!(paints(vec![Some((f, roots, lo, hi, shape))])[0].as_ref().unwrap().cells.is_none());
}

#[test]
fn sign_only_min_max_prunes_decided_branches() {
    // select(min(max(x, y - 5), x + 2), 0.25, 0.75) over x in [-1, 1], y in [-1, 1]:
    // - y - 5 is strictly negative ([-6, -4]), so inside max(..., ...) < 0 it drops.
    // - x + 2 is strictly positive ([1, 3]), so inside min(..., ...) < 0 it drops,
    //   even though its interval overlaps x ([-1, 1]) and value-based min cannot decide it.
    let mut c = Code(Vec::new());
    let x = c.at(1, 0, 0, 0, 0.0);
    let y = c.at(2, 0, 0, 0, 0.0);
    let five = c.k(5.0);
    let neg_branch = c.at(16, y, five, 0, 0.0);
    let mx = c.at(20, x, neg_branch, 0, 0.0);
    let two = c.k(2.0);
    let pos_branch = c.at(15, x, two, 0, 0.0);
    let mn = c.at(19, mx, pos_branch, 0, 0.0);
    let a = c.k(0.25);
    let b = c.k(0.75);
    let out = c.at(24, mn, a, b, 0.0);
    let roots = [out as i32, -1, -1, -1, -1, -1];
    let (pruned, pr, _) = prune(&c.0, &roots, [-1.0; 3], [1.0; 3]);
    assert!(!pruned.iter().any(|s| s.op == 19 || s.op == 20 || s.op == 2), "expected sign-only min/max and dead y branch to be pruned: {pruned:?}");
    let whole = Changing::new(c.0);
    let part = Changing::new(pruned);
    for ix in -10..=10 {
        for iy in -10..=10 {
            let q = [ix as f64 * 0.1, iy as f64 * 0.1, 0.0];
            assert_eq!(whole.values(0.0, q)[out as usize], part.values(0.0, q)[pr[0] as usize]);
        }
    }
}

fn leaf_of(c: &Cells, p: [f64; 3]) -> u32 {
    let mut n = 0;
    loop {
        match c.nodes[n] {
            Node::Leaf(l) => return l,
            Node::Split { axis, at, left } => n = left as usize + usize::from(p[axis as usize] as f32 >= at),
        }
    }
}
