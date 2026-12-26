//! What a load holds in its lists and text, bounded: a few lines can make more than any machine has room for.
//!
//! Every list a model makes is made here (`list_from`), and each list, function, relation and record is
//! known by where it stands in memory (`counted`), with how many values it holds written out: a list
//! standing twice in another counts twice, though it is held once. So one that shares its lists level
//! after level, small in memory and 2^60 values to whatever walks it, is refused as it is made, and every
//! walk of a value ends. What is counted is what still stands, never what a load made and dropped: it is
//! counted again each time about as much again has been made, and before anything is refused. Beside it
//! stand the lists being made, the names of the calls running, and the text outside any list (`beside`):
//! what a form read is gone once it is worked out (`back`), all but the text it gives.

use crate::load_reads::{Read, ReadSet};
use crate::sexp::{self, SK, Sexp};
use crate::value::{Callable, Closure, RelationValue};
use crate::{Doc, InkError, R, Value};
use ink_core::hash::MixHash;
use ink_core::save::{Loader, Save, Saver};
use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

/// Values in one list.
const LONGEST: usize = 1_000_000;

/// Values (72 bytes each) a load holds at once, and one list written out: two lists of `LONGEST` and some.
/// All the models here load at a tenth of it, and of `MOST_BYTES`.
const MOST: usize = 2_250_000;

/// Bytes of text and records a load holds at once.
pub(super) const MOST_BYTES: usize = 50_000_000;

/// Lists in lists, as deep as forms in forms: each walk of a value goes down them on the stack.
const DEEPEST: usize = sexp::MAX_NESTING;

#[derive(Clone, Default)]
pub(crate) struct Lists {
    /// By address, a multiple of its alignment: mixed, as a table slots by the low bits.
    made: HashMap<usize, Made, MixHash>,
    /// What `made` holds, those gone since the last count among them.
    held: Size,
    beside: Beside,
    count_at: usize,
}

ink_core::saved! {
#[derive(Clone, Copy, Default)]
pub(super) struct Size {
    values: usize,
    bytes: usize,
}
}

ink_core::saved! {
/// What stands outside the lists made.
#[derive(Clone, Copy, Default)]
pub(super) struct Beside {
    size: Size,
    /// Of its text, what `for` and `let` wrote into the forms they make: gone with those (`expanded_gone`).
    expanded: usize,
}
}

#[derive(Clone)]
struct Made {
    /// Keeps its address from being given to another, not what it held.
    it: Weak<dyn Any + Send + Sync>,
    holds: Size,
    written: usize,
    depth: usize,
}

/// Written after all that holds a list: each by where it stands among what was written (`Saver::place`),
/// and known, read again, by where it stands now.
impl Save for Lists {
    fn save(&self, w: &mut Saver) {
        let Lists { made, held, beside, count_at } = self;
        let of = |it: Arc<dyn Any + Send + Sync>| [it.is::<Vec<Value>>(), it.is::<Closure>(), it.is::<RelationValue>()].iter().position(|&is| is).unwrap_or(3);
        let still: Vec<_> = made.iter().filter_map(|(&at, m)| Some(((of(m.it.upgrade()?), w.place(at)?), m.holds, m.written, m.depth))).collect();
        ink_core::saved!(to w; still, held, beside, count_at);
    }
    fn load(r: &mut Loader) -> Option<Lists> {
        let still = Vec::<((usize, u32), Size, usize, usize)>::load(r)?;
        let made = still.into_iter().map(|((of, place), holds, written, depth)| {
            let (key, it) = match of {
                0 => kept_at::<Vec<Value>>(r, place),
                1 => kept_at::<Closure>(r, place),
                2 => kept_at::<RelationValue>(r, place),
                _ => kept_at::<serde_json::Value>(r, place),
            }?;
            Some((key, Made { it, holds, written, depth }))
        });
        let made = made.collect::<Option<_>>()?;
        Some(Lists { made, held: Save::load(r)?, beside: Save::load(r)?, count_at: Save::load(r)? })
    }
}

fn kept_at<T: Any + Send + Sync>(r: &Loader, place: u32) -> Option<(usize, Weak<dyn Any + Send + Sync>)> {
    r.shared::<T>(place).map(|v| (Arc::as_ptr(v) as usize, Arc::downgrade(v) as _))
}

/// What a value holds: a list's, or a function's or a relation's by name.
fn within(v: &Value) -> (&[Value], &[(String, Value)]) {
    match v {
        Value::Vec(l) => (l, &[]),
        Value::Fn(Callable::Closure(c)) => (&[], &c.env),
        Value::Relation(r) => (&[], &r.data),
        _ => (&[], &[]),
    }
}

/// The bytes of a value that a copy of it copies: a text's. All else is shared.
fn text(v: &Value) -> usize {
    if let Value::Str(s) = v { s.len() } else { 0 }
}

