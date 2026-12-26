//! Re-root the sheet at the press line. Each half is rigid during the stroke.
//! Coordinates are across (positive to the right of the mark), up toward
//! the punch, and along the mark. Only the first two change during forming.
use super::super::{
    Bend as Mark, Fold, Report,
    solid::{Solid, triangulate},
    tree::Tree,
};
use super::*;
use crate::v2::{self, P};
use ink_core::{
    V3,
    v3::{add, scale, sub},
};

fn axis(b: &Mark) -> (P, f64) {
    let d = v2::sub(b.to, b.from);
    let len = v2::norm(d);
    (v2::mul(d, 1. / len), len)
}
fn sign(b: &Mark) -> f64 {
    if b.direction == "UP" { 1. } else { -1. }
}

#[derive(Clone, Copy)]
struct Frame {
    origin: V3,
    x: V3,
    y: V3,
    normal: V3,
}
impl Frame {
    fn vector(self, p: P) -> V3 {
        add(scale(self.x, p[0]), scale(self.y, p[1]))
    }
    fn point(self, p: P) -> V3 {
        add(self.origin, self.vector(p))
    }
}

struct Panel {
    face: usize,
    side: f64,
    held: bool,
    base: Vec<V3>,
    offset: V3,
    sag: f64,
    // A first bend curling up from a seated leg lies entirely above
    // the leg's bearing plane, including the arc between its chords.
    rises: bool,
}

impl Panel {
    fn vertices(&self) -> impl Iterator<Item = V3> + '_ {
        self.base.iter().flat_map(|&p| [p, add(p, self.offset)])
    }
    fn placed(&self, b: &Bend, h: f64) -> Solid {
        let (s, c) = (self.side * h).sin_cos();
        let rotate = |[x, y, z]: V3| [c * x - s * y, s * x + c * y, z];
        let shift = [-self.side * h * b.rn, -b.rm, 0.];
        let base: Vec<_> = self.base.iter().map(|&p| rotate(add(p, shift))).collect();
        Solid::prism(&base, rotate(self.offset))
    }
}

// Follow edges in either direction. A folded zone maps the near tangent
// to the far tangent by an arc at mid-thickness, replacing its flat BA.
fn panels(tree: &Tree, r: &Report, done: u64, active: usize) -> Option<Vec<Panel>> {
    let mark = &r.bends[active];
    let ([u, v], _) = axis(mark);
    let t = r.thickness_mm;
    let mut root = Frame { origin: [0.; 3], x: [v, 0., u], y: [-u, 0., v], normal: [0., sign(mark), 0.] };
    root.origin = scale(root.vector(mark.from), -1.);
    let mut out = Vec::new();
    let [right, left] = tree.sides[active];
    let mut stack = vec![(right, active, root, 1., true), (left, active, root, -1., true)];
    while let Some((face, parent, f, side, held)) = stack.pop() {
        let offset = scale(f.normal, t);
        for triangle in triangulate(&tree.faces[face])? {
            let base = triangle.map(|p| sub(f.point(p), scale(offset, 0.5))).to_vec();
            out.push(Panel { face, side, held, base, offset, sag: 0., rises: false });
        }
        for (i, &[a, b]) in tree.sides.iter().enumerate() {
            if i == parent || (a != face && b != face) {
                continue;
            }
            let (next, dir) = if a == face { (b, 1.) } else { (a, -1.) };
            let m = &r.bends[i];
            let ([dx, dy], len) = axis(m);
            let d = [-dy * dir, dx * dir];
            let half = v2::mul(d, m.allowance_mm / 2.);
            let start = f.point(v2::sub(m.from, half));
            let offset = scale(f.vector([dx, dy]), len);
            let tangent = f.vector(d);
            if done >> i & 1 == 0 {
                let end = add(start, scale(tangent, m.allowance_mm));
                let base = [(start, -0.5), (start, 0.5), (end, 0.5), (end, -0.5)].map(|(p, k)| add(p, scale(f.normal, t * k))).to_vec();
                out.push(Panel { face: next, side, held, base, offset, sag: 0., rises: false });
                stack.push((next, i, f, side, held));
                continue;
            }
            let turn = sign(m) * m.angle_deg.to_radians();
            let radius = m.inside_radius_mm + t / 2.;
            let center = add(start, scale(f.normal, sign(m) * radius));
            let steps = (m.angle_deg / CHORD).ceil() as usize;
            let sag = (radius + t / 2.) * (1. - (turn / (2. * steps as f64)).cos());
            let normal = |theta: f64| sub(scale(f.normal, theta.cos()), scale(tangent, theta.sin()));
            let at = |theta: f64, k: f64| add(center, scale(normal(theta), k * t - sign(m) * radius));
            for j in 0..steps {
                let theta = |j: usize| turn * j as f64 / steps as f64;
                let base = vec![at(theta(j), -0.5), at(theta(j), 0.5), at(theta(j + 1), 0.5), at(theta(j + 1), -0.5)];
                out.push(Panel { face: next, side, held: false, base, offset, sag, rises: held && sign(m) == sign(mark) });
            }
            let delta = sub(add(scale(tangent, turn.cos()), scale(f.normal, turn.sin())), tangent);
            let mut child = Frame { origin: [0.; 3], x: add(f.x, scale(delta, d[0])), y: add(f.y, scale(delta, d[1])), normal: normal(turn) };
            child.origin = sub(at(turn, 0.), child.vector(v2::add(m.from, half)));
            stack.push((next, i, child, side, false));
        }
    }
    Some(out)
}

