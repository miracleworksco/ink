use crate::common::{num_or_nan as num, *};
use serde_json::{Value, json};

mod claims;
mod drives;
mod frames;
mod joints;
mod riders;
mod time_spans;

pub use time_spans::REPROS;

fn rows(d: &Value) -> &Vec<Value> {
    d.get("pairs").or(d.get("requirements")).and_then(Value::as_array).unwrap_or_else(|| panic!("no rows:\n{}", pretty(d)))
}

fn row(i: Ink) -> Value {
    let d = i.ok();
    rows(&d).first().cloned().unwrap_or_else(|| panic!("no rows:\n{}", pretty(&d)))
}

fn nums(v: &Value) -> Vec<f64> {
    v.as_array().map_or(vec![], |a| a.iter().map(num).collect())
}

fn has(v: &Value, k: &str) -> bool {
    v.get(k).is_some_and(|x| !x.is_null())
}

fn note(v: &Value) -> &str {
    v["note"].as_str().unwrap_or("")
}

fn verdicts(d: &Value) -> Vec<String> {
    rows(d).iter().map(verdict).collect()
}

fn pair<'a>(d: &'a Value, a: &str, b: &str) -> &'a Value {
    rows(d).iter().find(|p| p["pair"] == json!([a, b])).unwrap_or_else(|| panic!("no pair {a}~{b}:\n{}", pretty(d)))
}
