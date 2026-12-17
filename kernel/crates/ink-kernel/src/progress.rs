/// One JSON line per event appended to `$INK_PROGRESS`: `total`, `running`, `sweep`, `done`, `loaded`,
/// `answer`, `estimates`; each stamped `at` (Unix seconds).
pub fn progress(mut line: serde_json::Value) {
    use std::io::Write;
    if let Some(f) = sink().lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        if let (Some(o), Ok(now)) = (line.as_object_mut(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)) {
            o.insert("at".into(), serde_json::json!(now.as_secs_f64()));
        }
        // One write, so a reader (or a kill) never meets half a line.
        let _ = f.write_all(format!("{line}\n").as_bytes());
    }
}

type Sink = std::sync::Mutex<Option<std::fs::File>>;

/// `$INK_PROGRESS`, opened at the first event, until `to` names another.
fn sink() -> &'static Sink {
    static SINK: std::sync::OnceLock<Sink> = std::sync::OnceLock::new();
    SINK.get_or_init(|| {
        let path = std::env::var_os("INK_PROGRESS");
        std::sync::Mutex::new(path.and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok()))
    })
}

/// Events from now on go to `path` (none for `None`), not `$INK_PROGRESS`: a process that
/// answers one call after another (`ink mcp`'s worker) gives each call its own.
pub fn to(path: Option<&std::path::Path>) {
    let f = path.and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok());
    *sink().lock().unwrap_or_else(|e| e.into_inner()) = f;
}

pub fn reporting() -> bool {
    sink().lock().unwrap_or_else(|e| e.into_inner()).is_some()
}
