//! "Buy This Thing" Procurement & Fabrication BOM engine for Ink assemblies and PCBs.
//!
//! Composes directly with `ink` and `ink-catalog` to extract
//! human- and agent-actionable procurement lists (Buy by vendor, 3D Print, CNC/Laser,
//! PCB fabrication) with zero guessed SKUs or prices.

pub use ink_bom_schema::stock as bench;
pub mod catalog;
pub mod extract;
pub mod fab;
mod mass;
pub mod pcb;
pub mod render;
pub mod render_html;
pub use ink_bom_schema as types;

pub use bench::{ShopProfile, load_shop_profile};
pub use extract::{BomOptions, extract_bom};
pub use render::{
    render_build_packet_html as render_bom_build_packet_html, render_build_packet_md as render_bom_build_packet_md, render_csv, render_json, render_markdown, render_vendor_carts,
};
pub use render_html::render_html;
pub use types::*;
