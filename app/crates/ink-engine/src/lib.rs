//! `ink-engine`: the headless backend daemon behind the viewer (.ink loading, file watch, checks,
//! mass, catalog, SSE/HTTP API and the live viewer MCP server), as a library its binary wraps,
//! and `ink engine` (cli.rs) for an `ink` that carries it.

use std::future::IntoFuture;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::middleware::{self, Next};
use axum::routing::{get, head, post};
use tokio::net::TcpListener;

use crate::find_ink::find_ink;
use crate::viewer_mcp::ViewerMcpServer;

mod answers;
#[doc(hidden)] // for ../../tests, which read the real catalog
pub mod assembly;
mod catalog;
mod checks;
pub mod cli;
mod dto;
mod engine;
mod find_ink;
mod http;
mod inner;
mod is_inside;
mod load;
mod mass;
mod model_checks;
mod model_mass;
mod runs;
mod spacemouse_bridge;
mod viewer_mcp;

use crate::engine::Engine;
use crate::http::{
    handle_bundle_with_headers, handle_camera, handle_cancel_solve, handle_clear_overlays, handle_delete_overlay, handle_diagnostics, handle_events, handle_examples,
    handle_focus_witness, handle_get_overlay, handle_health, handle_inspect, handle_open, handle_post_overlay, handle_project, handle_select, handle_snapshot_bundle,
    handle_snapshot_reply, handle_solve_overlay, handle_state_with_headers, json_err,
};

/// How long requests in flight (an open event stream among them) may run on once stdin closes.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

// The shared normalizer probes the first four bytes after a verbatim prefix
// for "UNC\\". On a drive path the fourth byte can be inside a UTF-8 character.
fn clean_path(path: &std::path::Path) -> PathBuf {
    if let Some(raw) = path.to_str()
        && let Some(rest) = raw.strip_prefix(r"\\?\").or_else(|| raw.strip_prefix("//?/"))
        && rest.len() >= 4
        && !rest.is_char_boundary(4)
    {
        return if matches!(rest.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic()) { PathBuf::from(rest) } else { path.to_owned() };
    }
    ink_viewport::ink_open::clean_path(path)
}

struct CliArgs {
    project: PathBuf,
    model: Option<PathBuf>,
    port: u16,
    token: String,
    exit_on_stdin_eof: bool,
}

const USAGE: &str = "usage: ink engine [--project DIR] [--model FILE] [--port N] [--token T] [--exit-on-stdin-eof] [--spacemouse-bridge] [--version]
Runs the live engine daemon until stopped, and prints one ready JSON line (its ports and token) once it listens.
  --project DIR         the project folder to serve (default: the current folder)
  --model FILE          a .ink file to open at start
  --port N              the HTTP port (default: any free port)
  --token T             the bearer token clients must send (default: a fresh random one)
  --exit-on-stdin-eof   stop when stdin closes, so the engine ends with the process that started it
  --spacemouse-bridge   run only the native focus-gated SpaceMouse stdio bridge for desktop hosts";

/// What the arguments ask for: the daemon, the SpaceMouse bridge, or words printed without starting one.
enum Asked {
    Serve(CliArgs),
    SpaceMouseBridge,
    Help,
    Version,
}

/// An argument it does not know is an error, never a daemon started by a mistyped request.
fn parse_args(args: &[String]) -> Result<Asked, String> {
    let mut args = args.iter().cloned();
    let mut a = CliArgs { project: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")), model: None, port: 0, token: String::new(), exit_on_stdin_eof: false };
    let mut spacemouse_bridge = false;
    while let Some(arg) = args.next() {
        // A value is no option: `--project --help` asks for help, and is no project named `--help`.
        let mut value = || args.next().filter(|v| !v.starts_with('-')).ok_or_else(|| format!("{arg} takes a value"));
        match arg.as_str() {
            "--help" | "-h" | "help" => return Ok(Asked::Help),
            "--version" | "-V" => return Ok(Asked::Version),
            "--spacemouse-bridge" => spacemouse_bridge = true,
            "--project" => a.project = PathBuf::from(value()?),
            "--model" => a.model = Some(PathBuf::from(value()?)),
            "--port" => a.port = value()?.parse().map_err(|_| "--port takes a number from 0 to 65535".to_string())?,
            "--token" => a.token = value()?,
            "--exit-on-stdin-eof" => a.exit_on_stdin_eof = true,
            _ => return Err(format!("unknown argument '{arg}'")),
        }
    }
    if spacemouse_bridge {
        return Ok(Asked::SpaceMouseBridge);
    }
    if a.token.is_empty() {
        a.token = uuid::Uuid::new_v4().simple().to_string();
    }
    Ok(Asked::Serve(a))
}

/// Runs `ink-engine ARGS...` (the arguments after the program name) on a multi-thread tokio
/// runtime of its own, and returns its exit code: 0 served (or `--help`, `--version`), 1 it
/// could not start, 2 its arguments were wrong.
pub fn run_cli(args: &[String]) -> i32 {
    let started = Instant::now();
    let args = match parse_args(args) {
        Ok(Asked::Serve(args)) => args,
        Ok(Asked::SpaceMouseBridge) => return spacemouse_bridge::run(),
        Ok(Asked::Help) => {
            println!("{USAGE}");
            return 0;
        }
        Ok(Asked::Version) => {
            println!("ink-engine {}", env!("CARGO_PKG_VERSION"));
            return 0;
        }
        Err(why) => {
            eprintln!("Error: {why}\n{USAGE}");
            return 2;
        }
    };
    let served = run_daemon(serve(args, started));
    match served {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("Error: {err:?}");
            1
        }
    }
}

fn snapshot_reply() -> axum::routing::MethodRouter<Engine> {
    // Allow a 2760 × 1600 RGBA capture plus PNG and base64 overhead in JSON.
    // All other requests keep Axum's default 2 MiB limit.
    post(handle_snapshot_reply).layer(axum::extract::DefaultBodyLimit::max(24 * 1024 * 1024))
}

// HTTP has already drained or exhausted its grace period when serve returns. Dropping
// the runtime would wait indefinitely for blocking model loads, even after stdin EOF.
fn run_daemon(serve: impl Future<Output = anyhow::Result<()>>) -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let result = rt.block_on(serve);
    rt.shutdown_background();
    result
}

