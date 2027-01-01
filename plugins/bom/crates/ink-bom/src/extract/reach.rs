//! Whether a bought cable that arrives short still reaches. A route drawn at the length of its cable,
//! `(length 152)`, carries that length whatever its ports need, so its run alone says nothing of how
//! short the cable could be. The router does: the whole design is loaded again as it is written, but
//! for that one number. A cable too short for its route is an error of the load.

use super::harness::{parse_routed_def, routed_in};
use super::source::{body_form, def_rhs, sub_form};
use super::{Extractor, ns_of};
use crate::BomOptions;
use ink::lang::{Doc, Item};
use ink::sexp::{SK, Sexp};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A number written in a file, by its line and column.
pub(super) type Written = (PathBuf, u32, u32);

/// A folder deleted when done with.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The `(wire-bundle ...)` and `(ribbon-cable ...)` calls in `form`, none within another's arguments.
fn routing_calls<'s>(form: &'s Sexp, out: &mut Vec<&'s Sexp>) {
    match form.head_args() {
        Some(("wire-bundle" | "ribbon-cable", _)) => out.push(form),
        _ => form.list().into_iter().flatten().for_each(|f| routing_calls(f, out)),
    }
}

/// The number a routing call's own `(length MM)` is written as, when that is `run`.
fn written_length(call: &Sexp, run: f64) -> Option<&Sexp> {
    let ("wire-bundle" | "ribbon-cable", args) = call.head_args()? else { return None };
    let mm = args.iter().find_map(|arg| match arg.head_args()? {
        ("length", [mm]) => Some(mm),
        _ => None,
    })?;
    matches!(mm.k, SK::Num(v, ..) if (v - run).abs() <= 1e-3).then_some(mm)
}

/// `text` with the number at `line` and `col` written as `mm` instead.
fn rewritten(text: &str, line: u32, col: u32, mm: f64) -> Option<String> {
    let start = text.split_inclusive('\n').take(line as usize - 1).map(str::len).sum::<usize>();
    let at = start + text[start..].chars().take(col as usize - 1).map(char::len_utf8).sum::<usize>();
    let len = text[at..].find(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '"' | ';'))?;
    ink::sexp::number(&text[at..at + len]).ok()?;
    Some(format!("{}{mm}mm{}", &text[..at], &text[at + len..]))
}

/// The files a load read, by real path, and what each held.
fn files_of(doc: &Doc) -> BTreeMap<PathBuf, u128> {
    doc.files_read().iter().filter_map(|(path, key)| Some((path.canonicalize().ok()?, (*key)?))).collect()
}

/// Each routed conductor `it` draws, by its geometry.
fn conductors(doc: &Doc, ctx: &ink::eval::Ctx, it: &Item) -> HashSet<u128> {
    let geometry = |tag| {
        let mut fp = ink::graph::Fingerprint::default();
        doc.g.fingerprint(&[tag], &ctx.params, false, &mut fp);
        fp.value()
    };
    routed_in(&doc.g, it.shape).0.into_iter().map(geometry).collect()
}

