//! The flat blank as a tree of faces joined by bends.
//!
//! What is read
//! - The outline and each cutout as a field built of axis half-planes: std's
//!   `rect-2d`, unions and differences of them, and `polygon` with every edge
//!   along X or Y (lowered either as its own tree or as its largest
//!   rectangles). Where such a field is at most 0 is decided by the signs of
//!   its half-planes alone, so the region read is the region evaluated.
//!   Offsets pass through f64 sums on the way; lines closer than `SNAP` are
//!   one line.
//! - Any other cutout is never traced. It is shown by interval bounds to miss
//!   every edge of every face and zone, so it lies inside one of them, or the
//!   blank is refused.
//!
//! What a tree promises
//! - Each bend's zone is its mark's length by its allowance, and nothing else
//!   bends. Faces are what is left of the blank, so they end on the zones'
//!   tangent lines. Cutouts inside a face are filled: a face is its outer edge.
//! - Along the whole mark there is material on both sides of both tangent
//!   lines, one face on each side, and no material across either end of the
//!   zone (a corner cut free, however narrow).
//! - The faces std's `sheet-folded` turns with a bend are exactly those on
//!   its left here, tabs and lances included. A tab that std would fold
//!   differently from how the flat is cut is refused.
//!
//! Relief size is a shop rule and stays in `rules`. Every refusal starts with
//! "Unverified:".
use super::*;
use crate::eval::eval_interval;
use crate::graph::{BinOp, Node, NodeId, UnOp};
use ink_core::interval::I;

/// mm. Coordinates closer than this are the same line.
const SNAP: f64 = 1e-9;
/// Field nodes read for one outline or cutout.
const NODES: usize = 1 << 14;
/// Half-plane tests spent turning one field into rectangles.
const TESTS: usize = 20_000_000;
/// Interval bounds spent on cutouts that are not rectangles.
const BOUNDS: usize = 400_000;

pub(super) struct Tree {
    /// Simple polygons, counter-clockwise. Face 0 is the one no bend folds.
    pub faces: Vec<Vec<[f64; 2]>>,
    /// By bend in report order: [right face, left face] looking from the
    /// mark's start to its end. The left one folds.
    pub sides: Vec<[usize; 2]>,
}

/// [x, y] by [lo, hi].
type Rect = [[f64; 2]; 2];

/// Where a field built of axis half-planes is at most a level.
enum Set {
    /// On `axis`: at most `at` (`true`) or at least it.
    Half(usize, f64, bool),
    All(Vec<Set>),
    Any(Vec<Set>),
    Fixed(bool),
}

impl Set {
    fn has(&self, p: [f64; 2]) -> bool {
        match self {
            &Set::Half(axis, at, below) => (p[axis] <= at) == below,
            Set::All(v) => v.iter().all(|s| s.has(p)),
            Set::Any(v) => v.iter().any(|s| s.has(p)),
            &Set::Fixed(b) => b,
        }
    }

    fn lines(&self, out: &mut [Vec<f64>; 2]) -> usize {
        match self {
            &Set::Half(axis, at, _) => {
                out[axis].push(at);
                1
            }
            Set::All(v) | Set::Any(v) => v.iter().map(|s| s.lines(out)).sum(),
            Set::Fixed(_) => 1,
        }
    }

    /// The set as rectangles between its own lines. None if it is unbounded
    /// or too large to enumerate.
    fn rects(&self) -> Option<Vec<Rect>> {
        let mut grid = [Vec::new(), Vec::new()];
        let leaves = self.lines(&mut grid);
        let [gx, gy] = grid.map(lines);
        if gx.is_empty() || gy.is_empty() || !gx.iter().chain(&gy).all(|v| v.is_finite()) || (gx.len() + 1) * (gy.len() + 1) * leaves > TESTS {
            return None;
        }
        // One sample inside each cell, and one beyond each end.
        let at = |g: &[f64], i: usize| {
            if i == 0 {
                g[0] - 1.
            } else if i == g.len() {
                g[i - 1] + 1.
            } else {
                0.5 * (g[i - 1] + g[i])
            }
        };
        let mut out = Vec::new();
        for j in 0..=gy.len() {
            let mut run: Option<usize> = None;
            for i in 0..=gx.len() + 1 {
                let inside = i <= gx.len() && self.has([at(&gx, i), at(&gy, j)]);
                if inside && (i == 0 || i == gx.len() || j == 0 || j == gy.len()) {
                    return None;
                }
                match (inside, run) {
                    (true, None) => run = Some(i),
                    (false, Some(i0)) => {
                        out.push([[gx[i0 - 1], gx[i - 1]], [gy[j - 1], gy[j]]]);
                        run = None;
                    }
                    _ => {}
                }
            }
        }
        Some(out)
    }
}

/// Sorted, each at least `SNAP` above the one before.
fn lines(mut v: Vec<f64>) -> Vec<f64> {
    v.sort_by(f64::total_cmp);
    let mut out: Vec<f64> = Vec::with_capacity(v.len());
    for x in v {
        if out.last().is_none_or(|&last| x - last > SNAP) {
            out.push(x);
        }
    }
    out
}

