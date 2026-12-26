//! What a load holds, written as bytes and read again by a later process (ink-lang's `warm`).
//!
//! A type's definition stands in `saved!`, so every field of it is kept, one added too. An `Arc` several
//! hold is written once and read back as one that several hold. What cannot be written (a plugin's running
//! solver) refuses, and nothing is kept.
//! The bytes are read only by a program of the same code (their key holds it), so nothing in them
//! says its type; what reads wrong (a file cut short) reads as `None`.

use crate::graph::Graph;
use rustc_hash::FxHashMap;
use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hash};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// What a load keeps on disk is made of these (`saved!`).
#[diagnostic::on_unimplemented(
    message = "`{Self}` is held by a loaded document, and does not say how it is kept on disk",
    label = "not saved",
    note = "put `ink_core::saved! {{ ... }}` round its definition: every field is then written, and read back, with a load",
    note = "where it cannot be read back (it runs, or is known by where it stands): `ink_core::saved!(never {Self});`"
)]
pub trait Save: Sized {
    fn save(&self, w: &mut Saver);
    fn load(r: &mut Loader) -> Option<Self>;
}

pub struct Saver {
    out: Vec<u8>,
    /// Each `Arc` written, by where it stands: its place among those of its type.
    shared: FxHashMap<usize, u32>,
    places: FxHashMap<TypeId, u32>,
    /// Long runs of bytes, each kept apart: read back beside the rest.
    pub blobs: Vec<Arc<[u8]>>,
    refused: Option<&'static str>,
    /// What the types that need more than their bytes read (ink-lang's `Registry`).
    pub with: &'static (dyn Any + Sync),
}

impl Saver {
    pub fn new(with: &'static (dyn Any + Sync)) -> Saver {
        Saver { out: Vec::new(), shared: FxHashMap::default(), places: FxHashMap::default(), blobs: Vec::new(), refused: None, with }
    }

    /// Nothing written here is to be read: `what` cannot be.
    pub fn refuse(&mut self, what: &'static str) {
        self.refused.get_or_insert(what);
    }

    pub fn done(&mut self) -> Result<Vec<u8>, &'static str> {
        self.refused.map_or(Ok(std::mem::take(&mut self.out)), Err)
    }

    pub fn raw(&mut self, bytes: &[u8]) {
        self.out.extend_from_slice(bytes);
    }

    pub fn bytes(&mut self, bytes: &[u8]) {
        bytes.len().save(self);
        self.raw(bytes);
    }

    /// The place of the `Arc` at this address among those of its type written.
    pub fn place(&self, at: usize) -> Option<u32> {
        self.shared.get(&at).copied()
    }

    /// `of` written by `write` where it was not yet, else its place.
    pub fn share<T: ?Sized + 'static>(&mut self, of: &Arc<T>, write: impl FnOnce(&T, &mut Saver)) {
        let at = Arc::as_ptr(of).cast::<()>() as usize;
        match self.place(at) {
            Some(i) => (i + 1).save(self),
            None => {
                0u32.save(self);
                write(of, self);
                let next = self.places.entry(TypeId::of::<T>()).or_default();
                self.shared.insert(at, *next);
                *next += 1;
            }
        }
    }
}

pub struct Loader<'a> {
    bytes: &'a [u8],
    /// Each `Arc` read, in its type's list (a `Vec<Arc<T>>`).
    shared: FxHashMap<TypeId, Box<dyn Any>>,
    graph: Result<Graph, Option<Box<dyn FnOnce() -> Option<Graph> + 'a>>>,
    blob: Box<dyn Fn(usize) -> Option<Arc<[u8]>> + 'a>,
    pub with: &'static (dyn Any + Sync),
}