impl Extractor<'_> {
    /// Whether every route `members` draw is drawn at the set length `run` and still lays out at
    /// `short`. `routes` names the bindings that draw each member. Anything that cannot be shown is no.
    pub(super) fn lays_out(&self, items: &[Item], members: &[usize], routes: &HashMap<usize, Vec<String>>, run: f64, short: f64, opts: &BomOptions) -> bool {
        let mut asked = Vec::new();
        for &k in members {
            let Some(found) = routes.get(&k).and_then(|by| self.set_lengths(&items[k], by, run)) else { return false };
            asked.extend(found.into_iter().map(|at| (at, routes[&k].clone())));
        }
        asked.sort_unstable();
        asked.dedup();
        !asked.is_empty()
            && asked.into_iter().all(|(at, by)| {
                let key = (at, short.to_bits());
                if !self.laid_out.borrow().contains_key(&key) {
                    let reached = self.loads_at(&key.0, &by, short, items, opts).unwrap_or_default();
                    self.laid_out.borrow_mut().insert(key.clone(), reached);
                }
                members.iter().all(|k| self.laid_out.borrow()[&key].contains(k))
            })
    }

    /// Where the length of each route `it` draws is written. `None` when one is not plainly `run`.
    fn set_lengths(&self, it: &Item, routes: &[String], run: f64) -> Option<Vec<Written>> {
        let body = self.item_body(it)?;
        let file = self.resolve_file(self.doc.home_of(body))?.canonicalize().ok()?;
        let forms = self.forms(&file)?;
        let body_name = body.of.as_deref().unwrap_or(&body.name);
        let mut calls = Vec::new();
        if routes.is_empty() {
            // Drawn in the body itself, with no binding.
            routing_calls(sub_form(body_form(&forms, body_name)?, "shape")?, &mut calls);
        }
        for name in routes {
            // The binding is written where the body is.
            calls.push((ns_of(name) == ns_of(body_name)).then(|| def_rhs(&forms, name.rsplit('.').next()?))??);
        }
        calls.into_iter().map(|call| written_length(call, run).map(|mm| (file.clone(), mm.line, mm.col))).collect()
    }

    /// Load this design with the length written at `at` made `short`, everything else as it was read:
    /// every other file, param, target and motion. The `items` whose every conductor is drawn anew by
    /// that: one that is not is drawn by something else. `routes` must come out at the new length.
    fn loads_at(&self, (file, line, col): &Written, routes: &[String], short: f64, items: &[Item], opts: &BomOptions) -> Option<HashSet<usize>> {
        static COPIES: AtomicUsize = AtomicUsize::new(0);
        let mut read = files_of(self.doc);
        // The text it was loaded from, or none: a design held in memory can be older than its file.
        let mut text = |path: &Path| {
            let bytes = std::fs::read(path).ok()?;
            (read.remove(path)? == Doc::content_key(&bytes)).then(|| String::from_utf8(bytes).ok())?
        };
        let edited = rewritten(&text(file)?, *line, *col, short)?;
        // The copies stand where the design's own files do, from an empty folder. What they name beside
        // them is not there, so it is read from the folders they are copied from.
        let (home, beside) = (self.design.parent()?, file.parent()?);
        let scratch = Scratch(std::env::temp_dir().join(format!("ink-bom-reach-{}-{}", std::process::id(), COPIES.fetch_add(1, Ordering::Relaxed))));
        std::fs::create_dir(&scratch.0).ok()?;
        let copy = |path: &Path, text: &str| {
            let to = scratch.0.join(path.strip_prefix(home).ok()?);
            std::fs::create_dir_all(to.parent()?).ok()?;
            std::fs::write(&to, text).ok()?;
            to.canonicalize().ok()
        };
        let mut copies = vec![copy(file, &edited)?];
        if *file != self.design {
            copies.push(copy(&self.design, &text(&self.design)?)?);
        }
        let root = copies.last()?.clone();
        let dirs: Vec<PathBuf> = [home, beside].into_iter().map(Path::to_path_buf).chain(self.dirs.iter().cloned()).collect();
        let registry = self.doc.registry;
        let load = || {
            // A trial: nothing of a copy that is gone in a moment is worth keeping on disk.
            let mut doc = ink::cache::trial(|| Doc::load_file_importing(registry, &root, &opts.params, &dirs)?.laid_for(opts.target.as_deref())).ok()?;
            let items = match opts.target.as_deref() {
                Some(target) => doc.items(target),
                None => doc.default_items(),
            };
            Some((doc, items.ok()?))
        };
        let (mut doc, built) = std::thread::scope(|s| std::thread::Builder::new().stack_size(super::LOAD_STACK_BYTES).spawn_scoped(s, load).ok()?.join().ok()?)?;
        let ctx = doc.pose(&opts.params, self.ctx.t).ok()?.reading(&mut doc, &built.iter().flat_map(Item::reads).collect::<Vec<_>>()).ok()?;
        let mut reread = files_of(&doc);
        let same_files = copies.iter().all(|c| reread.remove(c).is_some()) && reread == read;
        let same_params = self.doc.params.iter().zip(&self.ctx.params).filter(|(p, _)| !p.name.contains([':', ' '])).all(|(p, v)| {
            let again = doc.params.iter().position(|q| q.name == p.name).map(|i| ctx.params[i]);
            again.is_some_and(|w| w == *v || (w.is_nan() && v.is_nan()))
        });
        let same_items = built.len() == items.len() && built.iter().zip(items).all(|(a, b)| a.label == b.label);
        let set = |name: &String| parse_routed_def(&doc, &ctx, name, doc.def(name)?).map(|r| r.conductors.iter().all(|c| (c.length_mm - short).abs() <= 2e-3));
        if !(same_files && same_params && same_items && routes.iter().all(|name| set(name) == Some(true))) {
            return None;
        }
        let redrawn = |(k, it): (usize, &Item)| {
            let before = conductors(self.doc, self.ctx, it);
            (!before.is_empty() && before.is_disjoint(&conductors(&doc, &ctx, &built[k]))).then_some(k)
        };
        Some(items.iter().enumerate().filter_map(redrawn).collect())
    }
}
