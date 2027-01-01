//! The files an import leaves: one answer at a time, and never over someone's work.
//!
//! The receipt lists each file of the last answer with its hash. A file that still has it is the
//! importer's to replace or take away; any other is not, and stops the import before it writes.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::with_suffix;
use crate::step_io::sha256_bytes;

pub(super) struct Outputs {
    dir: PathBuf,
    receipt: PathBuf,
    /// Name and hash of each file of the last answer.
    last: BTreeMap<String, String>,
    /// The file being read, which may be the copy the last import kept.
    source: PathBuf,
}

fn name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

fn refused(p: &Path) -> String {
    format!(
        "{} is not as `ink step import` last wrote it (edited since, or not the importer's), and an import would replace it. Nothing was written: move it away, or give another output name.",
        p.display()
    )
}

impl Outputs {
    /// What stands at `out` now; `Err` where a file there is not as an import left it.
    pub fn open(out: &Path, source: &Path) -> Result<Self, String> {
        let receipt = with_suffix(out, ".step-receipt.json");
        let last = fs::read_to_string(&receipt)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|r| serde_json::from_value(r["wrote"].clone()).ok())
            .unwrap_or_default();
        let this = Self { dir: out.parent().unwrap_or_else(|| Path::new(".")).to_path_buf(), receipt, last, source: source.to_path_buf() };
        // Every receipt has a status: a file of that name without one is someone's own.
        if this.receipt.exists() && !fs::read_to_string(&this.receipt).is_ok_and(|t| serde_json::from_str::<Value>(&t).is_ok_and(|r| r["status"].is_string())) {
            return Err(refused(&this.receipt));
        }
        let known: Vec<PathBuf> = this.last.keys().map(|n| this.dir.join(n)).collect();
        this.yields(known.iter().map(PathBuf::as_path).chain([out, &with_suffix(out, ".draft.ink"), &with_suffix(out, ".source.step")]))?;
        Ok(this)
    }

    /// Whether `p` is the file being read, by whatever path or link.
    fn is_source(&self, p: &Path) -> bool {
        fs::canonicalize(p).is_ok_and(|p| p == self.source)
    }

    /// Whether each of `paths` is free to write: not there, or as the last import left it.
    fn yields<'a>(&self, paths: impl IntoIterator<Item = &'a Path>) -> Result<(), String> {
        for p in paths.into_iter().filter(|p| !self.is_source(p)) {
            let Ok(now) = fs::read(p) else { continue };
            if self.last.get(&name(p)) != Some(&sha256_bytes(&now)) {
                return Err(refused(p));
            }
        }
        Ok(())
    }

    /// Puts `files` in place of the last answer and writes `receipt` beside them (none where
    /// there are no files), with their hashes in it.
    pub fn put(self, files: Vec<(PathBuf, Vec<u8>)>, receipt: &mut Value) -> Result<(), String> {
        let fail = |p: &Path, e: std::io::Error| format!("failed writing {}: {e}", p.display());
        let old: Vec<PathBuf> = self.last.keys().map(|n| self.dir.join(n)).collect();
        self.yields(old.iter().chain(files.iter().map(|f| &f.0)).map(PathBuf::as_path))?;
        for p in old.iter().filter(|p| !self.is_source(p) && !files.iter().any(|f| f.0 == **p) && p.exists()) {
            fs::remove_file(p).map_err(|e| fail(p, e))?;
        }
        if files.is_empty() {
            if !self.last.is_empty() {
                fs::remove_file(&self.receipt).map_err(|e| fail(&self.receipt, e))?;
            }
            return Ok(());
        }
        fs::create_dir_all(&self.dir).map_err(|e| format!("failed creating output dir: {e}"))?;
        let mut wrote: BTreeMap<String, String> = BTreeMap::new();
        for (p, bytes) in &files {
            let (name, hash) = (name(p), sha256_bytes(bytes));
            // The file being read stands as it is, and is the importer's only if it was before.
            if !self.is_source(p) {
                fs::write(p, bytes).map_err(|e| fail(p, e))?;
            } else if self.last.get(&name) != Some(&hash) {
                continue;
            }
            wrote.insert(name, hash);
        }
        receipt["wrote"] = json!(wrote);
        let text = format!("{}\n", serde_json::to_string_pretty(receipt).unwrap_or_default());
        fs::write(&self.receipt, text).map_err(|e| fail(&self.receipt, e))?;
        receipt["receipt"] = json!(self.receipt.to_string_lossy());
        Ok(())
    }
}