impl<'a> Loader<'a> {
    pub fn new(bytes: &'a [u8], with: &'static (dyn Any + Sync)) -> Loader<'a> {
        Loader { bytes, shared: FxHashMap::default(), graph: Err(None), blob: Box::new(|_| None), with }
    }

    /// With the graph what it reads is over, asked for once, where something first needs it, and the `Saver`'s blobs.
    pub fn over(self, graph: impl FnOnce() -> Option<Graph> + 'a, blob: impl Fn(usize) -> Option<Arc<[u8]>> + 'a) -> Loader<'a> {
        Loader { graph: Err(Some(Box::new(graph))), blob: Box::new(blob), ..self }
    }

    pub fn blob(&self, i: usize) -> Option<Arc<[u8]>> {
        (self.blob)(i)
    }

    pub fn graph(&mut self) -> Option<&Graph> {
        if let Err(make) = &mut self.graph {
            self.graph = Ok(make.take()?()?);
        }
        self.graph.as_ref().ok()
    }

    /// The graph, where every byte was read.
    pub fn done(mut self) -> Option<Graph> {
        self.graph()?;
        if self.is_done() { self.graph.ok() } else { None }
    }

    pub fn is_done(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn raw(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.bytes.split_at_checked(n)?;
        self.bytes = rest;
        Some(head)
    }

    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = usize::load(self)?;
        self.raw(n)
    }

    /// How many of something follow, each at least a byte: no more room is taken for them than there are bytes.
    pub fn count(&mut self) -> Option<usize> {
        usize::load(self).filter(|&n| n <= self.bytes.len())
    }

    pub fn shared<T: ?Sized + 'static>(&self, place: u32) -> Option<&Arc<T>> {
        self.shared.get(&TypeId::of::<T>())?.downcast_ref::<Vec<Arc<T>>>()?.get(place as usize)
    }

    /// What `Saver::share` wrote.
    pub fn share<T: ?Sized + 'static>(&mut self, read: impl FnOnce(&mut Self) -> Option<Arc<T>>) -> Option<Arc<T>> {
        match u32::load(self)? {
            0 => {
                let made = read(self)?;
                let all = self.shared.entry(TypeId::of::<T>()).or_insert_with(|| Box::new(Vec::<Arc<T>>::new()));
                all.downcast_mut::<Vec<Arc<T>>>()?.push(made.clone());
                Some(made)
            }
            i => self.shared(i - 1).cloned(),
        }
    }
}

