use super::{COST, REGS, WIDE, is_constant, program, registers, runs, slots, wide};
use crate::paint::Node;
use crate::shapes::Moving;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Text {
    pub wide: bool,
    pub slots: u32,
    pub slope_slots: u32,
    /// Whether a paint's program is wide (the shade pass's text needs the wide file only then).
    pub paint_wide: bool,
    /// The group's registers the paints' narrow programs name (in eights, 8 to `REGS`; `of`).
    pub paint_regs: u32,
    /// The spill slots the paints' programs use (a wide one's: in eights).
    pub paint_slots: u32,
    /// Whether a paint's program reads a grid.
    pub paint_grids: bool,
    /// The browser's text for `shade_paint` (`shade_paint`; web/src/shaders.ts
    /// `buildShadePaintInterpWgsl`): groups of 32, `paint_regs` registers, grids read only where
    /// `paint_grids` says. (A native pass's text is alike for every model's paints, so a model
    /// read again makes no pipeline: tests/interp.rs.)
    pub shade_paint: bool,
    /// Back spill slots (`fs`, `fds`) in storage buffer binding 51 (`fspill`) instead of
    /// `var<private>` arrays so Vulkan/Metal drivers allocate zero permanent per-thread scratch VRAM.
    pub spill_buf: bool,
}

impl Text {
    /// The text that runs a table's programs: every formula's and paint's,
    /// or (`only`) those formulas' alone, which a hybrid pass marches
    /// (`wgsl_mine`), never painting.
    pub fn of(table: &[u32], at: u32, only: Option<&[u32]>) -> Text {
        let (ids, parts) = (table[2] as usize, if only.is_some() { 0 } else { table[3] as usize });
        let program = |p: u32| (p != u32::MAX).then(|| &table[(p - at) as usize..]);
        let formulas: Vec<&[u32]> = (0..ids).filter(|&k| only.is_none_or(|o| o.contains(&(k as u32)))).filter_map(|k| program(table[4 + 3 * k])).collect();
        let paints: Vec<&[u32]> = (0..parts).flat_map(|k| paint_programs(table, at, k)).collect();
        let most = |ps: &[&[u32]]| ps.iter().map(|p| slots(p)).max().unwrap_or(0);
        // (A pass reaching the spill slots zeroes them for every thread it starts: no more than the programs use.)
        let bucket = |n: u32| n.next_multiple_of(8);
        let slope_slots = most(&formulas);
        let paint_wide = paints.iter().any(|p| wide(p));
        // (A paint of constants names no register; a wide one's are its own.)
        let paint_regs = paints.iter().filter(|p| !is_constant(p) && !wide(p)).map(|p| registers(p)).max().unwrap_or(0).next_multiple_of(8).clamp(8, REGS as u32);
        let paint_grids = paints.iter().any(|p| (0..p[0] as usize).any(|i| p[4 + 2 * i] & 31 == 25));
        Text {
            wide: paint_wide || formulas.iter().any(|p| wide(p)),
            slots: bucket(slope_slots.max(most(&paints))),
            slope_slots: bucket(slope_slots),
            paint_wide,
            paint_regs,
            paint_slots: bucket(most(&paints)),
            paint_grids,
            shade_paint: false,
            spill_buf: false,
        }
    }

    /// The text for formulas `ids` alone of the table a scene's programs
    /// `prg` end with (their last word its place, interp.wgsl `f_head`).
    pub fn of_ids(prg: &[u32], ids: &[u32]) -> Text {
        let at = prg.last().copied().unwrap_or(0);
        Text::of(&prg[at as usize..], at, Some(ids))
    }

    /// The text a pass that runs paints alone needs (shade.wgsl): the wide
    /// file only where a paint needs it, the paints' spill slots (no
    /// formula's, no slope's).
    pub fn paint(self) -> Text {
        Text { wide: self.paint_wide, slots: self.paint_slots, slope_slots: 0, spill_buf: false, ..self }
    }

    /// `paint`, for the browser's `shade_paint` (`Text::shade_paint`).
    pub fn shade_paint(self) -> Text {
        Text { shade_paint: true, ..self.paint() }
    }

