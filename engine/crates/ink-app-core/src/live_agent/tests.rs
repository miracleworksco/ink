use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use ink_agent::acp::{AgentEvent as Acp, AgentProvider};

use super::{bridge::*, discovery::*, out::*, viewer::*};
use crate::state::{AgentBridge, AgentEvent, BotStatus, LEAD_BOT};

fn drain(rx: &mpsc::Receiver<AgentEvent>) -> Vec<AgentEvent> {
    rx.try_iter().collect()
}

#[test]
fn a_turn_streams_as_one_reply_with_tool_pills_that_go() {
    let (tx, rx) = mpsc::channel();
    let mut out = Out::new(tx);
    let s = || "s1".to_string();
    out.agent(Acp::ToolCallStarted { session: s(), id: "t1".into(), title: "viewer_snapshot".into(), kind: "other".into() }, LEAD_BOT, "Claude Code");
    out.agent(Acp::TextDelta { session: s(), text: "The plate ".into() }, LEAD_BOT, "Claude Code");
    out.agent(Acp::TextDelta { session: s(), text: "is 20 mm.".into() }, LEAD_BOT, "Claude Code");
    out.agent(Acp::ToolCallFinished { session: s(), id: "t1".into(), title: None, ok: true }, LEAD_BOT, "Claude Code");
    out.agent(Acp::TurnComplete { session: s(), stop_reason: "end_turn".into() }, LEAD_BOT, "Claude Code");

    let mut state = crate::state::AppState::new(crate::assembly::test_robot());
    let events = drain(&rx);
    let started = events.iter().filter(|e| matches!(e, AgentEvent::HelperStarted(_))).count();
    let finished = events.iter().filter(|e| matches!(e, AgentEvent::HelperFinished { .. })).count();
    assert_eq!((started, finished), (1, 1), "{events:?}");
    for e in events {
        state.apply(e);
    }
    let replies: Vec<_> = state.chat.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(replies, ["The plate is 20 mm."], "one reply, no extra lines for a turn that ended well");
    assert!(state.helpers.is_empty());
    assert!(!state.chat[0].streaming);
    assert_eq!(state.lead.status, BotStatus::Idle);
}

#[test]
fn words_after_a_tool_call_are_a_new_paragraph() {
    let (tx, rx) = mpsc::channel();
    let mut out = Out::new(tx);
    let s = || "s1".to_string();
    out.agent(Acp::TextDelta { session: s(), text: "I'll look.".into() }, LEAD_BOT, "Codex");
    out.agent(Acp::ToolCallStarted { session: s(), id: "t".into(), title: "viewer_state".into(), kind: "other".into() }, LEAD_BOT, "Codex");
    out.agent(Acp::ToolCallFinished { session: s(), id: "t".into(), title: None, ok: true }, LEAD_BOT, "Codex");
    out.agent(Acp::TextDelta { session: s(), text: "You selected ".into() }, LEAD_BOT, "Codex");
    out.agent(Acp::TextDelta { session: s(), text: "the lens.".into() }, LEAD_BOT, "Codex");
    out.agent(Acp::TurnComplete { session: s(), stop_reason: "end_turn".into() }, LEAD_BOT, "Codex");
    let mut state = crate::state::AppState::new(crate::assembly::test_robot());
    for e in drain(&rx) {
        state.apply(e);
    }
    assert_eq!(state.chat.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["I'll look.\n\nYou selected the lens."]);
}

#[test]
fn a_silent_or_cut_turn_and_permissions_are_said() {
    let (tx, rx) = mpsc::channel();
    let mut out = Out::new(tx);
    out.agent(Acp::PermissionDecided { session: "s".into(), title: "Edit /etc/passwd".into(), approved: false, reason: "outside the project".into() }, LEAD_BOT, "Claude Code");
    out.agent(Acp::TurnComplete { session: "s".into(), stop_reason: "cancelled".into() }, LEAD_BOT, "Claude Code");
    let mut state = crate::state::AppState::new(crate::assembly::test_robot());
    for e in drain(&rx) {
        state.apply(e);
    }
    let lines: Vec<_> = state.chat.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(lines, ["Refused: Edit /etc/passwd (outside the project)", "Lead Bot's turn ended (cancelled)."]);
}