// The held panels and unformed zones tile each rigid leg. Clip that
// tiling to the required shoulder footprint and check for missing stock.
fn supported(parts: &[Panel], side: f64, half: f64, reach: f64, len: f64) -> bool {
    if reach <= half {
        return true;
    }
    let mut area = 0.;
    for p in parts.iter().filter(|p| p.side == side && p.held) {
        let project = |q: V3| [side * q[0] - half, q[2]];
        let mut poly = if p.base.len() == 3 {
            p.base.iter().copied().map(project).collect::<Vec<_>>()
        } else {
            let (a, b) = (p.base[0], p.base[3]);
            [a, b, add(b, p.offset), add(a, p.offset)].map(project).to_vec()
        };
        for (axis, dir, limit) in [(0, 1., reach - half), (1, -1., 0.), (1, 1., len)] {
            let mut next = Vec::new();
            let Some(mut a) = poly.last().copied() else { break };
            for &b in &poly {
                let (da, db) = (dir * a[axis] - limit, dir * b[axis] - limit);
                if (da > 0.) != (db > 0.) {
                    next.push(v2::add(a, v2::mul(v2::sub(b, a), da / (da - db))));
                }
                if db <= 0. {
                    next.push(b);
                }
                a = b;
            }
            poly = next;
        }
        area += poly.iter().zip(poly.iter().cycle().skip(1)).map(|(&a, &b)| v2::cross(a, b)).sum::<f64>().abs() / 2.;
    }
    area >= (reach - half) * len * (1. - 1e-10)
}

fn extrude(poly: &[P], lo: f64, hi: f64) -> Solid {
    let base: Vec<_> = poly.iter().map(|&[x, y]| [x, y, lo]).collect();
    Solid::prism(&base, [0., 0., hi - lo])
}

