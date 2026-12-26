use crate::compiled::{Changing, LEAF, Leaf, PRELUDE, Says};
use crate::grids::Grid;
use crate::paint::Paint;
use std::sync::Arc;

pub type WindowBox = ([f32; 3], [f32; 3], f32, u32);

pub struct Part {
    pub body: u32,
    pub name: String,
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    pub formula: Changing,
    pub paint: Option<Paint>,
    pub own: Vec<Changing>,
    pub named: Vec<Vec<u32>>,
    pub windows: Vec<Vec<WindowBox>>,
    pub sets: Vec<Vec<u32>>,
}

pub struct Shapes {
    pub t0: f64,
    pub t1: f64,
    pub parts: Vec<Part>,
    pub grids: Arc<Vec<Grid>>,
}

#[derive(Clone)]
pub struct MovingPart {
    pub body: u32,
    pub bodies: Vec<u32>,
    pub formula: Changing,
    pub name: String,
    pub paint: Option<Paint>,
    pub own: Vec<Changing>,
    pub first: u32,
}

#[derive(Clone)]
pub struct Moving {
    pub t0: f64,
    pub t1: f64,
    pub parts: Vec<MovingPart>,
    pub grids: Arc<Vec<Grid>>,
    /// Per formula id, whether a box names it (scene.rs `add_shapes`);
    /// empty where the boxes are not known: every formula.
    pub boxed: Vec<bool>,
}

impl MovingPart {
    /// Whether its boxes at a moment are asked by its formula's range which hold any of it (`Moving::wgsl_ranges`).
    pub(crate) fn ranged(&self) -> bool {
        self.bodies.len() > 1 && self.formula.unprovable().is_none() && self.formula.steps(u32::MAX) <= SHADER_STEPS
    }

    /// How many moments its formulas and its paint read, one after another among the scene's.
    fn moments(&self) -> u32 {
        let paint = self.paint.as_ref().map_or(0, |q| q.f.moment_frontier(Some(&q.roots)).count());
        (std::iter::once(&self.formula).chain(&self.own).map(|f| f.frontier.len()).sum::<usize>() + paint) as u32
    }
}

/// The most elements WGSL promises an array may be written out with.
const ARRAY_MOST: usize = 2047;

pub(crate) const SPEED_UP_FORMULAS: usize = 2048;
pub(crate) const SPEED_UP_STEPS: usize = 200_000;

pub(crate) fn can_speed_up<'a>(formulas: impl Iterator<Item = &'a Changing> + Clone) -> bool {
    formulas.clone().take(SPEED_UP_FORMULAS + 1).count() <= SPEED_UP_FORMULAS && formulas.map(Changing::emitted_steps).sum::<usize>() <= SPEED_UP_STEPS
}

/// Which formulas a set of group shaders (`Moving::groups`) holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// Every formula a box names, with its part's whole formula (what the
    /// proving marches read past a box, `changing_whole`).
    Ranged,
    /// Every formula a box names.
    Sampled,
    /// The formulas a box names that a native shader holds well
    /// (`Moving::native`); the interpreter runs the rest (`Moving::interpreted`).
    Native,
}

/// A formula a group holds: its id, itself, and whether the group marches it.
type HeldFormula<'a> = (u32, &'a Changing, bool);

/// The variants of a part a native shader holds, the most used first
/// (ink_open.rs `limit_variants`).
pub(crate) const NATIVE_VARIANTS: usize = 16;

impl Moving {
    pub fn window(&self, p: usize, t: f64) -> usize {
        let n = self.parts[p].bodies.len();
        if n <= 1 {
            return 0;
        }
        (((t - self.t0) / (self.t1 - self.t0) * n as f64).floor().max(0.0) as usize).min(n - 1)
    }

    /// Each body of windows, and which placing it is drawn from at `t`.
    pub(crate) fn shown(&self, t: f64) -> impl Iterator<Item = (u32, u32)> {
        self.parts.iter().enumerate().filter(|(_, p)| !p.bodies.is_empty()).map(move |(k, p)| (p.body, p.bodies[self.window(k, t)]))
    }

    /// GPU word order, shared by native playback and the browser's scalar program.
    pub(crate) fn moment_formulas(&self) -> impl Iterator<Item = (&Changing, Option<&[i32; 6]>)> {
        self.parts.iter().flat_map(|p| {
            let shapes = std::iter::once(&p.formula).chain(&p.own).map(|f| (f, None));
            shapes.chain(p.paint.iter().map(|q| (&q.f, Some(&q.roots))))
        })
    }

    pub fn moment(&self, t: f64) -> Vec<u32> {
        self.moment_formulas()
            .flat_map(|(f, roots)| match roots {
                Some(r) => f.moment_paint(t, r),
                None => f.moment(t),
            })
            .map(f32::to_bits)
            .collect()
    }

    pub fn agrees(&self, times: &[f64]) -> Result<(), String> {
        let (Some(&a), Some(&b)) = (times.first(), times.last()) else { return Err("a table of no moments".into()) };
        let near = |x: f64, y: f64| (x - y).abs() <= 1e-6 * y.abs().max(1.0);
        if near(a, self.t0) && near(b, self.t1) {
            Ok(())
        } else {
            Err(format!("placements from t = {a} to {b} s, parts whose shape changes from {} to {} s: the files are of different motions", self.t0, self.t1))
        }
    }