#[test]
fn a_disconnect_takes_every_pill_with_it() {
    let (tx, rx) = mpsc::channel();
    let mut out = Out::new(tx);
    out.agent(Acp::ToolCallStarted { session: "s".into(), id: "t1".into(), title: "viewer_state".into(), kind: "other".into() }, LEAD_BOT, "Codex");
    out.agent(Acp::HelperSpawned { session: "s".into(), helper_id: "h".into(), title: "Search".into() }, LEAD_BOT, "Codex");
    out.agent(Acp::TextDelta { session: "s".into(), text: "Half a".into() }, LEAD_BOT, "Codex");
    out.agent(Acp::Disconnected { message: "agent connection closed".into() }, LEAD_BOT, "Codex");
    let mut state = crate::state::AppState::new(crate::assembly::test_robot());
    for e in drain(&rx) {
        state.apply(e);
    }
    assert!(state.helpers.is_empty(), "{:?}", state.helpers);
    assert!(state.chat.iter().all(|m| !m.streaming));
    assert_eq!(state.chat.last().unwrap().text, "Codex stopped: agent connection closed");
    assert_eq!(state.lead.status, BotStatus::Idle);
}

#[test]
fn idle_background_tool_updates_do_not_mark_bot_busy() {
    let (tx, rx) = mpsc::channel();
    let mut out = Out::new(tx);
    let mut state = crate::state::AppState::new(crate::assembly::test_robot());
    out.agent_in_turn(Acp::ToolCallStarted { session: "s".into(), id: "compact".into(), title: "Compacting context".into(), kind: "other".into() }, LEAD_BOT, "Claude Code", false);
    out.agent_in_turn(Acp::Status { session: "s".into(), text: "compacting".into() }, LEAD_BOT, "Claude Code", false);
    out.agent_in_turn(Acp::TextDelta { session: "s".into(), text: "Context compacted.".into() }, LEAD_BOT, "Claude Code", false);
    for e in drain(&rx) {
        state.apply(e);
    }
    assert_eq!(state.helpers.len(), 1, "background tool still shows its activity pill");
    assert!(!state.agent_busy(), "background tool on idle session must not flip bot busy / show Stop");
    assert!(state.chat.iter().any(|m| !m.streaming && m.text == "Context compacted."), "idle-session notice text must still appear in chat: {:?}", state.chat);
    out.agent_in_turn(Acp::ToolCallFinished { session: "s".into(), id: "compact".into(), title: None, ok: true }, LEAD_BOT, "Claude Code", false);
    for e in drain(&rx) {
        state.apply(e);
    }
    assert!(state.helpers.is_empty());
    assert!(!state.agent_busy());
}

fn mock_acp_bin() -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let mock = target.join("debug").join(format!("ink-agent-mock-acp{}", std::env::consts::EXE_SUFFIX));
    if !mock.is_file() {
        let built = std::process::Command::new(env!("CARGO")).args(["build", "--locked", "-p", "ink-agent", "--bin", "ink-agent-mock-acp"]).status().unwrap();
        assert!(built.success());
    }
    mock
}