/// About what a record takes in memory, in bytes, and how deep it goes.
fn json_size(v: &serde_json::Value) -> (usize, usize) {
    use serde_json::Value as J;
    let all = |of: &mut dyn Iterator<Item = (usize, &J)>| {
        of.fold((JSON, 1), |(bytes, deep), (key, v)| {
            let (b, d) = json_size(v);
            (bytes + key + b, deep.max(d + 1))
        })
    };
    match v {
        J::String(s) => (JSON + s.len(), 0),
        J::Array(a) => all(&mut a.iter().map(|v| (0, v))),
        J::Object(m) => all(&mut m.iter().map(|(k, v)| (k.len(), v))),
        _ => (JSON, 0),
    }
}
const JSON: usize = 64;

/// Hands on what is written, as far as `left` bytes, asking now and then whether to stop.
struct Bounded<'a> {
    put: &'a mut dyn FnMut(&str),
    left: usize,
    until_asked: usize,
    cancel: Option<&'a AtomicBool>,
    cancelled: bool,
}

impl fmt::Write for Bounded<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.until_asked = match self.until_asked.checked_sub(1 + s.len() / 64) {
            Some(n) => n,
            None => {
                self.cancelled = self.cancel.is_some_and(|c| c.load(Ordering::Relaxed));
                crate::load::ASK_EVERY
            }
        };
        if self.cancelled {
            return Err(fmt::Error);
        }
        let fits = s.floor_char_boundary(self.left);
        self.left -= fits;
        (self.put)(&s[..fits]);
        if fits < s.len() { Err(fmt::Error) } else { Ok(()) }
    }
}

impl Lists {
    /// How many values and bytes stand, counted anew.
    #[cfg(test)]
    pub(super) fn held(&self) -> (usize, usize) {
        let mut l = self.clone();
        let n = l.with(Size::default());
        (n.values, n.bytes)
    }

    /// Whether there is room for `more` with nothing counted again: as good as always.
    #[inline]
    fn has_room(&self, more: Size) -> bool {
        let values = self.held.values + more.values;
        values <= self.count_at && values + self.beside.size.values <= MOST && self.held.bytes + self.beside.size.bytes + more.bytes <= MOST_BYTES
    }

    /// How much is held with `more`, counted again.
    fn with(&mut self, more: Size) -> Size {
        let sum = |l: &Self| Size { values: l.held.values + l.beside.size.values + more.values, bytes: l.held.bytes + l.beside.size.bytes + more.bytes };
        self.made.retain(|_, m| m.it.strong_count() > 0);
        self.held = self.made.values().fold(Size::default(), |n, m| Size { values: n.values + m.holds.values, bytes: n.bytes + m.holds.bytes });
        self.count_at = self.held.values + self.held.values.clamp(MOST / 1024, MOST / 8);
        sum(self)
    }

    /// What stands beside the lists now, for `back`.
    pub(super) fn mark(&self) -> Beside {
        self.beside
    }

    /// Back to what stood at `mark`, and `made`: what else was read or made since then is gone.
    #[inline]
    pub(super) fn back(&mut self, mark: Beside, made: &R<Value>) {
        self.beside = mark;
        if let Ok(Value::Str(s)) = made {
            self.beside.size.bytes += s.len();
        }
    }

    pub(super) fn expanded(&self) -> usize {
        self.beside.expanded
    }

    /// The forms made since `expanded` was `since` are gone, and the text written into them.
    pub(super) fn expanded_gone(&mut self, since: usize) {
        self.beside.size.bytes -= self.beside.expanded - since;
        self.beside.expanded = since;
    }
}

impl Doc {
    #[inline]
    fn room(&mut self, more: Size, at: &Sexp) -> R<()> {
        if self.lists.has_room(more) { Ok(()) } else { self.room_counted(more, at) }
    }

    #[cold]
    fn room_counted(&mut self, more: Size, at: &Sexp) -> R<()> {
        self.ask_now(at)?;
        match self.lists.with(more) {
            Size { values, .. } if values > MOST => Err(self.err(at, format!("this load's lists would hold {values} values at once (limit {MOST})"))),
            Size { bytes, .. } if bytes > MOST_BYTES => Err(self.err(at, format!("this load would hold {bytes} bytes of text and records at once (limit {MOST_BYTES})"))),
            _ => Ok(()),
        }
    }

    /// A list of `n` values, or a text of `n` bytes, is as long as one may be.
    pub(super) fn no_longer(&self, n: usize, what: &str, at: &Sexp) -> R<()> {
        if n > LONGEST { Err(self.err(at, format!("{what} would produce {n} elements (limit 1e6)"))) } else { Ok(()) }
    }

