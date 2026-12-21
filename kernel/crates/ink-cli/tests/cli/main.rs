pub const INK: &str = env!("CARGO_BIN_EXE_ink");
pub const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

mod assemblies;
mod benchmarks;
mod cache;
mod commands;
mod common;
mod docs;
mod doctor;
mod engagement;
mod imports;
mod ink_path;
mod mcp;
mod models;
mod motion;
mod pipe;
#[cfg(unix)]
mod plugins;
mod queries;
mod range;
mod shop;
mod text;
mod wiring;
