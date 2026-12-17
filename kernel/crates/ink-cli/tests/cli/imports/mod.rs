use crate::common::*;
use serde_json::{Value, json};

mod meshes;
mod models;
mod render;

pub(crate) use render::png_rows;

fn by_name(d: &Value) -> std::collections::BTreeMap<String, Value> {
    d["requirements"].as_array().unwrap().iter().map(|a| (a["name"].as_str().unwrap().to_string(), a.clone())).collect()
}

fn warned(d: &Value, all: &[&str]) -> bool {
    d["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().is_some_and(|w| all.iter().all(|s| w.contains(s)))))
}