    /// The bodies whose shape or paint changes with time (a window of boxes
    /// for each stretch of time, or a formula reading moment words): what a
    /// rigid placement cannot carry from one moment to the next.
    pub fn deforming(&self) -> impl Iterator<Item = u32> + '_ {
        self.parts
            .iter()
            .filter(|p| {
                p.bodies.len() > 1
                    || !p.formula.frontier.is_empty()
                    || p.own.iter().any(|f| !f.frontier.is_empty())
                    || p.paint.as_ref().is_some_and(|q| q.f.moment_frontier(Some(&q.roots)).next().is_some())
            })
            .map(|p| p.body)
    }

    pub fn moment_words(&self) -> usize {
        self.moment_formulas().map(|(f, roots)| f.moment_frontier(roots).count()).sum()
    }

    /// The words a scene's words end with (scene/patch.rs `add_shapes`), from word `at`: room for
    /// the moments (`moment_words`, at least one), the fence (a word 0 that no compiler can know
    /// is: prelude.wgsl `fz`), the grids' words (grids.rs `words`), and last the place of the
    /// interpreter's table (interp.wgsl `f_head`; `u32::MAX`, none). The formulas' text reads
    /// them back from the end of the words (`lay.prg_len`, `back`), so it is the same wherever
    /// they are: a whole build whose formulas are the same makes no pipeline again.
    pub fn tail(&self, at: u32, table: Option<u32>) -> Vec<u32> {
        let t = self.tail_at(at);
        let mut w = vec![0u32; (t.grids - at) as usize];
        w.extend(crate::grids::words(&self.grids, t.grids));
        w.push(table.unwrap_or(u32::MAX));
        debug_assert_eq!(w.len(), self.tail_words());
        w
    }

    /// The length of `tail`.
    pub fn tail_words(&self) -> usize {
        self.back().moments as usize
    }

    /// Where a tail (`tail`) from word `at` holds its moments, its fence and its grids.
    pub fn tail_at(&self, at: u32) -> Tail {
        let moments = self.moment_words().max(1) as u32;
        Tail { moments: at, fence: at + moments, grids: at + moments + 1 }
    }

    /// How many words before the end of the scene's words its tail's moments, fence and grids
    /// start (`tail`).
    fn back(&self) -> Tail {
        let grids = crate::grids::words_len(&self.grids) as u32 + 1;
        Tail { moments: self.moment_words().max(1) as u32 + 1 + grids, fence: grids + 1, grids }
    }

    pub fn wgsl(&self) -> String {
        self.text(None, &|_| true, Says::All)
    }

    pub fn wgsl_group(&self, g: &Group) -> String {
        self.text(Some(g), &|_| false, Says::All)
    }

    /// A group for sampling marches only: each formula's
    /// value and slope, without the ranges the proving marches read.
    pub fn wgsl_sampled(&self, g: &Group) -> String {
        self.text(Some(g), &|_| false, Says::Sampled)
    }

    /// The whole formula of each part that comes in windows, by its range alone (`changing_range`):
    /// which of a window's boxes hold any of it at a moment. A window's boxes hold all it passes.
    ///
    /// Parts of one shape share a text, `changingN_ranged`: what differs among them is read from a table (`ranged_word`), whose first words
    /// are each part's id, its text and where its own begin. (A harness's ten cores were ten texts, 7 s to compile; as one,
    /// 0.6.)
    pub fn wgsl_ranges(&self) -> Option<String> {
        // (A shape's steps, and its parts: each one's formula, and what it reads.)
        type Parts = Vec<(u32, Vec<Leaf>)>;
        let mut shapes: Vec<(String, Parts)> = Vec::new();
        let mut base = 0;
        for p in &self.parts {
            if p.ranged() {
                let f = p.formula.range_shape();
                let own = f.leaves.into_iter().map(|l| if let Leaf::Moment(i) = l { Leaf::Moment(base + i) } else { l }).collect();
                match shapes.iter_mut().find(|(steps, _)| *steps == f.steps) {
                    Some((_, parts)) => parts.push((p.first, own)),
                    None => shapes.push((f.steps, vec![(p.first, own)])),
                }
            }
            base += p.moments();
        }
        let parts = shapes.iter().map(|(_, parts)| parts.len()).sum::<usize>();
        if parts == 0 {
            return None;
        }
        let mut out = self.head();
        let (mut table, mut words) = (Vec::new(), Vec::new());
        for (n, (steps, parts)) in shapes.iter().enumerate() {
            // (What every part of the shape reads alike is written out; the rest in as many words as differ.)
            let mut at: std::collections::HashMap<Vec<Leaf>, usize> = std::collections::HashMap::new();
            let mut rows: Vec<Vec<u32>> = vec![Vec::new(); parts.len()];
            let mut read = |i: usize| {
                let all: Vec<Leaf> = parts.iter().map(|(_, leaves)| leaves[i]).collect();
                if all.iter().all(|&l| l == all[0]) {
                    return all[0].wgsl();
                }
                let moment = matches!(all[0], Leaf::Moment(_));
                let k = *at.entry(all).or_insert_with_key(|all| {
                    let k = rows[0].len();
                    for (row, l) in rows.iter_mut().zip(all) {
                        match *l {
                            Leaf::Moment(m) => row.push(m),
                            Leaf::Const(lo, hi) => row.extend([lo, hi]),
                        }
                    }
                    k
                });
                format!("ranged_{}(at + {k}u)", if moment { "moment" } else { "const" })
            };
            let text: String = steps.split(LEAF).enumerate().map(|(k, s)| if k % 2 == 0 { s.to_owned() } else { read(s[1..].parse().expect("a leaf's number")) }).collect();
            out += &format!("fn changing{n}_ranged(ax: vec2f, ay: vec2f, az: vec2f, at: u32) -> vec2f {{\n  iv_begin();\n{text}}}\n");
            for (&(id, _), row) in parts.iter().zip(rows) {
                table.extend([id, n as u32, words.len() as u32]);
                words.extend(row);
            }
        }
        let first = table.len() as u32;
        table.iter_mut().skip(2).step_by(3).for_each(|at| *at += first);
        table.extend(words);
        // (In arrays of as many as WGSL promises an array may be written out with: Safari takes no more.)
        let arrays = table.chunks(ARRAY_MOST).len();
        for (k, words) in table.chunks(ARRAY_MOST).enumerate() {
            let list: Vec<String> = words.iter().map(|w| format!("{w}u")).collect();
            out += &format!("const RANGED{k}: array<u32, {}> = array<u32, {}>({});\n", list.len(), list.len(), list.join(", "));
        }
        out += "fn ranged_word(i: u32) -> u32 {\n";
        for k in 1..arrays {
            out += &format!("  if i < {}u {{\n    return RANGED{}[i - {}u];\n  }}\n", k * ARRAY_MOST, k - 1, (k - 1) * ARRAY_MOST);
        }
        out += &format!("  return RANGED{}[i - {}u];\n}}\n", arrays - 1, (arrays - 1) * ARRAY_MOST);
        out += "fn ranged_moment(i: u32) -> vec2f {\n  return iv_moment(changing_moment(ranged_word(i)));\n}\n";
        out += "fn ranged_const(i: u32) -> vec2f {\n  return vec2f(bitcast<f32>(ranged_word(i)), bitcast<f32>(ranged_word(i + 1u)));\n}\n";
        out += &changing_switch("ranged", &(0..shapes.len() as u32).collect::<Vec<_>>());
        out += &format!(
            "fn changing_range(k: u32, ax: vec2f, ay: vec2f, az: vec2f, pieces: u32) -> vec2f {{\n  var i = 0u;\n  while i < {first}u && ranged_word(i) != k {{\n    i += 3u;\n  }}\n  if i >= {first}u {{\n    return vec2f(1.0);\n  }}\n  return changing_ranged(ranged_word(i + 1u), ax, ay, az, ranged_word(i + 2u));\n}}\n"
        );
        Some(out)
    }

    pub fn wgsl_paint(&self) -> String {
        self.text(Some(&Group::default()), &|_| true, Says::All)
    }

    /// Like `wgsl_paint`, returning `None` without building megabytes of discarded WGSL when
    /// `max_bytes` is exceeded.
    pub fn wgsl_paint_bounded(&self, max_bytes: Option<usize>) -> Option<String> {
        if let Some(limit) = max_bytes {
            // Conservative lower bound: every spatial step emits at least `  let v0 = p.x;\n` (16 B).
            let min_paint_bytes: usize = self.parts.iter().filter_map(|p| p.paint.as_ref()).map(|q| q.f.paint_steps().saturating_mul(14)).sum();
            if PRELUDE.len().saturating_add(min_paint_bytes) > limit {
                return None;
            }
        }
        self.text_bounded(Some(&Group::default()), &|_| true, Says::All, max_bytes)
    }

    pub fn wgsl_clear(&self, g: &Group, painted: &[usize]) -> String {
        self.text(Some(g), &|k| painted.contains(&k), Says::All)
    }

    pub fn ids(&self) -> Vec<u32> {
        self.parts.iter().flat_map(|p| (0..1 + p.own.len() as u32).map(move |j| p.first + j)).collect()
    }

    /// Whether any box names formula `id` (a model of unknown boxes: every formula).
    pub fn boxed(&self, id: u32) -> bool {
        self.boxed.get(id as usize).is_none_or(|&b| b)
    }

    /// Whether variant `j` of a part (0 its whole formula) is one a native shader holds well: one
    /// shader holds it, and it is among the variants a part keeps native (`NATIVE_VARIANTS`).
    pub fn native(j: usize, f: &Changing) -> bool {
        j <= NATIVE_VARIANTS && f.emitted_steps() <= if f.indexed() { UNION_STEPS } else { SHADER_STEPS }
    }

    /// The formulas `held` puts in shaders, part by part: each one's id, its formula, and whether
    /// a group marches it (else it is held only as its part's whole, `changing_whole`).
    fn held(&self, held: Held) -> Vec<(&MovingPart, Vec<HeldFormula<'_>>)> {
        let windowed = self.parts.iter().filter(|p| !p.bodies.is_empty());
        let fitted = self.parts.iter().filter(|p| p.bodies.is_empty());
        windowed
            .chain(fitted)
            .map(|p| {
                let mut out: Vec<HeldFormula> = std::iter::once(&p.formula)
                    .chain(&p.own)
                    .enumerate()
                    .filter(|&(j, f)| self.boxed(p.first + j as u32) && (held != Held::Native || Moving::native(j, f)))
                    .map(|(j, f)| (p.first + j as u32, f, true))
                    .collect();
                if held == Held::Ranged && out.first().is_some_and(|&(id, ..)| id != p.first) {
                    out.insert(0, (p.first, &p.formula, false));
                }
                (p, out)
            })
            .collect()
    }

    /// The formulas boxes name that the interpreter runs beside `Held::Native`'s groups.
    pub fn interpreted(&self) -> Vec<u32> {
        self.interpreted_with_steps().0
    }

    /// The same group can have a sampled shader for motion when it fits the browser budget.
    pub(crate) fn interpreted_with_steps(&self) -> (Vec<u32>, usize) {
        let mut ids = Vec::new();
        let mut steps = 0;
        for (part, formulas) in self.held(Held::Sampled) {
            for (id, f, _) in formulas {
                if !Self::native((id - part.first) as usize, f) {
                    ids.push(id);
                    steps += f.emitted_steps();
                }
            }
        }
        (ids, steps)
    }

    pub(crate) fn can_speed_up(&self, held: Held) -> bool {
        let made = self.held(held);
        can_speed_up(made.iter().flat_map(|(_, fs)| fs.iter().map(|f| f.1)))
    }

    pub fn groups(&self, budget: usize, most: usize, held: Held) -> Result<Vec<Group>, String> {
        let mut out: Vec<Group> = Vec::new();
        let mut cur = Group::default();
        let mut size = 0usize;
        let first_fitted = self.parts.iter().find(|p| p.bodies.is_empty()).map(|p| p.first);
        for (p, fs) in self.held(held) {
            if fs.is_empty() {
                continue;
            }
            if Some(p.first) == first_fitted && !cur.code.is_empty() {
                out.push(std::mem::take(&mut cur));
                size = 0;
            }
            let over = |f: &HeldFormula| f.1.emitted_steps() > if held != Held::Ranged && f.1.indexed() { most.max(UNION_STEPS) } else { most };
            if let Some(n) = fs.iter().find(|f| over(f)).map(|f| f.1.emitted_steps()) {
                return Err(format!("{}: a formula of {n} steps, over the {most} one shader may hold", p.name));
            }
            // (The proving marches read a part's whole formula past a box,
            // so every group marching its variants holds it too.)
            let whole = (held == Held::Ranged).then(|| p.formula.emitted_steps());
            let mut holds_whole = false;
            for (id, f, marched) in fs {
                let n = f.emitted_steps();
                let lead = |holds: bool| whole.filter(|_| id != p.first && !holds);
                if !cur.mine.is_empty() && size + lead(holds_whole).unwrap_or(0) + n > budget {
                    out.push(std::mem::take(&mut cur));
                    size = 0;
                    holds_whole = false;
                }
                if let Some(w) = lead(holds_whole) {
                    cur.code.push(p.first);
                    size += w;
                }
                holds_whole = whole.is_some();
                cur.code.push(id);
                size += n;
                if marched {
                    cur.mine.push(id);
                }
            }
        }
        if !cur.code.is_empty() {
            out.push(cur);
        }
        Ok(out)
    }

    fn text(&self, group: Option<&Group>, paints: &dyn Fn(usize) -> bool, says: Says) -> String {
        self.text_bounded(group, paints, says, None).expect("unbounded WGSL")
    }

    /// What every text of the parts' formulas begins with: where the scene's words of them are, and the prelude.
    fn head(&self) -> String {
        let back = self.back();
        let mut out = format!(
            "fn fence_word() -> u32 {{\n  return geo_word(lay.prg_len - {}u);\n}}\nfn changing_moment(i: u32) -> f32 {{\n  return bitcast<f32>(geo_word(lay.prg_len - {}u + i));\n}}\n{PRELUDE}",
            back.fence, back.moments
        );
        if !self.grids.is_empty() {
            out += &format!("fn grids_at() -> u32 {{\n  return lay.prg_len - {}u;\n}}\n{}", back.grids, crate::grids::reading());
        }
        out
    }

    /// (No word's place in the scene: its tail's from the end of its words, `back`, and each
    /// moment's from the first, so the text is its formulas' alone.)
    fn text_bounded(&self, group: Option<&Group>, paints: &dyn Fn(usize) -> bool, says: Says, max_bytes: Option<usize>) -> Option<String> {
        let mut out = self.head();
        if max_bytes.is_some_and(|limit| out.len() > limit) {
            return None;
        }
        let mut base = 0u32;
        let mut ids = Vec::new();
        let code = group.map(|g| g.code.iter().copied().collect::<std::collections::HashSet<_>>());
        let wanted = |id: u32| code.as_ref().is_none_or(|ids| ids.contains(&id));
        for (k, p) in self.parts.iter().enumerate() {
            for (j, f) in std::iter::once(&p.formula).chain(&p.own).enumerate() {
                let b = base;
                let id = p.first + j as u32;
                if wanted(id) {
                    let moment = |i: usize| format!("changing_moment({}u)", b + i as u32);
                    let name = format!("changing{id}");
                    out += &match says {
                        Says::All => f.wgsl(&name, &moment),
                        Says::Sampled => f.wgsl_sampled(&name, &moment),
                    };
                    ids.push(id);
                }
                base += f.frontier.len() as u32;
            }
            if let Some(q) = &p.paint {
                let b = base;
                if paints(k) {
                    out += &q.f.wgsl_paint(&format!("paint{k}"), &q.roots, &|j| format!("changing_moment({}u)", b + j as u32));
                    if max_bytes.is_some_and(|limit| out.len() > limit) {
                        return None;
                    }
                }
                base += q.f.moment_frontier(Some(&q.roots)).count() as u32;
            }
        }
        out += "fn changing_step_cost(k: u32) -> u32 {\n  return 1u;\n}\n";
        out += "fn changing_mine(k: u32) -> bool {\n";
        match group {
            None => out += "  return true;\n}\n",
            Some(g) if g.mine.is_empty() => out += "  return false;\n}\n",
            Some(g) => {
                let cases: Vec<String> = g.mine.iter().map(|k| format!("{k}u")).collect();
                out += &format!("  switch k {{\n    case {}: {{ return true; }}\n    default: {{ return false; }}\n  }}\n}}\n", cases.join(", "));
            }
        }
        for name in ["value", "slope", "range", "drange"].into_iter().take(if says == Says::Sampled { 2 } else { 4 }) {
            out += &changing_switch(name, &ids);
        }
        // Only the proving marches look up the whole body. Repeating the entire scene's
        // variant table in every sampling group dwarfs the group after a partial refit.
        if says == Says::Sampled || group.is_some_and(|g| g.code.is_empty() && g.mine.is_empty()) {
            out += "fn changing_whole(k: u32) -> vec2u {\n  return vec2u(k, 0u);\n}\n";
        } else {
            let entries: Vec<(u32, u32, usize)> = self
                .parts
                .iter()
                .flat_map(|p| {
                    let all = p.formula.steps(u32::MAX);
                    (0..1 + p.own.len() as u32).map(move |j| (p.first + j, p.first, all))
                })
                .collect();
            let switch = |name: &str, bucket: Option<u32>| {
                let mut f = format!("fn {name}(k: u32) -> vec2u {{\n  switch k {{\n");
                for &(id, first, all) in entries.iter().filter(|(id, _, _)| bucket.is_none_or(|b| id / 1024 == b)) {
                    f += &format!("    case {id}u: {{ return vec2u({first}u, {all}u); }}\n");
                }
                f + "    default: { return vec2u(k, 0u); }\n  }\n}\n"
            };
            if entries.len() <= 1024 {
                out += &switch("changing_whole", None);
            } else {
                // Split into <= 1024-case buckets so strict WGSL parsers (Chrome Tint, max 16,383 cases) accept large assemblies.
                let mut buckets: Vec<u32> = entries.iter().map(|(id, _, _)| id / 1024).collect();
                buckets.sort_unstable();
                buckets.dedup();
                for &b in &buckets {
                    out += &switch(&format!("changing_whole_{b}"), Some(b));
                }
                out += "fn changing_whole(k: u32) -> vec2u {\n  switch k / 1024u {\n";
                for &b in &buckets {
                    out += &format!("    case {b}u: {{ return changing_whole_{b}(k); }}\n");
                }
                out += "    default: { return vec2u(k, 0u); }\n  }\n}\n";
            }
        }
        let painted: Vec<(usize, usize)> =
            self.parts.iter().enumerate().filter(|&(k, _)| paints(k)).filter_map(|(k, p)| p.paint.as_ref().map(|q| (k, q.f.paint_steps()))).collect();
        out += &paint_switch(&painted);
        if max_bytes.is_some_and(|limit| out.len() > limit) { None } else { Some(out) }
    }
}

