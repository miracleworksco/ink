use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use async_trait::async_trait;
use ink_agent::viewer_mcp::{CameraPose, CameraRequest, InspectRequest, OpenRequest, PlaybackAction, Snapshot, SnapshotRequest, ViewerController, ViewerState};
use tokio::sync::{oneshot, watch};

use crate::backend::{Png, Rgba};

pub enum ViewerCall {
    State(oneshot::Sender<ViewerState>),
    Snapshot(SnapshotRequest, oneshot::Sender<anyhow::Result<Snapshot>>),
    Camera(CameraRequest, oneshot::Sender<anyhow::Result<CameraPose>>),
    Playback(PlaybackAction, oneshot::Sender<anyhow::Result<()>>),
    Inspect(InspectRequest, oneshot::Sender<anyhow::Result<ViewerState>>),
    Open(OpenRequest, oneshot::Sender<anyhow::Result<ViewerState>>),
}

impl ViewerCall {
    pub fn abandoned(&self) -> bool {
        match self {
            ViewerCall::State(tx) => tx.is_closed(),
            ViewerCall::Snapshot(_, tx) => tx.is_closed(),
            ViewerCall::Camera(_, tx) => tx.is_closed(),
            ViewerCall::Playback(_, tx) => tx.is_closed(),
            ViewerCall::Inspect(_, tx) | ViewerCall::Open(_, tx) => tx.is_closed(),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            ViewerCall::State(_) => "viewer_state",
            ViewerCall::Snapshot(..) => "viewer_snapshot",
            ViewerCall::Camera(..) => "viewer_camera",
            ViewerCall::Playback(..) => "viewer_playback",
            ViewerCall::Inspect(..) => "viewer_inspect",
            ViewerCall::Open(..) => "viewer_open",
        }
    }
}

const MAX_STORED_MARKUP_SNAPSHOTS: usize = 16;

type MarkupSlot = watch::Receiver<Option<Result<Png, String>>>;

struct MarkupStoreInner {
    entries: VecDeque<(u64, MarkupSlot)>,
    pinned: HashMap<u64, usize>,
    next_id: u64,
}

pub struct MarkupSnapshotStore {
    inner: Mutex<MarkupStoreInner>,
}

impl MarkupSnapshotStore {
    pub fn new() -> Arc<Self> {
        Arc::new(Self { inner: Mutex::new(MarkupStoreInner { entries: VecDeque::new(), pinned: HashMap::new(), next_id: 1 }) })
    }

    pub fn reserve_pinned(&self) -> (u64, watch::Sender<Option<Result<Png, String>>>) {
        let (tx, rx) = watch::channel(None);
        let mut g = self.inner.lock().expect("markup store lock");
        let id = g.next_id;
        g.next_id = g.next_id.saturating_add(1);
        *g.pinned.entry(id).or_default() += 1;
        g.entries.push_back((id, rx));
        prune_unpinned(&mut g);
        (id, tx)
    }

    pub fn unpin(&self, id: u64) {
        let mut g = self.inner.lock().expect("markup store lock");
        if let Some(count) = g.pinned.get_mut(&id) {
            if *count <= 1 {
                g.pinned.remove(&id);
            } else {
                *count -= 1;
            }
        }
        prune_unpinned(&mut g);
    }

    fn receiver(&self, id: u64) -> Option<MarkupSlot> {
        let g = self.inner.lock().expect("markup store lock");
        g.entries.iter().find_map(|(k, rx)| (*k == id).then(|| rx.clone()))
    }

    pub async fn resolve_async(&self, id: u64, width: Option<u32>, height: Option<u32>) -> anyhow::Result<Snapshot> {
        let mut rx = self.receiver(id).ok_or_else(|| anyhow::anyhow!("no stored markup snapshot with markup_id {id}"))?;
        let png = {
            let guard = tokio::time::timeout(WAIT, rx.wait_for(|v| v.is_some()))
                .await
                .map_err(|_| anyhow::anyhow!("the Ink window did not take markup snapshot {id} within {} s", WAIT.as_secs()))?
                .map_err(|_| anyhow::anyhow!("markup snapshot encoder ended unexpectedly"))?;
            match guard.as_ref().expect("wait_for ensured Some") {
                Ok(p) => p.clone(),
                Err(e) => anyhow::bail!("{e}"),
            }
        };
        resize_stored_png_async(png, width, height).await
    }

