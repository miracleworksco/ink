//! What a call that ran past its time limit had finished, read from the progress log its process
//! wrote (INK_PROGRESS), and what took the time.

use serde_json::{Value as J, json};

pub struct Finished {
    status: Option<String>,
    pub total: Option<u64>,
    of: String,
    kept: bool,
    pub done: Vec<J>,
    loaded: Vec<J>,
    running: Option<(J, Option<f64>)>,
    ranged: Vec<String>,
    answer: serde_json::Map<String, J>,
    estimates: serde_json::Map<String, J>,
    left_running: Vec<String>,
    requirements: Option<J>,
}

fn label(r: &J) -> String {
    match r {
        J::Array(p) => p.iter().filter_map(J::as_str).collect::<Vec<_>>().join(" ~ "),
        J::String(n) => n.clone(),
        J::Object(o) if o.contains_key("case") => label(&o["name"]),
        r => r.to_string(),
    }
}

pub fn limited(f: Option<&Finished>, secs: f64) -> String {
    let Some(f) = f else { return "It reported nothing as it ran: a larger timeout_s runs it again.".into() };
    if f.total.is_none() && f.done.is_empty() {
        return "Where it had got is below: a larger timeout_s runs it again from the start.".into();
    }
    let again = match (f.kept, std::env::var_os("INK_NO_CACHE")) {
        (true, None) => "What finished is cached, so the same call with a larger timeout_s takes it from there and goes on",
        (true, Some(_)) => "Nothing is cached here (INK_NO_CACHE), so a call with a larger timeout_s checks it all again",
        (false, _) => "What finished is not cached (each design is a trial), so a call with a larger timeout_s starts the search again",
    };
    let Some((r, at)) = f.running.as_ref() else {
        return format!("The time went to what finished and what was being checked when it stopped (the slowest under finished.slowest). {again}.");
    };
    let name = match r {
        J::Array(p) => p.iter().filter_map(J::as_str).collect::<Vec<_>>().join(" ~ "),
        J::String(n) => n.clone(),
        r => r.to_string(),
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    match at.map(|at| (now - at).max(0.0)) {
        Some(ran) if ran > 0.5 * secs => {
            let holder = |p: &[J]| -> Option<String> {
                let [a, b] = p else { return None };
                let (a, b): (Vec<&str>, Vec<&str>) = (a.as_str()?.split('/').collect(), b.as_str()?.split('/').collect());
                let k = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
                (k > 1 && k < a.len()).then(|| a[..k].join("/"))
            };
            let own = match r {
                J::String(n) => format!(", or give it a call of its own (name {n})"),
                J::Array(p) => holder(p).map_or(String::new(), |h| format!(", or check the assembly holding it alone (target {h})")),
                _ => String::new(),
            };
            let est = match f.estimates.get(&label(r)).and_then(|c| Some((c["class"].as_str(), c["basis"].as_str()?))) {
                Some((Some(class), basis)) => format!(" It was estimated at {class} before it ran ({basis})."),
                Some((None, basis)) => format!(" Its cost before it ran: {basis}."),
                None => String::new(),
            };
            format!("Most of the time went to {name}, still running after {ran:.0} s: it needs more than the call gave.{est} {again}{own}.")
        }
        _ => format!("The time went to what finished (the slowest under finished.slowest), and {name} was running when it stopped. {again}."),
    }
}

impl Finished {
    pub fn read(path: &std::path::Path) -> Option<Finished> {
        let text = std::fs::read(path).ok()?;
        let pending = crate::cli::require::Pending::default();
        let mut f = Finished {
            status: None,
            total: None,
            of: "results".into(),
            kept: false,
            done: Vec::new(),
            loaded: Vec::new(),
            running: None,
            ranged: Vec::new(),
            answer: Default::default(),
            estimates: Default::default(),
            left_running: Vec::new(),
            requirements: None,
        };
        let mut running: Vec<(J, Option<f64>, Vec<String>)> = Vec::new();
        for mut l in text.split(|&b| b == b'\n').filter_map(|l| serde_json::from_slice::<J>(l).ok()) {
            if let Some(update) = l.get_mut("requirement_update") {
                pending.replay(update.take());
                continue;
            }
            if let Some(s) = l["status"].as_str() {
                f.status = Some(s.to_string());
            }
            if let Some(of) = l["of"].as_str() {
                // A staged proof can switch from requirements to pairs.
                // A new total for more cases still belongs to the same stage.
                if f.of != of {
                    f.done.clear();
                    f.loaded.clear();
                    f.estimates.clear();
                    running.clear();
                }
                (f.total, f.of, f.kept) = (l["total"].as_u64(), of.to_string(), l["kept"] == true);
            } else if let J::Object(a) = &l["answer"] {
                f.answer.extend(a.clone());
            } else if let J::Object(e) = &l["estimates"] {
                for (k, c) in e {
                    f.estimates.entry(k.clone()).or_insert_with(|| c.clone());
                }
            } else if !l["running"].is_null() {
                let r = match &l["case"] {
                    J::Null => l["running"].clone(),
                    c => json!({"name": l["running"], "case": c}),
                };
                running.push((r, l["at"].as_f64(), l["ranged"].as_object().map_or(Vec::new(), |o| o.keys().cloned().collect())));
            } else if !l["done"].is_null() || !l["loaded"].is_null() {
                let what = |l: &J, k: &str| match &l["case"] {
                    J::Null => l[k].clone(),
                    c => json!({"name": l[k], "case": c}),
                };
                let (key, list) = if l["done"].is_null() { ("loaded", &mut f.loaded) } else { ("done", &mut f.done) };
                if let Some(k) = running.iter().position(|r| r.0 == what(&l, key)) {
                    running.remove(k);
                }
                list.push(l);
            }
        }
        f.requirements = pending.report();
        f.left_running = running.iter().map(|r| label(&r.0)).collect();
        if let Some((r, at, ranged)) = running.into_iter().next() {
            (f.running, f.ranged) = (Some((r, at)), ranged);
        }
        (f.total.is_some() || !f.done.is_empty() || f.status.is_some() || f.requirements.is_some()).then_some(f)
    }

    pub fn count(&self) -> String {
        let done = match (self.total, &self.status) {
            (Some(t), _) => format!("{} of {t} {} done", self.done.len(), self.of),
            (None, Some(s)) if self.done.is_empty() => s.clone(),
            (None, _) => format!("{} {} done", self.done.len(), self.of),
        };
        match (&self.running, self.ranged.len()) {
            (Some((J::String(n), _)), k) if k > 0 => format!("{done}; {n} over {k} ranged param{}: {}", if k == 1 { "" } else { "s" }, self.ranged.join(", ")),
            _ => done,
        }
    }

    pub fn json(&self) -> J {
        let ms = |l: &J| l["ms"].as_f64().unwrap_or(0.0);
        let mut counts = serde_json::Map::new();
        for l in &self.done {
            let s = l["status"].as_str().unwrap_or("unknown").to_string();
            let k = counts.get(&s).and_then(J::as_u64).unwrap_or(0);
            counts.insert(s, json!(k + 1));
        }
        let mut slowest: Vec<&J> = self.done.iter().chain(&self.loaded).collect();
        slowest.sort_by(|a, b| ms(b).total_cmp(&ms(a)));
        let named = |l: &J| match (&l["done"], &l["case"]) {
            (J::Null, _) => l["loaded"].clone(),
            (d, J::Null) => d.clone(),
            (d, c) => json!({"name": d, "case": c}),
        };
        let mut o = J::Object(self.answer.clone());
        o["stopped"] = json!(true);
        if let Some(rows) = &self.requirements {
            // (A fault can be told of them while the pairs are asked, after the last snapshot said that none was.)
            let was = o["checks"]["requirements"]["verdict"].as_str().filter(|v| ["stopped", "skipped"].contains(v)).map(str::to_owned);
            if let Some(was) = was {
                crate::extend(&mut o["checks"]["requirements"], rows.clone());
                o["checks"]["requirements"]["verdict"] = json!("stopped");
                for (verdict, by) in [(was.as_str(), -1), ("stopped", 1)] {
                    if let Some(n) = o["counts"][verdict].as_i64() {
                        o["counts"][verdict] = json!(n + by);
                    }
                }
            } else if !o["checks"].is_object() {
                crate::extend(&mut o, rows.clone());
            }
        }
        if self.total.is_none() && self.done.is_empty() {
            o["status_when_stopped"] = json!(self.status);
            return o;
        }
        let rows: Vec<J> = self.done.iter().filter_map(|l| l.get("row")).cloned().collect();
        // A raw done event can describe a single case, not the whole question.
        if !rows.is_empty() && (self.of != "requirements" || self.requirements.is_none()) {
            o[&self.of] = J::Array(rows);
        }
        o["finished"] = json!({"done": self.done.len(), "total": self.total, "of": self.of, "counts": counts,
            "slowest": slowest.iter().take(5).map(|l| json!({"name": named(l), "ms": (ms(l) * 10.0).round() / 10.0})).collect::<Vec<_>>()});
        if let Some((r, _)) = &self.running {
            o["finished"]["running_when_stopped"] = r.clone();
        }
        let left_out = |k: &String| self.left_running.contains(k) || !self.done.iter().any(|l| label(&l["done"]) == *k);
        let mut left: Vec<(&String, &J)> = self.estimates.iter().filter(|(k, c)| c.is_object() && left_out(k)).collect();
        let rank = |c: &J| ink::cost::CLASSES.iter().position(|x| c["class"] == x.1).unwrap_or(2);
        left.sort_by_key(|(_, c)| std::cmp::Reverse(rank(c)));
        if !left.is_empty() {
            o["finished"]["left_estimated"] = left.iter().take(5).map(|(k, c)| json!({"name": k, "cost_estimate": c})).collect();
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_questions_count_as_answers_in_an_interrupted_proof() {
        let log = std::env::temp_dir().join(format!("ink-case-cutoff-{}", std::process::id()));
        std::fs::write(
            &log,
            r#"{"answer":{"checks":{"requirements":{"verdict":"stopped"}}}}
{"of":"requirements","total":4}
{"requirement_update":{"scope":{"sources":"1234"}}}
{"requirement_update":{"asked":["ok-so-far","failed"]}}
{"done":"ok-so-far","status":"yes","row":{"name":"ok-so-far","verdict":"yes"}}
{"requirement_update":{"row":{"name":"failed","verdict":"no"}}}
{"requirement_update":{"row":{"name":"ok-so-far","verdi"#,
        )
        .unwrap();
        let answer = Finished::read(&log).unwrap().json();
        let _ = std::fs::remove_file(&log);
        assert!(answer["requirements"].is_null());
        let report = &answer["checks"]["requirements"];
        assert_eq!(report["requirements"], json!([{"name":"failed","verdict":"no"}]));
        assert_eq!(report["unfinished_requirements"], json!(["ok-so-far"]));
        assert_eq!(report["counts"], json!({"no":1,"stopped":1}));
        assert_eq!(report["verdict"], "stopped");
        assert_eq!(report["all_proven"], false);
    }

    /// A fault found while the pairs are asked, after a snapshot in which no requirement was.
    #[test]
    fn a_fault_found_after_the_last_snapshot_is_told_and_counted() {
        let log = std::env::temp_dir().join(format!("ink-late-fault-{}", std::process::id()));
        std::fs::write(
            &log,
            r#"{"answer":{"counts":{"stopped":1,"skipped":5},"checks":{"requirements":{"verdict":"skipped"}}}}
{"requirement_update":{"scope":{"sources":"1234"}}}
{"requirement_update":{"asked":["crossed","open"]}}
{"requirement_update":{"row":{"name":"crossed","verdict":"no"}}}
"#,
        )
        .unwrap();
        let answer = Finished::read(&log).unwrap().json();
        let _ = std::fs::remove_file(&log);
        let report = &answer["checks"]["requirements"];
        assert_eq!((&report["verdict"], &report["counts"]), (&json!("stopped"), &json!({"no":1,"stopped":1})));
        assert_eq!(answer["counts"], json!({"stopped":2,"skipped":4}));
    }

    #[test]
    fn a_saved_requirement_is_not_a_finished_pair() {
        let log = std::env::temp_dir().join(format!("ink-stage-change-{}", std::process::id()));
        std::fs::write(
            &log,
            r#"{"of":"requirements","total":1}
{"done":"bad","status":"no","row":{"name":"bad","verdict":"no"}}
{"of":"pairs","total":1}
"#,
        )
        .unwrap();
        let f = Finished::read(&log).unwrap();
        let _ = std::fs::remove_file(&log);
        assert_eq!(f.count(), "0 of 1 pairs done");
        assert!(f.json()["pairs"].is_null());
    }

    #[test]
    fn a_claim_running_at_a_later_case_is_left() {
        let log = std::env::temp_dir().join(format!("ink-mcp-left-estimated-{}", std::process::id()));
        let est = |c: &str| format!("{{\"class\":\"{c}\",\"basis\":\"b\"}}");
        let lines = [
            "{\"total\":2,\"of\":\"requirements\",\"kept\":true}".to_string(),
            format!("{{\"estimates\":{{\"walls\":{},\"gap\":{}}}}}", est("seconds"), est("under a second")),
            "{\"running\":\"walls\"}".into(),
            "{\"done\":\"walls\",\"status\":\"holds\",\"ms\":900}".into(),
            "{\"running\":\"gap\"}".into(),
            "{\"done\":\"gap\",\"status\":\"holds\",\"ms\":3}".into(),
            "{\"running\":{\"load\":{\"name\":{\"case\":1}}}}".into(),
            "{\"loaded\":{\"load\":{\"name\":{\"case\":1}}},\"ms\":40}".into(),
            "{\"running\":\"walls\",\"case\":{\"name\":\"Bo\"}}".into(),
        ];
        std::fs::write(&log, lines.join("\n") + "\n").unwrap();
        let f = Finished::read(&log).unwrap();
        let _ = std::fs::remove_file(&log);
        let left = &f.json()["finished"]["left_estimated"];
        assert!(left.as_array().map(Vec::len) == Some(1) && left[0]["name"] == "walls" && left[0]["cost_estimate"]["class"] == "seconds", "{left}");
    }

    #[test]
    fn a_solve_stopped_gives_where_it_had_got() {
        let log = std::env::temp_dir().join(format!("ink-mcp-status-{}", std::process::id()));
        std::fs::write(&log, "{\"status\":\"classifying\"}\n{\"status\":\"stepping: step 20\",\"answer\":{\"study\":\"duct\",\"solver\":{\"steps\":20}}}\n").unwrap();
        let f = Finished::read(&log).unwrap();
        let _ = std::fs::remove_file(&log);
        let j = f.json();
        assert_eq!(f.count(), "stepping: step 20");
        assert!(j["stopped"] == true && j["solver"]["steps"] == 20 && j["status_when_stopped"] == "stepping: step 20" && j.get("finished").is_none(), "{j}");
        assert!(limited(Some(&f), 10.0).starts_with("Where it had got is below"));
    }

    #[test]
    fn a_run_at_cases_counts_each_and_its_loads() {
        let log = std::env::temp_dir().join(format!("ink-mcp-cases-{}", std::process::id()));
        std::fs::write(
            &log,
            "{\"total\":1,\"of\":\"requirements\",\"kept\":true}\n{\"running\":\"fits\"}\n{\"done\":\"fits\",\"status\":\"holds\",\"ms\":5}\n\
             {\"total\":3,\"of\":\"requirements\",\"kept\":true}\n{\"running\":{\"load\":{\"n\":2}}}\n{\"loaded\":{\"load\":{\"n\":2}},\"ms\":900}\n\
             {\"running\":\"fits\",\"case\":{\"n\":2}}\n{\"done\":\"fits\",\"case\":{\"n\":2},\"status\":\"holds\",\"ms\":7}\n\
             {\"running\":{\"load\":{\"n\":3}}}\n{\"loaded\":{\"load\":{\"n\":3}},\"ms\":800}\n{\"running\":\"fits\",\"case\":{\"n\":3}}\n",
        )
        .unwrap();
        let f = Finished::read(&log).unwrap();
        let _ = std::fs::remove_file(&log);
        let j = f.json();
        assert_eq!(f.count(), "2 of 3 requirements done");
        assert_eq!(j["finished"]["slowest"][0], json!({"name": {"load": {"n": 2}}, "ms": 900.0}));
        assert_eq!(j["finished"]["running_when_stopped"], json!({"name": "fits", "case": {"n": 3}}));
    }

    #[test]
    fn a_run_in_progress_names_what_is_running() {
        let log = std::env::temp_dir().join(format!("ink-mcp-sweep-{}", std::process::id()));
        std::fs::write(&log, "{\"total\":1,\"of\":\"requirements\",\"kept\":true}\n{\"running\":\"hand-clear\",\"ranged\":{\"pitch0\":[-100,100],\"roll0\":[-180,180]}}\n")
            .unwrap();
        let f = Finished::read(&log).unwrap();
        let _ = std::fs::remove_file(&log);
        assert_eq!(f.count(), "0 of 1 requirements done; hand-clear over 2 ranged params: pitch0, roll0");
        std::fs::write(&log, "{\"total\":3,\"of\":\"pairs\",\"kept\":true}\n{\"running\":[\"a\",\"b\"],\"at\":10}\n{\"running\":[\"a\",\"c\"],\"at\":11}\n{\"running\":[\"a\",\"d\"],\"at\":12}\n{\"done\":[\"a\",\"d\"],\"status\":\"holds\",\"ms\":5}\n").unwrap();
        let f = Finished::read(&log).unwrap();
        let _ = std::fs::remove_file(&log);
        assert_eq!(f.json()["finished"]["running_when_stopped"], json!(["a", "b"]));
    }
}