/// Where `sign * field <= limit`, for a field that is only maxima, minima,
/// negations and shifts of x and y.
fn read(g: &Graph, ctx: &Ctx, id: NodeId, sign: f64, limit: f64, left: &mut usize) -> Option<Set> {
    *left = left.checked_sub(1)?;
    let scalar = |id| section::number(g, ctx, &Value::Field(id, None));
    let both = |a: Option<Set>, b: Option<Set>, all: bool| {
        let v = vec![a?, b?];
        Some(if all { Set::All(v) } else { Set::Any(v) })
    };
    match g.nodes[id as usize] {
        Node::Const(c) => Some(Set::Fixed(sign * c <= limit)),
        Node::Lipschitz(a, ..) | Node::Tag(_, a) => read(g, ctx, a, sign, limit, left),
        Node::Var(v) => {
            let axis = v.axis().filter(|&k| k < 2)?;
            Some(Set::Half(axis, sign * limit, sign > 0.))
        }
        Node::Un(UnOp::Neg, a) => read(g, ctx, a, -sign, limit, left),
        // |a| <= L where both a and -a are; |a| >= -L where either is.
        Node::Un(UnOp::Abs, a) => both(read(g, ctx, a, 1., limit, left), read(g, ctx, a, -1., limit, left), sign > 0.),
        Node::Bin(op @ (BinOp::Max | BinOp::Min | BinOp::Emax), a, b) => {
            // Emax has max's sign, but not its other levels.
            if op == BinOp::Emax && limit != 0. {
                return None;
            }
            both(read(g, ctx, a, sign, limit, left), read(g, ctx, b, sign, limit, left), (op == BinOp::Min) != (sign > 0.))
        }
        Node::Bin(op @ (BinOp::Add | BinOp::Sub), a, b) => {
            let minus = if op == BinOp::Sub { -1. } else { 1. };
            if let Some(c) = scalar(b) { read(g, ctx, a, sign, limit - sign * minus * c, left) } else { read(g, ctx, b, sign * minus, limit - sign * scalar(a)?, left) }
        }
        // A scale keeps where a field is 0, and nothing else exactly.
        Node::Bin(BinOp::Mul, a, b) if limit == 0. => {
            let (k, f) = if let Some(k) = scalar(a) { (k, b) } else { (scalar(b)?, a) };
            if k == 0. {
                return None;
            }
            read(g, ctx, f, sign * k.signum(), 0., left)
        }
        _ => None,
    }
}

/// An axis-parallel bend.
struct Line {
    /// The axis its mark runs along.
    along: usize,
    c: f64,
    lo: f64,
    hi: f64,
    /// +1 if left of the mark is toward increasing coordinates across it.
    side: f64,
    half: f64,
    tab: bool,
    /// A lance's flange ends this far past its line (0: it does not).
    tip: f64,
}

impl Line {
    fn zone(&self) -> Rect {
        let mut r = [[0.; 2]; 2];
        r[self.along] = [self.lo, self.hi];
        r[1 - self.along] = [self.c - self.half, self.c + self.half];
        r
    }

    /// std's `sheet-is-beyond`: the point turns with this bend.
    fn beyond(&self, p: [f64; 2]) -> bool {
        let s = self.side * (p[1 - self.along] - self.c);
        s > self.half && (!self.tab || (self.lo <= p[self.along] && p[self.along] <= self.hi && (self.tip <= 0. || s <= self.tip)))
    }
}

const EMPTY: u32 = u32::MAX;

/// Cells between the lines of every rectangle in play.
struct Grid {
    x: Vec<f64>,
    y: Vec<f64>,
    material: Vec<bool>,
    /// The bend whose zone holds the cell.
    zone: Vec<u32>,
    face: Vec<u32>,
}

impl Grid {
    fn size(&self) -> [usize; 2] {
        [self.x.len() - 1, self.y.len() - 1]
    }

    fn cell(&self, i: usize, j: usize) -> usize {
        j * (self.x.len() - 1) + i
    }

    /// Index of the line a coordinate was snapped to.
    fn line(&self, axis: usize, v: f64) -> usize {
        let g = if axis == 0 { &self.x } else { &self.y };
        g.partition_point(|&r| r <= v).saturating_sub(1)
    }

    fn span(&self, r: &Rect) -> [[usize; 2]; 2] {
        [0, 1].map(|k| [self.line(k, r[k][0]), self.line(k, r[k][1])])
    }

    fn centre(&self, i: usize, j: usize) -> [f64; 2] {
        [0.5 * (self.x[i] + self.x[i + 1]), 0.5 * (self.y[j] + self.y[j + 1])]
    }

    /// The cell `steps` across and `t` along a bend's axis, if there is one.
    fn at(&self, along: usize, t: usize, across: isize) -> Option<(usize, usize)> {
        let a = usize::try_from(across).ok()?;
        let (i, j) = if along == 0 { (t, a) } else { (a, t) };
        let [nx, ny] = self.size();
        (i < nx && j < ny).then_some((i, j))
    }

