//! Names a catalog part had in an earlier release, for the designs that still say them, from the catalog's table of them (`FILE`). Read only where a name is
//! not found, so a part's file has its names of today and no others, and a design written then opens as it stood.
//!
//! `paths`: a file gone since, and the one that draws the same part, or `{"gone": why}` where none does. `frames`: the parts that lost the same, and by body or assembly each
//! frame that is lost or stands elsewhere now: where it stood, `[origin x-axis z-axis]`, that as `{"fault": ...}` where it was wrong and is put
//! right or as `{"among": [PORT ...], "at": ...}` where it is the middle of those ports' pins and no one of them, or what to write now.

use crate::model::Xf;
use crate::value::Scope;
use crate::{Doc, load};
use serde_json::Value as J;
use std::collections::{HashMap, hash_map::Entry};
use std::iter::once;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

const FILE: &str = "old-names.json";
/// What a whole catalog has in its `parts` (`load::is_catalog`).
pub(crate) const NOTICE: &str = "LICENSE.txt";

/// Whether a file read is one of what a table was found by (`Doc::asked`): no evaluation of a file reads it anew.
pub(crate) fn is_of_table(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == FILE || n == NOTICE)
}

struct Table {
    path: PathBuf,
    key: u128,
    paths: HashMap<String, String>,
    gone: HashMap<String, String>,
    parts: HashMap<String, usize>,
    frames: Vec<J>,
}

enum Old {
    /// It stood here, `[origin x-axis z-axis]`; in the middle of the pins of the ports named.
    At([f64; 9], Vec<String>),
    /// It stood here by a fault, since put right.
    Fault([f64; 9]),
    /// There is no such place: what to write.
    Now(String),
}

/// The table of the catalog whose folder `PARTS` is: one kept part by part has none, and takes the installed one's. None of a project's
/// own `parts`.
fn table(parts: &Path) -> Option<Arc<Table>> {
    static KEPT: Mutex<Option<HashMap<PathBuf, Option<Arc<Table>>>>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    kept.get_or_insert_with(HashMap::new)
        .entry(parts.to_path_buf())
        .or_insert_with(|| {
            if !load::is_catalog(parts) {
                return None;
            }
            let installed = load::installed_import_dirs();
            once(parts.to_path_buf()).chain(installed.iter().map(|d| d.join("parts"))).find_map(|p| read(&p)).map(Arc::new)
        })
        .clone()
}

/// The table in `parts` as it stands: a process outlives the catalog it began with. `seen`: what the load has looked at, this now too.
fn now(parts: &Path, seen: &mut Vec<(PathBuf, Option<u128>)>) -> Option<Arc<Table>> {
    static READ: Mutex<Option<HashMap<u128, Arc<Table>>>> = Mutex::new(None);
    let path = parts.join(FILE);
    let key = match seen.iter().find(|(p, _)| *p == path) {
        Some((_, key)) => *key,
        None => {
            seen.push(load::index_read(&path));
            seen.last()?.1
        }
    }?;
    let mut all = READ.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_with(HashMap::new);
    Some(match all.entry(key) {
        Entry::Occupied(e) => e.get().clone(),
        Entry::Vacant(e) => e.insert(Arc::new(read(parts).filter(|t| t.key == key)?)).clone(),
    })
}

