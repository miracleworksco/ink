use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::assembly::{self, Assembly};
use crate::backend::{Pointer, ViewportBackend};
use crate::catalog::{self, CatalogModel};
use crate::cli::Options;
use crate::forces::Forces;
use crate::live_agent::{AppViewer, LiveAgentBridge, find_ink, find_ink_for_solve, find_ink_plugins, provider};
use crate::markup::Markup;
use crate::model_checks::{ModelChecks, Requirements};
use crate::model_mass::ModelMass;
use crate::state::{AgentBridge, AgentEvent, AppState, MockAgent};

use super::{AppCore, LoadStatus};

impl AppCore {
    pub fn from_options(opts: &Options, backend: Box<dyn ViewportBackend>) -> AppCore {
        let catalog = catalog::list_project_models(&opts.project);
        let choice = opts.agent;
        let ink = find_ink();
        let plugins = find_ink_plugins();
        let agent_ink = ink.clone();
        let solve_ink = find_ink_for_solve();
        let mut core = AppCore::new(backend, opts.project.clone(), catalog, move |viewer, project| match provider(choice) {
            Some(p) => Box::new(LiveAgentBridge::start(p, project.to_path_buf(), viewer, agent_ink.clone(), plugins.clone())),
            None => Box::new(MockAgent::new(Duration::from_millis(45))),
        });
        core.model_mass = ModelMass::new(ink.clone());
        core.requirements = Requirements::new(ink.clone());
        core.model_checks = ModelChecks::new(ink);
        core.forces = Forces::new(solve_ink);
        if let Some(model) = &opts.model {
            core.open_path(model);
        }
        core
    }

    pub fn new(
        backend: Box<dyn ViewportBackend>,
        project: PathBuf,
        catalog: Vec<CatalogModel>,
        mut make_agent: impl FnMut(Arc<AppViewer>, &Path) -> Box<dyn AgentBridge> + 'static,
    ) -> AppCore {
        let (viewer, viewer_calls) = AppViewer::new();
        let markup_store = viewer.markup_store();
        AppCore {
            state: AppState::new(Assembly::empty()),
            backend,
            agent: make_agent(viewer.clone(), &project),
            make_agent: Box::new(make_agent),
            viewer,
            viewer_calls,
            viewer_queue: VecDeque::new(),
            capture: None,
            project,
            catalog,
            solo: None,
            part_colors: Vec::new(),
            part_colors_from_checks: false,
            view: None,
            drag: None,
            markup: Markup::default(),
            markup_camera: None,
            markup_store,
            tracks_presentation: false,
            scene_gen: 0,
            presented_gen: 0,
            stroke_frame: None,
            dirty: true,
            served: BTreeMap::new(),
            abandoned: 0,
            loads: 0,
            reloads: 0,
            failed_loads: 0,
            load: LoadStatus::Empty,
            model_checks: ModelChecks::new(None),
            requirements: Requirements::new(None),
            case_watch: None,
            forces: Forces::new(None),
            arrows_drawn: Vec::new(),
            forces_drawn: Vec::new(),
            arrows_gen: 0,
            forces_secs: None,
            check_sources: None,
            model_mass: ModelMass::new(None),
            save_failed: false,
            catalog_index: None,
            title: String::new(),
            paste_dir: pasted_dir().join(format!("{}-{}", std::process::id(), PASTES.fetch_add(1, Ordering::Relaxed))),
            paste_dir_owned: false,
            cancelling: false,
            window_active: false,
        }
    }

    pub fn open_path(&mut self, path: &Path) {
        let same = |a: &Path, b: &Path| a == b || a.canonicalize().ok().is_some_and(|a| b.canonicalize().ok() == Some(a));
        self.open(path, !same(path, &self.state.assembly.file));
    }