    pub fn resolve_blocking(&self, id: u64, width: Option<u32>, height: Option<u32>) -> anyhow::Result<Snapshot> {
        let rx = self.receiver(id).ok_or_else(|| anyhow::anyhow!("no stored markup snapshot with markup_id {id}"))?;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let png = loop {
            if let Some(res) = rx.borrow().clone() {
                break res.map_err(anyhow::Error::msg)?;
            }
            if !rx.has_changed().is_ok_and(|_| true) && rx.borrow().is_none() {
                anyhow::bail!("markup snapshot encoder ended unexpectedly");
            }
            if std::time::Instant::now() >= deadline {
                anyhow::bail!("timed out waiting for markup snapshot {id}");
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        resize_stored_png_sync(png, width, height)
    }
}

fn prune_unpinned(g: &mut MarkupStoreInner) {
    let mut unpinned = g.entries.iter().filter(|(id, _)| !g.pinned.contains_key(id)).count();
    while unpinned > MAX_STORED_MARKUP_SNAPSHOTS {
        if let Some(pos) = g.entries.iter().position(|(id, _)| !g.pinned.contains_key(id)) {
            g.entries.remove(pos);
            unpinned -= 1;
        } else {
            break;
        }
    }
}

/// The arguments of a snapshot that change the view drawn (all but its size and markup id).
pub(crate) fn view_args(req: &SnapshotRequest) -> Vec<&'static str> {
    [
        ("view", req.view.is_some()),
        ("camera", req.camera.is_some()),
        ("focus", req.focus.is_some()),
        ("slice", req.slice.is_some()),
        ("t", req.t.is_some()),
        ("target", req.target.is_some()),
        ("only", req.only.as_ref().is_some_and(|v| !v.is_empty())),
        ("hide", req.hide.as_ref().is_some_and(|v| !v.is_empty())),
    ]
    .into_iter()
    .filter_map(|(name, set)| set.then_some(name))
    .collect()
}

fn needs_resize(stored: &Png, width: Option<u32>, height: Option<u32>) -> bool {
    width.is_some_and(|w| w < stored.width) || height.is_some_and(|h| h < stored.height)
}

fn resize_stored_png_sync(stored: Png, width: Option<u32>, height: Option<u32>) -> anyhow::Result<Snapshot> {
    if !needs_resize(&stored, width, height) {
        return Ok(stored.into());
    }
    let decoded = image::load_from_memory(&stored.bytes).map_err(|e| anyhow::anyhow!("decoding stored markup snapshot: {e}"))?.to_rgba8();
    let rgba = Rgba { width: decoded.width(), height: decoded.height(), pixels: decoded.into_raw() };
    Ok(rgba.fit_within(width, height).and_then(|p| p.png()).map_err(anyhow::Error::msg)?.into())
}

async fn resize_stored_png_async(stored: Png, width: Option<u32>, height: Option<u32>) -> anyhow::Result<Snapshot> {
    if !needs_resize(&stored, width, height) {
        return Ok(stored.into());
    }
    tokio::task::spawn_blocking(move || resize_stored_png_sync(stored, width, height)).await.map_err(|e| anyhow::anyhow!("resizing stored markup snapshot: {e}"))?
}

pub struct AppViewer {
    tx: mpsc::Sender<ViewerCall>,
    markup_store: Arc<MarkupSnapshotStore>,
}

const WAIT: Duration = Duration::from_secs(60);

impl AppViewer {
    pub fn new() -> (Arc<AppViewer>, mpsc::Receiver<ViewerCall>) {
        let (tx, rx) = mpsc::channel();
        (Arc::new(AppViewer { tx, markup_store: MarkupSnapshotStore::new() }), rx)
    }

    pub fn markup_store(&self) -> Arc<MarkupSnapshotStore> {
        self.markup_store.clone()
    }

    #[cfg(test)]
    pub(crate) fn send_for_test(&self, call: ViewerCall) {
        self.tx.send(call).unwrap();
    }

    async fn ask<T>(&self, call: impl FnOnce(oneshot::Sender<T>) -> ViewerCall) -> anyhow::Result<T> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(call(tx)).map_err(|_| anyhow::anyhow!("the Ink window is closed"))?;
        match tokio::time::timeout(WAIT, rx).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(_)) => anyhow::bail!("the Ink window dropped the call"),
            Err(_) => anyhow::bail!("the Ink window did not answer within {} s", WAIT.as_secs()),
        }
    }
}

#[async_trait]
impl ViewerController for AppViewer {
    async fn state(&self) -> anyhow::Result<ViewerState> {
        self.ask(ViewerCall::State).await
    }
    async fn snapshot(&self, req: SnapshotRequest) -> anyhow::Result<Snapshot> {
        if let Some(id) = req.markup_id {
            let asked = view_args(&req);
            anyhow::ensure!(asked.is_empty(), "viewer_snapshot with markup_id returns the frozen annotated turn view and cannot combine {}", asked.join(", "));
            return tokio::time::timeout(WAIT, self.markup_store.resolve_async(id, req.width, req.height))
                .await
                .map_err(|_| anyhow::anyhow!("markup snapshot {id} did not finish within {} s", WAIT.as_secs()))?;
        }
        self.ask(|tx| ViewerCall::Snapshot(req, tx)).await?
    }
    async fn camera(&self, req: CameraRequest) -> anyhow::Result<Option<CameraPose>> {
        // The window answers at the start of the flight, while the eye is still moving.
        let requested = req.pose.clone();
        self.ask(|tx| ViewerCall::Camera(req, tx)).await??;
        Ok(requested)
    }
    async fn playback(&self, action: PlaybackAction, _origin: Option<String>) -> anyhow::Result<Option<f64>> {
        self.ask(|tx| ViewerCall::Playback(action, tx)).await??;
        Ok(None)
    }
    async fn inspect(&self, req: InspectRequest) -> anyhow::Result<ViewerState> {
        self.ask(|tx| ViewerCall::Inspect(req, tx)).await?
    }
    async fn open(&self, req: OpenRequest) -> anyhow::Result<ViewerState> {
        self.ask(|tx| ViewerCall::Open(req, tx)).await?
    }
}
