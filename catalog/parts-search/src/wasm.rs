//! ABI for ink.build's app (no imports). Strings cross as UTF-8 at a place `alloc` gave; the callee frees it.
//! `begin(format)` → 0 if the export format matches; `add(at, len)` one export line → 0, else 1 with the
//! error in `out()`; `end()`; or, for those three, `open(at, len)` of a whole `Catalog::pack` → how many parts `list()` has, else u32::MAX; `ask(at, len)` {"words", "family", "limit", "offset", "most", "with"} (limit/offset as strings) → byte count,
//! JSON at `out()`: `ink parts`'s answer plus "ok": true, or {"ok": false, "error", "too_big"};
//! `list()` and `part(at, len)` return byte counts with JSON at `out()`: [[path, shape | null, name | null, part | null, manufacturer | null]] and export line less words or null.

use super::{Catalog, FORMAT, Part, Query, answer};
use serde_json::{Map, Value as J, json};
use std::cell::RefCell;

#[derive(Default)]
struct State {
    read: Vec<Part>,
    catalog: Option<Catalog>,
    by_rel: std::collections::HashMap<String, usize>,
    out: Vec<u8>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len);
    let at = v.as_mut_ptr();
    std::mem::forget(v);
    at
}

fn taken(at: *mut u8, len: usize) -> String {
    // SAFETY: `at` is alloc(len)'s, filled with `len` bytes by the caller.
    let bytes = unsafe { Vec::from_raw_parts(at, len, len) };
    String::from_utf8_lossy(&bytes).into_owned()
}

#[unsafe(no_mangle)]
pub extern "C" fn begin(format: u32) -> u32 {
    STATE.with_borrow_mut(|s| *s = State::default());
    (format != FORMAT) as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn add(at: *mut u8, len: usize) -> u32 {
    let line = taken(at, len);
    STATE.with_borrow_mut(|s| match Part::of_export(&line) {
        Ok(p) => {
            s.read.push(p);
            0
        }
        Err(e) => {
            s.out = e.into_bytes();
            1
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn end() {
    STATE.with_borrow_mut(|s| {
        let c = Catalog::new(std::mem::take(&mut s.read));
        opened(s, c);
    });
}

fn opened(s: &mut State, c: Catalog) {
    s.by_rel = c.parts.iter().enumerate().filter(|(_, p)| !p.held).map(|(i, p)| (p.rel.clone(), i)).collect();
    s.catalog = Some(c);
}

#[unsafe(no_mangle)]
pub extern "C" fn open(at: *mut u8, len: usize) -> u32 {
    // SAFETY: `at` is alloc(len)'s, filled with `len` bytes by the caller.
    let bytes = unsafe { Vec::from_raw_parts(at, len, len) };
    STATE.with_borrow_mut(|s| match Catalog::unpack_known(bytes) {
        Some(c) => {
            opened(s, c);
            s.by_rel.len() as u32
        }
        None => u32::MAX,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ask(at: *mut u8, len: usize) -> usize {
    let asked: J = serde_json::from_str(&taken(at, len)).unwrap_or_default();
    let words: Vec<String> = asked["words"].as_array().into_iter().flatten().filter_map(|w| w.as_str().map(String::from)).collect();
    let q = Query {
        words: &words,
        family: asked["family"].as_str(),
        limit: asked["limit"].as_str(),
        offset: asked["offset"].as_str(),
        most_terms: asked["most"].as_u64().map(|n| n as usize),
        fields: asked["fields"].as_str(),
        strict: asked["strict"].as_bool().unwrap_or(false),
        with: asked["with"].as_str(),
    };
    STATE.with_borrow_mut(|s| {
        let a = match &s.catalog {
            None => json!({"ok": false, "error": {"message": "no catalog has been read"}}),
            Some(c) => match answer(c, &q, &|_| Some(Map::new())) {
                Ok(a) => J::Object([("ok".to_string(), J::Bool(true))].into_iter().chain(a).collect()),
                Err(r) => {
                    let mut e = Map::new();
                    e.insert("message".into(), json!(r.message));
                    if let Some(h) = r.hint {
                        e.insert("hint".into(), json!(h));
                    }
                    json!({"ok": false, "error": e, "too_big": r.too_big})
                }
            },
        };
        answered(s, a)
    })
}

fn answered(s: &mut State, a: J) -> usize {
    s.out = a.to_string().into_bytes();
    s.out.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn list() -> usize {
    STATE.with_borrow_mut(|s| {
        let parts = s.catalog.as_ref().map(|c| c.parts.iter().filter(|p| !p.held).map(Part::row).collect()).unwrap_or_default();
        answered(s, J::Array(parts))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn part(at: *mut u8, len: usize) -> usize {
    let rel = taken(at, len);
    STATE.with_borrow_mut(|s| {
        let p = s.catalog.as_ref().zip(s.by_rel.get(&rel)).map(|(c, &i)| J::Object(c.parts[i].entry(Map::new())));
        answered(s, p.unwrap_or_default())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn out() -> *const u8 {
    STATE.with_borrow(|s| s.out.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn out_len() -> usize {
    STATE.with_borrow(|s| s.out.len())
}
