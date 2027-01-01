//! Local purchasing plans, manual exports and an optional signed-in supplier client.

pub mod adapter;
pub mod bom;
mod directory;
pub mod par;
pub mod suppliers;
pub use ink_bom_schema::parts_ui;
pub mod catalog;
pub mod manual;
mod plan;
pub mod render;
pub mod render_html;
pub mod schema;

pub use crate::plan::{
    CadExporter, PrintExporter, plan_from_bom, plan_from_bom_with_cad_exporter, plan_from_bom_with_contexts, plan_from_bom_with_exporters, plan_with_in_house_lines,
};
pub use crate::render_html::render_order_packet_html;

use crate::adapter::VendorRegistry;
use crate::catalog::CatalogLinks;
use crate::manual::order_pad::OrderPad;

/// Includes local file formats and routing information, never a connection.
pub fn default_registry() -> VendorRegistry {
    let mut registry = VendorRegistry::new(Box::new(CatalogLinks));
    directory::register(&mut registry);
    registry.register(Box::new(manual::jlcpcb::Jlcpcb));
    registry.register(Box::new(manual::lcsc::Lcsc));
    registry.register(Box::new(OrderPad::mcmaster_carr()));
    registry.register(Box::new(OrderPad::gobilda()));
    registry.register(Box::new(OrderPad::servocity()));
    registry.register(Box::new(OrderPad::thorlabs()));
    registry
}