pub(in crate::brake) fn sweep(tree: &Tree, r: &Report, done: u64, active: usize, tool: Tool, named_radius: bool) -> Result<bool, Hit> {
    let m = &r.bends[active];
    let unknown = |why: &str| Hit { flange: tree.sides[active][0], obstacle: why.into(), uncertain: true, stock: false };
    let (_, len) = axis(m);
    let (t, w, hf, half) = (r.thickness_mm, r.opening_mm / 2., m.angle_deg.to_radians() / 2., m.allowance_mm / 2.);
    let parts = panels(tree, r, done, active).ok_or_else(|| unknown("cannot triangulate flange"))?;
    let mut along = [0., len];
    let mut runs = [half; 2];
    let mut wraps = false;
    for p in &parts {
        for [x, y, z] in p.vertices() {
            if ![x, y, z].iter().all(|v| v.abs() < WIDE) {
                return Err(unknown("material exceeds press envelope"));
            }
            along = [along[0].min(z), along[1].max(z)];
            if p.held {
                wraps |= p.side * x < half - 1e-8;
                let run = &mut runs[usize::from(p.side > 0.)];
                *run = run.max(p.side * x);
            }
        }
    }
    let (outline, tip, mirror, _) = profile(tool);
    // The held legs lie entirely in the section of this isolated bend.
    // Reuse its nose, flank, ram and die seating checks. A hit beyond the
    // actual polygon's span is only a possible obstruction; one about the
    // stock is not: each run is the farthest any held material reaches.
    let strip = Strip {
        thickness: t,
        corner: 0.,
        length: runs[0] + runs[1],
        opening: 2. * w,
        bends: vec![Fold { id: 1, x: runs[0], angle: m.angle_deg, radius: m.inside_radius_mm, allowance: 2. * half }],
        named_radius,
    };
    super::sweep(&strip, 0, 0, tool).map_err(|mut hit| {
        hit.flange = tree.sides[active][1 - hit.flange];
        if m.angle_deg <= 4. * outline[tip][2].abs().atan().to_degrees() + 2e-9 && !hit.stock {
            hit.uncertain = true;
        }
        hit
    })?;
    let (b, support) = Bend::setup(m.inside_radius_mm, m.allowance_mm, t, r.opening_mm, hf).ok_or_else(|| unknown("V die setup"))?;
    // Material missing from part of the shoulder's band (a notch, a taper) is not shown to stop the bend, only
    // not shown to let it: the rules' flange support check makes it a finding at V/2.
    let reach = support.most;
    if !tree.rounds.is_empty() {
        let footprint = [0, 1].map(|k| {
            let (a, b) = (m.from[k], m.to[k]);
            if a == b { [a - reach, a + reach] } else { [a.min(b), a.max(b)] }
        });
        if crate::brake::tree::missing(&tree.rounds, footprint).is_some() {
            return Err(unknown("insufficient flat at a rounded edge on the V die shoulder"));
        }
    }
    for side in [-1., 1.] {
        if !supported(&parts, side, half, reach, len) {
            return Err(unknown("insufficient flat on the V die shoulder"));
        }
    }
    if !wraps && parts.iter().all(|p| p.held) {
        return Ok(false);
    }
    let (edges, stray) = chords(outline, tip, mirror);
    let contour: Vec<_> = edges.iter().map(|e| [e.a[0], e.a[1] - b.r]).collect();
    let triangles = triangulate(&contour).ok_or_else(|| unknown("cannot triangulate punch"))?;
    let full: Vec<_> = triangles.iter().map(|p| extrude(p, along[0] - 1., along[1] + 1.)).collect();
    let cut: Vec<_> = triangles.iter().map(|p| extrude(p, 0., len)).collect();
    let slope = DIE_FACE.to_radians().tan();
    let depth = (w * slope).min(DIE_HEIGHT - 5.);
    let wall = die_half_width(r.opening_mm);
    let clamp = extrude(
        &[[-CLAMP_HALF_WIDTH, SHOULDER - b.r], [CLAMP_HALF_WIDTH, SHOULDER - b.r], [CLAMP_HALF_WIDTH, CLAMP_TOP - b.r], [-CLAMP_HALF_WIDTH, CLAMP_TOP - b.r]],
        along[0] - 1.,
        along[1] + 1.,
    );
    let ram = extrude(
        &[[-RAM_HALF_WIDTH, CLAMP_TOP - b.r], [RAM_HALF_WIDTH, CLAMP_TOP - b.r], [RAM_HALF_WIDTH, RAM_TOP - b.r], [-RAM_HALF_WIDTH, RAM_TOP - b.r]],
        along[0] - 1.,
        along[1] + 1.,
    );
    let mut segmented = false;
    let mut todo = vec![(0., hf), (0., 0.), (hf, hf)];
    let speeds: Vec<_> = parts.iter().map(|p| p.vertices().map(|[x, y, _]| x.abs().max((x - p.side * half).abs()).hypot(y - b.rm) + b.rn).fold(0., f64::max)).collect();
    let mut tries = 0;
    let mut near = None;
    while let Some((lo, hi)) = todo.pop() {
        let h = (lo + hi) / 2.;
        let centre = b.pose(I::point(h)).centre.mid();
        let range = b.pose(I::new(lo, hi)).centre;
        let lift = (range.hi - centre).max(centre - range.lo);
        let die = [-1., 1.].map(|dir| {
            extrude(&[[dir * wall, -centre], [dir * w, -centre], [dir * (w - depth / slope), -centre - depth], [dir * wall, -centre - depth]], along[0] - 1., along[1] + 1.)
        });
        let foot = extrude(&[[-wall, -centre - depth], [wall, -centre - depth], [wall, -centre - DIE_HEIGHT], [-wall, -centre - DIE_HEIGHT]], along[0] - 1., along[1] + 1.);
        let bed = extrude(
            &[
                [-BED_HALF_WIDTH, -centre - DIE_HEIGHT],
                [BED_HALF_WIDTH, -centre - DIE_HEIGHT],
                [BED_HALF_WIDTH, -centre - DIE_HEIGHT - BED_HEIGHT],
                [-BED_HALF_WIDTH, -centre - DIE_HEIGHT - BED_HEIGHT],
            ],
            along[0] - 1.,
            along[1] + 1.,
        );
        let placed: Vec<_> = parts.iter().map(|p| p.placed(&b, h)).collect();
        // Speed bound per radian: rotation about the arc centre plus
        // translation as flat material feeds into the growing bend.
        let travel: Vec<_> = speeds.iter().map(|v| v * (hi - lo) / 2.).collect();
        let mut close = None;
        let mut need_short = false;
        for (i, p) in parts.iter().enumerate().filter(|(_, p)| !p.held) {
            let hit = |what: &str, uncertain| Hit { flange: p.face, obstacle: format!("{what} at {:.2}°", 2. * h.to_degrees()), uncertain, stock: false };
            let s = &placed[i];
            let [min, max] = s.bounds();
            let pad = MARGIN + p.sag + travel[i];
            let above = p.vertices().all(|[x, y, _]| p.side * x - p.sag >= half && (p.rises || y - p.sag >= -t / 2. - 1e-9));
            let hits_clamp = max[1] + pad >= SHOULDER - b.r && min[0] - pad <= CLAMP_HALF_WIDTH && max[0] + pad >= -CLAMP_HALF_WIDTH && s.gap(&clamp) <= pad;
            let hits_ram =
                max[1] + pad >= CLAMP_TOP - b.r && min[0] - pad <= RAM_HALF_WIDTH && max[0] + pad >= -RAM_HALF_WIDTH && (max[1] + pad >= RAM_TOP - b.r || s.gap(&ram) <= pad);
            let hits_bed = !above
                && min[1] - pad - lift <= -DIE_HEIGHT - centre
                && min[0] - pad <= BED_HALF_WIDTH
                && max[0] + pad >= -BED_HALF_WIDTH
                && (min[1] - pad - lift <= -centre - DIE_HEIGHT - BED_HEIGHT || s.gap(&bed) <= pad + lift);
            if hits_clamp || hits_ram || hits_bed {
                close = Some(hit("ram or bed", true));
            }
            let axial_gap = (-max[2]).max(min[2] - len);
            for (j, q) in parts.iter().enumerate() {
                if p.side == q.side || (!q.held && j < i) {
                    continue;
                }
                let [a, z] = placed[j].bounds();
                if (a[2] - max[2]).max(min[2] - z[2]) > MARGIN + p.sag + q.sag {
                    continue;
                }
                let gap = s.gap(&placed[j]);
                if gap <= pad + travel[j] + q.sag {
                    let uncertain = gap >= -p.sag - q.sag - 1e-7;
                    let clash = hit(&format!("flange {}", q.face + 1), uncertain);
                    if !uncertain {
                        return Err(clash);
                    }
                    close = Some(clash);
                }
            }
            // Entire active zone, including the unconsumed flats between
            // the moving tangencies and the two rigid legs.
            let outer = b.r + t;
            let extent = outer * hi.sin() + half - lo * b.rn;
            if !p.vertices().all(|[x, _, _]| p.side * x > half + MARGIN + p.sag)
                && axial_gap <= MARGIN + p.sag
                && min[0] <= extent + pad
                && max[0] >= -extent - pad
                && min[1] <= -b.r * hi.cos() + (half - lo * b.rn) * hi.sin() + pad
                && max[1] >= -outer - pad
            {
                close = Some(hit("active bend zone", true));
            }
            if !above && die.iter().chain([&foot]).any(|d| s.gap(d) <= pad + lift) {
                close = Some(hit("V die", true));
            }
            let punch_pad = pad + stray;
            for (long, short) in full.iter().zip(&cut) {
                if !segmented {
                    let gap = s.gap(long);
                    if gap > punch_pad {
                        continue;
                    }
                    if gap <= MARGIN + p.sag + stray {
                        segmented = true;
                    } else {
                        need_short = true;
                    }
                }
                if axial_gap <= MARGIN + p.sag + stray {
                    let gap = s.gap(short);
                    if gap < -p.sag - stray - 1e-7 {
                        return Err(hit("segmented punch", false));
                    }
                    if gap <= punch_pad {
                        close = Some(hit("segmented punch", true));
                    }
                }
            }
        }
        if near.is_some() {
            continue;
        }
        if wraps {
            return Err(unknown("material wraps around the bend, check for collinear marks requiring a shared stroke"));
        }
        if close.is_some() || (need_short && !segmented) {
            tries += 1;
            if hi - lo <= hf / FINEST || tries >= BUDGET {
                if let Some(hit) = close {
                    // A near miss can precede actual penetration. Point
                    // witnesses can prove a block, never a clear stroke.
                    near = Some(hit);
                    todo.clear();
                    todo.extend((0..=WITNESSES).map(|k| {
                        let angle = hf * k as f64 / WITNESSES as f64;
                        (angle, angle)
                    }));
                }
                segmented = true;
            } else {
                todo.extend([(lo, h), (h, hi)]);
            }
        }
    }
    near.map_or(Ok(segmented), Err)
}
