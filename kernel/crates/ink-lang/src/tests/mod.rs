use super::*;

mod folded;
mod forms;
mod geometry;
mod guided;
mod hardening;
mod imports;
pub(crate) mod loose;
mod moving;
mod ports;
mod providers;
mod quantities;
mod strangers;
mod warm;
mod wiring;

pub(crate) struct Scratch(std::path::PathBuf);

impl Scratch {
    pub(crate) fn new(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("ink-{tag}-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) static CORE: Registry = Registry::new(&[]);