    /// Use storage-backed spill slots (`fspill`, binding 51) whenever `slots > 0`.
    pub fn with_spill_buf(self) -> Text {
        Text { spill_buf: self.slots > 0, ..self }
    }
}

/// Part k's paint's programs, its cells' leaves (`table`).
pub fn paint_programs(table: &[u32], at: u32, k: usize) -> Vec<&[u32]> {
    let ids = table[2] as usize;
    let t = table[4 + 3 * ids + 2 * k];
    if t == u32::MAX {
        return Vec::new();
    }
    let t = (t - at) as usize;
    let (mut out, mut stack) = (Vec::new(), vec![0usize]);
    while let Some(n) = stack.pop() {
        let (w0, w1) = (table[t + 2 * n], table[t + 2 * n + 1]);
        if w0 & 3 == 3 {
            out.push(&table[(w1 - at) as usize..]);
        } else {
            stack.extend([(w0 >> 2) as usize, (w0 >> 2) as usize + 1]);
        }
    }
    out
}

type Job<'a> = (&'a crate::compiled::Changing, u32, Option<&'a [i32; 6]>, bool);

/// Cache one part at a time, including its variants and paint leaves. Moment
/// addresses are relative so that editing another part does not invalidate it.
fn programs(jobs: &[Job<'_>], dir: Option<&std::path::Path>) -> Vec<Result<Vec<u32>, String>> {
    use crate::ink_open::cache::{Blob, Key, Keyed, Reader, write_pod_vec};
    let Some(dir) = dir else {
        return jobs.par_iter().map(|&(f, base, paint, all)| program(f, base, paint, all)).collect();
    };
    static SCHEMA: std::sync::OnceLock<Key> = std::sync::OnceLock::new();
    let schema = SCHEMA.get_or_init(|| {
        Keyed::new("interp-part-v1")
            .bytes(include_bytes!("mod.rs"))
            .bytes(include_bytes!("ir.rs"))
            .bytes(include_bytes!("allot.rs"))
            .bytes(include_bytes!("table.rs"))
            .bytes(include_bytes!("../compiled/mod.rs"))
            .u64(cfg!(target_endian = "little") as u64)
            .done()
    });
    let hash_job = |h: &mut Keyed, &(f, _, paint, all): &Job<'_>| {
        h.u64(all as u64).bytes(paint.map_or(&[], |roots| bytemuck::bytes_of(roots)));
        h.code(&f.code).bytes(&f.kinds).bytes(bytemuck::cast_slice(&f.frontier));
        // Piece membership is computed on the original, unfolded expression; given `f.code`,
        // `f.folded` uniquely determines `f.given()` without cloning or re-hashing `f.code`.
        // Paint and whole-formula (`all`) jobs never partition into pieces, so `f.folded`
        // cannot affect their compiled code (and disk-cached paint leaves drop `f.folded`).
        if paint.is_none() && !all {
            f.hash_folded(h);
        }
    };
    let mut h = Keyed::new("programs");
    h.bytes(schema).u64(jobs.len() as u64);
    const PAR_HASH_MIN: usize = 32;
    const PAR_HASH_CHUNK: usize = 64;
    if jobs.len() >= PAR_HASH_MIN {
        let digests: Vec<Key> = jobs
            .par_chunks(PAR_HASH_CHUNK)
            .map(|chunk| {
                let mut ch = Keyed::new("programs-chunk");
                for job in chunk {
                    hash_job(&mut ch, job);
                }
                ch.done()
            })
            .collect();
        for d in &digests {
            h.bytes(d);
        }
    } else {
        for job in jobs {
            hash_job(&mut h, job);
        }
    }
    let file = Blob::new(dir, h.done());
    let mut results = file
        .read(|raw| {
            let mut r = Reader(raw);
            let code: Vec<_> = jobs.iter().map(|_| Some(Ok(r.pod_vec::<u32>()?))).collect::<Option<_>>()?;
            r.0.is_empty().then_some(code)
        })
        .unwrap_or_else(|| {
            let code: Vec<_> = jobs.par_iter().map(|&(f, _, paint, all)| program(f, 0, paint, all)).collect();
            if code.iter().all(Result::is_ok) {
                let mut bytes = Vec::new();
                for p in code.iter().flatten() {
                    write_pod_vec(&mut bytes, p);
                }
                file.save(&bytes);
            }
            code
        });
    for (result, &(_, base, _, _)) in results.iter_mut().zip(jobs) {
        if let Ok(code) = result {
            moved(code, base);
        }
    }
    results
}