    /// What a cell is: no material, a bend's zone, or a face.
    fn label(&self, i: isize, j: isize) -> (u32, u32) {
        let [nx, ny] = self.size();
        match (usize::try_from(i), usize::try_from(j)) {
            (Ok(i), Ok(j)) if i < nx && j < ny && self.material[self.cell(i, j)] => (self.zone[self.cell(i, j)], self.face[self.cell(i, j)]),
            _ => (EMPTY, EMPTY),
        }
    }
}

fn near(what: &str, p: [f64; 2]) -> String {
    format!("Unverified: {what} near ({:.2}, {:.2})", p[0], p[1])
}

pub(super) fn lineage(g: &Graph, ctx: &Ctx, chains: &[Value], faces: usize, sides: &[[usize; 2]]) -> Result<(Vec<Vec<bool>>, Vec<Vec<usize>>), String> {
    // n bends joining n + 1 faces into one piece is a tree.
    let n = sides.len();
    if chains.len() != n {
        return Err("Unverified: invalid sheet bend lineage".into());
    }
    let mut links = vec![Vec::new(); faces];
    for (k, &[r, l]) in sides.iter().enumerate() {
        links[r].push((k, l));
        links[l].push((k, r));
    }
    // folds[k][f]: face f is on bend k's left, reached from there without crossing k.
    let reach = |from: usize, except: usize| {
        let mut seen = vec![false; faces];
        seen[from] = true;
        let mut stack = vec![from];
        while let Some(f) = stack.pop() {
            for &(k, other) in &links[f] {
                if k != except && !seen[other] {
                    seen[other] = true;
                    stack.push(other);
                }
            }
        }
        seen
    };
    if faces != n + 1 || reach(0, n).contains(&false) {
        return Err("Unverified: the bends do not join the blank's faces into one tree (a loose piece, or bends round a closed loop)".into());
    }
    let folds: Vec<Vec<bool>> = (0..n).map(|k| reach(sides[k][1], k)).collect();
    // The bends each bend's own zone folds with, against the lineage std built the fold from.
    let parents: Vec<Vec<usize>> = (0..n).map(|k| (0..n).filter(|&a| a != k && folds[a][sides[k][0]]).collect()).collect();
    for (k, chain) in chains.iter().enumerate() {
        let Value::Vec(chain) = chain else { return Err("Unverified: the sheet's bend order is not a list".into()) };
        let said: Option<Vec<usize>> = chain.iter().map(|v| section::number(g, ctx, v).map(|a| a as usize)).collect();
        let mut said = said.ok_or("Unverified: the sheet's bend order is not fixed at load time")?;
        said.sort_unstable();
        if said != parents[k] {
            return Err(format!("Unverified: bend {} folds with other bends in the model than the flat's faces put it on", k + 1));
        }
    }
    Ok((folds, parents))
}

