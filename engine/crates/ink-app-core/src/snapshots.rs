use ink_agent::viewer_mcp::{ForceArrowInfo, Snapshot, SnapshotRequest};
use ink_viewport::CameraPose;
use tokio::sync::{oneshot, watch};

use crate::backend::{Captured, Png};
use crate::core::{AppCore, MAX_MARKUP_SNAPSHOT_SIDE};
use crate::forces;
use crate::live_agent::ViewerCall;
use crate::markup::Markup;

type MarkupSender = watch::Sender<Option<Result<Png, String>>>;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ViewKey {
    scene: u64,
    camera: Option<CameraPose>,
    real_look: bool,
    size: (u32, u32),
}

#[derive(Clone)]
pub(crate) struct Drawn {
    arrows_gen: u64,
    arrows: Vec<ForceArrowInfo>,
    bounds: Option<([f32; 3], [f32; 3])>,
}

pub(crate) enum Capture {
    Agent { req: Box<SnapshotRequest>, tx: oneshot::Sender<anyhow::Result<Snapshot>>, counted: bool, began: ViewKey, drawn: Drawn },
    Markup { began: ViewKey, drawn: Drawn, turns: Vec<MarkupTurn> },
}

pub(crate) struct MarkupTurn {
    id: u64,
    tx: MarkupSender,
    markup: Markup,
}

impl AppCore {
    pub(crate) fn view_key(&self) -> ViewKey {
        ViewKey { scene: self.scene_gen, camera: self.backend.camera(), real_look: self.backend.real_look(), size: self.backend.size() }
    }

    fn drawn(&self) -> Drawn {
        Drawn { arrows_gen: self.arrows_gen, arrows: self.forces_drawn.clone(), bounds: self.state.assembly.bounds }
    }

    pub(crate) fn begin_agent_snapshot(&mut self, req: SnapshotRequest, tx: oneshot::Sender<anyhow::Result<Snapshot>>, counted: bool) {
        match self.backend.start_snapshot() {
            Ok(()) => {
                self.capture = Some(Capture::Agent { req: Box::new(req), tx, counted, began: self.view_key(), drawn: self.drawn() });
                self.poll_capture();
            }
            Err(e) => {
                self.count_served("viewer_snapshot", counted);
                drop(tx.send(Err(anyhow::Error::msg(e))));
            }
        }
    }

    pub(crate) fn capture_markup_snapshot(&mut self) -> Result<u64, String> {
        let now = self.view_key();
        let shares = matches!(&self.capture, Some(Capture::Markup { began, .. }) if *began == now);
        if !shares {
            match self.capture.take() {
                Some(Capture::Agent { req, tx, counted, .. }) => {
                    self.backend.cancel_snapshot();
                    self.viewer_queue.push_front((ViewerCall::Snapshot(*req, tx), counted));
                }
                Some(Capture::Markup { turns, .. }) => {
                    self.backend.cancel_snapshot();
                    self.markup_failed(turns, "the 3D view changed before its picture was taken");
                }
                None => {}
            }
            self.backend.start_snapshot()?;
            self.capture = Some(Capture::Markup { began: now, drawn: self.drawn(), turns: Vec::new() });
        }
        let (id, tx) = self.markup_store.reserve_pinned();
        if let Some(Capture::Markup { turns, .. }) = &mut self.capture {
            turns.push(MarkupTurn { id, tx, markup: self.markup.clone() });
        }
        self.poll_capture();
        Ok(id)
    }