    /// `n` more bytes of text held, until `Lists::back`.
    pub(super) fn text(&mut self, n: usize, at: &Sexp) -> R<()> {
        if n > 0 {
            self.room(Size { values: 0, bytes: n }, at)?;
            self.lists.beside.size.bytes += n;
            self.spend(n / 64, at)?;
        }
        Ok(())
    }

    /// `n` bytes of text written into the forms a `for` or a `let` makes.
    pub(super) fn text_expanded(&mut self, n: usize, at: &Sexp) -> R<()> {
        self.text(n, at)?;
        self.lists.beside.expanded += n;
        Ok(())
    }

    /// `e` worked out for a `for` or a `let`: a text it gives is held as long as the forms made of it.
    pub(super) fn eval_expanded(&mut self, e: &Sexp, env: &mut crate::Env) -> R<Value> {
        let mark = self.lists.mark();
        let made = self.eval(e, env);
        self.lists.back(mark, &made);
        self.lists.beside.expanded += made.as_ref().map_or(0, text);
        made
    }

    /// What `write` writes, to `put`, as far as `most` bytes and while this load's caller waits: whether that was all.
    fn write_out(&self, most: usize, at: &Sexp, put: &mut dyn FnMut(&str), write: impl FnOnce(&mut dyn fmt::Write) -> fmt::Result) -> R<bool> {
        let mut out = Bounded { put, left: most, until_asked: 0, cancel: self.canceller().map(|c| &**c), cancelled: false };
        let whole = write(&mut out).is_ok();
        if out.cancelled { Err(self.err(at, "cancelled")) } else { Ok(whole) }
    }

    fn too_long(&self, at: &Sexp) -> InkError {
        self.err(at, format!("this value written out is more than {MOST_BYTES} bytes of text"))
    }

    /// `e` as written, to be kept.
    pub(super) fn form_text(&mut self, e: &Sexp) -> R<String> {
        let mut out = String::new();
        if !self.write_out(MOST_BYTES, e, &mut |s| out.push_str(s), |w| write!(w, "{e}"))? {
            return Err(self.too_long(e));
        }
        self.text(out.len(), e)?;
        Ok(out)
    }

    /// `v` as an error says it, cut short where it is longer than anyone reads.
    pub(super) fn said_text(&self, v: &Value, at: &Sexp) -> R<String> {
        let mut out = String::new();
        if !self.write_out(10_000, at, &mut |s| out.push_str(s), |w| self.write_value(v, w))? {
            out.push_str(" ...");
        }
        Ok(out)
    }

    /// Equal values can carry different stated masses into the attributes of a cached part.
    pub(super) fn env_key(&self, env: &crate::Env, reads: &[ReadSet], at: &Sexp) -> R<u128> {
        let mut key = crate::graph::Fingerprint::default();
        for (i, read) in reads.iter().enumerate() {
            for source in read.as_deref().unwrap_or_default() {
                let (kind, index) = match source {
                    Read::Mass(k) => (0, *k as u64),
                    Read::ByBody(k) => (1, *k as u64),
                    Read::ProductMass(bits) => (2, *bits),
                    Read::Density => (3, 0),
                    Read::Material => (4, 0),
                    Read::Shape(k) => (5, *k as u64),
                    Read::SwapInput => (6, 0),
                    _ => continue,
                };
                key.word(i as u64).word(kind).word(index);
            }
        }
        if !self.write_out(MOST_BYTES, at, &mut |s| _ = key.raw(s.as_bytes()), |w| write!(w, "{env:?}"))? {
            return Err(self.too_long(at));
        }
        Ok(key.value())
    }

    /// `v` read from where it is kept, a copy.
    pub(super) fn text_read(&mut self, v: Value, at: &Sexp) -> R<Value> {
        self.text(text(&v), at)?;
        Ok(v)
    }

    /// `v` copied from where it is kept.
    pub(super) fn copy(&mut self, v: &Value, at: &Sexp) -> R<Value> {
        self.text(text(v), at)?;
        Ok(v.clone())
    }

    /// The text of `env`, copied for a function or a reader.
    pub(super) fn env_copied(&mut self, env: &[(String, Value)], at: &Sexp) -> R<()> {
        self.text(env.iter().map(|(_, v)| text(v)).sum(), at)
    }

    /// `n` values held by a call while it runs, until `returned`.
    pub(super) fn running(&mut self, n: usize, at: &Sexp) -> R<()> {
        self.room(Size { values: n, bytes: 0 }, at)?;
        self.lists.beside.size.values += n;
        Ok(())
    }

    pub(super) fn returned(&mut self, n: usize) {
        self.lists.beside.size.values -= n;
    }

