//! A deadline can interrupt the worker between two answers. Keep one row
//! per question. The engine and MCP can kill the process, so they replay the same
//! updates from their private file, up to the last complete line.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub(crate) struct Pending(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    scope: J,
    session: Option<std::fs::File>,
    cases: bool,
    waiting: BTreeSet<String>,
    rows: BTreeMap<String, J>,
    one: BTreeSet<String>,
    /// What the load had broken already (`cases::broken_at_load`).
    broken: Vec<Node>,
}

impl State {
    fn apply(&mut self, mut event: J) {
        if let Some(scope) = event.get_mut("scope") {
            self.scope = scope.take();
        }
        if let Some(sources) = event.get("case_sources") {
            self.scope["case_sources"] = sources.clone();
        }
        if let Some(names) = event["asked"].as_array() {
            for n in names.iter().filter_map(J::as_str) {
                if !self.rows.contains_key(n) {
                    self.waiting.insert(n.to_owned());
                }
            }
        }
        if let Some(name) = event["row"]["name"].as_str().map(str::to_owned) {
            self.waiting.remove(&name);
            if event["one_value"] == true {
                self.one.insert(name.clone());
            }
            self.rows.insert(name, event["row"].take());
        }
    }

    fn save(&mut self, event: J) {
        use std::io::Write;
        if let Some(file) = &mut self.session
            && file.write_all(format!("{event}\n").as_bytes()).is_err()
        {
            self.session = None;
        }
        if ink::progress::reporting() {
            ink::claims::progress(json!({"requirement_update": event}));
        }
        self.apply(event);
    }
}

impl Pending {
    pub(super) fn for_session() -> Self {
        let file = std::env::var_os("INK_CHECK_SESSION").and_then(|d| std::fs::File::create_new(Path::new(&d).join("answers")).ok());
        Self(Arc::new(Mutex::new(State { session: file, ..Default::default() })))
    }

    pub(super) fn sources(&self, inputs: &J) {
        if let Some(files) = inputs.get("case_sources") {
            self.0.lock().unwrap().save(json!({"case_sources":files}));
        }
    }

    pub(super) fn start(&self, scope: &J, inputs: &J, cases: bool) {
        let mut s = self.0.lock().unwrap();
        let mut fields = scope.clone();
        extend(&mut fields, inputs.clone());
        if cases {
            fields["not_checked_here"] = json!(["Only requirements discovered so far are named. Further parameter cases may declare more."]);
        }
        s.save(json!({"scope": fields}));
        s.cases = cases;
    }

    pub(super) fn ask<'a>(&self, names: impl Iterator<Item = &'a String>) {
        let mut s = self.0.lock().unwrap();
        let new: Vec<_> = names.filter(|n| !s.waiting.contains(*n) && !s.rows.contains_key(*n)).collect();
        if !new.is_empty() {
            s.save(json!({"asked":new}));
        }
    }

    pub(super) fn keep(&self, node: &Node, earlier: Option<&cases::Earlier<'_>>, placement: &str) {
        let s = self.0.lock().unwrap();
        // A later case can change the answer, except for a counterexample.
        let fails = node.fact.held == Some(Verdict::No);
        // Some providers can return an undecided measurement rather than
        // a stop error if the deadline expires during their search.
        let undecided_at_limit = matches!(node.fact.held, Some(Verdict::NotSettled(_))) && ink::stop::reached();
        if s.cases && !fails || node.fact.held == Some(Verdict::Stopped) || undecided_at_limit {
            return;
        }
        if let Some(previous) = s.rows.get(&node.asked.what)
            && (!fails || previous["verdict"] == "no" && s.cases)
        {
            return;
        }
        drop(s);
        let combined = earlier.map(|prior| prior.failure(node));
        let row = combined.as_ref().unwrap_or(node).report_row(placement);
        self.0.lock().unwrap().save(json!({"row": row, "one_value":node.one_value()}));
    }

    pub(super) fn known(&self, broken: &[Node]) {
        self.0.lock().unwrap().broken = broken.to_vec();
    }

    /// `node`, or the no that was known of it before its turn came too late.
    pub(super) fn or_known(&self, node: Node) -> Node {
        if node.fact.held != Some(Verdict::Stopped) {
            return node;
        }
        self.0.lock().unwrap().broken.iter().find(|n| n.asked == node.asked).cloned().unwrap_or(node)
    }

    pub(super) fn complete(&self, nodes: &[Node], placement: &str, scope: &J, inputs: &J) {
        self.start(scope, inputs, false);
        for n in nodes {
            self.keep(n, None, placement);
        }
    }

    pub(crate) fn replay(&self, event: J) {
        self.0.lock().unwrap().apply(event);
    }

    pub(crate) fn report(&self) -> Option<J> {
        let s = self.0.lock().unwrap();
        if s.scope.is_null() {
            return None;
        }
        let mut out = s.scope.clone();
        let mut counts = json!({});
        let mut rows = vec![];
        for row in s.rows.values() {
            let v = row["verdict"].as_str().unwrap_or("no answer");
            counts[v] = json!(counts[v].as_u64().unwrap_or_default() + 1);
            rows.push(row.clone());
        }
        counts["stopped"] = json!(s.waiting.len());
        if !s.one.is_empty() {
            out["yes_at_one_value"] = json!(s.one);
        }
        out["counts"] = counts;
        out["requirements"] = J::Array(rows);
        out["unfinished_requirements"] = json!(s.waiting);
        out["stopped"] = json!(true);
        out["all_yes"] = json!(false);
        out["all_proven"] = json!(false);
        Some(out)
    }
}

/// What an editor's killed requirement search left in its private session.
pub fn interrupted_requirements(log: &[u8]) -> Option<J> {
    let pending = Pending::default();
    let mut sources = None;
    for line in log.split_inclusive(|b| *b == b'\n').filter(|s| s.ends_with(b"\n")) {
        let event: J = serde_json::from_slice(line).ok()?;
        if let Some(id) = event["scope"]["sources"].as_str()
            && sources.replace(id.to_owned()).is_some_and(|prior| prior != id)
        {
            return None;
        }
        sources.as_ref()?;
        pending.replay(event);
    }
    let mut report = pending.report()?;
    report["ok"] = json!(true);
    Some(report)
}
