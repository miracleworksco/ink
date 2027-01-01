//! `ink interfere`, asked from here. It alone says whether parts clash, or stand too close, at a moment or over a motion:
//! a manifest's gate and a report hold its answer as it gave it, and what they show is read out of that.

use crate::report::{mid, num};
use crate::scene::AssemblyScene;
use ink_core::V3;
use serde_json::{Map, Value};
use std::path::Path;

/// Deep models recurse deeply where they are read, as `ink`'s own worker does.
const STACK: usize = 256 << 20;

/// What `ink interfere FILE --OPTION VALUE...` answers. An option takes a value, a list of them if it is repeatable, or
/// `true` if it takes none.
pub fn interfere(file: &Path, options: &Map<String, Value>) -> Result<Value, String> {
    let mut words = vec![file.to_str().ok_or("the path is not UTF-8")?.to_owned()];
    for (option, given) in options {
        for value in given.as_array().map_or(std::slice::from_ref(given), Vec::as_slice) {
            words.push(format!("--{option}"));
            match value {
                Value::Bool(true) => {}
                Value::String(s) => words.push(s.clone()),
                Value::Number(n) => words.push(n.to_string()),
                _ => return Err(format!("{option}: give a number, a string, true, or a list of those")),
            }
        }
    }
    std::thread::scope(|scope| {
        let ask = || ink_cli::interfere(ink_catalog::registry(), &words).map_err(|e| e.message);
        std::thread::Builder::new().stack_size(STACK).spawn_scoped(scope, ask).map_err(|e| e.to_string())?.join().map_err(|_| "ink interfere panicked; see stderr".to_string())?
    })
}

/// Whether everything asked was proven: nothing less passes.
pub fn passed(answer: &Value) -> bool {
    answer["verdict"] == "passed"
}

/// Why it did not pass, a line for each kind of reason: none where it did.
pub fn problems(answer: &Value) -> Vec<String> {
    let mut why: Vec<String> = answer["blockers"].as_array().into_iter().flatten().filter_map(|b| b["detail"].as_str().map(str::to_owned)).collect();
    if why.is_empty() && !passed(answer) {
        why.push(format!("ink interfere answers {}", answer["verdict"]));
    }
    why
}

/// One thing it did not pass, where to see it.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    /// `overlap`, `too close`, `keep-out` or `unknown`.
    pub kind: &'static str,
    /// The two parts, or the part in a keep-out.
    pub parts: Vec<String>,
    /// How deep, how close, or that it is not known.
    pub measure: String,
    pub detail: String,
    /// A point of each part, one and the same inside both where they overlap.
    pub at: Option<[V3; 2]>,
    /// The moment it is seen at, where the design moves.
    pub t: Option<f64>,
}

impl Finding {
    /// The parts, and the volume one is kept out of.
    pub fn subject(&self) -> String {
        self.parts.join(" ↔ ")
    }
    /// Shown not to be as asked, rather than not shown to be.
    pub fn fails(&self) -> bool {
        self.kind != "unknown"
    }

    /// Where to draw it in `scene`: where it is, or between the parts where that is not known.
    pub(crate) fn place(&self, scene: &AssemblyScene) -> Option<[V3; 2]> {
        self.at.or_else(|| {
            let boxes: Vec<_> = self.parts.iter().filter_map(|p| Some(scene.parts[*scene.name_to_index.get(p)?].world_aabb)).filter(|b| b.is_valid()).collect();
            let at = match boxes[..] {
                [a] => a.center(),
                [a, b] => a.intersect(&b).map_or_else(|| mid(a.center(), b.center()), |both| both.center()),
                _ => return None,
            };
            Some([at, at])
        })
    }
}

/// Everything `answer` does not pass, in the order it names them.
pub fn findings(answer: &Value) -> Vec<Finding> {
    let rows = |of: &Value, key: &str| of[key].as_array().cloned().unwrap_or_default();
    let names = |of: &Value| of.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
    let mut out = Vec::new();
    for row in rows(answer, "pairs") {
        out.extend(finding(&row, "overlap", names(&row["pair"])));
        out.extend(finding(&row["clearance"], "too close", names(&row["pair"])));
    }
    for volume in rows(answer, "keepouts") {
        let name = volume["name"].as_str().unwrap_or("?");
        out.extend(rows(&volume, "parts").iter().filter_map(|row| finding(row, "keep-out", vec![row["part"].as_str()?.to_owned(), name.to_owned()])));
    }
    out
}

fn finding(row: &Value, fails: &'static str, parts: Vec<String>) -> Option<Finding> {
    let kind = match row["status"].as_str()? {
        "fails" => fails,
        "unknown" => "unknown",
        _ => return None,
    };
    let point = |v: &Value| serde_json::from_value::<V3>(v.clone()).ok().filter(|p| p.iter().all(|c| c.is_finite()));
    let pair = &row["witness_pair"];
    let apart = point(&pair["in_first"]).zip(point(&pair["in_second"])).map(|(a, b)| [a, b]);
    let at = apart.or_else(|| Some([point(&row["depth_at"]).or_else(|| point(&row["witness"]))?; 2]));
    let depth = row["depth"].as_f64();
    let measure = match (kind, depth, row["gap"].as_f64()) {
        ("unknown", ..) => "not settled".to_owned(),
        (_, Some(d), _) => format!("{} mm deep", num(d, 4)),
        (_, _, Some(g)) => format!("{} mm apart", num(g, 4)),
        _ => "—".to_owned(),
    };
    let mut said: Vec<String> = Vec::new();
    if let Some(t) = row["t"].as_f64() {
        said.push(format!("at t = {t} s"));
    }
    said.extend(row["params"].as_object().into_iter().flatten().map(|(name, v)| format!("{name} = {v}")));
    if let Some(gap) = row["required"].as_f64() {
        said.push(format!("{gap} mm asked"));
    }
    if let Some(v) = row["overlap_volume"]["estimate"].as_f64() {
        said.push(format!("about {} mm³ shared", num(v, 3)));
    }
    let notes: &[&str] = if kind == "unknown" { &["unavailable", "hint", "note"] } else { &["contact_set_aside"] };
    said.extend(notes.iter().find_map(|k| row[*k].as_str()).map(str::to_owned));
    Some(Finding { kind, parts, measure, detail: said.join(" · "), at, t: row["t"].as_f64() })
}