    /// `n` values made one after another, their room taken before the first. Their text stays counted.
    pub(super) fn gather(&mut self, n: usize, at: &Sexp, mut item: impl FnMut(&mut Self, usize) -> R<Value>) -> R<Vec<Value>> {
        let before = self.lists.beside.size.values;
        self.running(n, at)?;
        let mut made = Vec::with_capacity(n);
        let r = (0..n).try_for_each(|i| {
            self.spend(1, at)?;
            made.push(item(self, i)?);
            Ok(())
        });
        self.lists.beside.size.values = before;
        r.map(|()| made)
    }

    /// The one way a model's list is made.
    pub(super) fn list_from(&mut self, n: usize, what: &str, at: &Sexp, item: impl FnMut(&mut Self, usize) -> R<Value>) -> R<Value> {
        self.no_longer(n, what, at)?;
        let mark = self.lists.mark();
        let made = self.gather(n, at, item);
        self.lists.beside = mark;
        self.counted(Value::list(made?), at)
    }

    /// `v` with `one` done to each value in it that is no list.
    pub(super) fn mapped(&mut self, v: &Value, what: &str, at: &Sexp, one: &mut dyn FnMut(&mut Self, &Value) -> Value) -> R<Value> {
        match v {
            Value::Vec(l) => self.list_from(l.len(), what, at, |d, i| d.mapped(&l[i], what, at, one)),
            Value::Str(_) => self.copy(v, at),
            _ => Ok(one(self, v)),
        }
    }

    /// `v` made, and what it holds that was not made by `list_from`, counted with what this load holds.
    pub(super) fn counted(&mut self, v: Value, at: &Sexp) -> R<Value> {
        self.count(&v, at)?;
        Ok(v)
    }

    /// How many values `v` holds written out, itself one, and how deep it goes.
    fn count(&mut self, v: &Value, at: &Sexp) -> R<(usize, usize)> {
        let key = match v {
            Value::Vec(l) => Arc::as_ptr(l) as usize,
            Value::Fn(Callable::Closure(c)) => Arc::as_ptr(c) as usize,
            Value::Relation(r) => Arc::as_ptr(r) as usize,
            Value::Data(d) => match d.root() {
                Some(root) => Arc::as_ptr(root) as usize,
                None => return Ok((1, 0)),
            },
            _ => return Ok((1, 0)),
        };
        if let Some(m) = self.lists.made.get(&key) {
            return Ok((m.written, m.depth));
        }
        let (mut holds, mut written, mut depth) = (Size { values: 1, bytes: 0 }, 1usize, 0);
        let it: Weak<dyn Any + Send + Sync> = match v {
            Value::Vec(l) => Arc::downgrade(l) as _,
            Value::Fn(Callable::Closure(c)) => {
                // A form in the body is shared with where it is written: only a bare word or text is copied.
                holds.bytes = if let SK::Str(s) | SK::Sym(s) = &c.body.k { s.len() } else { 0 };
                Arc::downgrade(c) as _
            }
            Value::Relation(r) => {
                holds.bytes = r.kind.len() + r.zone.as_ref().map_or(0, |(what, _)| what.len());
                Arc::downgrade(r) as _
            }
            Value::Data(d) => {
                let root = d.root().expect("only a record read whole has a key");
                (holds.bytes, depth) = json_size(root);
                // A file's record is held once, by what read it, however many ask for it.
                if self.json.values().any(|file| file.root().is_some_and(|r| Arc::ptr_eq(r, root))) {
                    holds.bytes = 0;
                }
                Arc::downgrade(root) as _
            }
            _ => unreachable!("only these have a key"),
        };
        let (list, named) = within(v);
        self.no_longer(list.len(), "this", at)?;
        self.spend(list.len(), at)?;
        for x in list.iter().chain(named.iter().map(|(_, x)| x)) {
            let (w, d) = if let Value::Field(..) = x { (1, 0) } else { self.count(x, at)? };
            (written, depth) = (written.saturating_add(w), depth.max(d + 1));
            holds.values += 1;
            holds.bytes += text(x);
        }
        if written > MOST {
            let hint = "a list that stands in it twice counts twice, and so does each list in that one";
            return Err(self.err_hint(at, format!("this {} holds {written} values written out (limit {MOST})", v.kind()), Some(hint.into())));
        }
        if depth > DEEPEST {
            return Err(self.err(at, format!("this {} nests more than {DEEPEST} deep", v.kind())));
        }
        self.room(holds, at)?;
        self.lists.held.values += holds.values;
        self.lists.held.bytes += holds.bytes;
        self.lists.made.insert(key, Made { it, holds, written, depth });
        Ok((written, depth))
    }

    /// A value of a record, as JSON, to be held.
    pub(super) fn json_copied(&mut self, v: &Value, at: &Sexp) -> R<()> {
        self.spend(1, at)?;
        self.text(if let Value::Data(d) = v { json_size(d.value()).0 } else { JSON + text(v) }, at)
    }
}