/// A program (`program`) whose moments are read `by` words further on.
fn moved(code: &mut [u32], by: u32) {
    let n = code[0] as usize;
    for ins in code[4..4 + 2 * n].as_chunks_mut::<2>().0 {
        if ins[0] & 31 == super::MOMENT || ins[0] & super::B_MOMENT != 0 {
            ins[1] += by;
        }
    }
}

pub fn table(m: &Moving, at: u32, notes: &mut Vec<String>) -> Result<Vec<u32>, String> {
    table_cached(m, at, notes, None)
}

/// The interpreter's table of `m`'s programs from word `at`, `m`'s tail (`Moving::tail`) after
/// it: its moments and grids where that tail has them. (Its last word, where the scene's words
/// end, is the tail's: interp.wgsl `f_head`.)
pub(crate) fn table_cached(m: &Moving, at: u32, notes: &mut Vec<String>, dir: Option<&std::path::Path>) -> Result<Vec<u32>, String> {
    let word_at = |base: u32, words: usize| u32::try_from(words).ok().and_then(|words| base.checked_add(words));
    let too_large = || "the interpreter's program table exceeds its 32-bit word offsets".to_string();
    let ids = m.parts.iter().map(|p| 1 + p.own.len()).sum::<usize>();
    let head = ids.checked_mul(3).and_then(|n| n.checked_add(m.parts.len().checked_mul(2)?)).and_then(|n| n.checked_add(4)).ok_or_else(too_large)?;
    word_at(at, head).ok_or_else(too_large)?;
    // (Each program's moments from the first moment's word: where that is, the table's length
    // says, once it is written.)
    let mut base = 0u32;
    let mut jobs = Vec::with_capacity(ids + m.parts.len());
    let mut batches = Vec::with_capacity(m.parts.len());
    let whole = [Node::Leaf(0)];
    // Each paint's cells (paint.rs; an unsplit paint is one), those of
    // parts alike once: its nodes and its leaves' first job.
    let mut trees: Vec<(&[Node], usize, usize)> = Vec::new();
    let mut tree_of: Vec<Option<usize>> = vec![None; m.parts.len()];
    let mut shared: HashMap<*const crate::paint::Cells, usize> = Default::default();
    for (k, p) in m.parts.iter().enumerate() {
        let start = jobs.len();
        for (j, f) in std::iter::once(&p.formula).chain(&p.own).enumerate() {
            jobs.push((f, base, None, j > 0));
            base = word_at(base, f.frontier.len()).ok_or("the interpreter's moment offsets exceed 32 bits")?;
        }
        if let Some(q) = &p.paint {
            let alike = q.cells.as_ref().and_then(|c| shared.get(&Arc::as_ptr(c)).copied());
            tree_of[k] = Some(alike.unwrap_or_else(|| {
                let first = jobs.len();
                match &q.cells {
                    Some(c) => {
                        jobs.extend(c.leaves.iter().map(|(f, roots)| (f, base, Some(roots), false)));
                        shared.insert(Arc::as_ptr(c), trees.len());
                    }
                    None => jobs.push((&q.f, base, Some(&q.roots), false)),
                }
                trees.push((q.cells.as_ref().map_or(&whole[..], |c| &c.nodes), first, jobs.len() - first));
                trees.len() - 1
            }));
            base = word_at(base, q.f.moment_frontier(Some(&q.roots)).count()).ok_or("the interpreter's moment offsets exceed 32 bits")?;
        }
        batches.push(start..jobs.len());
    }
    let mut programs = batches.into_par_iter().flat_map_iter(|range| programs(&jobs[range], dir)).collect::<Vec<_>>();
    let nodes = trees.iter().map(|t| 2 * t.0.len()).sum::<usize>();
    let words = programs.iter().filter_map(|p| p.as_ref().ok()).try_fold(head + nodes, |n, code| n.checked_add(code.len())).ok_or_else(too_large)?;
    word_at(at, words).ok_or_else(too_large)?;
    let mut w = Vec::new();
    w.try_reserve_exact(words).map_err(|e| format!("allocating the interpreter's program table: {e}"))?;
    w.resize(head, 0);
    w[2] = ids as u32;
    w[3] = m.parts.len() as u32;
    // (Where each program written starts: its moments placed once the table's length is known.)
    let mut starts = Vec::with_capacity(programs.len());
    let mut written: Vec<Option<(u32, u32)>> = vec![None; trees.len()];
    let mut next = 0;
    for (k, p) in m.parts.iter().enumerate() {
        let all = p.formula.steps(u32::MAX) as u32;
        for j in 0..=p.own.len() {
            let id = p.first as usize + j;
            let code = std::mem::replace(&mut programs[next], Ok(Vec::new())).map_err(|e| format!("{}: {e}", p.name))?;
            next += 1;
            let place = at + w.len() as u32;
            w[4 + 3 * id..4 + 3 * id + 3].copy_from_slice(&[place, p.first, all]);
            starts.push(w.len());
            w.extend(code);
        }
        let slot = 4 + 3 * ids + 2 * k;
        w[slot] = u32::MAX;
        let Some(t) = tree_of[k] else { continue };
        let (tree, first, leaves) = trees[t];
        if written[t].is_none() {
            next = next.max(first + leaves);
            let leaf = &programs[first..first + leaves];
            match leaf.iter().find_map(|r| r.as_ref().err()) {
                Some(e) => notes.push(format!("a paint left out, its part its own colour: {}: {e}", p.name)),
                None => {
                    // Two words a node (interp.wgsl `f_paint_at`): a split's axis
                    // and its children's place, and where it is cut; a leaf's 3 and
                    // its program's place.
                    let place = at + w.len() as u32;
                    let nodes = w.len();
                    for n in tree {
                        w.extend(match *n {
                            Node::Split { axis, at, left } => [axis as u32 | left << 2, at.to_bits()],
                            Node::Leaf(_) => [3, 0],
                        });
                    }
                    let mut most = 0;
                    let mut found = Vec::with_capacity(leaves);
                    for code in leaf.iter().flatten() {
                        found.push(at + w.len() as u32);
                        most = most.max(runs(code, u32::MAX));
                        starts.push(w.len());
                        w.extend(code);
                    }
                    for (i, n) in tree.iter().enumerate() {
                        if let Node::Leaf(j) = *n {
                            w[nodes + 2 * i + 1] = found[j as usize];
                        }
                    }
                    written[t] = Some((place, most as u32));
                }
            }
        }
        if let Some((place, most)) = written[t] {
            (w[slot], w[slot + 1]) = (place, most);
        }
    }
    let end = word_at(at, w.len()).ok_or_else(too_large)?;
    word_at(end, m.tail_words()).ok_or_else(too_large)?;
    let tail = m.tail_at(end);
    for p in starts {
        moved(&mut w[p..], tail.moments);
    }
    w[1] = tail.grids;
    Ok(w)
}