#[cfg(unix)]
#[test]
fn dropping_the_bridge_stops_an_agent_that_hangs() {
    let dir = std::env::temp_dir().join(format!("ink-app-core-hang-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pid_file = dir.join("agent.pid");
    let script = format!("echo $$ > '{}'; exec sleep 30", pid_file.display());
    let (viewer, _calls) = AppViewer::new();
    let provider = AgentProvider::new("hang", "Hanging agent", "/bin/sh", &["-c", &script]);
    let bridge = LiveAgentBridge::start(provider, std::env::temp_dir(), viewer, None, Vec::new());
    let t = std::time::Instant::now();
    let pid = loop {
        if let Some(pid) = std::fs::read_to_string(&pid_file).ok().and_then(|p| p.trim().parse::<u32>().ok()) {
            break pid;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "the agent never started");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(crate::tests::process_state(pid).is_some());
    let ended = bridge.ended.clone();
    let t = std::time::Instant::now();
    drop(bridge);
    assert!(t.elapsed() < STOP_WAIT, "closed in {:?}", t.elapsed());
    assert!(ended.load(std::sync::atomic::Ordering::SeqCst), "the agent's thread ended");
    assert!(crate::tests::reaped(pid), "the agent's process {pid} was killed and reaped");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_bridge_talks_to_a_real_acp_process() {
    let mock = mock_acp_bin();
    let (viewer, _calls) = AppViewer::new();
    let provider = AgentProvider::new("mock", "Mock agent", mock.to_str().unwrap(), &[]);
    let mut bridge = LiveAgentBridge::start(provider, std::env::temp_dir(), viewer, None, Vec::new());
    let mut state = crate::state::AppState::new(crate::assembly::test_robot());
    state.select(Some("root/arm/beam"), Some([1.0, 2.0, 3.0]));
    let r = state.send("make it thicker").unwrap();
    bridge.send(r);
    let t = std::time::Instant::now();
    while t.elapsed() < Duration::from_secs(30) {
        for e in bridge.poll() {
            state.apply(e);
        }
        if state.chat.iter().any(|m| m.from == crate::state::Speaker::Bot(LEAD_BOT.into()) && !m.streaming && !m.text.is_empty()) && state.lead.status == BotStatus::Idle {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let reply = state.chat.iter().find(|m| m.from == crate::state::Speaker::Bot(LEAD_BOT.into())).map(|m| m.text.clone()).unwrap_or_default();
    assert!(reply.contains("[Selected in 3D: part \"root/arm/beam\" in the arm subsystem, at point (1, 2, 3)]"), "{:?}", state.chat);
    assert!(reply.contains("make it thicker"), "{reply}");
    assert!(!state.chat.iter().any(|m| m.text.contains("is connected")), "connecting is not news in the conversation: {:?}", state.chat);
}

#[test]
fn live_agent_cancel_stops_turn_releases_markup_and_keeps_session_usable() {
    let mock = mock_acp_bin();
    let (viewer, _calls) = AppViewer::new();
    let provider = AgentProvider::new("mock", "Mock agent", mock.to_str().unwrap(), &[]);
    let mut bridge = LiveAgentBridge::start(provider, std::env::temp_dir(), viewer, None, Vec::new());
    let mut state = crate::state::AppState::new(crate::assembly::test_robot());
    let mut r = state.send("wait").unwrap();
    r.markup_id = Some(77);
    bridge.send(r);

    let t = std::time::Instant::now();
    let mut released = Vec::new();
    while t.elapsed() < Duration::from_secs(20) {
        for e in bridge.poll() {
            if let AgentEvent::MarkupReleased(id) = e {
                released.push(id);
            }
            state.apply(e);
        }
        if state.chat.iter().any(|m| m.streaming && m.text.contains("working")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(state.agent_busy(), "expected active turn before cancel: {:?}", state.chat);

    let mut r2 = state.send("wait").unwrap();
    r2.markup_id = Some(88);
    bridge.send(r2);
    bridge.cancel();
    bridge.cancel();

    let t = std::time::Instant::now();
    while t.elapsed() < Duration::from_secs(20) {
        for e in bridge.poll() {
            if let AgentEvent::MarkupReleased(id) = e {
                released.push(id);
            }
            state.apply(e);
        }
        if !state.agent_busy() && released.contains(&77) && released.contains(&88) {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(!state.agent_busy(), "single Stop must end active turn and queued follow-up");
    assert!(state.chat.iter().all(|m| !m.streaming), "streaming bubble should close after cancel");
    released.sort_unstable();
    assert_eq!(released, [77, 88], "cancelled turn and queued follow-up must both release pinned markup");
    assert!(state.chat.iter().any(|m| m.text.contains("cancelled")), "cancellation note expected: {:?}", state.chat);

    bridge.cancel();
    let before_wait = state.chat.len();
    bridge.send(state.send("wait").unwrap());
    let t = std::time::Instant::now();
    while t.elapsed() < Duration::from_secs(20) {
        for e in bridge.poll() {
            state.apply(e);
        }
        if state.chat[before_wait..].iter().any(|m| m.from == crate::state::Speaker::Bot(LEAD_BOT.into()) && m.streaming && m.text.contains("working")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(state.agent_busy(), "next wait turn must stay active (not prematurely cancelled by extra Stop)");
    bridge.cancel();
    let t = std::time::Instant::now();
    while t.elapsed() < Duration::from_secs(20) {
        for e in bridge.poll() {
            state.apply(e);
        }
        if !state.agent_busy() {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(!state.agent_busy());

    let before_len = state.chat.len();
    bridge.send(state.send("again").unwrap());
    let t = std::time::Instant::now();
    while t.elapsed() < Duration::from_secs(20) {
        for e in bridge.poll() {
            state.apply(e);
        }
        if state.chat[before_len..].iter().any(|m| m.from == crate::state::Speaker::Bot(LEAD_BOT.into()) && !m.streaming && m.text.contains("again")) && !state.agent_busy() {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(
        state.chat[before_len..].iter().any(|m| m.from == crate::state::Speaker::Bot(LEAD_BOT.into()) && !m.streaming && m.text.contains("again")),
        "follow-up bot reply should succeed after cancel: {:?}",
        state.chat
    );
}

#[cfg(unix)]
#[test]
fn live_agent_cancel_interrupts_pending_prompt_during_launch() {
    let (viewer, _calls) = AppViewer::new();
    let provider = AgentProvider::new("slow", "Slow agent", "/bin/sh", &["-c", "exec sleep 30"]);
    let mut bridge = LiveAgentBridge::start(provider, std::env::temp_dir(), viewer, None, Vec::new());
    let mut state = crate::state::AppState::new(crate::assembly::test_robot());
    let mut r = state.send("hello during startup").unwrap();
    r.markup_id = Some(99);
    bridge.send(r);

    let t = std::time::Instant::now();
    while !state.agent_busy() && t.elapsed() < Duration::from_secs(5) {
        for e in bridge.poll() {
            state.apply(e);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(state.agent_busy(), "prompt submitted during launch must make Stop available");

    let mut released = Vec::new();
    bridge.cancel();
    let t = std::time::Instant::now();
    while (state.agent_busy() || !released.contains(&99)) && t.elapsed() < Duration::from_secs(5) {
        for e in bridge.poll() {
            if let AgentEvent::MarkupReleased(id) = e {
                released.push(id);
            }
            state.apply(e);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!state.agent_busy(), "cancel during launch must return immediately to Idle");
    assert_eq!(released, [99], "cancel during launch must release pinned markup");
}

#[test]
fn find_ink_plugins_combines_configured_bundled_user_and_checkout_manifests() {
    let dir = std::env::temp_dir().join(format!("ink-app-core-plugins-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let exe_dir = dir.join("app-bin");
    let user_plugins = dir.join("home/.ink/plugins");
    let checkout_root = dir.join("checkout");
    let relative = Path::new("custom.ink-plugin.json");
    let custom = std::path::absolute(relative).unwrap();
    let bundled = exe_dir.join("plugins/bundled.ink-plugin.json");
    let user_elec = user_plugins.join("ink-electronics.ink-plugin.json");
    let checkout = checkout_root.join("electronics/bin/ink-electronics.ink-plugin.json");
    let configured = std::env::join_paths([relative, Path::new("")]).unwrap();

    assert!(find_ink_plugins_from(None, Some(&exe_dir), Some(&user_plugins), &checkout_root).is_empty());
    assert!(find_ink_plugins_from(Some(std::ffi::OsStr::new("")), Some(&exe_dir), Some(&user_plugins), &checkout_root).is_empty());
    assert_eq!(find_ink_plugins_from(Some(&configured), Some(&exe_dir), Some(&user_plugins), &checkout_root), std::slice::from_ref(&custom));

    std::fs::create_dir_all(checkout.parent().unwrap()).unwrap();
    std::fs::write(&checkout, "{}").unwrap();
    assert_eq!(find_ink_plugins_from(None, Some(&exe_dir), Some(&user_plugins), &checkout_root), std::slice::from_ref(&checkout));
    assert_eq!(find_ink_plugins_from(Some(&configured), Some(&exe_dir), Some(&user_plugins), &checkout_root), [custom.clone(), checkout.clone()]);
    let both = std::env::join_paths([relative, &checkout]).unwrap();
    assert_eq!(find_ink_plugins_from(Some(&both), Some(&exe_dir), Some(&user_plugins), &checkout_root), [custom.clone(), checkout.clone()]);

    // Shipped/user-installed electronics manifest wins over the repo checkout fallback without duplicating it.
    std::fs::create_dir_all(bundled.parent().unwrap()).unwrap();
    std::fs::write(&bundled, "{}").unwrap();
    std::fs::create_dir_all(&user_plugins).unwrap();
    std::fs::write(&user_elec, "{}").unwrap();
    assert_eq!(find_ink_plugins_from(None, Some(&exe_dir), Some(&user_plugins), &checkout_root), [bundled.clone(), user_elec.clone()]);
    assert_eq!(find_ink_plugins_from(Some(&configured), Some(&exe_dir), Some(&user_plugins), &checkout_root), [custom, bundled, user_elec]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
fn write_test_script(path: &Path, script: &str) {
    use std::io::Write as _;

    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut sh = std::process::Command::new("/bin/sh").args(["-c", "cat > \"$0\" && chmod 755 \"$0\""]).arg(path).stdin(std::process::Stdio::piped()).spawn().unwrap();
    sh.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
    assert!(sh.wait().unwrap().success());
}

#[cfg(unix)]
#[test]
fn find_ink_for_solve_skips_kernel_only_and_prefers_solve_capable_builds() {
    let dir = std::env::temp_dir().join(format!("ink-app-core-solve-bin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let kernel = dir.join("kernel/target/release/ink");
    let engine = dir.join("engine/target/release/ink");
    let sim = dir.join("sim/target/release/ink");
    let cli_kernel_only = dir.join("path/ink");

    write_test_script(&kernel, "#!/bin/sh\nexit 1\n");
    // A kernel-only CLI can advertise a plugin named solve when plugins are enabled.
    write_test_script(&cli_kernel_only, "#!/bin/sh\n[ \"$INK_NO_PLUGINS\" != 1 ]\n");
    assert_eq!(find_ink_from(None, &dir), Some(kernel.clone()));
    assert_eq!(find_ink_for_solve_from(None, None, &dir), None);
    assert_eq!(find_ink_for_solve_from(Some(cli_kernel_only.clone().into_os_string()), None, &dir), None);

    write_test_script(&engine, "#!/bin/sh\nexit 0\n");
    assert_eq!(find_ink_from(None, &dir), Some(engine.clone()));
    assert_eq!(find_ink_for_solve_from(Some(cli_kernel_only.clone().into_os_string()), None, &dir), Some(engine.clone()));

    write_test_script(&sim, "#!/bin/sh\nexit 0\n");
    assert_eq!(find_ink_from(None, &dir), Some(sim.clone()));
    assert_eq!(find_ink_for_solve_from(Some(cli_kernel_only.into_os_string()), None, &dir), Some(sim));

    let _ = std::fs::remove_dir_all(&dir);
}

/// The `ink` with the engine in it builds under app/, or engine/ in Ink's released source.
#[cfg(unix)]
#[test]
fn find_ink_for_solve_finds_the_engine_build_in_either_repository() {
    let dir = std::env::temp_dir().join(format!("ink-app-core-solve-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write_test_script(&dir.join("kernel/target/release/ink"), "#!/bin/sh\nexit 1\n");
    let app = dir.join("app/target/release/ink");
    write_test_script(&app, "#!/bin/sh\nexit 0\n");
    assert_eq!(find_ink_for_solve_from(None, None, &dir), Some(app.clone()));
    assert_eq!(find_ink_from(None, &dir), Some(app));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn find_ink_for_solve_checks_later_path_entries_and_bounds_stalled_probes() {
    let dir = std::env::temp_dir().join(format!("ink-app-core-solve-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let first_dir = dir.join("first");
    let stalled_dir = dir.join("stalled");
    let second_dir = dir.join("second");
    let fallback_dir = dir.join("checkout");

    let kernel_only = first_dir.join("ink");
    let stalled = stalled_dir.join("ink");
    let solve_capable = second_dir.join("ink");
    let checkout_sim = fallback_dir.join("sim/target/release/ink");

    write_test_script(&kernel_only, "#!/bin/sh\nexit 1\n");
    write_test_script(&stalled, "#!/bin/sh\nexec sleep 30\n");
    write_test_script(&solve_capable, "#!/bin/sh\nexit 0\n");
    write_test_script(&checkout_sim, "#!/bin/sh\nexit 0\n");

    let path_two = std::env::join_paths([&first_dir, &second_dir]).unwrap();
    assert_eq!(find_ink_for_solve_from(None, Some(path_two), &fallback_dir), Some(solve_capable.clone()));

    let path_with_stall = std::env::join_paths([&first_dir, &stalled_dir, &second_dir]).unwrap();
    let start = std::time::Instant::now();
    let found = find_ink_for_solve_within(None, Some(path_with_stall), &fallback_dir, Duration::from_millis(150));
    assert_eq!(found, Some(solve_capable));
    assert!(start.elapsed() < Duration::from_secs(2), "stalled probe should be killed promptly, took {:?}", start.elapsed());

    let _ = std::fs::remove_dir_all(&dir);
}