    fn open(&mut self, path: &Path, another: bool) {
        if self.drag.take().is_some() {
            self.backend.pointer(Pointer::Up);
        }
        if another {
            self.unshow(assembly::from_labels(path, &[], None));
        } else {
            self.set_solo(None);
            self.clear_part_colors();
            self.clear_markup();
            self.forget_checks();
            self.forget_masses();
            self.forces.forget();
        }
        self.load = LoadStatus::Opening;
        self.backend.load_file(path);
        self.dirty = true;
    }

    pub fn outside_project_dir(&self) -> Option<PathBuf> {
        let file = &self.state.assembly.file;
        let pasted = pasted_dir();
        if file.as_os_str().is_empty() || file.starts_with(&pasted) {
            return None;
        }
        let real = file.canonicalize().ok()?;
        if real.starts_with(pasted.canonicalize().unwrap_or(pasted)) {
            return None;
        }
        if ink_agent::acp::is_inside(&self.project, &real) {
            return None;
        }
        let dir = real.parent().filter(|p| !p.as_os_str().is_empty() && p.is_dir())?;
        let real_dir = dir.canonicalize().ok()?;
        if self.project.canonicalize().ok().as_ref() == Some(&real_dir) {
            return None;
        }
        Some(real_dir)
    }

    pub fn switch_project(&mut self, dir: &Path) -> bool {
        let real = match dir.canonicalize() {
            Ok(d) if d.is_dir() => d,
            _ => {
                self.state.note("Ink", format!("Could not move the agents to {}: it is not a folder.", dir.display()));
                self.dirty = true;
                return false;
            }
        };
        if self.project.canonicalize().ok().as_ref() == Some(&real) {
            return false;
        }
        // Swap viewer channel and drop old agent before starting new one so two agents never overlap.
        let (viewer, calls) = AppViewer::new();
        self.viewer_queue.clear();
        if self.capture.take().is_some() {
            self.backend.cancel_snapshot();
        }
        self.markup_store = viewer.markup_store();
        self.viewer = viewer;
        self.viewer_calls = calls;
        drop(std::mem::replace(&mut self.agent, Box::new(NoAgent)));
        self.cancelling = false;
        self.project = real;
        self.catalog = catalog::list_project_models(&self.project);
        self.agent = (self.make_agent)(self.viewer.clone(), &self.project);
        self.state.new_conversation();
        self.state.note("Ink", format!("The agents now work in {}, in a new session.", self.project.display()));
        self.dirty = true;
        true
    }

    pub fn open_text(&mut self, text: &str) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        if !self.paste_dir_owned {
            if let Err(e) = std::fs::create_dir_all(pasted_dir()) {
                self.state.note("Ink", format!("The pasted model could not be saved: {e}"));
                return false;
            }
            loop {
                match std::fs::create_dir(&self.paste_dir) {
                    Ok(()) => {
                        self.paste_dir_owned = true;
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        self.paste_dir = pasted_dir().join(format!("{}-{}", std::process::id(), PASTES.fetch_add(1, Ordering::Relaxed)));
                    }
                    Err(e) => {
                        self.state.note("Ink", format!("The pasted model could not be saved to {}: {e}", self.paste_dir.display()));
                        return false;
                    }
                }
            }
        }
        let path = self.paste_dir.join("pasted.ink");
        match std::fs::write(&path, text) {
            Ok(()) => {
                self.open(&path, true);
                true
            }
            Err(e) => {
                self.state.note("Ink", format!("The pasted model could not be saved to {}: {e}", path.display()));
                false
            }
        }
    }

    pub fn paste_dir(&self) -> &Path {
        &self.paste_dir
    }
}

impl Drop for AppCore {
    fn drop(&mut self) {
        if self.paste_dir_owned {
            let _ = std::fs::remove_dir_all(&self.paste_dir);
        }
    }
}

struct NoAgent;

impl AgentBridge for NoAgent {
    fn send(&mut self, _: crate::state::AgentRequest) {}
    fn poll(&mut self) -> Vec<AgentEvent> {
        Vec::new()
    }
}

static PASTES: AtomicU64 = AtomicU64::new(0);

fn pasted_dir() -> PathBuf {
    std::env::temp_dir().join("ink-app")
}