/// `changing_NAME`: formula `k`'s, of `ids`.
fn changing_switch(name: &str, ids: &[u32]) -> String {
    let (args, call, ret, none) = match name {
        "value" => ("p: vec3f", "p", "f32", "1.0"),
        "slope" => ("p: vec3f", "p", "vec4f", "vec4f(1.0, 0.0, 0.0, 0.0)"),
        "range" => ("ax: vec2f, ay: vec2f, az: vec2f", "ax, ay, az", "vec2f", "vec2f(1.0)"),
        // (`Moving::wgsl_ranges`: of a shape's parts, the one whose words begin at `pieces`.)
        "ranged" => ("ax: vec2f, ay: vec2f, az: vec2f", "ax, ay, az", "vec2f", "vec2f(1.0)"),
        _ => ("ax: vec2f, ay: vec2f, az: vec2f, dir: vec3f", "ax, ay, az, dir", "vec4f", "vec4f(1.0, 1.0, 0.0, 0.0)"),
    };
    // (In switches of at most 8 cases, chosen by a switch of groups:
    // the Radeon's compiler (RADV, Mesa 26.2) drew the heat
    // exchanger's 17 formulas wrong from one switch of 17 cases
    // once a formula's bound made them larger, and right from 16.)
    let sfx = if name == "value" { String::new() } else { format!("_{name}") };
    let mut groups: Vec<u32> = ids.iter().map(|k| k / 8).collect();
    groups.dedup();
    let mut out = format!("fn changing_{name}(k: u32, {args}, pieces: u32) -> {ret} {{\n  switch k / 8u {{\n");
    for g in &groups {
        out += &format!("    case {g}u: {{ return changing_{name}_{g}(k, {call}, pieces); }}\n");
    }
    out += &format!("    default: {{ return {none}; }}\n  }}\n}}\n");
    for g in &groups {
        out += &format!("fn changing_{name}_{g}(k: u32, {args}, pieces: u32) -> {ret} {{\n  switch k {{\n");
        for k in ids.iter().filter(|k| *k / 8 == *g) {
            out += &format!("    case {k}u: {{ return changing{k}{sfx}({call}, pieces); }}\n");
        }
        out += &format!("    default: {{ return {none}; }}\n  }}\n}}\n");
    }
    out
}