fn read(parts: &Path) -> Option<Table> {
    let path = parts.join(FILE);
    let bytes = load::read_file(&path).ok()?;
    let mut j: J = serde_json::from_slice(&bytes).ok()?;
    let said = |now: &J| now.as_str().map(str::to_string);
    let rows = j["paths"].as_object()?;
    let paths = rows.iter().filter_map(|(a, b)| Some((a.clone(), said(b)?))).collect();
    let gone = rows.iter().filter_map(|(a, b)| Some((a.clone(), said(&b["gone"])?))).collect();
    let frames = std::mem::take(j["frames"].as_array_mut()?);
    let of = |(i, f): (usize, &J)| f["parts"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(|p| (p.to_string(), i)).collect::<Vec<_>>();
    let by_part = frames.iter().enumerate().flat_map(of).collect();
    Some(Table { path, key: Doc::content_key(&bytes), paths, gone, parts: by_part, frames })
}

/// `path` without its `.` and `..`, as written.
fn plain(path: &Path) -> PathBuf {
    path.components().fold(PathBuf::new(), |mut to, c| {
        match c {
            Component::CurDir => {}
            Component::ParentDir if to.file_name().is_some() => _ = to.pop(),
            c => to.push(c),
        }
        to
    })
}

/// The `parts` a file is in, the catalog's or a project's own (`table` tells), and the file's place under it, `switch/D2F.ink`.
fn in_parts(path: &Path) -> Option<(PathBuf, String)> {
    let parts = path.ancestors().skip(1).find(|d| d.file_name().is_some_and(|n| n == "parts"))?;
    Some((parts.to_path_buf(), path.strip_prefix(parts).ok()?.to_str()?.replace('\\', "/")))
}

impl Doc {
    /// Why the catalog has the part no more that an import, `written` so, finds at `path` (`there`), or would. Asked of each installed catalog that
    /// is looked in before the one that holds the file: an older catalog behind it, or a copy kept from a server (`load::remote`), may still have
    /// it. What those say now, and the load rests on it. A project's own part is its own.
    pub(super) fn path_gone(&mut self, path: &Path, written: &str, there: bool) -> Option<String> {
        let (own, at) = match in_parts(&plain(path)) {
            Some((parts, at)) if load::is_catalog(&parts) => (Some(load::canonical(&parts)), at),
            _ if there => return None,
            _ => (None, plain(Path::new(written)).to_str()?.replace('\\', "/").strip_prefix("parts/")?.to_string()),
        };
        let holds = |parts: &PathBuf| there && own.as_ref() == Some(&load::canonical(parts));
        let mut asked = load::installed_import_dirs().into_iter().map(|d| d.join("parts")).take_while(|p| !holds(p)).collect::<Vec<_>>();
        asked.extend(own.filter(|_| !there));
        let why = asked.iter().find_map(|parts| now(parts, &mut self.lookups)?.gone.get(&at).cloned())?;
        Some(format!("the parts catalog has {at} no more. {why}"))
    }

    /// What an import, `written` so and gone from `path`, is written as now.
    pub(super) fn path_now(&mut self, path: &Path, written: &str) -> Option<String> {
        let here = in_parts(path).and_then(|(parts, at)| {
            self.asked(&parts);
            Some((table(&parts)?, at))
        });
        // (One that is nowhere is said to be beside its design, and is looked for in the catalog all the same.)
        let installed = || {
            let at = written.strip_prefix("parts/").filter(|_| !path.exists())?;
            let table = load::installed_import_dirs().iter().find_map(|d| {
                let parts = d.join("parts");
                self.asked(&parts);
                table(&parts)
            })?;
            Some((table, at.to_string()))
        };
        let (table, at) = here.or_else(installed)?;
        let now = format!("{}{}", written.strip_suffix(at.as_str())?, table.paths.get(&at)?);
        self.files_read.push((table.path.clone(), Some(table.key)));
        Some(now)
    }

    /// The part's name, and what an earlier release had by this one: for a design, not for the catalog's own files.
    fn old_frame(&mut self, child: &str, name: &str) -> Option<(String, Old)> {
        // (A catalog's own file has its names of today, by there being a table where it is.)
        if self.scope != Scope::STD
            && let Some((parts, _)) = in_parts(&self.files[self.scope.file as usize].path)
        {
            self.asked(&parts);
        }
        let (asked, old) = self.looked_up(child, name);
        // (Read also where one has no table, or nothing by that name: it may, another time.)
        asked.iter().for_each(|parts| self.asked(parts));
        old
    }

    /// What these `parts` have a table by: that they are a catalog's, each place looked in, and the table found.
    fn asked(&mut self, parts: &Path) {
        if self.old_names_of.iter().any(|p| p == parts) {
            return;
        }
        self.old_names_of.push(parts.to_path_buf());
        self.files_read.push(load::index_read(&parts.join(NOTICE)));
        if load::is_catalog(parts) {
            let found = table(parts);
            for path in once(parts.to_path_buf()).chain(load::installed_import_dirs().iter().map(|d| d.join("parts"))).map(|p| p.join(FILE)) {
                let key = found.as_ref().filter(|t| t.path == path).map(|t| t.key);
                self.files_read.push((path, key));
                if key.is_some() {
                    break;
                }
            }
        }
    }

    /// The `parts` of each file that names the child, as far as the first whose table has the name, and what that says. A design in a
    /// folder `parts` of its own names the child too, and has no table: the catalog's file is asked after it.
    fn looked_up(&self, child: &str, name: &str) -> (Vec<PathBuf>, Option<(String, Old)>) {
        if self.scope == Scope::STD || in_parts(&self.files[self.scope.file as usize].path).is_some_and(|(parts, _)| table(&parts).is_some()) {
            return (Vec::new(), None);
        }
        // (A body given its params, or driven, is a copy of the one its file writes.)
        let mut base = child;
        while let Some(of) = self.body(base).map(|b| &b.of).or(self.assembly(base).map(|a| &a.of)).and_then(|of| of.as_deref()) {
            base = of;
        }
        let mut asked = Vec::new();
        let old = self.files.iter().find_map(|f| {
            let (local, _) = f.objects.iter().find(|(_, o)| *o == base)?;
            let (parts, at) = in_parts(&f.path)?;
            let table = table(&parts);
            asked.push(parts);
            let table = table?;
            let old = &table.frames[*table.parts.get(&at)?]["in"][local][name];
            let place = |j: &J| serde_json::from_value(j.clone()).ok();
            let old = match old {
                J::String(now) => Old::Now(now.clone()),
                J::Object(o) => match o.get("fault") {
                    Some(from) => Old::Fault(place(from)?),
                    None => Old::At(place(o.get("at")?)?, serde_json::from_value(o.get("among")?.clone()).ok()?),
                },
                _ => Old::At(place(old)?, vec![]),
            };
            Some((f.stem.clone().unwrap_or(at), old))
        });
        (asked, old)
    }

    /// Whether a body or assembly has the frame, or had it.
    pub(super) fn has_frame(&mut self, child: &str, name: &str) -> bool {
        self.frame_in(child, name).is_ok() || matches!(self.old_frame(child, name), Some((_, Old::At(..))))
    }

    /// The frame `name` where 0.3.10 had it, if it is lost or stands elsewhere now, and else as `frame_in` finds it. Said once a name.
    pub(super) fn named_frame(&mut self, child: &str, name: &str) -> Result<Xf, String> {
        let now = self.frame_in(child, name);
        let Some((part, old)) = self.old_frame(child, name) else { return now };
        let away = |me: &Self, f: &Xf, from: &[f64; 9]| {
            let t = f.t.map(|n| me.load_value(n).unwrap_or(f64::NAN));
            (0..3).map(|i| (t[i] - from[i]).powi(2)).sum::<f64>().sqrt()
        };
        match old {
            Old::Now(write) => now.map_err(|_| format!("{part} has no frame '{name}' any more: {write}")),
            Old::Fault(from) => {
                let f = now?;
                let mm = away(self, &f, &from);
                let far = if mm < 0.01 { "turned from how".to_string() } else { format!("{} mm from where", (mm * 100.0).round() / 100.0) };
                self.warn_once(format!("'{name}' of {part} stands {far} 0.3.10 had it: that was wrong, and is corrected"));
                Ok(f)
            }
            Old::At(at, among) => {
                let pins =
                    self.part_places(child).map(|(_, ports)| ports.ports.iter().flat_map(|p| p.pins.iter().map(|pin| (format!("{}/{}", p.name, pin.name), pin.at))).collect());
                let pins: Vec<(String, Xf)> = pins.unwrap_or_default();
                // A clamp's screw and mouth stand in front of their contact, and can be nearer to the one beside it: what is off the line counts three times.
                let off = |f: &Xf| {
                    let d: [f64; 3] = std::array::from_fn(|i| self.load_value(f.t[i]).unwrap_or(f64::NAN) - at[i]);
                    let along: f64 = (0..3).map(|i| d[i] * at[i + 6]).sum();
                    let aside: f64 = (0..3).map(|i| (d[i] - along * at[i + 6]).powi(2)).sum();
                    9.0 * aside + along * along
                };
                let pin = if among.is_empty() {
                    let near = pins.iter().map(|(n, f)| (off(f), n)).filter(|(mm, _)| mm.is_finite()).min_by(|a, b| a.0.total_cmp(&b.0));
                    near.map_or(String::new(), |(_, n)| format!("; the pin a wire goes to there is {n}"))
                } else {
                    let of: Vec<&str> = pins.iter().map(|(n, _)| &**n).filter(|n| among.iter().any(|port| n.split('/').next() == Some(port))).collect();
                    format!(", in the middle of a row; write the pin a wire goes to, one of {}", of.join(" "))
                };
                self.warn_once(format!("'{name}' of {part} is a name of 0.3.10, and stands where that had it{pin}"));
                let [ox, oy, oz, a, b, c, d, e, f] = at;
                let (x, z) = ([a, b, c], [d, e, f]);
                let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
                let mut at = self.identity();
                for (i, o) in [ox, oy, oz].into_iter().enumerate() {
                    at.t[i] = self.g.constant(o);
                    at.r[i] = [x[i], y[i], z[i]].map(|v| self.g.constant(v));
                }
                Ok(at)
            }
        }
    }
}
