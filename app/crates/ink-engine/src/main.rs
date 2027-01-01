//! `ink-engine`: the engine's standalone binary (the daemon is `ink_engine::run_cli`).

fn main() -> std::process::ExitCode {
    let Ok(args) = std::env::args_os().skip(1).map(|arg| arg.into_string()).collect::<Result<Vec<_>, _>>() else {
        eprintln!("ink-engine: arguments and paths must be valid UTF-8");
        return std::process::ExitCode::from(2);
    };
    std::process::ExitCode::from(ink_engine::run_cli(&args) as u8)
}