pub(super) fn build(g: &Graph, ctx: &Ctx, sheet: &[Value], report: &Report) -> Result<Tree, String> {
    let n = report.bends.len();
    let (Some(&Value::Field(outline, _)), Some(Value::Vec(holes)), Some(Value::Vec(rows)), Some(Value::Vec(chains))) = (sheet.first(), sheet.get(1), sheet.get(4), sheet.get(5))
    else {
        return Err("Unverified: the sheet has no outline, cutouts or bend order to read".into());
    };
    if n == 0 || rows.len() != n || chains.len() != n || u32::try_from(n).is_err() {
        return Err("Unverified: the sheet's bends do not match the report's".into());
    }

    let mut bends = Vec::with_capacity(n);
    for (b, row) in report.bends.iter().zip(rows.iter()) {
        let along = match (b.from[0] == b.to[0], b.from[1] == b.to[1]) {
            (true, false) => 1,
            (false, true) => 0,
            _ => return Err(format!("Unverified: bend {} is not parallel to X or Y", b.bend)),
        };
        let d = b.to[along] - b.from[along];
        let tip = if let Value::Vec(r) = row { r.get(14).and_then(|v| section::number(g, ctx, v)) } else { None };
        let Some(tip) = tip.filter(|_| b.allowance_mm.is_finite() && b.allowance_mm > 4. * SNAP && d.abs() > 4. * SNAP) else {
            return Err(format!("Unverified: bend {} has no zone the face tree can read", b.bend));
        };
        bends.push(Line {
            along,
            c: b.from[1 - along],
            lo: b.from[along].min(b.to[along]),
            hi: b.from[along].max(b.to[along]),
            side: if along == 1 { -d.signum() } else { d.signum() },
            half: 0.5 * b.allowance_mm,
            tab: b.tab,
            tip,
        });
    }

    let rects = |id: NodeId| read(g, ctx, id, 1., 0., &mut { NODES }).and_then(|s| s.rects());
    let Some(blank) = rects(outline) else {
        return Err("Unverified: the outline is not a polygon with every edge along X or Y, or a union of such rectangles".into());
    };
    // Cutouts that are rectangles are cut from the blank. The rest wait until its edges are known.
    let (mut cuts, mut round) = (Vec::new(), Vec::new());
    for (k, hole) in holes.iter().enumerate() {
        let &Value::Field(id, _) = hole else { return Err(format!("Unverified: cutout {} is not a field", k + 1)) };
        match rects(id) {
            Some(r) => cuts.extend(r),
            None => round.push((k, id)),
        }
    }

    let mut grid = [Vec::new(), Vec::new()];
    for r in blank.iter().chain(&cuts).copied().chain(bends.iter().map(Line::zone)) {
        (0..2).for_each(|k| grid[k].extend(r[k]));
    }
    for b in bends.iter().filter(|b| b.tip > 0.) {
        grid[1 - b.along].push(b.c + b.side * b.tip);
    }
    let [x, y] = grid.map(lines);
    if x.len() < 2 || y.len() < 2 {
        return Err("Unverified: the outline holds no material".into());
    }
    let cells = (x.len() - 1) * (y.len() - 1);
    if cells.saturating_mul(n) > TESTS {
        return Err("Unverified: the blank has too many edges for the face tree".into());
    }
    let mut grid = Grid { x, y, material: vec![false; cells], zone: vec![EMPTY; cells], face: vec![EMPTY; cells] };
    for (rects, fill) in [(&blank, true), (&cuts, false)] {
        for r in rects {
            let [[i0, i1], [j0, j1]] = grid.span(r);
            for j in j0..j1 {
                for i in i0..i1 {
                    let c = grid.cell(i, j);
                    grid.material[c] = fill;
                }
            }
        }
    }
    for (k, b) in bends.iter().enumerate() {
        let [[i0, i1], [j0, j1]] = grid.span(&b.zone());
        for j in j0..j1 {
            for i in i0..i1 {
                let c = grid.cell(i, j);
                if grid.material[c] && grid.zone[c] != EMPTY {
                    return Err(near(&format!("the zones of bends {} and {} share material", grid.zone[c] + 1, k + 1), grid.centre(i, j)));
                }
                grid.zone[c] = k as u32;
            }
        }
    }

    // Faces: material outside every zone, joined across cell edges. Meeting at a corner joins nothing.
    let [nx, ny] = grid.size();
    let mut faces = 0u32;
    for start in 0..cells {
        if !grid.material[start] || grid.zone[start] != EMPTY || grid.face[start] != EMPTY {
            continue;
        }
        grid.face[start] = faces;
        let mut stack = vec![start];
        while let Some(c) = stack.pop() {
            let (i, j) = (c % nx, c / nx);
            let around = [(i > 0).then(|| c - 1), (i + 1 < nx).then(|| c + 1), (j > 0).then(|| c - nx), (j + 1 < ny).then(|| c + nx)];
            for d in around.into_iter().flatten() {
                if grid.material[d] && grid.zone[d] == EMPTY && grid.face[d] == EMPTY {
                    grid.face[d] = faces;
                    stack.push(d);
                }
            }
        }
        faces += 1;
    }

    // Each bend: one face along each tangent line, the whole mark long, and both ends cut free.
    let mut sides = Vec::with_capacity(n);
    for (k, b) in bends.iter().enumerate() {
        let id = k + 1;
        let span = grid.span(&b.zone());
        let ([t0, t1], [a0, a1]) = (span[b.along], span[1 - b.along]);
        let (mut right, mut left) = (EMPTY, EMPTY);
        for t in t0..t1 {
            // Just inside the zone and just outside it, on the low and the high tangent line.
            for (inside, outside, high) in [(a0 as isize, a0 as isize - 1, false), (a1 as isize - 1, a1 as isize, true)] {
                let which = if high == (b.side > 0.) { "left" } else { "right" };
                let (i, j) = grid.at(b.along, t, inside).expect("a zone cell");
                let lacks = || near(&format!("bend {id} lacks material along its {which} tangent line"), grid.centre(i, j));
                if !grid.material[grid.cell(i, j)] {
                    return Err(lacks());
                }
                let (i, j) = grid.at(b.along, t, outside).ok_or_else(lacks)?;
                let c = grid.cell(i, j);
                if !grid.material[c] {
                    return Err(lacks());
                }
                if grid.zone[c] != EMPTY {
                    return Err(near(&format!("bends {id} and {} have no flat between them", grid.zone[c] + 1), grid.centre(i, j)));
                }
                *(if which == "left" { &mut left } else { &mut right }) = grid.face[c];
            }
        }
        for t in [t0.checked_sub(1), (t1 < [nx, ny][b.along]).then_some(t1)].into_iter().flatten() {
            for a in a0..a1 {
                let (i, j) = grid.at(b.along, t, a as isize).expect("a cell beside the zone");
                let c = grid.cell(i, j);
                if grid.material[c] {
                    let what = if grid.zone[c] == EMPTY {
                        format!("bend {id}'s zone ends against material, not at an edge or a relief,")
                    } else {
                        format!("bend {id}'s zone ends against bend {}'s", grid.zone[c] + 1)
                    };
                    return Err(near(&what, grid.centre(i, j)));
                }
            }
        }
        if left == right {
            return Err(format!("Unverified: bend {id} does not divide the blank: the same face lies on both sides"));
        }
        sides.push([right as usize, left as usize]);
    }

    let faces = faces as usize;
    let (folds, parents) = lineage(g, ctx, chains, faces, &sides)?;
    // Every piece of material turns with exactly the bends it is left of.
    for j in 0..ny {
        for i in 0..nx {
            let c = grid.cell(i, j);
            if !grid.material[c] {
                continue;
            }
            let (zone, p) = (grid.zone[c] as usize, grid.centre(i, j));
            let turns = |k: usize| if grid.zone[c] == EMPTY { folds[k][grid.face[c] as usize] } else { k != zone && folds[k][sides[zone][0]] };
            for (k, b) in bends.iter().enumerate() {
                if turns(k) && !b.beyond(p) {
                    return Err(near(&format!("the flat puts material on bend {}'s flange that the model does not fold with it", k + 1), p));
                }
                if !turns(k) && b.beyond(p) && parents[k].iter().all(|&a| turns(a)) {
                    return Err(near(&format!("the model folds material with bend {} that the flat does not cut free of the rest (a tab, or a notch, would)", k + 1), p));
                }
            }
        }
    }

    // A cutout that is not rectangles must miss every edge between unlike cells.
    if !round.is_empty() {
        let mut edges: Vec<Rect> = Vec::new();
        for j in 0..=ny {
            for i in 0..=nx {
                let (i, j) = (i as isize, j as isize);
                let here = grid.label(i, j);
                let (x, y) = (grid.x[i as usize], grid.y[j as usize]);
                if j < ny as isize && grid.label(i - 1, j) != here {
                    edges.push([[x, x], [y, grid.y[j as usize + 1]]]);
                }
                if i < nx as isize && grid.label(i, j - 1) != here {
                    edges.push([[x, grid.x[i as usize + 1]], [y, y]]);
                }
            }
        }
        let finest = report.thickness_mm / 100.;
        let mut left = BOUNDS;
        for (k, id) in round {
            let tape = crate::Tape::new(g, id);
            let mut todo = edges.clone();
            while let Some(e) = todo.pop() {
                if eval_interval(&tape, ctx, [I::new(e[0][0], e[0][1]), I::new(e[1][0], e[1][1]), I::point(0.)], None).lo > 0. {
                    continue;
                }
                let axis = usize::from(e[1][1] > e[1][0]);
                let mid = 0.5 * (e[axis][0] + e[axis][1]);
                left = left.saturating_sub(1);
                if left == 0 || !(e[axis][1] - e[axis][0] > finest) {
                    return Err(near(
                        &format!("cutout {} is not rectangles and may cross the outline or a bend's tangent line", k + 1),
                        [0.5 * (e[0][0] + e[0][1]), 0.5 * (e[1][0] + e[1][1])],
                    ));
                }
                let (mut a, mut b) = (e, e);
                a[axis][1] = mid;
                b[axis][0] = mid;
                todo.extend([a, b]);
            }
        }
    }

    // Number the face nothing folds 0, the rest as found (rows up from the lowest, left to right).
    let base = (0..faces).find(|&f| folds.iter().all(|left| !left[f])).ok_or("Unverified: every face folds with some bend")?;
    let number = |f: usize| {
        if f == base {
            0
        } else if f < base {
            f + 1
        } else {
            f
        }
    };
    let mut polygons = vec![Vec::new(); faces];
    for f in 0..faces {
        polygons[number(f)] = trace(&grid, f as u32).ok_or_else(|| {
            format!("Unverified: a face touches itself at a corner, so it is not a simple polygon (beside bend {})", sides.iter().position(|pair| pair.contains(&f)).unwrap() + 1)
        })?;
    }
    Ok(Tree { faces: polygons, sides: sides.iter().map(|s| s.map(number)).collect() })
}

