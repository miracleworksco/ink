//! Lightweight stdio bridge (`ink engine --spacemouse-bridge`) exposing the native focus-gated
//! SpaceMouse reader (Linux evdev+EVIOCGRAB, macOS IOKit seize) to desktop hosts over JSON lines.

use ink_viewport::{Input, SpaceMouse};
use std::io::{BufRead, Read, Write};
use std::sync::mpsc;

enum Msg {
    Focus(bool),
    Wake,
    Exit,
}

pub(crate) fn parse_focus_command(line: &str) -> Option<bool> {
    let mut parts = line.split_whitespace();
    if parts.next()? != "focus" {
        return None;
    }
    let value = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    match value {
        "1" | "true" | "on" => Some(true),
        "0" | "false" | "off" => Some(false),
        _ => None,
    }
}

pub(crate) fn encode_ready_line(native: bool) -> String {
    format!(r#"{{"t":"ready","native":{native}}}"#)
}

pub(crate) fn encode_state_line(connected: bool, grabbed: bool) -> String {
    format!(r#"{{"t":"state","connected":{connected},"grabbed":{grabbed}}}"#)
}

pub(crate) fn encode_input_line(axes: [f64; 6], buttons: &[u32]) -> String {
    serde_json::json!({
        "t": "input",
        "axes": axes,
        "buttons": buttons,
    })
    .to_string()
}

pub(crate) fn run() -> i32 {
    let mut stdout = std::io::stdout().lock();
    if writeln!(stdout, "{}", encode_ready_line(SpaceMouse::native_supported())).is_err() || stdout.flush().is_err() {
        return 0;
    }

    let (tx, rx) = mpsc::sync_channel::<Msg>(64);
    let wake_tx = tx.clone();
    let mut cap = SpaceMouse::spawn(move || {
        let _ = wake_tx.try_send(Msg::Wake);
    });

    let stdin_tx = tx;
    let reader = std::thread::Builder::new().name("ink-spacemouse-stdin".into()).spawn(move || {
        let stdin = std::io::stdin();
        let mut input = stdin.lock();
        let mut line = String::new();
        loop {
            // A focus command is a few bytes. A broken host that never sends
            // a newline must not grow the bridge buffer indefinitely.
            line.clear();
            match input.by_ref().take(256).read_line(&mut line) {
                Ok(1..=255) => {}
                _ => break,
            }
            if let Some(focused) = parse_focus_command(&line)
                && stdin_tx.send(Msg::Focus(focused)).is_err()
            {
                break;
            }
        }
        let _ = stdin_tx.send(Msg::Exit);
    });

    if reader.is_err() {
        return 1;
    }

    let mut focused = false;
    let mut last_status = cap.status();
    let mut last_axes = [0.0f64; 6];

    while let Ok(msg) = rx.recv() {
        match msg {
            Msg::Exit => break,
            Msg::Focus(next) => {
                focused = next;
                cap.set_focused(focused);
            }
            Msg::Wake => {}
        }

        let status = cap.status();
        if status != last_status {
            last_status = status;
            if writeln!(stdout, "{}", encode_state_line(status.connected, status.grabbed)).is_err() || stdout.flush().is_err() {
                break;
            }
        }

        let mut axes_changed = false;
        let mut buttons = Vec::new();
        for ev in cap.inputs(focused) {
            match ev {
                Input::SpaceMouse(a) => {
                    last_axes = a;
                    axes_changed = true;
                }
                Input::SpaceMouseButton(b) => buttons.push(b),
                _ => {}
            }
        }

        if (axes_changed || !buttons.is_empty()) && (writeln!(stdout, "{}", encode_input_line(last_axes, &buttons)).is_err() || stdout.flush().is_err()) {
            break;
        }
    }

    cap.set_focused(false);
    drop(cap);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_commands_parse_cleanly() {
        assert_eq!(parse_focus_command("focus 1"), Some(true));
        assert_eq!(parse_focus_command("focus 0"), Some(false));
        assert_eq!(parse_focus_command("  focus true  "), Some(true));
        assert_eq!(parse_focus_command("focus false"), Some(false));
        assert_eq!(parse_focus_command("focus"), None);
        assert_eq!(parse_focus_command("other 1"), None);
        assert_eq!(parse_focus_command("focus on trailing garbage"), None);
        assert_eq!(parse_focus_command(""), None);
    }

    #[test]
    fn protocol_lines_are_valid_json() {
        let ready: serde_json::Value = serde_json::from_str(&encode_ready_line(true)).unwrap();
        assert_eq!(ready["t"], "ready");
        assert_eq!(ready["native"], true);

        let state: serde_json::Value = serde_json::from_str(&encode_state_line(true, true)).unwrap();
        assert_eq!(state["t"], "state");
        assert_eq!(state["connected"], true);
        assert_eq!(state["grabbed"], true);

        let input: serde_json::Value = serde_json::from_str(&encode_input_line([0.5, -0.25, 0.0, 0.0, 0.0, 1.0], &[2, 27])).unwrap();
        assert_eq!(input["t"], "input");
        assert_eq!(input["axes"][0], 0.5);
        assert_eq!(input["axes"][5], 1.0);
        assert_eq!(input["buttons"], serde_json::json!([2, 27]));
    }
}
