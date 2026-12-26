use crate::commands::num as f;
use crate::common::*;
use serde_json::Value;
use std::collections::BTreeMap;

mod analysis;
mod cable_chains;
mod drives;
mod interference;
mod relations;

pub use interference::ANCESTOR_CONTACT;

fn sc(tag: &str) -> Scratch {
    Scratch::new(&format!("asm-{tag}"))
}

fn run(s: &Scratch, args: &[&str]) -> Value {
    s.ink(args).ok()
}

fn refused(s: &Scratch, args: &[&str]) -> Value {
    s.ink(args).err()
}

fn msg(d: &Value) -> &str {
    d["error"]["message"].as_str().unwrap_or("")
}

fn nums(v: &Value) -> Vec<f64> {
    v.as_array().map_or(vec![], |a| a.iter().map(f).collect())
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array().map_or(vec![], |a| a.iter().map(|x| x.as_str().unwrap_or("?").to_string()).collect())
}

fn short(s: &Scratch, args: &[&str]) -> BTreeMap<String, String> {
    let mut a = vec!["require"];
    a.extend_from_slice(args);
    statuses(&run(s, &a)).into_iter().map(|(k, v)| (k.rsplit('/').next().unwrap().to_string(), v)).collect()
}

fn map<const N: usize>(kv: [(&str, &str); N]) -> BTreeMap<String, String> {
    kv.into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}
