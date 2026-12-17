use crate::common::{num as n, *};
use crate::{any_has, has, same};
use serde_json::{Value, json};
use std::collections::BTreeMap;

mod elastic;
mod loads;
mod queries;
mod setup;
mod stress;
mod thermal;

fn by(v: &Value, key: &str) -> BTreeMap<String, Value> {
    v.as_array().unwrap_or_else(|| panic!("not a list: {}", pretty(v))).iter().map(|r| (r[key].as_str().unwrap_or("?").to_string(), r.clone())).collect()
}

fn fresh<S: AsRef<std::ffi::OsStr>>(sc: &Scratch, args: impl IntoIterator<Item = S>) -> Ink {
    sc.ink(args).env("INK_NO_CACHE", "1")
}

fn first(d: &Value) -> Value {
    d["requirements"][0].clone()
}

fn message_has(value: &Value, expected: &[&str]) {
    let message = value.as_str().expect("diagnostic message");
    for text in expected {
        assert!(message.contains(text), "expected {text:?} in {message}");
    }
}