/// Put round a type's definition, it is saved: each of its fields, or its variants and theirs. One added is saved
/// with the rest. A field whose own type is not saved says so: put this round that type too, or `never` what cannot
/// be read back, and a document that holds one is loaded from the start each time. `to w; a, b` writes each.
#[macro_export]
macro_rules! saved {
    (to $w:expr; $($v:expr),* $(,)?) => {{
        let w: &mut $crate::save::Saver = $w;
        $($v.save(w);)*
    }};
    ($(#[$at:meta])* $vis:vis struct $t:ident { $($(#[$fat:meta])* $fvis:vis $f:ident : $ft:ty),* $(,)? }) => {
        $(#[$at])* $vis struct $t { $($(#[$fat])* $fvis $f: $ft),* }
        impl $crate::save::Save for $t {
            fn save(&self, w: &mut $crate::save::Saver) {
                $($crate::save::Save::save(&self.$f, w);)*
            }
            fn load(r: &mut $crate::save::Loader) -> Option<Self> {
                Some(Self { $($f: $crate::save::Save::load(r)?),* })
            }
        }
    };
    ($(#[$at:meta])* $vis:vis enum $t:ident {
        $($(#[$vat:meta])* $v:ident $(($($a:ty),* $(,)?))? $({$($(#[$bat:meta])* $b:ident : $bt:ty),* $(,)?})?),* $(,)?
    }) => {
        $(#[$at])* $vis enum $t { $($(#[$vat])* $v $(($($a),*))? $({$($(#[$bat])* $b: $bt),*})?),* }
        impl $crate::save::Save for $t {
            fn save(&self, w: &mut $crate::save::Saver) {
                #[allow(clippy::enum_variant_names)]
                enum Of { $($v),* }
                $($crate::saved!(@put self, w, Of::$v, $t::$v $(($($a),*))? $({$($b),*})?);)*
            }
            fn load(r: &mut $crate::save::Loader) -> Option<Self> {
                #[allow(clippy::enum_variant_names)]
                enum Of { $($v),* }
                let of = r.raw(1)?[0];
                $(if of == Of::$v as u8 {
                    return Some(Self::$v $(($(<$a as $crate::save::Save>::load(r)?),*))? $({$($b: $crate::save::Save::load(r)?),*})?);
                })*
                None
            }
        }
    };
    // A variant's number, then what it holds, where it is that one.
    (@put $s:expr, $w:expr, $n:expr, $t:ident::$v:ident) => {
        if let $t::$v = $s { $w.raw(&[$n as u8]); }
    };
    (@put $s:expr, $w:expr, $n:expr, $t:ident::$v:ident {$($b:ident),*}) => {
        if let $t::$v {$($b),*} = $s { $w.raw(&[$n as u8]); $($crate::save::Save::save($b, $w);)* }
    };
    (@put $s:expr, $w:expr, $n:expr, $t:ident::$v:ident ($a:ty)) => { $crate::saved!(@tuple $s, $w, $n, $t::$v (a)); };
    (@put $s:expr, $w:expr, $n:expr, $t:ident::$v:ident ($a:ty, $b:ty)) => { $crate::saved!(@tuple $s, $w, $n, $t::$v (a, b)); };
    (@put $s:expr, $w:expr, $n:expr, $t:ident::$v:ident ($a:ty, $b:ty, $c:ty)) => { $crate::saved!(@tuple $s, $w, $n, $t::$v (a, b, c)); };
    (@tuple $s:expr, $w:expr, $n:expr, $t:ident::$v:ident ($($a:ident),*)) => {
        if let $t::$v($($a),*) = $s { $w.raw(&[$n as u8]); $($crate::save::Save::save($a, $w);)* }
    };
    // What no load holds between its forms, or none that is kept may.
    (never $($t:ty),*) => {
        $(impl $crate::save::Save for $t {
            fn save(&self, w: &mut $crate::save::Saver) {
                w.refuse(stringify!($t));
            }
            fn load(_: &mut $crate::save::Loader) -> Option<Self> {
                None
            }
        })*
    };
}

/// `run` on several threads at once, until each returns. Not rayon's: a load can hold a lock its
/// workers wait on, or run on one.
pub fn threads<T: Send>(most: usize, run: impl Fn() -> T + Sync) -> Vec<T> {
    let n = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(most.max(1));
    std::thread::scope(|s| {
        let others: Vec<_> = (1..n).map(|_| s.spawn(&run)).collect();
        let mine = run();
        std::iter::once(mine).chain(others.into_iter().map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))).collect()
    })
}

macro_rules! whole {
    ($($t:ty),*) => {
        $(impl Save for $t {
            #[inline]
            fn save(&self, w: &mut Saver) {
                let mut n = *self as u64;
                while n >= 0x80 {
                    w.out.push(n as u8 | 0x80);
                    n >>= 7;
                }
                w.out.push(n as u8);
            }
            #[inline]
            fn load(r: &mut Loader) -> Option<$t> {
                let mut n = 0u64;
                for (i, &b) in r.bytes.iter().enumerate().take(10) {
                    n |= ((b & 0x7f) as u64) << (7 * i);
                    if b < 0x80 {
                        r.bytes = &r.bytes[i + 1..];
                        return n.try_into().ok();
                    }
                }
                None
            }
        })*
    };
}
whole!(u32, u64, usize);

macro_rules! as_bytes {
    ($($t:ty),*) => {
        $(impl Save for $t {
            fn save(&self, w: &mut Saver) {
                w.raw(&self.to_le_bytes());
            }
            fn load(r: &mut Loader) -> Option<$t> {
                Some(<$t>::from_le_bytes(r.raw(size_of::<$t>())?.try_into().ok()?))
            }
        })*
    };
}
as_bytes!(u8, i32, i64, u128, i128, f32, f64);

impl Save for bool {
    fn save(&self, w: &mut Saver) {
        w.raw(&[*self as u8]);
    }
    fn load(r: &mut Loader) -> Option<bool> {
        Some(r.raw(1)?[0] != 0)
    }
}

impl Save for char {
    fn save(&self, w: &mut Saver) {
        (*self as u32).save(w);
    }
    fn load(r: &mut Loader) -> Option<char> {
        char::from_u32(u32::load(r)?)
    }
}

impl Save for String {
    fn save(&self, w: &mut Saver) {
        w.bytes(self.as_bytes());
    }
    fn load(r: &mut Loader) -> Option<String> {
        Some(std::str::from_utf8(r.bytes()?).ok()?.to_owned())
    }
}

impl Save for PathBuf {
    fn save(&self, w: &mut Saver) {
        w.bytes(self.as_os_str().as_encoded_bytes());
        if self.to_str().is_none() {
            w.refuse("a path that is no text");
        }
    }
    fn load(r: &mut Loader) -> Option<PathBuf> {
        String::load(r).map(PathBuf::from)
    }
}

/// A name the program holds for good: each read is kept as long as it runs, once.
impl Save for &'static str {
    fn save(&self, w: &mut Saver) {
        w.bytes(self.as_bytes());
    }
    fn load(r: &mut Loader) -> Option<&'static str> {
        static NAMES: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
        let name = std::str::from_utf8(r.bytes()?).ok()?;
        let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        let names = names.get_or_insert_default();
        Some(names.get(name).copied().unwrap_or_else(|| {
            let name: &'static str = name.to_owned().leak();
            names.insert(name);
            name
        }))
    }
}

impl<T: Save> Save for Option<T> {
    fn save(&self, w: &mut Saver) {
        self.is_some().save(w);
        if let Some(v) = self {
            v.save(w);
        }
    }
    fn load(r: &mut Loader) -> Option<Self> {
        Some(if bool::load(r)? { Some(T::load(r)?) } else { None })
    }
}

impl<T: Save, E: Save> Save for Result<T, E> {
    fn save(&self, w: &mut Saver) {
        self.is_ok().save(w);
        match self {
            Ok(v) => v.save(w),
            Err(e) => e.save(w),
        }
    }
    fn load(r: &mut Loader) -> Option<Self> {
        Some(if bool::load(r)? { Ok(T::load(r)?) } else { Err(E::load(r)?) })
    }
}

impl<T: Save> Save for Box<T> {
    fn save(&self, w: &mut Saver) {
        (**self).save(w);
    }
    fn load(r: &mut Loader) -> Option<Self> {
        T::load(r).map(Box::new)
    }
}

fn save_all<T: Save>(all: &[T], w: &mut Saver) {
    all.len().save(w);
    all.iter().for_each(|x| x.save(w));
}

impl<T: Save> Save for Vec<T> {
    fn save(&self, w: &mut Saver) {
        save_all(self, w);
    }
    fn load(r: &mut Loader) -> Option<Self> {
        let n = r.count()?;
        let mut all = Vec::with_capacity(n);
        for _ in 0..n {
            all.push(T::load(r)?);
        }
        Some(all)
    }
}

impl<T: Save, const N: usize> Save for [T; N] {
    fn save(&self, w: &mut Saver) {
        self.iter().for_each(|x| x.save(w));
    }
    fn load(r: &mut Loader) -> Option<Self> {
        let mut all = Vec::with_capacity(N);
        for _ in 0..N {
            all.push(T::load(r)?);
        }
        all.try_into().ok()
    }
}

impl<K: Save + Eq + Hash, V: Save, S: BuildHasher + Default> Save for HashMap<K, V, S> {
    fn save(&self, w: &mut Saver) {
        self.len().save(w);
        for (k, v) in self {
            saved!(to w; k, v);
        }
    }
    fn load(r: &mut Loader) -> Option<Self> {
        let n = r.count()?;
        let mut all = HashMap::with_capacity_and_hasher(n, S::default());
        for _ in 0..n {
            all.insert(K::load(r)?, V::load(r)?);
        }
        Some(all)
    }
}

impl<K: Save + Eq + Hash, S: BuildHasher + Default> Save for HashSet<K, S> {
    fn save(&self, w: &mut Saver) {
        self.len().save(w);
        self.iter().for_each(|k| k.save(w));
    }
    fn load(r: &mut Loader) -> Option<Self> {
        let n = r.count()?;
        let mut all = HashSet::with_capacity_and_hasher(n, S::default());
        for _ in 0..n {
            all.insert(K::load(r)?);
        }
        Some(all)
    }
}

macro_rules! tuples {
    ($(($($t:ident $i:tt),*))*) => {
        $(impl<$($t: Save),*> Save for ($($t,)*) {
            fn save(&self, w: &mut Saver) {
                $(self.$i.save(w);)*
            }
            fn load(r: &mut Loader) -> Option<Self> {
                Some(($($t::load(r)?,)*))
            }
        })*
    };
}
tuples! { (A 0, B 1) (A 0, B 1, C 2) (A 0, B 1, C 2, D 3) (A 0, B 1, C 2, D 3, E 4) }

impl<T: Save> Save for std::ops::Range<T> {
    fn save(&self, w: &mut Saver) {
        saved!(to w; self.start, self.end);
    }
    fn load(r: &mut Loader) -> Option<Self> {
        Some(T::load(r)?..T::load(r)?)
    }
}

impl<T: Save> Save for RefCell<T> {
    fn save(&self, w: &mut Saver) {
        self.borrow().save(w);
    }
    fn load(r: &mut Loader) -> Option<Self> {
        T::load(r).map(RefCell::new)
    }
}

impl<T: Save + Copy> Save for Cell<T> {
    fn save(&self, w: &mut Saver) {
        self.get().save(w);
    }
    fn load(r: &mut Loader) -> Option<Self> {
        T::load(r).map(Cell::new)
    }
}

impl<T: Save + 'static> Save for Arc<T> {
    fn save(&self, w: &mut Saver) {
        w.share(self, T::save);
    }
    fn load(r: &mut Loader) -> Option<Self> {
        r.share(|r| T::load(r).map(Arc::new))
    }
}

