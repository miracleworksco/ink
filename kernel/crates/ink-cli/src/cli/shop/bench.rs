//! `ink bench`, the old name of `ink shop`: the same command, taking the words and giving the envelope it always has.
//! `show` is `read` and `--bench` is `--profile`; of an option given twice the last counts; an answer says `command` and
//! `passed`, and holds a saved profile whole; and a call that cannot be read exits 2, one that fails 1.

use super::{Answer, USAGE, parsed, run};
use serde_json::{Value as J, json};

/// `ink bench ARGS...` or `ink-bench ARGS...`, its exit code. `version` is the plugin's own.
pub fn run_bench(args: &[String], version: &str) -> i32 {
    if args.iter().any(|a| matches!(a.as_str(), "-V" | "--version")) {
        println!("ink-bench {version}");
        return 0;
    }
    let as_json = args.iter().any(|a| a == "--json" || a.starts_with("--json="));
    let (args, shown) = as_shop(args);
    let answered = parsed(&args).map_err(|e| (e, 2)).and_then(|call| match call {
        None => Ok(None),
        Some((r, _)) => run(&r, std::env::current_dir().ok().as_deref()).map(Some).map_err(|e| (e, 1)),
    });
    match answered {
        Ok(None) => crate::out(USAGE),
        Ok(Some(a)) if as_json => crate::out(&format!("{:#}\n", envelope(a, shown))),
        Ok(Some(a)) => crate::out(&format!("{}\n", a.text)),
        Err((error, code)) => {
            match as_json {
                true => crate::out(&format!("{}\n", json!({"command": "bench", "passed": false, "error": error, "exit_code": code}))),
                false => eprintln!("error: {error}"),
            }
            return code;
        }
    }
    0
}

/// The call as `ink shop` takes it, each valued option in one word, and whether it said `show`.
fn as_shop(args: &[String]) -> (Vec<String>, bool) {
    const ONCE: [&str; 5] = ["--profile", "--section", "--name", "--altitude", "--as"];
    const MANY: [&str; 2] = ["--add-capability", "--remove-capability"];
    let mut out: Vec<String> = Vec::new();
    let mut words = args.iter().peekable();
    while let Some(w) = words.next() {
        let (key, inline) = w.split_once('=').filter(|_| w.starts_with("--")).map_or((w.as_str(), None), |(k, v)| (k, Some(v.to_owned())));
        let key = if key == "--bench" { "--profile" } else { key };
        if !ONCE.contains(&key) && !MANY.contains(&key) {
            out.push(w.clone());
            continue;
        }
        if ONCE.contains(&key) {
            out.retain(|o| !o.starts_with(&format!("{key}=")));
        }
        match inline.or_else(|| words.next_if(|v| !v.starts_with("--")).cloned()) {
            Some(v) => out.push(format!("{key}={v}")),
            // Left for the parser to say it needs one.
            None => return (vec!["read".into(), key.into()], false),
        }
    }
    let action = out.iter_mut().find(|w| !w.starts_with('-')).filter(|w| *w == "show");
    let shown = action.is_some();
    if let Some(w) = action {
        *w = "read".into();
    }
    (out, shown)
}

fn envelope(a: Answer, shown: bool) -> J {
    let mut out = json!({"command": "bench", "passed": true});
    let fields = out.as_object_mut().unwrap();
    match a.saved {
        Some(p) => {
            let path = p.path.as_ref().map_or_else(String::new, |x| x.display().to_string());
            fields.extend([("action".into(), a.doc["action"].clone()), ("profile".into(), p.to_json()), ("files".into(), json!({ "profile": path }))]);
        }
        None => fields.extend(a.doc.as_object().cloned().unwrap_or_default()),
    }
    if shown {
        out["action"] = json!("show");
    }
    out
}
