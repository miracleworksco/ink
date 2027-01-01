//! Deterministic temporary export directories and filenames for live `.ink` CAD/mesh exports.

use std::path::{Path, PathBuf};

use ink_buy::bom::{BomReport, MachinedPart, PrintPart};

/// The assembly's `.ink` source, for slicing its parts: the `.ink` input itself, else the BOM's
/// `source_file` when it names an existing `.ink` file.
pub(crate) fn source_ink_file(input: Option<&Path>, bom_source: &str) -> Option<PathBuf> {
    let is_ink = |p: &Path| p.is_file() && p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ink"));
    input.filter(|p| is_ink(p)).map(Path::to_path_buf).or_else(|| Some(PathBuf::from(bom_source)).filter(|p| !bom_source.trim().is_empty() && is_ink(p)))
}

/// A unique temp path for one exported part.
pub(crate) fn temp_export_path(part_name: &str, n: usize, ext: &str) -> PathBuf {
    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    std::env::temp_dir().join(format!("ink-buy-export-{}-{ts}-{n}-{}.{ext}", std::process::id(), sanitize_temp_stem(part_name)))
}

/// Where a live plan exports each custom part: `<run dir>/<body name>.<ext>`. Every BOM slot (each
/// `cnc_laser` / `print_3d` line, even two with one id) gets its own name, fixed in BOM order before
/// any export runs and unique case-insensitively (`-2`, `-3`, …), so names never depend on export
/// order or collide on a case-insensitive filesystem. The run directory is created on first use and
/// removed with everything in it on drop.
pub(crate) struct ExportNames<'b> {
    bom: &'b BomReport,
    persistent: bool,
    dir: PathBuf,
    machined: Vec<String>,
    printed: Vec<String>,
    created: std::sync::OnceLock<Result<(), String>>,
}

impl<'b> ExportNames<'b> {
    pub(crate) fn new(bom: &'b BomReport) -> Self {
        static RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let run = RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self::in_dir(bom, std::env::temp_dir().join(format!("ink-buy-export-{}-{ts}-{run}", std::process::id())))
    }

    pub(crate) fn bundle(bom: &'b BomReport, dir: &Path) -> Self {
        let mut names = Self::new(bom);
        names.dir = dir.join("cad").join(names.dir.file_name().unwrap());
        names.persistent = true;
        names
    }
    fn in_dir(bom: &'b BomReport, dir: PathBuf) -> Self {
        let mut used = std::collections::BTreeSet::new();
        let mut suffixes = std::collections::BTreeMap::new();
        let mut stem = |body: Option<&str>, id: &str, name: &str| {
            // Keep the filename slot of an older list even without a usable export target.
            let base = sanitize_temp_stem(body.or_else(|| id.strip_prefix("custom:").filter(|s| !s.is_empty())).unwrap_or(name));
            if used.insert(base.to_ascii_lowercase()) {
                return base;
            }
            let next = suffixes.entry(base.to_ascii_lowercase()).or_insert(2..);
            next.map(|k| format!("{base}-{k}")).find(|s| used.insert(s.to_ascii_lowercase())).expect("unbounded")
        };
        let machined = bom.cnc_laser.iter().map(|p| stem(p.body_target_name(), &p.id, &p.name)).collect();
        let printed = bom.print_3d.iter().map(|p| stem(p.body_target_name(), &p.id, &p.name)).collect();
        Self { persistent: false, bom, dir, machined, printed, created: std::sync::OnceLock::new() }
    }

    /// The export path of this BOM's CNC / sheet part (the very slot, not a copy).
    pub(crate) fn machined(&self, part: &MachinedPart, ext: &str) -> Result<PathBuf, String> {
        let slot = self.bom.cnc_laser.iter().position(|p| std::ptr::eq(p, part));
        self.path(slot.map(|i| &self.machined[i]), &part.name, ext)
    }

    /// The export path of this BOM's 3D-print part (the very slot, not a copy).
    pub(crate) fn printed(&self, part: &PrintPart, ext: &str) -> Result<PathBuf, String> {
        let slot = self.bom.print_3d.iter().position(|p| std::ptr::eq(p, part));
        self.path(slot.map(|i| &self.printed[i]), &part.name, ext)
    }

    fn path(&self, stem: Option<&String>, name: &str, ext: &str) -> Result<PathBuf, String> {
        let stem = stem.ok_or_else(|| format!("'{name}' is not a part of this plan's BOM"))?;
        self.created.get_or_init(|| std::fs::create_dir_all(&self.dir).map_err(|e| format!("could not create the export directory: {e}"))).clone()?;
        Ok(self.dir.join(format!("{stem}.{ext}")))
    }