/// A face's outer edge, counter-clockwise, corners only.
fn trace(grid: &Grid, face: u32) -> Option<Vec<[f64; 2]>> {
    let [nx, ny] = grid.size();
    let own = |i: isize, j: isize| grid.label(i, j) == (EMPTY, face);
    // Directed edges with the face on their left, by the vertex they leave.
    let mut out: HashMap<(usize, usize), Vec<(usize, usize)>> = HashMap::new();
    for j in 0..ny {
        for i in 0..nx {
            let (a, b) = (i as isize, j as isize);
            if !own(a, b) {
                continue;
            }
            for (free, from, to) in [
                (!own(a, b - 1), (i, j), (i + 1, j)),
                (!own(a + 1, b), (i + 1, j), (i + 1, j + 1)),
                (!own(a, b + 1), (i + 1, j + 1), (i, j + 1)),
                (!own(a - 1, b), (i, j + 1), (i, j)),
            ] {
                if free {
                    out.entry(from).or_default().push(to);
                }
            }
        }
    }
    // The outer loop leaves the lowest of the leftmost vertices heading right, a corner.
    let start = *out.keys().min()?;
    let (mut at, mut heading, mut seen, mut corners) = (start, [0isize, -1], HashSet::new(), Vec::new());
    loop {
        if !seen.insert(at) {
            return None;
        }
        let step = |to: (usize, usize)| [to.0 as isize - at.0 as isize, to.1 as isize - at.1 as isize];
        // Where the face meets itself at a vertex, turn left: stay with the cell just followed.
        let left = [-heading[1], heading[0]];
        let next = *out[&at].iter().find(|&&to| step(to) == left).or(out[&at].first())?;
        if step(next) != heading {
            corners.push([grid.x[at.0], grid.y[at.1]]);
        }
        (heading, at) = (step(next), next);
        if at == start {
            break;
        }
    }
    (corners.len() >= 4).then_some(corners)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Doc, Registry};

    static CORE: Registry = Registry::new(&[]);

    /// 1.6002 mm sheet, 0.9906 mm inside radius, K 0.4: OSH Cut's 5052.
    fn tree(outline: &str, holes: &str, bends: &str) -> Result<Tree, String> {
        let src = format!("(import \"std\")\n(def r 0.9906)\n(def S (sheet {outline} (vec {holes}) 1.6002 0.4 (vec {bends})))");
        let doc = Doc::load_str_in(&CORE, &src, "t.ink", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
        let Some((_, Value::Vec(s))) = doc.defs.iter().find(|(n, _)| n == "S") else { panic!("no sheet S") };
        let ctx = doc.ctx(&[], 0.).unwrap();
        let Value::Vec(rows) = &s[4] else { panic!() };
        let report = Report { thickness_mm: section::number(&doc.g, &ctx, &s[2]).unwrap(), bends: section::bends(&doc.g, &ctx, rows).unwrap(), ..Report::default() };
        build(&doc.g, &ctx, s, &report)
    }

    fn polygon(pts: &[[f64; 2]]) -> String {
        format!("(polygon (vec {}))", pts.iter().map(|p| format!("(vec {} {})", p[0], p[1])).collect::<String>())
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> String {
        polygon(&[[x0, y0], [x1, y0], [x1, y1], [x0, y1]])
    }

    fn slab(x0: f64, y0: f64, x1: f64, y1: f64) -> String {
        format!("(move (rect-2d {} {}) {} {} 0)", x1 - x0, y1 - y0, 0.5 * (x0 + x1), 0.5 * (y0 + y1))
    }

    /// Half a 90 degree zone.
    const H: f64 = 0.5 * std::f64::consts::FRAC_PI_2 * (0.9906 + 0.4 * 1.6002);

    fn area(p: &[[f64; 2]]) -> f64 {
        0.5 * (0..p.len()).map(|i| p[i][0] * p[(i + 1) % p.len()][1] - p[(i + 1) % p.len()][0] * p[i][1]).sum::<f64>()
    }

    fn refused(got: Result<Tree, String>, says: &str) {
        match got {
            Ok(t) => panic!("built {:?}, wanted a refusal saying {says}", t.faces),
            Err(e) => assert!(e.starts_with("Unverified: ") && e.contains(says), "{e}"),
        }
    }

    fn close(a: &[[f64; 2]], b: &[[f64; 2]]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(p, q)| (p[0] - q[0]).abs() < 1e-9 && (p[1] - q[1]).abs() < 1e-9)
    }

    #[test]
    fn one_bend_trims_both_faces_to_its_tangent_lines() {
        // Going +y, left is -x: the low strip folds, the rest is the base.
        let t = tree(&rect(0., 0., 80., 120.), "", "(sheet-bend (vec 30 0) (vec 30 120) 90 r)").unwrap();
        assert_eq!(t.sides, [[0, 1]]);
        assert!(close(&t.faces[0], &[[30. + H, 0.], [80., 0.], [80., 120.], [30. + H, 120.]]), "{:?}", t.faces[0]);
        assert!(close(&t.faces[1], &[[0., 0.], [30. - H, 0.], [30. - H, 120.], [0., 120.]]), "{:?}", t.faces[1]);
        // The mark reversed folds the other side.
        let t = tree(&rect(0., 0., 80., 120.), "", "(sheet-bend (vec 30 120) (vec 30 0) 90 r)").unwrap();
        assert!(t.sides == [[0, 1]] && close(&t.faces[1], &[[30. + H, 0.], [80., 0.], [80., 120.], [30. + H, 120.]]), "{:?}", t.faces);
        // rect-2d reads the same as the polygon.
        let t = tree(&slab(0., 0., 80., 120.), "", "(sheet-bend (vec 30 0) (vec 30 120) 90 r)").unwrap();
        assert!(close(&t.faces[1], &[[0., 0.], [30. - H, 0.], [30. - H, 120.], [0., 120.]]), "{:?}", t.faces[1]);
    }

    #[test]
    fn a_flange_on_a_flange_hangs_off_it() {
        let two = "(sheet-bend (vec 30 0) (vec 30 120) 90 r) (sheet-bend (vec 15 0) (vec 15 120) 90 r)";
        let t = tree(&rect(0., 0., 80., 120.), "", two).unwrap();
        assert_eq!(t.faces.len(), 3);
        // Bend 1 joins the base to the middle, bend 2 the middle to the lip.
        assert_eq!(t.sides[0][0], 0);
        assert_eq!(t.sides[1][0], t.sides[0][1]);
        assert!((area(&t.faces[t.sides[1][1]]) - (15. - H) * 120.).abs() < 1e-6);
    }

    /// A tray: a 40 mm square floor with a 30 mm wall on each side, bend
    /// zones starting at the floor's edges.
    fn tray(outline: &str, holes: &str) -> Result<Tree, String> {
        let (a, b) = (20., 20. + H);
        let bends = format!(
            "(sheet-bend (vec {b} {a}) (vec {b} -{a}) 90 r) (sheet-bend (vec -{b} -{a}) (vec -{b} {a}) 90 r)
             (sheet-bend (vec -{a} {b}) (vec {a} {b}) 90 r) (sheet-bend (vec {a} -{b}) (vec -{a} -{b}) 90 r)"
        );
        tree(outline, holes, &bends)
    }

    #[test]
    fn a_cross_folds_four_walls_off_its_floor_however_it_is_written() {
        let native =
            polygon(&[[-20., -50.], [20., -50.], [20., -20.], [50., -20.], [50., 20.], [20., 20.], [20., 50.], [-20., 50.], [-20., 20.], [-50., 20.], [-50., -20.], [-20., -20.]]);
        let union = format!("(min {} {})", slab(-50., -20., 50., 20.), slab(-20., -50., 20., 50.));
        let (p, u) = (tray(&native, "").unwrap(), tray(&union, "").unwrap());
        assert_eq!(p.sides, u.sides);
        assert_eq!(p.faces.len(), 5);
        assert!(p.faces.iter().zip(&u.faces).all(|(a, b)| close(a, b)), "{:?} {:?}", p.faces, u.faces);
        assert!(close(&p.faces[0], &[[-20., -20.], [20., -20.], [20., 20.], [-20., 20.]]), "{:?}", p.faces[0]);
        for (k, &[right, left]) in p.sides.iter().enumerate() {
            assert_eq!(right, 0, "bend {}", k + 1);
            assert!((area(&p.faces[left]) - (30. - 2. * H) * 40.).abs() < 1e-6, "bend {}: {:?}", k + 1, p.faces[left]);
        }
        // The +x wall is bend 1's.
        assert!(p.faces[p.sides[0][1]].iter().all(|v| v[0] >= 20. + 2. * H - 1e-9));
    }

    #[test]
    fn a_zone_must_end_at_an_edge_or_a_relief() {
        // A flange x < 30 along y = 0..60; the base runs on to y = 120.
        let l = polygon(&[[0., 0.], [80., 0.], [80., 120.], [30., 120.], [30., 60.], [0., 60.]]);
        let flange = "(sheet-bend (vec 30 0) (vec 30 60) 90 r)";
        refused(tree(&l, "", flange), "bend 1's zone ends against material");
        // Any slot past the zone's far side cuts it free: how wide and deep is the shop's rule.
        let t = tree(&l, &rect(28., 60., 30. + H + 0.5, 60.4), flange).unwrap();
        assert_eq!(t.sides, [[0, 1]]);
        assert_eq!(t.faces[0].len(), 8, "the base keeps the slot's notch: {:?}", t.faces[0]);
        assert!(close(&t.faces[1], &[[0., 0.], [30. - H, 0.], [30. - H, 60.], [0., 60.]]), "{:?}", t.faces[1]);
        // One that stops short of the zone's far side does not.
        refused(tree(&l, &rect(28., 60., 30. + H - 0.2, 60.4), flange), "bend 1's zone ends against material");
        // A mark that stops inside the sheet divides nothing.
        refused(tree(&rect(0., 0., 80., 120.), "", "(sheet-bend (vec 30 0) (vec 30 60) 90 r)"), "ends against material");
        // A zone that starts inside the floor's corner runs into the next wall's arm.
        let cross =
            polygon(&[[-20., -50.], [20., -50.], [20., -20.], [50., -20.], [50., 20.], [20., 20.], [20., 50.], [-20., 50.], [-20., 20.], [-50., 20.], [-50., -20.], [-20., -20.]]);
        let inner = "(sheet-bend (vec 21 20) (vec 21 -20) 90 r) (sheet-bend (vec -21 -20) (vec -21 20) 90 r)";
        refused(tree(&cross, "", inner), "bend 1's zone ends against material");
        let wide = "(sheet-bend (vec 21 25) (vec 21 -25) 90 r)";
        refused(tree(&cross, "", wide), "bend 1 lacks material along its");
    }

    #[test]
    fn a_tab_is_safe_only_where_the_flat_cuts_it_as_the_model_folds_it() {
        // Two tabs on the top edge of a plate, zones starting at that edge.
        let plate = polygon(&[[0., 0.], [100., 0.], [100., 50.], [80., 50.], [80., 70.], [60., 70.], [60., 50.], [30., 50.], [30., 70.], [10., 70.], [10., 50.], [0., 50.]]);
        let y = 50. + H;
        let t = tree(&plate, "", &format!("(sheet-tab (vec 10 {y}) (vec 30 {y}) 90 r)")).unwrap();
        assert_eq!(t.sides, [[0, 1]]);
        assert!(close(&t.faces[1], &[[10., 50. + 2. * H], [30., 50. + 2. * H], [30., 70.], [10., 70.]]), "{:?}", t.faces[1]);
        let both = format!("(sheet-tab (vec 10 {y}) (vec 30 {y}) 90 r) (sheet-tab (vec 60 {y}) (vec 80 {y}) -90 r)");
        assert_eq!(tree(&plate, "", &both).unwrap().faces.len(), 3);
        // A plain bend there folds everything past its line: the other tab too, which nothing joins to it.
        refused(tree(&plate, "", &format!("(sheet-bend (vec 10 {y}) (vec 30 {y}) 90 r)")), "the model folds material with bend 1");
        // A lance is cut by holes inside the plate; its zone's ends meet the plate until they are read.
        let lance = "(sheet-lance (vec 40 20) (vec 60 20) 30 r 10)";
        refused(tree(&rect(0., 0., 100., 50.), "", lance), "bend 1's zone ends against material");
        let u = format!("{} {} {}", rect(39., 20. - H, 40., 30.), rect(60., 20. - H, 61., 30.), rect(39., 30., 61., 31.));
        let t = tree(&rect(0., 0., 100., 50.), &u, lance).unwrap();
        assert!(close(&t.faces[1], &[[40., 20. + lance_half()], [60., 20. + lance_half()], [60., 30.], [40., 30.]]), "{:?}", t.faces[1]);
    }

    fn lance_half() -> f64 {
        0.5 * 30f64.to_radians() * (0.9906 + 0.4 * 1.6002)
    }

    #[test]
    fn cutouts_that_are_not_rectangles_must_stay_inside_one_face_or_zone() {
        let bend = "(sheet-bend (vec 30 0) (vec 30 120) 90 r)";
        let hole = |x: f64, r: f64| format!("(move (circle-2d {r}) {x} 60 0)");
        let plain = tree(&rect(0., 0., 80., 120.), "", bend).unwrap();
        for x in [60., 30.] {
            let t = tree(&rect(0., 0., 80., 120.), &hole(x, 1.), bend).unwrap();
            assert!(t.faces.iter().zip(&plain.faces).all(|(a, b)| close(a, b)), "a hole at x = {x} changes no face");
        }
        refused(tree(&rect(0., 0., 80., 120.), &hole(30. + H, 1.), bend), "cutout 1 is not rectangles");
        refused(tree(&rect(0., 0., 80., 120.), &hole(80., 3.), bend), "cutout 1 is not rectangles");
        // A rectangular one on the tangent line is read, and breaks the line.
        refused(tree(&rect(0., 0., 80., 120.), &rect(30., 50., 40., 70.), bend), "bend 1 lacks material along its right tangent line");
        // Inside a face it is filled.
        let t = tree(&rect(0., 0., 80., 120.), &slab(50., 50., 60., 70.), bend).unwrap();
        assert!(t.faces.iter().zip(&plain.faces).all(|(a, b)| close(a, b)));
    }

    #[test]
    fn what_cannot_be_read_is_unverified() {
        let bend = "(sheet-bend (vec 30 0) (vec 30 120) 90 r)";
        refused(tree(&polygon(&[[0., 0.], [80., 0.], [80., 100.], [60., 120.], [0., 120.]]), "", bend), "the outline is not a polygon with every edge along X or Y");
        refused(tree("(rounded-rect-2d 200 300 5)", "", bend), "the outline is not");
        refused(tree(&rect(0., 0., 80., 120.), "", "(sheet-bend (vec 20 0) (vec 40 120) 90 r)"), "bend 1 is not parallel to X or Y");
        // Two zones back to back leave no face between them.
        let tight = format!("(sheet-bend (vec 30 0) (vec 30 120) 90 r) (sheet-bend (vec {} 0) (vec {} 120) -90 r)", 30. - 2. * H, 30. - 2. * H);
        refused(tree(&rect(0., 0., 80., 120.), "", &tight), "have no flat between them");
        // A frame bent across one whole side folds. Bent across one leg only, the leg's two sides join round the back.
        let frame = tree(&rect(0., 0., 100., 100.), &rect(20., 20., 80., 80.), "(sheet-tab (vec 0 10) (vec 100 10) 90 r)");
        assert!(frame.is_ok(), "{:?}", frame.err());
        refused(tree(&rect(0., 0., 100., 100.), &rect(20., 5., 80., 80.), "(sheet-tab (vec 0 10) (vec 20 10) 90 r)"), "bend 1 does not divide the blank");
    }
}