/// An empty one is written out each time: all of them may stand at one address, whatever they are of.
impl<T: Save + 'static> Save for Arc<[T]> {
    fn save(&self, w: &mut Saver) {
        self.is_empty().save(w);
        if !self.is_empty() {
            w.share(self, save_all);
        }
    }
    fn load(r: &mut Loader) -> Option<Self> {
        if bool::load(r)? { Some(Arc::new([])) } else { r.share(|r| Vec::load(r).map(Arc::from)) }
    }
}

impl Save for Arc<str> {
    fn save(&self, w: &mut Saver) {
        self.is_empty().save(w);
        if !self.is_empty() {
            w.share(self, |s, w| w.bytes(s.as_bytes()));
        }
    }
    fn load(r: &mut Loader) -> Option<Self> {
        if bool::load(r)? { Some(Arc::from("")) } else { r.share(|r| Some(Arc::from(std::str::from_utf8(r.bytes()?).ok()?))) }
    }
}

/// What only its maker can read back.
impl Save for Arc<dyn Any + Send + Sync> {
    fn save(&self, w: &mut Saver) {
        w.refuse("a value of a plugin's own");
    }
    fn load(_: &mut Loader) -> Option<Self> {
        None
    }
}

// Known by where it stands: read back, it would be another.
saved!(never crate::grid::Source);