pub fn wgsl(t: Text) -> &'static String {
    wgsl_for(t, if t.shade_paint { 32 } else { 64 })
}

pub(crate) fn wgsl_for(t: Text, lanes: u32) -> &'static String {
    let mut texts = TEXTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, text)) = texts.iter().find(|(k, _)| *k == (t, lanes)) {
        return text;
    }
    let text = include_str!("../interp.wgsl");
    let (run, end) = (text.find("// RUN:").expect("RUN"), text.find("// END").expect("END"));
    let spills = |x: &str| {
        if t.slots == 0 {
            return x.to_string();
        }
        let s = x.replace("//V:", "");
        if t.spill_buf { s.replace("//VS:", "") } else { s.replace("//VP:", "") }
    };
    let (files, slope_priv, wide) = match t.wide {
        true => (WIDE, WIDE, spills(&text[run..end]).replace("fw_", "fx_")),
        false => (1, 1, "fn fx_run(at: u32, p: vec3f, pieces: u32) -> f32 {\n  return 1.0;\n}\n".into()),
    };
    let regs = if t.shade_paint { t.paint_regs.clamp(8, REGS as u32) } else { REGS as u32 };
    let made: &'static String = Box::leak(Box::new(format!(
        "const F_REGS: u32 = {regs}u;\nconst F_LANES: u32 = {lanes}u;\nconst F_WIDE: u32 = {files}u;\nconst F_SLOPE_PRIV: u32 = {slope_priv}u;\nconst F_SPILL: u32 = {}u;\nconst F_SPILLD: u32 = {}u;\nconst F_COST: u32 = {COST}u;\n{}{wide}{}{}{}{}",
        t.slots.max(1),
        t.slope_slots.max(1),
        spills(text),
        paint_regs_file(t.shade_paint),
        paint_grids(!t.shade_paint || t.paint_grids),
        crate::compiled::PRELUDE,
        crate::grids::reading()
    )));
    texts.push(((t, lanes), made));
    made
}

