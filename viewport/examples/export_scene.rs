//! Export a `.ink` model to a compact binary `.inkb` scene bundle for the WebGPU browser player.
//!
//! Usage:
//!   cargo run --release --example export_scene -- FILE.ink OUT.inkb [--no-fit] [--grid N]

use ink_viewport::OpenOptions;
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut opts = OpenOptions { fit_in_background: false, fit_seconds: 0.0, ..Default::default() };

    while let Some(a) = args.next() {
        match a.as_str() {
            "--no-fit" => opts.fit = false,
            "--grid" => {
                let v: f64 = args.next().expect("--grid needs a number").parse().expect("--grid number");
                opts.grid = v;
                opts.fit_grid = v;
            }
            _ if input.is_none() => input = Some(a.into()),
            _ if output.is_none() => output = Some(a.into()),
            other => {
                eprintln!("unexpected arg: {other}");
                std::process::exit(2);
            }
        }
    }
    let (Some(input), Some(output)) = (input, output) else {
        eprintln!("usage: export_scene FILE.ink OUT.inkb [--no-fit] [--grid N]");
        std::process::exit(2);
    };

    match ink_viewport::bundle::export_ink(&input, &opts, &output) {
        Ok(s) => {
            println!(
                "exported {} -> {}: {} bodies ({} fitted), {} instances, {} boxes ({} marched), geo {:.2} MB (max GPU buf {:.2} MB), bundle {:.2} MB in {:.2} s (encoded in {:.1} ms)",
                s.name,
                output.display(),
                s.bodies,
                s.fitted_bodies,
                s.instances,
                s.boxes,
                s.marched,
                s.geo_bytes as f64 / 1e6,
                s.max_gpu_buffer_bytes as f64 / 1e6,
                s.total_bytes as f64 / 1e6,
                s.open_s,
                s.encode_s * 1e3,
            );
        }
        Err(e) => {
            eprintln!("export_scene failed: {e}");
            std::process::exit(1);
        }
    }
}