#[cfg(test)]
mod tests {
    use super::*;

    fn back<T: Save>(v: &T) -> Option<T> {
        let mut w = Saver::new(&());
        v.save(&mut w);
        let bytes = w.done().unwrap();
        let mut r = Loader::new(&bytes, &());
        let v = T::load(&mut r)?;
        assert!(r.is_done());
        // Cut short anywhere, it reads as nothing.
        for n in 0..bytes.len() {
            assert!(T::load(&mut Loader::new(&bytes[..n], &())).is_none(), "{n} of {} bytes", bytes.len());
        }
        Some(v)
    }

    #[test]
    fn what_is_written_is_read_back_and_what_was_shared_is_shared() {
        let (word, list): (Arc<str>, Arc<[String]>) = ("a word".into(), vec!["x".to_string(), String::new()].into());
        let v = (vec![word.clone(), "".into(), word.clone()], (list.clone(), list), (u32::MAX, u64::MAX, -0.0f64), (i128::MIN, 'µ', Some(false)));
        let b = back(&v).unwrap();
        assert_eq!(b, v);
        assert!(b.2.2.is_sign_negative());
        assert!(Arc::ptr_eq(&b.0[0], &b.0[2]) && Arc::ptr_eq(&b.1.0, &b.1.1));
        let map: FxHashMap<u32, Option<&'static str>> = (0..300).map(|i| (i * i, (i % 3 == 0).then_some("three"))).collect();
        assert_eq!(back(&map).unwrap(), map);
        let nothing: (Arc<str>, Arc<[u32]>) = ("".into(), Arc::new([]));
        assert_eq!(back(&nothing).unwrap(), nothing);
    }

    #[test]
    fn what_cannot_be_written_is_refused() {
        struct Running;
        saved!(never Running);
        let mut w = Saver::new(&());
        (vec![1u32], Some(Running)).save(&mut w);
        assert_eq!(w.done(), Err("Running"));
    }
}