/// Where a scene's tail (`Moving::tail`) holds its moments, its fence and its grids: words, or
/// (`Moving::back`) words before the end of the scene's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tail {
    pub moments: u32,
    pub fence: u32,
    pub grids: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    pub code: Vec<u32>,
    pub mine: Vec<u32>,
}

/// The group whose shader marches each formula a stage-0 march's shaders mark theirs (each
/// shader's `changing_mine`, in order), for binning its boxes by group (lit/formula_walk.wgsl
/// `fbin_box`): none for a formula no shader marks. None where binning cannot tell the groups
/// apart: one shader, more than `frame::F_MAX_GROUPS`, a formula two mark, or more formulas than
/// one switch may hold (Chrome's Tint: 16,383 cases; web/src/shaders.ts mirrors it).
pub fn formula_group_wgsl(mines: &[Vec<u32>]) -> Option<String> {
    const MOST_CASES: usize = 12_000;
    if !(2..=crate::frame::F_MAX_GROUPS).contains(&mines.len()) || mines.iter().map(Vec::len).sum::<usize>() > MOST_CASES {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    if !mines.iter().flatten().all(|id| seen.insert(*id)) {
        return None;
    }
    let mut out = String::from("fn formula_group(k: u32) -> u32 {\n  switch k {\n");
    for (g, ids) in mines.iter().enumerate().filter(|(_, ids)| !ids.is_empty()) {
        let cases: Vec<String> = ids.iter().map(|k| format!("{k}u")).collect();
        out += &format!("    case {}: {{ return {g}u; }}\n", cases.join(", "));
    }
    out += "    default: { return 0xffffffffu; }\n  }\n}\n";
    Some(out)
}

pub const GROUP_STEPS: usize = 600;
pub const QUICK_GROUP_STEPS: usize = 3000;
pub const SHADER_STEPS: usize = 4096;
/// As much of a union of more pieces than a mask names (`Changing::indexed`): a box runs the few
/// pieces its set lists. A bundle of five routed cables is 12 000 steps, 10 ms a frame so and 92 ms
/// interpreted (Radeon 8060S, 1600 x 1000), its shaders made in half a second. Not where a march
/// proves its boxes: each of its evaluations is several of these.
pub const UNION_STEPS: usize = 16_384;
/// A browser bundle's groups (value and slope only, `wgsl_sampled`): each march pass
/// runs every waiting box, so fewer, larger groups mean fewer dependent dispatches a
/// round. (A 1,155-body robot: 3 groups at 12000 steps, 10 at 3000, for 10% faster rest frames
/// on an RTX 3080; at 24000, Stress5K's 2 groups took twice as long to compile, 14 s.)
pub const SAMPLED_GROUP_STEPS: usize = 12_000;

fn paint_switch(parts: &[(usize, usize)]) -> String {
    if parts.len() <= 1024 {
        let mut out = String::from("fn changing_paint(k: u32, p: vec3f) -> array<f32, 6> {\n  switch k {\n");
        for (k, _) in parts {
            out += &format!("    case {k}u: {{ return paint{k}(p); }}\n");
        }
        out += "    default: { return array<f32, 6>(-1e30, -1e30, -1e30, -1e30, -1e30, -1e30); }\n  }\n}\n";
        out += "fn changing_paint_steps(k: u32, p: vec3f) -> u32 {\n  switch k {\n";
        for (k, n) in parts {
            out += &format!("    case {k}u: {{ return {n}u; }}\n");
        }
        out += "    default: { return 0u; }\n  }\n}\n";
        return out;
    }
    let mut buckets: Vec<usize> = parts.iter().map(|(k, _)| k / 1024).collect();
    buckets.sort_unstable();
    buckets.dedup();
    let mut out = String::new();
    for &b in &buckets {
        out += &format!("fn changing_paint_{b}(k: u32, p: vec3f) -> array<f32, 6> {{\n  switch k {{\n");
        for &(k, _) in parts.iter().filter(|(k, _)| k / 1024 == b) {
            out += &format!("    case {k}u: {{ return paint{k}(p); }}\n");
        }
        out += "    default: { return array<f32, 6>(-1e30, -1e30, -1e30, -1e30, -1e30, -1e30); }\n  }\n}\n";
        out += &format!("fn changing_paint_steps_{b}(k: u32) -> u32 {{\n  switch k {{\n");
        for &(k, n) in parts.iter().filter(|(k, _)| k / 1024 == b) {
            out += &format!("    case {k}u: {{ return {n}u; }}\n");
        }
        out += "    default: { return 0u; }\n  }\n}\n";
    }
    out += "fn changing_paint(k: u32, p: vec3f) -> array<f32, 6> {\n  switch k / 1024u {\n";
    for &b in &buckets {
        out += &format!("    case {b}u: {{ return changing_paint_{b}(k, p); }}\n");
    }
    out += "    default: { return array<f32, 6>(-1e30, -1e30, -1e30, -1e30, -1e30, -1e30); }\n  }\n}\n";
    out += "fn changing_paint_steps(k: u32, p: vec3f) -> u32 {\n  switch k / 1024u {\n";
    for &b in &buckets {
        out += &format!("    case {b}u: {{ return changing_paint_steps_{b}(k); }}\n");
    }
    out += "    default: { return 0u; }\n  }\n}\n";
    out
}

pub const STEPS_PER_UNIT: u32 = 256;
/// Measured on the Radeon 8060S (results/one-mechanism/radeon/rates/), a tenth over its dearest.
pub const RANGE_COST: u32 = 175;
pub const ERR_COST: u32 = 160;
pub const DRANGE_COST: u32 = 230;
pub const SLOPE_COST: u32 = 4;
pub const MOST_STEPS: usize = 0xfff << 19;

pub fn steps_code(n: usize) -> u32 {
    if n < 0x8000 {
        return n as u32;
    }
    assert!(n <= MOST_STEPS, "{n} steps, past a record's {MOST_STEPS}");
    (0..16u32)
        .find_map(|e| {
            let m = n.div_ceil(1 << (e + 4));
            (m <= 0xfff).then(|| 0x8000 | e << 11 | (m as u32 - 0x800))
        })
        .expect("a count within MOST_STEPS")
}

pub fn steps_of(code: u32) -> usize {
    if code < 0x8000 { code as usize } else { ((0x800 | (code & 0x7ff)) as usize) << (((code >> 11) & 15) + 4) }
}

pub fn proof_label(unsure: u32) -> String {
    format!("formulas checked, {unsure} unsure")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum March {
    #[default]
    Proving,
    Sampling,
}

impl March {
    pub fn name(self) -> &'static str {
        match self {
            March::Proving => "proving",
            March::Sampling => "sampling",
        }
    }

    pub fn first(self) -> Cross {
        match self {
            March::Proving => Cross::Quick,
            March::Sampling => Cross::Sampling,
        }
    }
    pub fn later(self) -> Cross {
        match self {
            March::Sampling => Cross::Sampling,
            _ => Cross::Proof,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cross {
    Quick,
    Proof,
    Sampling,
}

const TURNS: &str = include_str!("cross_turns.wgsl");

pub fn cross_wgsl_for(march: Cross) -> String {
    let tail = match march {
        Cross::Sampling => format!(
            "const CROSS_STEP: f32 = 0.02;\nconst CROSS_FINER: f32 = 8.0;\nconst CROSS_FINE_STEPS: f32 = 32768.0;\nconst CHANGING_SLOPE_COST: u32 = {SLOPE_COST}u;\nvar<private> changing_unsure: bool = false;\nvar<private> changing_defer: bool = false;\n{}",
            include_str!("cross_sampling.wgsl")
        ),
        Cross::Proof => format!(
            "const CHANGING_STEPS_PER_UNIT: u32 = {STEPS_PER_UNIT}u;\nconst CHANGING_RANGE_COST: u32 = {RANGE_COST}u;\nconst CHANGING_DRANGE_COST: u32 = {DRANGE_COST}u;\nconst CHANGING_ERR_COST: u32 = {ERR_COST}u;\nconst CHANGING_SLOPE_COST: u32 = {SLOPE_COST}u;\n{}",
            include_str!("cross_proof.wgsl")
        ),
        Cross::Quick => format!(
            "const CHANGING_STEPS_PER_UNIT: u32 = {STEPS_PER_UNIT}u;\nconst CHANGING_ERR_COST: u32 = {ERR_COST}u;\nconst CHANGING_SLOPE_COST: u32 = {SLOPE_COST}u;\n{}",
            include_str!("cross_quick.wgsl")
        ),
    };
    format!("{TURNS}{tail}")
}

pub fn none() -> String {
    format!(
        "fn changing_value(k: u32, p: vec3f, pieces: u32) -> f32 {{ return 1.0; }}\nfn changing_drange(k: u32, ax: vec2f, ay: vec2f, az: vec2f, dir: vec3f, pieces: u32) -> vec4f {{ return vec4f(1.0, 1.0, 0.0, 0.0); }}\nfn changing_whole(k: u32) -> vec2u {{ return vec2u(k, 0u); }}\nfn changing_slope(k: u32, p: vec3f, pieces: u32) -> vec4f {{ return vec4f(1.0, 0.0, 0.0, 0.0); }}\nfn changing_range(k: u32, ax: vec2f, ay: vec2f, az: vec2f, pieces: u32) -> vec2f {{ return vec2f(1.0); }}\nfn changing_paint(k: u32, p: vec3f) -> array<f32, 6> {{ return array<f32, 6>(-1e30, -1e30, -1e30, -1e30, -1e30, -1e30); }}\nfn changing_paint_steps(k: u32, p: vec3f) -> u32 {{ return 0u; }}\nfn changing_mine(k: u32) -> bool {{ return true; }}\nfn changing_step_cost(k: u32) -> u32 {{ return 1u; }}\nfn fence_word() -> u32 {{ return 0u; }}\n{PRELUDE}"
    )
}

pub fn attach_shapes(s: &mut crate::scene::Scene, tables: &mut crate::lit::looks::Tables, shapes: Shapes) -> Result<String, String> {
    s.add_shapes(shapes, crate::scene::Anchor::Block(3))?;
    paint_looks(s, tables);
    tables.grow_trees(s);
    Ok(s.moving.as_ref().unwrap().parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "))
}

/// Each instance of a painted part its own look, whose eighth number names its paint (the part's
/// index and 1).
pub fn paint_looks(s: &crate::scene::Scene, tables: &mut crate::lit::looks::Tables) {
    let Some(m) = &s.moving else { return };
    for (i, &b) in s.inst_body.iter().enumerate() {
        if let Some(k) = m.parts.iter().position(|p| p.body == b && p.paint.is_some()) {
            let mut l = tables.looks[tables.irec[i][1] as usize];
            l[7] = f32::from_bits(k as u32 + 1);
            tables.irec[i][1] = tables.looks.len() as u32;
            tables.looks.push(l);
        }
    }
}

#[cfg(test)]
mod group_tests {
    use super::*;
    use crate::compiled::Step;

    /// A chain of `n` steps: x, then `n - 1` negations.
    fn chain(n: usize) -> Changing {
        let mut c = vec![Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 }];
        for k in 1..n {
            c.push(Step { op: 5, a: k as u32 - 1, b: 0, c: 0, v: 0.0 });
        }
        Changing::new(c)
    }

    #[test]
    fn a_records_steps_are_never_fewer() {
        let mut n = 0usize;
        while n <= MOST_STEPS {
            let c = steps_code(n);
            let back = steps_of(c);
            assert!(c < 1 << 16 && back >= n && (n >= 0x8000 || back == n) && (back - n) * 2048 <= n, "{n}: {c:#x} says {back}");
            n = n * 9 / 8 + 1;
        }
        for n in [0x7fff, 0x8000, 0x8001, 65535, 65536, 90852, 380101, MOST_STEPS] {
            assert!(steps_of(steps_code(n)) >= n, "{n}");
        }
    }

    #[test]
    fn the_corner_says_checked_not_proved() {
        assert_eq!(proof_label(7), "formulas checked, 7 unsure");
        assert!(!proof_label(0).contains("proved"));
    }

    #[test]
    fn formulas_are_grouped_within_a_budget() {
        let part = |first: u32, whole: usize, own: &[usize]| MovingPart {
            body: first,
            bodies: vec![first],
            formula: chain(whole),
            name: format!("p{first}"),
            paint: None,
            own: own.iter().map(|&n| chain(n)).collect(),
            first,
        };
        let web = Moving { t0: 0.0, t1: 1.0, parts: vec![part(0, SHADER_STEPS + 1, &[]), part(1, 30, &[])], grids: Default::default(), boxed: vec![] };
        assert_eq!(web.interpreted_with_steps(), (vec![0], SHADER_STEPS + 1));

        let parts = vec![part(0, 400, &[30, 230, 20, 220, 50, 4]), part(7, 30, &[]), part(8, 1100, &[])];
        let m = Moving { t0: 0.0, t1: 1.0, parts, grids: Default::default(), boxed: vec![] };
        let groups = m.groups(600, 4096, Held::Ranged).unwrap();
        let steps = |k: u32| {
            m.parts
                .iter()
                .find_map(|p| {
                    (k >= p.first && k <= p.first + p.own.len() as u32)
                        .then(|| if k == p.first { p.formula.emitted_steps() } else { p.own[(k - p.first - 1) as usize].emitted_steps() })
                })
                .unwrap()
        };
        let mut mine: Vec<u32> = groups.iter().flat_map(|g| g.mine.clone()).collect();
        mine.sort();
        assert_eq!(mine, m.ids(), "{groups:?}");
        for g in &groups {
            let total: usize = g.code.iter().map(|&k| steps(k)).sum();
            assert!(total <= 600 || g.code.len() <= 2, "{g:?}: {total} steps");
            for &k in &g.mine {
                let whole = m.parts.iter().find(|p| k >= p.first && k <= p.first + p.own.len() as u32).unwrap().first;
                assert!(g.code.contains(&whole) && g.code.contains(&k), "{g:?}");
            }
        }
        assert!(groups.len() >= 3, "{groups:?}");
        assert!(m.groups(600, 1000, Held::Ranged).unwrap_err().contains("p8"));
    }

    #[test]
    fn formulas_no_box_names_are_left_out_and_the_largest_interpreted() {
        let part = |first: u32, whole: usize, own: usize| MovingPart {
            body: first,
            bodies: Vec::new(),
            formula: chain(whole),
            name: format!("p{first}"),
            paint: None,
            own: (0..own).map(|j| chain(10 + j)).collect(),
            first,
        };
        // p0: a whole past one shader that no box names, its variants named;
        // p19: a whole past one shader a box names; p20: small, its first
        // variant unnamed.
        let parts = vec![part(0, SHADER_STEPS + 100, NATIVE_VARIANTS + 2), part(19, SHADER_STEPS + 1, 0), part(20, 50, 2)];
        let mut boxed = vec![true; 23];
        boxed[0] = false;
        boxed[21] = false;
        let m = Moving { t0: 0.0, t1: 1.0, parts, grids: Default::default(), boxed };
        let marched = |g: Vec<Group>| {
            let mut ids: Vec<u32> = g.iter().flat_map(|g| g.mine.clone()).collect();
            ids.sort();
            ids
        };
        let native = m.groups(SHADER_STEPS, SHADER_STEPS, Held::Native).unwrap();
        assert!(native.iter().all(|g| !g.code.contains(&0) && !g.code.contains(&19) && !g.code.contains(&21)), "{native:?}");
        assert_eq!(marched(native), [(1..=NATIVE_VARIANTS as u32).collect::<Vec<_>>(), vec![20, 22]].concat());
        assert_eq!(m.interpreted(), [NATIVE_VARIANTS as u32 + 1, NATIVE_VARIANTS as u32 + 2, 19]);
        assert!(m.groups(SHADER_STEPS, SHADER_STEPS, Held::Sampled).unwrap_err().contains("p19"));
        let sampled = m.groups(SHADER_STEPS, usize::MAX, Held::Sampled).unwrap();
        assert!(sampled.iter().all(|g| !g.code.contains(&0)), "{sampled:?}");
        assert_eq!(marched(sampled), [(1..=18).collect::<Vec<_>>(), vec![19, 20, 22]].concat());
        // (The proving marches hold an unnamed whole for its variants.)
        let ranged = m.groups(usize::MAX, usize::MAX, Held::Ranged).unwrap();
        assert!(ranged.iter().any(|g| g.code.contains(&0) && !g.mine.contains(&0)), "{ranged:?}");
        assert!(m.groups(usize::MAX, SHADER_STEPS, Held::Ranged).unwrap_err().contains("p0"));
    }

    #[test]
    fn indexed_formulas_count_shared_steps_in_each_piece() {
        let s = |op, a, b, v| Step { op, a, b, c: 0, v };
        let mut code = vec![s(1, 0, 0, 0.0)];
        let shared = 110;
        for i in 1..shared {
            code.push(s(5, i - 1, 0, 0.0));
        }
        let pieces = 40;
        let mut roots = Vec::new();
        for k in 0..pieces {
            let i = code.len() as u32;
            code.extend([s(0, 0, 0, k as f64), s(15, shared - 1, i, 0.0)]);
            roots.push(i + 1);
        }
        let mut root = roots[0];
        for &piece in &roots[1..] {
            code.push(s(19, root, piece, 0.0));
            root = code.len() as u32 - 1;
        }
        let f = Changing::new(code);
        assert!(f.indexed());
        assert!(f.paint_steps() < SHADER_STEPS);
        let emitted = pieces * (shared as usize + 1);
        assert_eq!(f.emitted_steps(), emitted);
        assert_eq!(f.space_steps(), emitted);
        let wgsl = f.wgsl("shape", &|_| unreachable!());
        let value = wgsl.split("fn shape_slope").next().unwrap();
        assert_eq!(value.matches("let v").count(), emitted);
        let part = |first, formula| MovingPart { body: first, bodies: vec![first], formula, name: format!("p{first}"), paint: None, own: vec![], first };
        let parts = vec![part(0, f), part(1, Changing::new(vec![s(1, 0, 0, 0.0)]))];
        let m = Moving { t0: 0.0, t1: 1.0, parts, grids: Default::default(), boxed: vec![] };
        assert!(m.groups(SHADER_STEPS, SHADER_STEPS, Held::Ranged).unwrap_err().contains(&format!("p0: a formula of {emitted} steps")));
        assert_eq!(m.groups(emitted, emitted, Held::Ranged).unwrap(), [Group { code: vec![0], mine: vec![0] }, Group { code: vec![1], mine: vec![1] }]);
    }
}
