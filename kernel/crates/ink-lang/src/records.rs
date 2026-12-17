use crate::InkError;
use crate::command::Args;
use serde_json::{Value as J, json};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Mutex;

pub struct Records {
    keys: Option<Vec<String>>,
    asked: Mutex<Vec<String>>,
}

impl Records {
    pub fn new(a: &Args) -> Records {
        let keys = a.opts.get("keys").map(|v| v.iter().flat_map(|s| s.split(',')).map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).collect());
        Records { keys, asked: Default::default() }
    }

    pub fn wants(&self, key: &str) -> bool {
        self.ask(key);
        self.has(key)
    }

    /// wants, without noting key as asked for (shape's hint lists what was).
    pub fn has(&self, key: &str) -> bool {
        self.keys.as_ref().is_none_or(|ks| ks.iter().any(|k| k == key || k.strip_prefix(key).is_some_and(|r| r.starts_with('.'))))
    }

    pub fn names(&self, path: &str) -> bool {
        self.ask(path);
        self.names_quietly(path)
    }

    /// names, without noting path as asked for.
    pub fn names_quietly(&self, path: &str) -> bool {
        self.keys.as_ref().is_some_and(|ks| ks.iter().any(|k| k == path || k.strip_prefix(path).is_some_and(|r| r.starts_with('.'))))
    }

    pub fn names_exactly(&self, path: &str) -> bool {
        self.keys.as_ref().is_some_and(|ks| ks.iter().any(|k| k == path))
    }

    pub fn ask(&self, key: &str) {
        let mut asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
        if !asked.iter().any(|k| k == key) {
            asked.push(key.to_string());
        }
    }

    pub fn shape(&self, records: Vec<J>, keep: &[&str]) -> Result<J, InkError> {
        match self.table(&records, keep) {
            Some(t) => Ok(t),
            None => Err(self.refusal(&records, keep)),
        }
    }

    /// shape's answer, None where it refuses a key no record has. Linear in the
    /// cells: a column is found by hashing its path, not by searching every
    /// column for every cell (quadratic: 28 of an `ink eval`'s 31 s on a robot
    /// of 1,155 targets and 2,492 params).
    pub fn table(&self, records: &[J], keep: &[&str]) -> Option<J> {
        let paths = self.paths(records, keep).ok()?;
        let flat: Vec<Vec<(Vec<String>, J)>> = records
            .iter()
            .map(|r| {
                let mut cells = Vec::new();
                for p in &paths {
                    if let Some(x) = pick(r, p) {
                        leaves(&x, &mut Vec::new(), &mut cells);
                    }
                }
                cells
            })
            .collect();
        let mut cols = union(flat.iter().flatten().map(|(c, _)| c));
        for p in &paths {
            if records.iter().all(|r| !picks(r, p)) {
                cols.push(vec![p.to_string()]);
            }
        }
        let opened: HashSet<&[String]> = cols.iter().flat_map(|d| (1..d.len()).map(move |k| &d[..k])).collect();
        let cols: Vec<&Vec<String>> = cols.iter().filter(|c| !opened.contains(c.as_slice())).collect();
        let at: HashMap<&[String], usize> = cols.iter().enumerate().map(|(i, c)| (c.as_slice(), i)).collect();
        let rows: Vec<J> = flat
            .into_iter()
            .map(|cells| {
                let mut row: Vec<J> = vec![J::Null; cols.len()];
                let mut set = vec![false; cols.len()];
                for (d, v) in cells {
                    if let Some(&i) = at.get(d.as_slice())
                        && !std::mem::replace(&mut set[i], true)
                    {
                        row[i] = v;
                    }
                }
                J::Array(row)
            })
            .collect();
        // Built, not json!: that would copy the rows.
        let mut out = J::Object([("columns".to_string(), cols.iter().map(|c| J::String(c.join("."))).collect()), ("rows".to_string(), J::Array(rows))].into_iter().collect());
        for &k in keep {
            let at: Vec<J> = records.iter().enumerate().filter_map(|(i, r)| Some(json!([i, r.get(k)?]))).collect();
            if !at.is_empty() {
                out[k] = J::Array(at);
            }
        }
        Some(out)
    }

    pub fn picked(&self, records: Vec<J>, ids: &[&str], keep: &[&str]) -> Result<Vec<J>, InkError> {
        let paths: Vec<String> = self.paths(&records, keep).map_err(|_| self.refusal(&records, keep))?.into_iter().filter(|p| !ids.contains(&p.as_str())).collect();
        Ok(records
            .iter()
            .map(|r| {
                let mut o = J::Object(ids.iter().filter_map(|&k| Some((k.to_string(), r.get(k)?.clone()))).collect());
                match &self.keys {
                    None => merge(&mut o, r.clone()),
                    Some(_) => paths.iter().filter_map(|p| pick(r, p)).for_each(|x| merge(&mut o, x)),
                }
                for &k in keep {
                    if let Some(v) = r.get(k) {
                        o[k] = v.clone();
                    }
                }
                o
            })
            .collect())
    }

    /// The paths a table has; Err(the first asked for that no whole record has).
    fn paths(&self, records: &[J], keep: &[&str]) -> Result<Vec<String>, String> {
        let Some(asked) = self.keys.clone() else {
            return Ok(union(keys(records)).into_iter().filter(|p| !keep.contains(&p.as_str())).collect());
        };
        let paths: Vec<String> = asked.into_iter().filter(|p| !keep.contains(&p.as_str())).collect();
        let whole: Vec<&J> = records.iter().filter(|r| keep.iter().all(|&k| r.get(k).is_none())).collect();
        match paths.iter().find(|p| !whole.is_empty() && whole.iter().all(|r| !picks(r, p))) {
            Some(p) => Err(p.clone()),
            None => Ok(paths),
        }
    }

    fn refusal(&self, records: &[J], keep: &[&str]) -> InkError {
        let p = self.paths(records, keep).err().unwrap_or_default();
        let asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
        let seen = union(keys(records).chain(asked.iter()));
        let near = crate::closest(&p, seen.iter().map(String::as_str)).map_or(String::new(), |m| format!("{m} "));
        InkError { hint: Some(format!("{near}keys here: {}. A dot steps into one (KEY.SUBKEY)", seen.join(", "))), ..InkError::msg(format!("--keys: no record has '{p}'")) }
    }
}