    pub(crate) fn poll_capture(&mut self) -> bool {
        if matches!(&self.capture, Some(Capture::Agent { tx, drawn, .. }) if !tx.is_closed() && drawn.arrows_gen != self.arrows_gen) {
            self.backend.cancel_snapshot();
            if let Some(Capture::Agent { req, tx, counted, .. }) = self.capture.take() {
                self.viewer_queue.push_front((ViewerCall::Snapshot(*req, tx), counted));
            }
            return false;
        }
        let stop = match &self.capture {
            None => return false,
            Some(Capture::Agent { tx, .. }) => tx.is_closed(),
            Some(Capture::Markup { began, .. }) => *began != self.view_key(),
        };
        if stop {
            self.backend.cancel_snapshot();
            match self.capture.take() {
                Some(Capture::Markup { turns, .. }) => self.markup_failed(turns, "the 3D view changed before its picture was taken"),
                _ => self.abandoned += 1,
            }
            self.dirty = true;
            return true;
        }
        let Some(result) = self.backend.poll_snapshot() else { return false };
        match self.capture.take().expect("a capture under way") {
            Capture::Agent { req, tx, counted, began, drawn } => {
                self.count_served("viewer_snapshot", counted);
                let marked = began == self.view_key();
                drop(tx.send(self.agent_picture(&req, result, &drawn, marked, began.size)));
            }
            Capture::Markup { began, drawn, turns } => match result {
                Ok(shot) if shot.camera == began.camera && (began.size == (0, 0) || (shot.rgba.width, shot.rgba.height) == began.size) => self.encode_markup(turns, shot, &drawn),
                Ok(shot) if shot.camera != began.camera => self.markup_failed(turns, "the 3D view moved before its picture was taken"),
                Ok(_) => self.markup_failed(turns, "the 3D view resized before its picture was taken"),
                Err(e) => self.markup_failed(turns, &e),
            },
        }
        self.dirty = true;
        true
    }

    fn agent_picture(&self, req: &SnapshotRequest, result: Result<Captured, String>, drawn: &Drawn, marked: bool, expected_size: (u32, u32)) -> anyhow::Result<Snapshot> {
        let shot = result.map_err(anyhow::Error::msg)?;
        let src_size = (shot.rgba.width, shot.rgba.height);
        let labels = AppCore::force_labels(&drawn.arrows, drawn.bounds, shot.camera, src_size);
        let mut img = shot.rgba.fit_within(req.width, req.height).map_err(anyhow::Error::msg)?;
        forces::composite_labels(&mut img, &labels, src_size);
        if marked && self.markup_camera == shot.camera && (expected_size == (0, 0) || src_size == expected_size) {
            self.markup.composite_onto_fitted(&mut img, src_size);
        }
        Ok(img.png().map_err(anyhow::Error::msg)?.into())
    }

    fn encode_markup(&mut self, turns: Vec<MarkupTurn>, shot: Captured, drawn: &Drawn) {
        let src_size = (shot.rgba.width, shot.rgba.height);
        let labels = AppCore::force_labels(&drawn.arrows, drawn.bounds, shot.camera, src_size);
        let raw = shot.rgba;
        let spawn = std::thread::Builder::new().name("ink-markup-encode".into()).spawn(move || {
            let fitted = raw.fit_within(Some(MAX_MARKUP_SNAPSHOT_SIDE), Some(MAX_MARKUP_SNAPSHOT_SIDE)).map(|mut f| {
                forces::composite_labels(&mut f, &labels, src_size);
                f
            });
            for MarkupTurn { tx, markup, .. } in turns {
                let res = fitted.clone().and_then(|mut fitted| {
                    markup.composite_onto_fitted(&mut fitted, src_size);
                    fitted.png()
                });
                let _ = tx.send(Some(res));
            }
        });
        if let Err(e) = spawn {
            self.state.note("Ink", format!("Could not start the 3D markup encoder ({e}); the agent will be told if it asks for the marked-up snapshot."));
        }
    }

    fn markup_failed(&mut self, turns: Vec<MarkupTurn>, why: &str) {
        if turns.is_empty() {
            return;
        }
        for t in turns {
            let _ = t.tx.send(Some(Err(format!("markup snapshot {} was not taken: {why}", t.id))));
        }
        self.state.note("Ink", format!("Could not capture the 3D markup snapshot ({why}); your message was sent, and the agent will be told if it asks for it."));
    }
}
