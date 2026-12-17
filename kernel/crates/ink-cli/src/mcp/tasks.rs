//! MCP Tasks extension (`io.modelcontextprotocol/tasks`, SEP-2663 / `2026-07-28`):
//! server-directed async execution for slow CAD/simulation calls (`mesh`, `require`, `interfere`,
//! `solve`, `topology`, `sensitivity`, `effort`), with `tasks/get`, `tasks/update`, and `tasks/cancel`.

use serde_json::{Value as J, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::process::{Running, kill};

pub const TASKS_EXT_KEY: &str = "io.modelcontextprotocol/tasks";
pub const CLIENT_CAPS_META_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
pub const POLL_INTERVAL_MS: u64 = 250;
pub const TASK_TTL_MS: u64 = 300_000;

/// Slow CAD, verification, and simulation commands eligible for server-directed async tasks.
pub const ASYNC_COMMANDS: &[&str] = &["mesh", "require", "interfere", "solve", "topology", "sensitivity", "effort"];

/// True if the client advertised `io.modelcontextprotocol/tasks` in per-request `_meta`.
pub fn client_supports_tasks(params: &J) -> bool {
    params.get("_meta").and_then(|m| m.get(CLIENT_CAPS_META_KEY)).and_then(|c| c.get("extensions")).and_then(|e| e.get(TASKS_EXT_KEY)).is_some_and(|v| !v.is_null())
}

/// True if this `tools/call` should launch an async task rather than blocking synchronously:
/// either the client explicitly passed a `task` object, or it advertised `io.modelcontextprotocol/tasks`
/// and invoked a slow CAD/simulation command.
pub fn should_run_as_task(params: &J, cmd: &str) -> bool {
    params.get("task").is_some_and(J::is_object) || (client_supports_tasks(params) && ASYNC_COMMANDS.contains(&cmd))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Status {
    Working,
    Completed,
    Failed,
    Cancelled,
}

impl Status {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

struct TaskEntry {
    task_id: String,
    run_key: String,
    status: Status,
    status_message: String,
    result: Option<J>,
    error: Option<J>,
}

impl TaskEntry {
    fn snapshot(&self) -> J {
        let mut out = json!({
            "taskId": self.task_id,
            "status": self.status.as_str(),
            "statusMessage": self.status_message,
        });
        match self.status {
            Status::Working => {
                out["pollIntervalMs"] = json!(POLL_INTERVAL_MS);
                out["ttlMs"] = json!(TASK_TTL_MS);
            }
            Status::Completed => {
                if let Some(r) = &self.result {
                    out["result"] = r.clone();
                }
            }
            Status::Failed => {
                if let Some(e) = &self.error {
                    out["error"] = e.clone();
                }
            }
            Status::Cancelled => {}
        }
        out
    }
}

#[derive(Clone, Default)]
pub struct TaskStore {
    next: Arc<AtomicU64>,
    entries: Arc<Mutex<HashMap<String, TaskEntry>>>,
}

impl TaskStore {
    /// Register a new `working` task and return `(task_id, run_key, CreateTaskResult)`.
    pub fn create(&self, cmd: &str) -> (String, String, J) {
        let seq = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let task_id = format!("task-{seq}");
        let run_key = format!("task:{task_id}");
        let status_message = format!("ink {cmd}: running");
        let entry = TaskEntry { task_id: task_id.clone(), run_key: run_key.clone(), status: Status::Working, status_message: status_message.clone(), result: None, error: None };
        let mut created = entry.snapshot();
        created["resultType"] = json!("task");
        self.entries.lock().unwrap().insert(task_id.clone(), entry);
        (task_id, run_key, created)
    }

    pub fn update_progress(&self, task_id: &str, message: String) {
        if let Some(e) = self.entries.lock().unwrap().get_mut(task_id)
            && e.status == Status::Working
        {
            e.status_message = message;
        }
    }

    pub fn complete(&self, task_id: &str, result: J) {
        if let Some(e) = self.entries.lock().unwrap().get_mut(task_id)
            && e.status == Status::Working
        {
            e.status = Status::Completed;
            e.status_message = "completed".into();
            e.result = Some(result);
        }
    }

    pub fn fail(&self, task_id: &str, message: String) {
        if let Some(e) = self.entries.lock().unwrap().get_mut(task_id)
            && e.status == Status::Working
        {
            e.status = Status::Failed;
            e.status_message = message.clone();
            e.error = Some(json!({"code": -32603, "message": message}));
        }
    }

    pub fn get(&self, task_id: &str) -> Result<J, String> {
        self.entries.lock().unwrap().get(task_id).map(TaskEntry::snapshot).ok_or_else(|| format!("unknown task '{task_id}'"))
    }

    pub fn update(&self, task_id: &str) -> Result<J, String> {
        let entries = self.entries.lock().unwrap();
        let Some(e) = entries.get(task_id) else {
            return Err(format!("unknown task '{task_id}'"));
        };
        Err(format!("task '{task_id}' is in state '{}', not 'input_required'", e.status.as_str()))
    }

    pub fn cancel(&self, task_id: &str, running: &Running) -> Result<J, String> {
        let (run_key, snap) = {
            let mut entries = self.entries.lock().unwrap();
            let Some(e) = entries.get_mut(task_id) else {
                return Err(format!("unknown task '{task_id}'"));
            };
            if e.status != Status::Working {
                return Ok(e.snapshot());
            }
            e.status = Status::Cancelled;
            e.status_message = "cancelled by client".into();
            (e.run_key.clone(), e.snapshot())
        };
        if let Some(Some(mut child)) = running.lock().unwrap().remove(&run_key) {
            kill(&mut child);
        }
        Ok(snap)
    }

    pub fn cancel_all(&self, running: &Running) {
        let active: Vec<String> = self.entries.lock().unwrap().values().filter(|e| e.status == Status::Working).map(|e| e.task_id.clone()).collect();
        for id in active {
            let _ = self.cancel(&id, running);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_capability_and_state_transitions_work() {
        let with_ext = json!({"_meta": {CLIENT_CAPS_META_KEY: {"extensions": {TASKS_EXT_KEY: {}}}}});
        assert!(client_supports_tasks(&with_ext));
        assert!(should_run_as_task(&with_ext, "mesh"));
        assert!(should_run_as_task(&with_ext, "require"));
        assert!(!should_run_as_task(&with_ext, "check"));
        assert!(should_run_as_task(&json!({"task": {}}), "check"));
        assert!(!should_run_as_task(&json!({}), "mesh"));

        let store = TaskStore::default();
        let (id, _, created) = store.create("mesh");
        assert_eq!(created["resultType"], "task");
        assert_eq!(created["status"], "working");
        assert_eq!(created["taskId"], id);
        store.update_progress(&id, "ink mesh: running for 2 s".into());
        assert_eq!(store.get(&id).unwrap()["statusMessage"], "ink mesh: running for 2 s");
        assert!(store.update(&id).is_err_and(|e| e.contains("not 'input_required'")));
        store.complete(&id, json!({"content": [], "isError": false}));
        let done = store.get(&id).unwrap();
        assert_eq!(done["status"], "completed");
        assert_eq!(done["result"]["isError"], false);
        assert!(store.get("task-999").is_err_and(|e| e.contains("unknown task")));
    }
}