fn keys(records: &[J]) -> impl Iterator<Item = &String> {
    records.iter().filter_map(|r| r.as_object()).flat_map(|m| m.keys())
}

fn union<'a, T: Eq + Hash + Clone + 'a>(items: impl Iterator<Item = &'a T>) -> Vec<T> {
    let mut seen: HashSet<&'a T> = HashSet::new();
    items.filter(|x| seen.insert(x)).cloned().collect()
}

fn pick(v: &J, path: &str) -> Option<J> {
    let J::Object(m) = v else { return v.is_null().then_some(J::Null) };
    if let Some(x) = m.get(path) {
        return Some(json!({path: x}));
    }
    path.match_indices('.').find_map(|(i, _)| {
        let k = &path[..i];
        Some(json!({k: pick(m.get(k)?, &path[i + 1..])?}))
    })
}

/// Whether pick finds path in v, without building what it finds.
fn picks(v: &J, path: &str) -> bool {
    let J::Object(m) = v else { return v.is_null() };
    m.contains_key(path) || path.match_indices('.').any(|(i, _)| m.get(&path[..i]).is_some_and(|x| picks(x, &path[i + 1..])))
}

fn merge(into: &mut J, from: J) {
    match (into, from) {
        (J::Object(a), J::Object(b)) => {
            for (k, v) in b {
                match a.get_mut(&k) {
                    Some(x) => merge(x, v),
                    None => {
                        a.insert(k, v);
                    }
                }
            }
        }
        (a, b) => *a = b,
    }
}