async fn serve(args: CliArgs, started: Instant) -> anyhow::Result<()> {
    let project_clean = clean_path(&args.project);
    eprintln!(
        "[ink-engine] starting version={} pid={} os={} arch={} project={}",
        env!("CARGO_PKG_VERSION"),
        std::process::id(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        project_clean.display()
    );
    if !project_clean.is_dir() {
        eprintln!("[ink-engine] warn project_dir_missing path={}", project_clean.display());
    }
    let ink_cli = find_ink().map(|p| clean_path(&p));
    let engine = Engine::new(project_clean, ink_cli);
    let result = serve_http(args, started, &engine).await;
    // Watchers, MCP and blocking loads can all outlive HTTP. Disconnect the workers
    // here so their child guards run before process exit, even on startup failure.
    let workers = {
        use crate::model_checks::{ModelChecks, Requirements};
        use crate::model_mass::ModelMass;
        let mut g = engine.inner.lock().unwrap();
        g.clear_loaded_model(&engine.events);
        (
            std::mem::replace(&mut g.model_checks, ModelChecks::new(None)),
            std::mem::replace(&mut g.requirements, Requirements::new(None)),
            std::mem::replace(&mut g.model_mass, ModelMass::new(None)),
        )
    };
    drop(workers);
    result
}

async fn serve_http(args: CliArgs, started: Instant, engine: &Engine) -> anyhow::Result<()> {
    // Local loopback daemon: default prewarm to plain frames (matching local browser viewers)
    // and defer background `ink check`/`ink mass` subprocesses to give the viewer time to draw.
    {
        let mut g = engine.inner.lock().unwrap();
        g.reads = crate::load::Reads { plain: true, keeps_motion: true };
        g.evidence_defer = Duration::from_millis(2500);
    }
    let (engine_instance_id, project_clean, ink_cli) = {
        let g = engine.inner.lock().unwrap();
        (g.instance_id.clone(), g.project.clone(), g.ink_cli_path.clone())
    };

    // Kick off the initial `--model` load before MCP/HTTP server setup so parsing and body
    // fitting overlap with socket binding on cold startup.
    if let Some(model) = args.model {
        let resolved = engine.resolve_path(&model.to_string_lossy());
        if resolved.is_file() {
            engine.start_open(resolved, None);
        } else {
            eprintln!("[ink-engine] warn initial_model_missing path={}", resolved.display());
        }
    }

    let mcp = match ViewerMcpServer::start(Arc::new(engine.clone())).await {
        Ok(server) => server,
        Err(err) => {
            eprintln!("[ink-engine] startup_failed stage=mcp error={err:#}");
            return Err(err);
        }
    };
    engine.set_mcp_url(mcp.url().to_string());
    eprintln!("[ink-engine] mcp_ready url={}", mcp.url());

    // Event-driven OS file watcher + burst-save coalescer (with adaptive fallback polling).
    tokio::spawn(crate::engine::watcher::run_watch_loop(engine.clone()));
    tokio::spawn(engine.clone().run_evidence());

    let expected_auth = format!("Bearer {}", args.token);
    let attended = engine.clone();
    let api = Router::new()
        .route("/state", get(handle_state_with_headers))
        .route("/checks/require", post(http::handle_require))
        .route("/diagnostics", get(handle_diagnostics))
        .route("/examples", get(handle_examples))
        .route("/bundle", get(handle_bundle_with_headers))
        .route("/bundle/{revision}/retired", head(http::handle_bundle_retired))
        .route("/events", get(handle_events))
        .route("/project", post(handle_project))
        .route("/open", post(handle_open))
        .route("/params", post(http::handle_params))
        .route("/params/sweep", post(http::handle_arm_sweep).delete(http::handle_disarm_sweep))
        .route("/camera", post(handle_camera))
        .route("/select", post(handle_select))
        .route("/inspect", post(handle_inspect))
        .route("/overlay", post(handle_post_overlay).delete(handle_clear_overlays))
        .route("/overlays/clear", post(handle_clear_overlays))
        .route("/overlay/solve", post(handle_solve_overlay))
        .route("/overlay/solve/{job_id}/cancel", post(handle_cancel_solve))
        .route("/overlay/{id}", get(handle_get_overlay).delete(handle_delete_overlay))
        .route("/overlay/{id}/delete", post(handle_delete_overlay))
        .route("/overlay/{id}/focus/{witness_id}", post(handle_focus_witness))
        .route("/snapshot-bundle/{request_id}", get(handle_snapshot_bundle))
        .route("/command-reply", post(http::handle_command_reply))
        .route("/snapshot-reply", snapshot_reply())
        .layer(middleware::from_fn(move |req: Request, next: Next| {
            let ok = req.headers().get(AUTHORIZATION).is_some_and(|v| v == expected_auth.as_str());
            let engine = attended.clone();
            async move {
                if !ok {
                    return json_err(StatusCode::UNAUTHORIZED, "unauthorized");
                }
                let _attending = engine.attend().await;
                next.run(req).await
            }
        }))
        .route("/health", get(handle_health))
        .with_state(engine.clone());

    let listener = match TcpListener::bind(("127.0.0.1", args.port)).await {
        Ok(l) => l,
        Err(err) => {
            eprintln!("[ink-engine] startup_failed stage=bind port={} error={err}", args.port);
            mcp.stop();
            return Err(err.into());
        }
    };
    let addr = listener.local_addr()?;
    let startup_ms = started.elapsed().as_millis() as u64;
    let (catalog_models, examples_count) = {
        let g = engine.inner.lock().unwrap();
        (g.catalog.len(), g.examples.len())
    };
    eprintln!(
        "[ink-engine] ready api=http://{addr} mcp={} ink_cli={} catalog_models={catalog_models} examples={examples_count} startup_ms={startup_ms}",
        mcp.url(),
        ink_cli.as_deref().map_or_else(|| "<none>".to_string(), |p| p.display().to_string())
    );
    let ready = serde_json::json!({
        "ready": true,
        "instanceId": engine_instance_id,
        "version": env!("CARGO_PKG_VERSION"),
        "pid": std::process::id(),
        "startupMs": startup_ms,
        "apiUrl": format!("http://{addr}"),
        "apiToken": args.token,
        "mcpUrl": mcp.url(),
        "mcpToken": mcp.token(),
        "inkCli": ink_cli.map(|p| p.to_string_lossy().into_owned()),
        "project": project_clean.to_string_lossy(),
    });
    {
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{ready}")?;
        stdout.flush()?;
    }

    if args.exit_on_stdin_eof {
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        std::thread::Builder::new().name("ink-stdin-eof".into()).spawn(move || {
            use std::io::Read;
            let mut stdin = std::io::stdin().lock();
            let mut buf = [0u8; 64];
            while let Ok(n) = stdin.read(&mut buf) {
                if n == 0 {
                    break;
                }
            }
            let _ = shutdown_tx.send(());
        })?;
        let mut stopping_rx = engine.shutdown.subscribe();
        let stopping = engine.clone();
        let served = axum::serve(listener, api).with_graceful_shutdown(async move {
            let _ = shutdown_rx.await;
            // Wake in-flight /checks/require so its child is reaped during the drain.
            stopping.inner.lock().unwrap().ink_cli_path = None;
            stopping.build_notify.notify_waiters();
            stopping.shutdown.send_replace(true);
        });
        // Close event streams immediately. Other in-flight requests still get
        // the full grace period, including streams stalled by a slow reader.
        let grace = async {
            match stopping_rx.changed().await {
                Ok(()) => tokio::time::sleep(SHUTDOWN_GRACE).await,
                Err(_) => std::future::pending().await,
            }
        };
        tokio::select! {
            served = served.into_future() => served?,
            () = grace => eprintln!("[ink-engine] stopped with requests still open"),
        }
    } else {
        axum::serve(listener, api).await?;
    }
    mcp.stop();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Asked, parse_args};

    #[test]
    fn shutdown_does_not_wait_for_a_blocking_load() {
        use std::sync::mpsc::channel;
        use std::time::Duration;

        let (release, blocked) = channel::<()>();
        let (done, stopped) = channel();
        let daemon = std::thread::spawn(move || {
            super::run_daemon(async move {
                let (started, running) = tokio::sync::oneshot::channel();
                tokio::task::spawn_blocking(move || {
                    started.send(()).unwrap();
                    let _ = blocked.recv();
                });
                running.await?;
                Ok(())
            })
            .unwrap();
            done.send(()).unwrap();
        });
        let result = stopped.recv_timeout(Duration::from_secs(5));
        drop(release);
        daemon.join().unwrap();
        result.expect("daemon waited for a blocking load after HTTP shutdown");
    }

    fn asked(args: &[&str]) -> Result<Asked, String> {
        parse_args(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    /// `ink engine --help` once started a daemon and opened two ports: unknown arguments were skipped.
    #[test]
    fn help_and_mistyped_arguments_start_no_daemon() {
        for help in [&["--help"][..], &["-h"], &["help"], &["--project", "p", "--help"], &["--exit-on-stdin-eof", "-h"]] {
            assert!(matches!(asked(help), Ok(Asked::Help)), "{help:?}");
        }
        assert!(matches!(asked(&["--version"]), Ok(Asked::Version)));
        assert!(matches!(asked(&["--spacemouse-bridge"]), Ok(Asked::SpaceMouseBridge)));
        for (bad, why) in [
            (&["--hlep"][..], "unknown argument '--hlep'"),
            (&["model.ink"], "unknown argument 'model.ink'"),
            (&["--port"], "--port takes a value"),
            (&["--port", "x"], "--port takes a number"),
            (&["--project", "--help"], "--project takes a value"),
            (&["--model", "--exit-on-stdin-eof"], "--model takes a value"),
            (&["--token", "-h"], "--token takes a value"),
        ] {
            assert!(asked(bad).is_err_and(|e| e.starts_with(why)), "{bad:?}");
        }
    }

    #[test]
    fn the_daemons_arguments_still_parse() {
        let Ok(Asked::Serve(a)) = asked(&["--project", "p", "--model", "m.ink", "--port", "8123", "--token", "t", "--exit-on-stdin-eof"]) else { panic!("serves") };
        assert_eq!((a.project.to_str(), a.model.as_deref().and_then(|m| m.to_str()), a.port, a.token.as_str(), a.exit_on_stdin_eof), (Some("p"), Some("m.ink"), 8123, "t", true));
        let Ok(Asked::Serve(a)) = asked(&[]) else { panic!("serves") };
        assert_eq!((a.port, a.token.len()), (0, 32));
    }

    /// On Windows, `wgpu-hal`'s DX12 backend passes `gpu_allocator`'s `ID3D12Heap` into
    /// `windows::Win32::Graphics::Direct3D12::ID3D12Device::CreatePlacedResource`. When multiple
    /// `windows` versions exist in the workspace's Cargo.lock (e.g. WGPUI on 0.59 and wgpu on 0.62),
    /// Cargo on Linux can silently downgrade `gpu-allocator`'s `>=0.53, <=0.62` dep to 0.59,
    /// breaking Windows MSVC builds without failing Linux checks.
    #[test]
    fn wgpu_hal_and_gpu_allocator_share_windows_version_in_lockfile() {
        let lock = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock"));
        let dep_version = |pkg: &str| -> Option<String> {
            for block in lock.split("[[package]]") {
                if !block.lines().any(|l| l.trim() == format!(r#"name = "{pkg}""#)) {
                    continue;
                }
                for line in block.lines() {
                    let trimmed = line.trim().trim_end_matches(',');
                    if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
                        && (inner == "windows" || inner.starts_with("windows "))
                    {
                        return Some(inner.to_string());
                    }
                }
            }
            None
        };

        let wgpu_win = dep_version("wgpu-hal").expect("wgpu-hal windows dependency in the workspace's Cargo.lock");
        let alloc_win = dep_version("gpu-allocator").expect("gpu-allocator windows dependency in the workspace's Cargo.lock");
        assert_eq!(alloc_win, wgpu_win, "gpu-allocator ({alloc_win}) and wgpu-hal ({wgpu_win}) must resolve to the same `windows` crate version for Windows DX12 builds");
    }
}
