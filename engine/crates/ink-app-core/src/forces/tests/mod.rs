use super::*;
use std::sync::mpsc;

mod answers;
mod drawing;
mod real_ink;

fn arrow(name: &str, kind: ForceKind, at: [f64; 3], f: [f64; 3]) -> ForceArrowInfo {
    ForceArrowInfo { name: name.into(), kind, at_mm: at, force_n: f, magnitude_n: (f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt(), landed_box_mm: None }
}

fn beam() -> Vec<ForceArrowInfo> {
    vec![
        arrow("hand", ForceKind::Applied, [100.0, 0.0, 0.0], [0.0, 0.0, -1000.0]),
        arrow("pin", ForceKind::Reaction, [0.0, 0.0, -4.94], [0.0, 0.0, 500.0]),
        arrow("roller", ForceKind::Reaction, [200.0, 0.0, -4.94], [0.0, 0.0, 500.0]),
    ]
}

fn iso() -> CameraPose {
    CameraPose { target: [100.0, 0.0, 0.0], yaw: -55.0, pitch: 28.0, distance: 600.0, fov: 30.0 }
}

fn view(arrows: Vec<ForceArrowInfo>, camera: CameraPose) -> ForceView {
    ForceView { arrows, camera, bounds: Some(([-5.0, -5.0, -5.0], [205.0, 5.0, 5.0])) }
}

fn gated() -> (Job, mpsc::Sender<Result<Solved, String>>, mpsc::Receiver<Ask>) {
    let (answer_tx, answer_rx) = mpsc::channel::<Result<Solved, String>>();
    let answers = Arc::new(std::sync::Mutex::new(answer_rx));
    let (asked_tx, asked_rx) = mpsc::channel();
    let job: Job = Arc::new(move |ask: Ask| -> Running {
        let answers = answers.clone();
        let asked = asked_tx.clone();
        Box::pin(async move {
            let _ = asked.send(ask);
            loop {
                if let Ok(a) = answers.lock().unwrap().try_recv() {
                    return Ok(a);
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
    });
    (job, answer_tx, asked_rx)
}

/// What `ink_open::studies` names in a file of only its own studies, for files no ink loads.
pub(crate) fn written(file: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    text.split("(study ").skip(1).filter_map(|r| r.split(|c: char| c.is_whitespace() || c == ')').next()).filter(|n| !n.is_empty()).map(str::to_string).collect()
}

fn model(dir: &Path, name: &str, text: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p
}

fn wait(f: &mut Forces) -> bool {
    wait_with(f, None)
}

#[derive(Debug, PartialEq)]
enum Did {
    Started(Stage, String, Option<f64>),
    Stopped(Stage, String),
}

fn staged() -> (Job, mpsc::Sender<Result<Solved, String>>, mpsc::Receiver<Did>) {
    let (answer_tx, answer_rx) = mpsc::channel::<Result<Solved, String>>();
    let answers = Arc::new(std::sync::Mutex::new(answer_rx));
    let (did_tx, did_rx) = mpsc::channel();
    let did_tx = Arc::new(std::sync::Mutex::new(did_tx));
    let job: Job = Arc::new(move |ask: Ask| -> Running {
        let answers = answers.clone();
        let did = did_tx.lock().unwrap().clone();
        Box::pin(async move {
            struct Unfinished(mpsc::Sender<Did>, Stage, String, bool);
            impl Drop for Unfinished {
                fn drop(&mut self) {
                    if !self.3 {
                        let _ = self.0.send(Did::Stopped(self.1, self.2.clone()));
                    }
                }
            }
            let _ = did.send(Did::Started(ask.stage, ask.study.clone(), ask.time));
            let mut guard = Unfinished(did, ask.stage, ask.study.clone(), false);
            loop {
                if let Ok(a) = answers.lock().unwrap().try_recv() {
                    guard.3 = true;
                    return Ok(a);
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
    });
    (job, answer_tx, did_rx)
}

const SOON: Duration = Duration::from_secs(10);

fn wait_with(f: &mut Forces, shown: Option<u128>) -> bool {
    let t = Instant::now();
    while t.elapsed() < SOON {
        if f.poll(shown) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

fn setup(study: &str, sources: Option<u128>, at: Option<f64>) -> Solved {
    Solved { study: study.into(), sources, solved_at_t: at, arrows: beam()[..1].to_vec(), reactions: Reactions::Pending, ..Solved::default() }
}

fn whole(study: &str, sources: Option<u128>, at: Option<f64>) -> Solved {
    Solved { study: study.into(), sources, solved_at_t: at, arrows: beam(), ..Solved::default() }
}

fn started(did: &mpsc::Receiver<Did>) -> (Stage, String, Option<f64>) {
    match did.recv_timeout(SOON).unwrap() {
        Did::Started(stage, study, t) => (stage, study, t),
        other => panic!("{other:?}"),
    }
}

fn nothing_more(did: &mpsc::Receiver<Did>) {
    assert!(did.recv_timeout(Duration::from_millis(60)).is_err(), "nothing else was run");
}