fn leaves(v: &J, at: &mut Vec<String>, out: &mut Vec<(Vec<String>, J)>) {
    match v {
        J::Object(m) => {
            for (k, x) in m {
                at.push(k.clone());
                leaves(x, at, out);
                at.pop();
            }
        }
        _ => out.push((at.clone(), v.clone())),
    }
}

pub fn to_compact(v: &J) -> String {
    fn write(v: &J, s: &mut String) {
        match v {
            J::Object(m) => {
                s.push('{');
                for (i, (k, x)) in m.iter().enumerate() {
                    if i > 0 {
                        s.push(',');
                    }
                    s.push_str(&J::String(k.clone()).to_string());
                    s.push(':');
                    match (k.as_str(), x) {
                        ("rows", J::Array(rows)) => {
                            s.push('[');
                            for (j, r) in rows.iter().enumerate() {
                                s.push_str(if j > 0 { ",\n" } else { "\n" });
                                s.push_str(&r.to_string());
                            }
                            s.push_str("\n]");
                        }
                        _ => write(x, s),
                    }
                }
                s.push('}');
            }
            J::Array(a) => {
                s.push('[');
                for (i, x) in a.iter().enumerate() {
                    if i > 0 {
                        s.push(',');
                    }
                    write(x, s);
                }
                s.push(']');
            }
            _ => s.push_str(&v.to_string()),
        }
    }
    let mut s = String::new();
    write(v, &mut s);
    s
}

