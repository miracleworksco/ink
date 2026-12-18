//! `ink-engine`: the engine's standalone binary (the daemon is `ink_engine::run_cli`).

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::ExitCode::from(ink_engine::run_cli(&args) as u8)
}