/// The register file `fp_run` uses: private per-thread registers for
/// `shade_paint` (eliminates threadgroup memory pressure and zero-init on
/// WebGPU), or the shared workgroup file `fw` elsewhere.
fn paint_regs_file(private: bool) -> &'static str {
    match private {
        true => "var<private> fp_r: array<f32, F_REGS>;\nfn fp_get(r: u32) -> f32 {\n  return fp_r[f_reg(r)];\n}\nfn fp_set(r: u32, v: f32) {\n  fp_r[f_reg(r)] = v;\n}\n",
        false => "fn fp_get(r: u32) -> f32 {\n  return fw_get(r);\n}\nfn fp_set(r: u32, v: f32) {\n  fw_set(r, v);\n}\n",
    }
}

/// A paint's grid read (interp.wgsl `fp_run`), or (`reads` false: no paint
/// reads one) none, so a pass running paints alone has no grid's code.
fn paint_grids(reads: bool) -> &'static str {
    match reads {
        true => "fn fp_grid(id: u32, m: u32, q: vec3f) -> f32 {\n  return grid_value(id, m, q);\n}\n",
        false => "fn fp_grid(id: u32, m: u32, q: vec3f) -> f32 {\n  return 0.0;\n}\n",
    }
}

/// The interpreter's text marching formulas `ids` alone (`changing_mine`),
/// beside native groups that march the rest (shapes.rs `Held::Native`).
pub fn wgsl_mine(t: Text, ids: &[u32]) -> String {
    wgsl_membership(t, ids, true)
}

pub(crate) fn wgsl_membership(t: Text, ids: &[u32], included: bool) -> String {
    const ALL: &str = "fn changing_mine(k: u32) -> bool {\n  return true;\n}\n";
    let mine = match ids {
        [] => format!("fn changing_mine(k: u32) -> bool {{\n  return {};\n}}\n", !included),
        _ => {
            let cases: Vec<String> = ids.iter().map(|k| format!("{k}u")).collect();
            format!(
                "fn changing_mine(k: u32) -> bool {{\n  switch k {{\n    case {}: {{ return {included}; }}\n    default: {{ return {}; }}\n  }}\n}}\n",
                cases.join(", "),
                !included
            )
        }
    };
    let text = wgsl(t);
    assert!(text.contains(ALL), "interp.wgsl's changing_mine");
    text.replacen(ALL, &mine, 1)
}

static TEXTS: Mutex<Vec<((Text, u32), &'static String)>> = Mutex::new(Vec::new());

pub fn is_wgsl(text: &str) -> bool {
    TEXTS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(_, t)| std::ptr::eq(text, t.as_str()) || text == t.as_str())
}