    /// `message` with the run directory taken out, so a failed export reads the same every run
    /// (it names the part's file, not where this run happened to put it).
    pub(crate) fn scrub(&self, message: String) -> String {
        let mut dir = self.dir.display().to_string();
        dir.push(std::path::MAIN_SEPARATOR);
        message.replace(&dir, "")
    }
}

impl Drop for ExportNames<'_> {
    fn drop(&mut self) {
        if !self.persistent && matches!(self.created.get(), Some(Ok(()))) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Temp CAD files exported from `.ink` inputs; removed on drop (success, error, or panic).
pub(crate) struct TempExports(pub(crate) Vec<PathBuf>);

impl Drop for TempExports {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn sanitize_temp_stem(raw: &str) -> String {
    let clean: String = raw.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '-' }).take(48).collect();
    let trimmed = clean.trim_matches('-');
    if trimmed.is_empty() { "part".to_owned() } else { trimmed.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_buy::bom::FabProcess;

    #[test]
    fn export_names_are_per_slot_case_insensitively_unique_and_independent_of_export_order() {
        let machined = |id: &str| MachinedPart { id: id.to_owned(), name: "part".to_owned(), process: FabProcess::LaserCut, quantity: 1, ..Default::default() };
        let print = |id: &str| PrintPart { id: id.to_owned(), name: "print".to_owned(), quantity: 1, ..Default::default() };
        let bom = BomReport {
            assembly_name: "a".to_owned(),
            // `Panel` / `panel` differ only in case; `side` appears twice with one id; `lid.panel`
            // and `lid-panel` sanitize alike.
            cnc_laser: vec![
                machined("custom:Panel"),
                machined("custom:panel"),
                machined("custom:side"),
                machined("custom:side"),
                machined("custom:lid.panel"),
                machined("custom:lid-panel"),
            ],
            print_3d: vec![print("custom:cover"), print("custom:clip/1"), print("custom:side-3"), print("custom:Side")],
            ..Default::default()
        };
        let names = ExportNames::new(&bom);
        let file = |p: PathBuf| p.file_name().unwrap().to_string_lossy().into_owned();
        // Asked in reverse BOM order, from many threads at once: names fixed by BOM order.
        let got: Vec<String> = std::thread::scope(|s| {
            let cnc: Vec<_> = bom.cnc_laser.iter().rev().map(|p| s.spawn(|| file(names.machined(p, "dxf").unwrap()))).collect();
            let prints: Vec<_> = bom.print_3d.iter().rev().map(|p| s.spawn(|| file(names.printed(p, "stl").unwrap()))).collect();
            cnc.into_iter().chain(prints).map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(got, ["lid-panel-2.dxf", "lid-panel.dxf", "side-2.dxf", "side.dxf", "panel-2.dxf", "Panel.dxf", "Side-4.stl", "side-3.stl", "clip-1.stl", "cover.stl"]);
        let lower: std::collections::BTreeSet<String> = got.iter().map(|g| g.to_ascii_lowercase()).collect();
        assert_eq!(lower.len(), got.len(), "no two files collide, even case-insensitively");

        // A copy of a part is not a slot of this BOM; another plan names identically, elsewhere.
        assert!(names.machined(&bom.cnc_laser[0].clone(), "dxf").is_err());
        let again = ExportNames::new(&bom);
        assert_eq!(file(again.machined(&bom.cnc_laser[1], "dxf").unwrap()), "panel-2.dxf");
        let dir = names.machined(&bom.cnc_laser[0], "dxf").unwrap().parent().unwrap().to_path_buf();
        assert_ne!(again.machined(&bom.cnc_laser[0], "dxf").unwrap().parent().unwrap(), dir, "one directory per run");
        // Errors name the part's file, never the run directory.
        let out = names.machined(&bom.cnc_laser[2], "dxf").unwrap();
        assert_eq!(names.scrub(format!("succeeded but did not create {}", out.display())), "succeeded but did not create side.dxf");
        drop(names);
        assert!(!dir.exists(), "the run directory goes with the plan");

        // An export directory that cannot be made is a clean error, not a later missing file.
        let blocker = std::env::temp_dir().join(format!("ink-buy-export-blocker-{}", std::process::id()));
        std::fs::write(&blocker, b"").unwrap();
        let blocked = ExportNames::in_dir(&bom, blocker.join("run"));
        let err = blocked.printed(&bom.print_3d[0], "stl").unwrap_err();
        let _ = std::fs::remove_file(&blocker);
        assert!(err.starts_with("could not create the export directory"), "{err}");
    }
}
