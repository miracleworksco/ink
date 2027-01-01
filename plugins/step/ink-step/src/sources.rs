//! What each file an export reads held when it was first read. An export reads its model many times over: Ink for its
//! record, a walk to find what may refuse, one in each helper and one for the file. All of them tell this, so a file
//! saved in between is found out, and what was built from two versions of it is not written.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use ink_core::graph::Fingerprint;
use serde_json::Value;

#[derive(Debug, Default)]
pub struct Sources(Mutex<Seen>);

#[derive(Debug, Default)]
struct Seen {
    /// `None` for one looked for that was not there.
    files: BTreeMap<PathBuf, Option<u128>>,
    /// The first found to hold something else than before.
    changed: Option<PathBuf>,
}

/// The content of a file as Ink names it (`ink_lang::Doc::content_key`).
fn content(bytes: &[u8]) -> u128 {
    Fingerprint::default().word(bytes.len() as u64).raw(bytes).value()
}

impl Sources {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn note(&self, path: PathBuf, held: Option<u128>) {
        let mut seen = self.seen();
        if *seen.files.entry(path.clone()).or_insert(held) != held {
            seen.changed.get_or_insert(path);
        }
    }

    /// The text of `path`, as this read finds it.
    pub fn text(&self, path: &Path) -> io::Result<String> {
        let bytes = std::fs::read(path);
        self.note(path.canonicalize().unwrap_or_else(|_| path.to_owned()), bytes.as_ref().ok().map(|b| content(b)));
        String::from_utf8(bytes?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// What Ink says it read (`files` of `ink inspect --construction`): imports, data, fonts and meshes with the model.
    pub fn ink_read(&self, files: &Value) {
        for file in files.as_array().into_iter().flatten() {
            if let Some(path) = file["path"].as_str().map(PathBuf::from) {
                self.note(path.canonicalize().unwrap_or(path), crate::kept::named(&file["content"]));
            }
        }
    }

    /// A file that has not held the same all along, up to now.
    pub fn changed(&self) -> Option<PathBuf> {
        let seen = self.seen();
        let holds = |path: &Path| std::fs::read(path).ok().map(|b| content(&b));
        seen.changed.clone().or_else(|| seen.files.iter().find(|(path, held)| holds(path) != **held).map(|(path, _)| path.clone()))
    }
}