pub fn to_pretty(v: &J) -> String {
    const WIDTH: usize = 100;
    /// One line, given up (false) once longer than `cap`: whether a value fits
    /// needs only its first `cap` bytes, not all of it at every depth.
    fn flat(v: &J, s: &mut String, cap: usize) -> bool {
        match v {
            J::Object(m) => {
                s.push('{');
                for (i, (k, x)) in m.iter().enumerate() {
                    s.push_str(if i > 0 { ", " } else { "" });
                    s.push_str(&J::String(k.clone()).to_string());
                    s.push_str(": ");
                    if s.len() > cap || !flat(x, s, cap) {
                        return false;
                    }
                }
                s.push('}');
            }
            J::Array(a) => {
                s.push('[');
                for (i, x) in a.iter().enumerate() {
                    s.push_str(if i > 0 { ", " } else { "" });
                    if s.len() > cap || !flat(x, s, cap) {
                        return false;
                    }
                }
                s.push(']');
            }
            _ => s.push_str(&v.to_string()),
        }
        s.len() <= cap
    }
    fn write(v: &J, indent: usize, col: usize, s: &mut String) {
        let mut one = String::new();
        let open = match v {
            J::Object(m) => !m.is_empty(),
            J::Array(a) => !a.is_empty(),
            _ => false,
        };
        let fits = flat(v, &mut one, if open { WIDTH.saturating_sub(col) } else { usize::MAX });
        let pad = |s: &mut String, n: usize| s.extend(std::iter::repeat_n(' ', n));
        match v {
            J::Object(m) if !m.is_empty() && !fits => {
                s.push_str("{\n");
                for (i, (k, x)) in m.iter().enumerate() {
                    pad(s, indent + 2);
                    let key = J::String(k.clone()).to_string();
                    s.push_str(&key);
                    s.push_str(": ");
                    write(x, indent + 2, indent + 4 + key.len(), s);
                    s.push_str(if i + 1 < m.len() { ",\n" } else { "\n" });
                }
                pad(s, indent);
                s.push('}');
            }
            J::Array(a) if !a.is_empty() && !fits => {
                s.push_str("[\n");
                for (i, x) in a.iter().enumerate() {
                    pad(s, indent + 2);
                    write(x, indent + 2, indent + 2, s);
                    s.push_str(if i + 1 < a.len() { ",\n" } else { "\n" });
                }
                pad(s, indent);
                s.push(']');
            }
            _ => s.push_str(&one),
        }
    }
    let mut s = String::new();
    write(v, 0, 0, &mut s);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// shape and to_pretty as they were before they were made linear: the oracle.
    mod before {
        use super::*;

        pub fn shape(r: &Records, records: Vec<J>, keep: &[&str]) -> Result<J, String> {
            let paths = r.paths(&records, keep)?;
            let flat: Vec<Vec<(Vec<String>, J)>> = records
                .iter()
                .map(|r| {
                    let mut cells = Vec::new();
                    for p in &paths {
                        if let Some(x) = pick(r, p) {
                            leaves(&x, &mut Vec::new(), &mut cells);
                        }
                    }
                    cells
                })
                .collect();
            let mut cols: Vec<Vec<String>> = Vec::new();
            for (c, _) in flat.iter().flatten() {
                if !cols.contains(c) {
                    cols.push(c.clone());
                }
            }
            for p in &paths {
                if records.iter().all(|r| pick(r, p).is_none()) {
                    cols.push(vec![p.to_string()]);
                }
            }
            let opened = |c: &Vec<String>| cols.iter().any(|d| d.len() > c.len() && d.starts_with(c));
            let cols: Vec<Vec<String>> = cols.iter().filter(|c| !opened(c)).cloned().collect();
            let rows: Vec<J> = flat.iter().map(|cells| J::Array(cols.iter().map(|c| cells.iter().find(|(d, _)| d == c).map_or(J::Null, |(_, v)| v.clone())).collect())).collect();
            let mut out = json!({"columns": cols.iter().map(|c| c.join(".")).collect::<Vec<_>>(), "rows": rows});
            for &k in keep {
                let at: Vec<J> = records.iter().enumerate().filter_map(|(i, r)| Some(json!([i, r.get(k)?]))).collect();
                if !at.is_empty() {
                    out[k] = J::Array(at);
                }
            }
            Ok(out)
        }

        pub fn to_pretty(v: &J) -> String {
            fn flat(v: &J, s: &mut String) {
                match v {
                    J::Object(m) => {
                        s.push('{');
                        for (i, (k, x)) in m.iter().enumerate() {
                            s.push_str(if i > 0 { ", " } else { "" });
                            s.push_str(&J::String(k.clone()).to_string());
                            s.push_str(": ");
                            flat(x, s);
                        }
                        s.push('}');
                    }
                    J::Array(a) => {
                        s.push('[');
                        for (i, x) in a.iter().enumerate() {
                            s.push_str(if i > 0 { ", " } else { "" });
                            flat(x, s);
                        }
                        s.push(']');
                    }
                    _ => s.push_str(&v.to_string()),
                }
            }
            fn write(v: &J, indent: usize, col: usize, s: &mut String) {
                let mut one = String::new();
                flat(v, &mut one);
                let pad = |s: &mut String, n: usize| s.extend(std::iter::repeat_n(' ', n));
                match v {
                    J::Object(m) if !m.is_empty() && col + one.len() > 100 => {
                        s.push_str("{\n");
                        for (i, (k, x)) in m.iter().enumerate() {
                            pad(s, indent + 2);
                            let key = J::String(k.clone()).to_string();
                            s.push_str(&key);
                            s.push_str(": ");
                            write(x, indent + 2, indent + 4 + key.len(), s);
                            s.push_str(if i + 1 < m.len() { ",\n" } else { "\n" });
                        }
                        pad(s, indent);
                        s.push('}');
                    }
                    J::Array(a) if !a.is_empty() && col + one.len() > 100 => {
                        s.push_str("[\n");
                        for (i, x) in a.iter().enumerate() {
                            pad(s, indent + 2);
                            write(x, indent + 2, indent + 2, s);
                            s.push_str(if i + 1 < a.len() { ",\n" } else { "\n" });
                        }
                        pad(s, indent);
                        s.push(']');
                    }
                    _ => s.push_str(&one),
                }
            }
            let mut s = String::new();
            write(v, 0, 0, &mut s);
            s
        }
    }

    /// Records of eval's kinds, varied by a seed: nested maps (some keys in some
    /// records only), nulls, kept keys, values that are lists, long and short.
    fn records(seed: u64, n: usize) -> Vec<J> {
        let mut x = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let mut next = |m: u64| {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (x >> 33) % m
        };
        (0..n)
            .map(|i| {
                let mut r = json!({"point": [i, 0.5, -1], "value": next(100) as f64 - 50.0, "inside": (next(3) > 0).then_some(next(2) == 0)});
                if next(3) == 0 {
                    r["band"] = json!([-0.1, 0.1]);
                }
                let params: serde_json::Map<String, J> = (0..next(6)).map(|k| (format!("p{}", next(8) + k), json!(next(5)))).collect();
                r["d_dparams"] = J::Object(params);
                if next(2) == 0 {
                    r["attrs"] = json!({"mass": next(9), "spec": {"name": "M3", "len": next(30)}, "note": null});
                }
                if next(4) == 0 {
                    r["undefined"] = json!(["sqrt of a negative"]);
                }
                if next(5) == 0 {
                    r["long"] = J::Array((0..next(40)).map(|k| json!(format!("item-{k}-{}", "x".repeat(next(12) as usize)))).collect());
                }
                r
            })
            .collect()
    }

    fn with_keys(keys: Option<&str>) -> Records {
        Records { keys: keys.map(|k| k.split(',').map(String::from).collect()), asked: Default::default() }
    }

    #[test]
    fn a_table_is_the_one_shape_made_before_it_was_linear() {
        let keys = [
            None,
            Some("value"),
            Some("d_dparams"),
            Some("d_dparams.p3,value"),
            Some("attrs.spec,attrs,grad"),
            Some("attrs.spec.name,band"),
            Some("band,long"),
            Some("undefined,value"),
        ];
        let mut compared = 0;
        for seed in 0..60 {
            for n in [0, 1, 2, 7, 30] {
                for k in keys {
                    let r = with_keys(k);
                    let want = before::shape(&r, records(seed, n), &["undefined"]);
                    let got = r.shape(records(seed, n), &["undefined"]);
                    match (want, got) {
                        (Ok(w), Ok(g)) => {
                            assert_eq!(w, g, "seed {seed}, {n} records, keys {k:?}");
                            compared += 1;
                        }
                        (Err(p), Err(e)) => assert_eq!(e.message, format!("--keys: no record has '{p}'"), "seed {seed}, keys {k:?}"),
                        (w, g) => panic!("seed {seed}, {n} records, keys {k:?}: before {w:?}, now {g:?}"),
                    }
                }
            }
        }
        assert!(compared > 1000, "{compared} tables compared");
    }

    #[test]
    fn pretty_text_is_the_text_made_before_it_stopped_early() {
        let mut values: Vec<J> = (0..40).map(|seed| json!({"ok": true, "targets": records(seed, (seed % 6) as usize), "ms": 1.5})).collect();
        values.extend(records(7, 30));
        values.extend([json!({}), json!([]), json!({"a": []}), json!({"a": {}}), json!("x".repeat(150)), json!([["y".repeat(97)]]), json!({"k": "z".repeat(93)})]);
        // Each length about the 100 columns a line holds, at each depth.
        for w in 80..110 {
            values.push(json!({"a": {"b": ["c".repeat(w)], "d": [1, 2]}, "e": ["f".repeat(w - 60), {"g": "h".repeat(w - 70)}]}));
        }
        for v in &values {
            assert_eq!(to_pretty(v), before::to_pretty(v), "{v}");
        }
    }

    #[test]
    fn with_no_keys_a_key_only_kept_records_hold_is_no_typo() {
        let all = Records { keys: None, asked: Default::default() };
        let records = vec![json!({"target": "a", "mass": 1}), json!({"target": "b", "mass": 2, "sampled": true, "unsettled": "2%"})];
        let out = all.picked(records.clone(), &["target"], &["unsettled"]).unwrap();
        assert_eq!(out, records);
        let typo = Records { keys: Some(vec!["sampled".into()]), asked: Default::default() };
        assert!(typo.picked(records, &["target"], &["unsettled"]).is_err());
    }
}
