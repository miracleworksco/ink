//! The model as it was last opened, kept on disk: what the language and the bodies' bounds came to, by
//! the files it all came from. A model opened again with every one of them unchanged is drawn from this
//! at once, while it is loaded behind the picture (`Opened::checking`); its fits are where every fit is
//! (`cache`), by their keys.
//!
//! What it rests on is what a live reload watches: each file read, by its bytes and its real path, and
//! each looked for and absent; with what decides where imports are found (`imports_rest_on`), what the open was asked
//! (`Options`), and this build of Ink, which also says how the file is laid out: there is none to migrate.
use super::cache::{self, BodyCache, Key, Keyed};
use super::*;
use crate::compiled::{Changing, Step};
use crate::paint::Paint;
use crate::shapes::Part;
use crate::train::{At, Seg, Train, Trains};
use cache::codec::{OPEN, Reader, decode_paint, encode_paint};
use std::path::PathBuf;

/// What is deflated at a time, so that as many threads read it as there are.
const CHUNK: usize = 1 << 22;

fn deflated(body: &[u8]) -> Vec<Bytes> {
    use rayon::prelude::*;
    use std::io::Write;
    let one = |chunk: &[u8]| {
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        Bytes(z.write_all(chunk).and_then(|()| z.finish()).expect("written to memory"))
    };
    body.par_chunks(CHUNK).map(one).collect()
}

fn inflated(chunks: &[Bytes]) -> Option<Vec<u8>> {
    use rayon::prelude::*;
    use std::io::Read;
    let one = |chunk: &Bytes| {
        let mut out = Vec::new();
        flate2::read::DeflateDecoder::new(&chunk.0[..]).take(CHUNK as u64 + 1).read_to_end(&mut out).ok()?;
        (out.len() <= CHUNK).then_some(out)
    };
    Some(chunks.par_iter().map(one).collect::<Option<Vec<_>>>()?.concat())
}

/// The models kept, and their bytes together: the oldest used goes first.
const MOST: usize = 64;
const BYTES: u64 = 512 << 20;

/// A value as it is kept: written, and read back only whole.
trait Pack: Sized {
    fn put(&self, out: &mut Vec<u8>);
    fn get(r: &mut Reader) -> Option<Self>;
}

macro_rules! plain {
    ($($t:ty),*) => {$(impl Pack for $t {
        fn put(&self, out: &mut Vec<u8>) {
            out.extend_from_slice(&self.to_le_bytes());
        }
        fn get(r: &mut Reader) -> Option<Self> {
            Some(<$t>::from_le_bytes(r.take(size_of::<$t>())?.try_into().ok()?))
        }
    })*};
}
plain!(u8, u32, i32, u64, u128, f32, f64);

macro_rules! fields {
    ($t:ident { $($f:ident),* $(,)? }) => {
        impl Pack for $t {
            fn put(&self, out: &mut Vec<u8>) {
                let $t { $($f),* } = self;
                $($f.put(out);)*
            }
            fn get(r: &mut Reader) -> Option<Self> {
                $(let $f = Pack::get(r)?;)*
                Some($t { $($f),* })
            }
        }
    };
}

impl Pack for usize {
    fn put(&self, out: &mut Vec<u8>) {
        (*self as u64).put(out);
    }
    fn get(r: &mut Reader) -> Option<Self> {
        usize::try_from(u64::get(r)?).ok()
    }
}

impl Pack for bool {
    fn put(&self, out: &mut Vec<u8>) {
        out.push(*self as u8);
    }
    fn get(r: &mut Reader) -> Option<Self> {
        Some(r.take(1)?[0] != 0)
    }
}

impl Pack for String {
    fn put(&self, out: &mut Vec<u8>) {
        self.len().put(out);
        out.extend_from_slice(self.as_bytes());
    }
    fn get(r: &mut Reader) -> Option<Self> {
        let n = usize::get(r)?;
        String::from_utf8(r.take(n)?.to_vec()).ok()
    }
}

impl Pack for PathBuf {
    fn put(&self, out: &mut Vec<u8>) {
        self.as_os_str().as_encoded_bytes().to_vec().put(out);
    }
    fn get(r: &mut Reader) -> Option<Self> {
        let bytes = Vec::<u8>::get(r)?;
        #[cfg(unix)]
        return Some(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes).into());
        #[cfg(not(unix))]
        String::from_utf8(bytes).ok().map(PathBuf::from)
    }
}

impl<T: Pack> Pack for Option<T> {
    fn put(&self, out: &mut Vec<u8>) {
        self.is_some().put(out);
        self.iter().for_each(|v| v.put(out));
    }
    fn get(r: &mut Reader) -> Option<Self> {
        if bool::get(r)? { T::get(r).map(Some) } else { Some(None) }
    }
}

/// Bytes in one piece, not one by one.
struct Bytes(Vec<u8>);

impl Pack for Bytes {
    fn put(&self, out: &mut Vec<u8>) {
        self.0.len().put(out);
        out.extend_from_slice(&self.0);
    }
    fn get(r: &mut Reader) -> Option<Self> {
        let n = usize::get(r)?;
        r.take(n).map(|b| Bytes(b.to_vec()))
    }
}

impl<T: Pack> Pack for Vec<T> {
    fn put(&self, out: &mut Vec<u8>) {
        self.len().put(out);
        self.iter().for_each(|v| v.put(out));
    }
    fn get(r: &mut Reader) -> Option<Self> {
        (0..usize::get(r)?).map(|_| T::get(r)).collect()
    }
}

impl<T: Pack + Copy + Default, const N: usize> Pack for [T; N] {
    fn put(&self, out: &mut Vec<u8>) {
        self.iter().for_each(|v| v.put(out));
    }
    fn get(r: &mut Reader) -> Option<Self> {
        let mut out = [T::default(); N];
        for v in &mut out {
            *v = T::get(r)?;
        }
        Some(out)
    }
}

macro_rules! tuples {
    ($(($($t:ident $i:tt),*)),*) => {$(impl<$($t: Pack),*> Pack for ($($t,)*) {
        fn put(&self, out: &mut Vec<u8>) {
            $(self.$i.put(out);)*
        }
        fn get(r: &mut Reader) -> Option<Self> {
            Some(($($t::get(r)?,)*))
        }
    })*};
}
tuples!((A 0, B 1), (A 0, B 1, C 2), (A 0, B 1, C 2, D 3));

fields!(Part { body, name, lo, hi, formula, paint, own, named, windows, sets });
fields!(CatalogPart { mpn, manufacturer, name, supplier });
fields!(Product { id, placed, catalog, undrawn });
fields!(BodyInfo { name, def_key, material, density_kg_m3, catalog, frames });
fields!(Train { first, segs, stretch, closed, members });
fields!(Trains { trains, frames });

impl Pack for Seg {
    fn put(&self, out: &mut Vec<u8>) {
        match *self {
            Seg::Line => None,
            Seg::Arc { r, rho, way } => Some((r, rho, way)),
        }
        .put(out);
    }
    fn get(r: &mut Reader) -> Option<Self> {
        Some(Option::get(r)?.map_or(Seg::Line, |(r, rho, way)| Seg::Arc { r, rho, way }))
    }
}

impl Pack for At {
    fn put(&self, out: &mut Vec<u8>) {
        match *self {
            At::Material { u, chord } => (true, (u, chord)).put(out),
            At::Cover { seg, k, n, size } => (false, (seg, k, n, size)).put(out),
        }
    }
    fn get(r: &mut Reader) -> Option<Self> {
        Some(if bool::get(r)? {
            let (u, chord) = Pack::get(r)?;
            At::Material { u, chord }
        } else {
            let (seg, k, n, size) = Pack::get(r)?;
            At::Cover { seg, k, n, size }
        })
    }
}

/// The table as the motion cache writes it, and what is placed along paths in it, which that cache leaves out.
impl Pack for Table {
    fn put(&self, out: &mut Vec<u8>) {
        Bytes(cache::codec::encode_motion(&cache::Motion { table: self.clone(), off: Default::default() })).put(out);
        self.trains.put(out);
    }
    fn get(r: &mut Reader) -> Option<Self> {
        let table = cache::codec::decode_motion(&Bytes::get(r)?.0)?.table;
        Some(Table { trains: Arc::new(Pack::get(r)?), ..table })
    }
}

/// A number in as few bytes as hold it, seven bits to each: a step mostly reads one just before it.
fn put_small(mut n: u32, out: &mut Vec<u8>) {
    while n > 0x7f {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn get_small(r: &mut Reader) -> Option<u32> {
    let mut n = 0u32;
    for shift in (0..35).step_by(7) {
        let b = r.take(1)?[0];
        n |= u32::from(b & 0x7f).checked_shl(shift)?;
        if b < 0x80 {
            return Some(n);
        }
    }
    None
}

/// A formula, most of what is kept of a model that has any: each step's kind, how far back each step it reads is, and
/// its number where it has one.
impl Pack for Changing {
    fn put(&self, out: &mut Vec<u8>) {
        let code = self.given();
        code.len().put(out);
        for (i, s) in code.iter().enumerate() {
            let numbered = s.v.to_bits() != 0;
            let reads = [s.a, s.b, s.c].iter().rposition(|&x| x != 0).map_or(0, |k| k + 1);
            out.push(s.op as u8);
            out.push(reads as u8 | (numbered as u8) << 2);
            [s.a, s.b, s.c][..reads].iter().for_each(|&x| put_small((i as u32).wrapping_sub(x), out));
            if numbered {
                s.v.put(out);
            }
        }
    }
    fn get(r: &mut Reader) -> Option<Self> {
        let n = usize::get(r)?;
        let mut code = Vec::new();
        for i in 0..n {
            let [op, how] = *r.take(2)? else { return None };
            let mut at = [0; 3];
            for x in at.get_mut(..(how & 3) as usize)? {
                *x = (i as u32).wrapping_sub(get_small(r)?);
            }
            code.push(Step { op: op.into(), a: at[0], b: at[1], c: at[2], v: if how & 4 != 0 { f64::get(r)? } else { 0.0 } });
        }
        Changing::read(code, Default::default()).ok()
    }
}

impl Pack for Paint {
    fn put(&self, out: &mut Vec<u8>) {
        self.f.put(out);
        self.roots.put(out);
        encode_paint(&self.cells).unwrap_or_default().put(out);
    }
    fn get(r: &mut Reader) -> Option<Self> {
        let (f, roots, cells) = <(Changing, [i32; 6], Vec<u8>)>::get(r)?;
        Some(Paint { f, roots, cells: decode_paint(&cells)? })
    }
}

impl Pack for DocumentStudy {
    fn put(&self, out: &mut Vec<u8>) {
        self.name.put(out);
        self.kind.to_string().put(out);
    }
    fn get(r: &mut Reader) -> Option<Self> {
        let (name, kind) = <(String, String)>::get(r)?;
        Some(DocumentStudy { name, kind: STUDY_KINDS.into_iter().find(|k| *k == kind)? })
    }
}

/// What else than its files an open of `path` with `o` rests on.
fn place(path: &Path, o: &Options) -> Option<Key> {
    // (Every option by name: a new one is to be thought of here. Those let go say when and in what order a model
    // is fitted, which is all the same once it is.)
    let Options {
        grid,
        windows_per_s,
        most_windows,
        own,
        within,
        boxes,
        motion_seconds,
        seconds,
        fit,
        fit_grid,
        web_share,
        fit_mm,
        fit_seconds: _,
        stand_ins: _,
        fit_in_background: _,
        save_fit_seconds: _,
        pieces,
        target,
        params,
        sweep,
        eye: _,
    } = o;
    // (What a slider asks changes with every step of it: only a file as it is written is kept.)
    if !params.is_empty() || sweep.is_some() || !fit || *web_share || std::env::var_os("INK_NO_CACHE").is_some() {
        return None;
    }
    let real = path.canonicalize().ok()?;
    let mut h = Keyed::new("ink-open-kept");
    h.u64(cache::build()).bytes(path.as_os_str().as_encoded_bytes()).bytes(real.as_os_str().as_encoded_bytes());
    let rests = ink::lang::imports_rest_on(&real);
    h.u64(rests as u64).u64((rests >> 64) as u64);
    // (Where a relative path leads from here is asked of each file, with its real path: see `unchanged`.)
    if let Some(root) = import_root_of(&real) {
        h.bytes(root.as_os_str().as_encoded_bytes());
    }
    h.bytes(target.as_deref().unwrap_or_default().as_bytes()).u64(target.is_some() as u64);
    h.f64s(&[*grid, *windows_per_s, *within, *motion_seconds, *seconds, *fit_grid, fit_mm.unwrap_or(f64::NAN)]);
    h.u64(*most_windows as u64).u64(*own as u64).u64(*boxes as u64).u64(*pieces as u64);
    Some(h.done())
}

fn file_of(dir: &Path, k: &Key) -> PathBuf {
    let hex: String = k.iter().map(|b| format!("{b:02x}")).collect();
    dir.join(format!("{hex}.open"))
}

/// Each file it came from, once, with its bytes' key and its real path (none: looked for, and absent).
type Rests = Vec<(PathBuf, Option<(u128, PathBuf)>)>;

fn unchanged(rests: &Rests) -> bool {
    use rayon::prelude::*;
    rests.par_iter().all(|(p, was)| match was {
        Some((key, real)) => p.canonicalize().is_ok_and(|r| r == *real) && ink::lang::read_file(p).is_ok_and(|b| ink::lang::Doc::content_key(&b) == *key),
        None => std::fs::metadata(p).is_err(),
    })
}

/// A model kept, or found just as it was kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keeping {
    /// Kept now, or not worth keeping.
    New,
    /// What was kept of it already is what it came to again.
    Same,
}

/// `opened` kept for the next open of `path`, where nothing of it is still to be fitted.
pub(super) fn keep(path: &Path, o: &Options, cache: &BodyCache, opened: &Opened) -> Keeping {
    let done = opened.guessed == 0 && opened.fit.pending == 0 && opened.fit.rough.is_empty() && opened.fit.unfit.is_empty();
    let read = opened.load_s + opened.boxes_s;
    let (Some(dir), true) = (cache.kept_dir(), done && read >= cache.worth && opened.shapes.grids.is_empty()) else { return Keeping::New };
    let Some(key) = place(path, o) else { return Keeping::New };
    let mut rests: Rests = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (p, k) in opened.file_keys.iter().filter(|(p, _)| seen.insert(p.clone())) {
        let was = match k {
            Some(k) => match p.canonicalize() {
                Ok(real) => Some((*k, real)),
                Err(_) => return Keeping::New,
            },
            None => None,
        };
        rests.push((p.clone(), was));
    }
    let mut body = Vec::new();
    pack(opened, &mut body);
    let mut out = Vec::new();
    rests.put(&mut out);
    deflated(&body).put(&mut out);
    let file = file_of(&dir, &key);
    if std::fs::read(&file).is_ok_and(|was| OPEN.body(&key, &was) == Some(&out)) {
        return Keeping::Same;
    }
    let whole = [&OPEN.magic[..], &OPEN.checksum(&key, &out), &out].concat();
    // Written whole under a name of its own, then renamed in place.
    let tmp = file.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&tmp, &whole).and_then(|()| std::fs::rename(&tmp, &file)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    prune(&dir);
    Keeping::New
}

/// The oldest used dropped past `MOST` models or `BYTES`; those of another build go so.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut all: Vec<_> = entries.flatten().filter_map(|e| e.metadata().ok().map(|m| (m.modified().ok(), m.len(), e.path()))).collect();
    all.sort_by_key(|e| std::cmp::Reverse(e.0));
    let mut bytes = 0;
    for (i, (_, len, path)) in all.iter().enumerate() {
        bytes += len;
        if i > 0 && (i >= MOST || bytes > BYTES) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The model kept of `path`, if every file it came from is as it was and every fit is still kept.
pub(super) fn open(path: &Path, o: &Options, cache: &BodyCache) -> Option<Opened> {
    let began = Instant::now();
    let key = place(path, o)?;
    let file = file_of(&cache.kept_dir()?, &key);
    let raw = std::fs::read(&file).ok()?;
    let mut r = Reader(OPEN.body(&key, &raw)?);
    let rests = Rests::get(&mut r)?;
    // (Their metadata before their bytes, as a load takes it.)
    let file_keys: Vec<_> = rests.iter().map(|(p, was)| (p.clone(), was.as_ref().map(|(k, _)| *k))).collect();
    let files = rests.iter().map(|(p, _)| (p.clone(), std::fs::metadata(p).ok())).collect();
    if !unchanged(&rests) {
        return None;
    }
    let body = inflated(&Vec::get(&mut r).filter(|_| r.0.is_empty())?)?;
    let mut r = Reader(&body);
    let generation = cache.begin_in(Layers::of(path));
    let mut opened = unpack(&mut r, cache, generation).filter(|_| r.0.is_empty())?;
    (opened.files, opened.file_keys, opened.checking) = (files, file_keys, true);
    opened.load_s = began.elapsed().as_secs_f64();
    if let Ok(f) = std::fs::File::options().append(true).open(&file) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
    Some(opened)
}

/// Everything of an open but its files, its times, and its fits, by whose keys they are found.
fn pack(x: &Opened, out: &mut Vec<u8>) {
    (x.dump.lo, x.dump.hi, x.dump.cell).put(out);
    cache::codec::write_pod_vec(out, &x.dump.bodies);
    cache::codec::write_pod_vec(out, &x.dump.instances);
    x.fit_keys.put(out);
    (x.shapes.t0, x.shapes.t1).put(out);
    x.shapes.parts.put(out);
    x.cut_variants.put(out);
    x.looks.put(out);
    x.finishes.iter().map(|f| (f.grain, f.axis, f.steep, f.glow)).collect::<Vec<_>>().put(out);
    (x.labels.clone(), x.placed_on.clone(), x.products.clone(), x.undrawn.clone()).put(out);
    x.piece_of.put(out);
    x.body_info.put(out);
    x.motion.put(out);
    (x.motion_off, x.what.clone(), x.left_out.clone(), x.windowed.clone()).put(out);
    (x.notes.clone(), x.box_mm, x.sources).put(out);
    (x.studies.clone(), x.document_studies.clone()).put(out);
    (x.keys.bodies.clone(), x.keys.rest).put(out);
    (x.fit.bodies, x.fit.boxes, x.fit.refused, x.fit.mm).put(out);
}

fn unpack(r: &mut Reader, cache: &BodyCache, generation: u64) -> Option<Opened> {
    let (lo, hi, cell) = Pack::get(r)?;
    let dump = Dump { lo, hi, cell, bodies: r.pod_vec()?, instances: r.pod_vec()?, ..Dump::default() };
    let fit_keys: Vec<Option<Key>> = Pack::get(r)?;
    // (Each key read once: a scene knows bodies that share a fit by its being one object.)
    let fits = fit_pass::kept_all(&fit_keys, |k| cache.fitted(k, generation));
    let fitted: Vec<Option<Arc<Fitted>>> = fit_keys.iter().map(|k| k.as_ref().map_or(Some(None), |k| fits[k].clone().map(Some))).collect::<Option<_>>()?;
    let ((t0, t1), parts) = (Pack::get(r)?, Pack::get(r)?);
    let shapes = Shapes { t0, t1, parts, grids: Default::default() };
    let (cut_variants, looks): (_, Vec<[f32; 6]>) = (Pack::get(r)?, Pack::get(r)?);
    let finishes = Vec::<(u32, u32, u32, f32)>::get(r)?.into_iter().map(|(grain, axis, steep, glow)| looks::Finish { grain, axis, steep, glow }).collect();
    let (labels, placed_on, products, undrawn): (Vec<String>, _, _, _) = Pack::get(r)?;
    let piece_of: Vec<Option<u32>> = Pack::get(r)?;
    let body_info: Vec<BodyInfo> = Pack::get(r)?;
    let motion: Option<Table> = Pack::get(r)?;
    let (motion_off, what, left_out, windowed) = Pack::get(r)?;
    let (notes, box_mm, sources) = Pack::get(r)?;
    let (studies, document_studies) = Pack::get(r)?;
    let (bodies, rest) = Pack::get(r)?;
    let (n, boxes, refused, mm) = Pack::get(r)?;
    let reused = fitted.iter().flatten().count();
    let fit = FitInfo { bodies: n, boxes, refused, mm, cache: cache::Counts { reused, made: 0 }, ..FitInfo::default() };
    let sound = fitted.len() == dump.bodies.len()
        && dump.instances.iter().all(|i| (i.body as usize) < dump.bodies.len())
        && looks.len() == dump.bodies.len()
        && body_info.len() == dump.bodies.len()
        && labels.len() == dump.instances.len()
        && piece_of.len() == dump.instances.len();
    sound.then(|| Opened {
        gpu_cache: cache.gpu_cache(&fitted, &fit_keys),
        dump,
        fitted,
        fit_keys,
        shapes,
        cut_variants,
        looks,
        finishes,
        labels,
        piece_of,
        placed_on,
        products,
        undrawn,
        body_info,
        motion_kept: motion.is_some(),
        motion,
        what,
        left_out,
        windowed,
        motion_off,
        notes,
        box_mm,
        load_s: 0.0,
        boxes_s: 0.0,
        motion_s: 0.0,
        fit,
        files: Vec::new(),
        file_keys: Vec::new(),
        sources,
        studies,
        document_studies,
        keys: cache::BodyKeys { bodies, rest },
        checking: true,
        guessed: 0,
        kept: Keeping::New,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A design folder of its own: `main.ink`, and what it imports.
    fn design(name: &str) -> (PathBuf, PathBuf, BodyCache) {
        let dir = std::env::temp_dir().join(format!("ink-kept-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        let write = |f: &str, text: &str| std::fs::write(dir.join(f), text).unwrap();
        write(
            "lib/peg.ink",
            "(import \"std\")\n(def look (read-json \"look.json\"))\n(body peg (shape (cylinder-z (get look \"r\") 9)) (attr color (select x (vec 0.8 0.1 0.1) (vec 0.1 0.1 0.8))) (attr material \"abs\") (attr grain \"brushed\") (frame top (at (move 0 0 4.5))))\n",
        );
        write("lib/look.json", "{\"r\": 2.5}");
        // A part that turns, one whose shape reads t (marched from its formula), a bought one, and a belt on its wheels.
        write(
            "main.ink",
            "(import \"std\")\n(t-span 0s 1s)\n(import \"lib/peg.ink\" as p)\n(body swells (shape (sphere (+ 3 (* 1.0 (sin (* 3rad/s t)))))) (attr color (vec 0.2 0.6 0.3)))\n\
             (def s (* 6 (/ t 1s)))\n(fn wheel (n) (subtract (extrude-z (gt-pulley-teeth-2d n 2 0) -3.5 3.5) (cylinder-z 2.5 10)))\n\
             (body p24 (shape (wheel 24)))\n(body p60 (shape (wheel 60)))\n(body drum (shape (subtract (cylinder-z 8 7) (cylinder-z 2.5 10))))\n\
             (assembly root (instance still p.peg) (instance turns p.peg (at (move 12 0 0)) (turn z (* 90deg/s t))) (instance swells swells (at (move 0 14 0)))\n\
             (instance a p24 (at) (turn z (* (/ 180 pi) (/ s (sync-pitch-r 2 24))))) (instance b p60 (at (move 47 0 0))) (instance i drum (at (move 17 12.472988 0)))\n\
             (drive belt (timing-belt gt2-2mm 6) (pulley a 24) (pulley b 60) (idler i 8) (teeth 92) (advance s)))\n",
        );
        let cache = BodyCache::with_disk(dir.join("cache").join("fit-v2"));
        (dir.join("main.ink"), dir, cache)
    }

    fn options() -> Options {
        Options { grid: 60.0, fit_grid: 60.0, fit_seconds: 0.0, pieces: true, ..Options::default() }
    }

    fn opened(path: &Path, cache: &BodyCache) -> Opened {
        open_cached(path, &options(), Some(cache)).unwrap()
    }

    /// Everything of a scene that is drawn, to the bit.
    fn drawn(x: Opened) -> impl PartialEq + std::fmt::Debug {
        let words = (x.labels.clone(), x.body_info.clone(), x.windowed.clone(), x.what.clone(), x.notes.clone());
        let (s, t, m) = x.scene().unwrap();
        let bits = |v: &[f32]| v.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        let moving = s
            .moving
            .as_ref()
            .map(|m| m.parts.iter().map(|p| (p.name.clone(), p.formula.code.clone(), p.own.iter().map(|o| o.code.clone()).collect::<Vec<_>>())).collect::<Vec<_>>());
        let table = m.map(|m| (m.times, m.base, m.group_xf.to_vec(), m.trains));
        (words, (s.tree, s.meta, bits(&s.surf), s.xf, s.inst_body, s.boxes), (t.irec, t.looks, t.roots, t.clear_instances), moving, table)
    }

    #[test]
    fn a_model_opened_again_is_drawn_as_it_was_left() {
        let (path, dir, cache) = design("again");
        let first = opened(&path, &cache);
        assert_eq!((first.kept, first.checking), (Keeping::New, false));
        assert!(first.motion.as_ref().is_some_and(|m| !m.trains.trains.is_empty()) && !first.shapes.parts.is_empty());
        // Another process: nothing in memory.
        let next = BodyCache::with_disk(dir.join("cache").join("fit-v2"));
        let kept = open_kept(&path, &options(), &next).expect("nothing changed");
        assert!(kept.checking && kept.sources == first.sources && kept.keys == first.keys && kept.file_keys.len() > 3);
        assert_eq!(drawn(kept), drawn(first));
        // The load behind it finds it the same, and is itself never the picture kept.
        let again = opened(&path, &next);
        assert_eq!((again.kept, again.checking), (Keeping::Same, false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bodies_of_one_shape_share_its_one_fit() {
        // A scene draws a fit once by which object it is, and has the formula of its refused boxes from the first body.
        let (path, dir, cache) = design("shared");
        let copies: String =
            (0..24).map(|i| format!("(body b{i} (shape (sphere 3)) (attr color (vec 0.{i:02} 0.5 0.5)))\n(instance i{i} b{i} (at (move {} 0 0)))\n", 9 * i)).collect();
        let (bodies, placed): (Vec<_>, Vec<_>) = copies.lines().partition(|l| l.starts_with("(body"));
        std::fs::write(&path, format!("(import \"std\")\n{}\n(assembly root {})\n", bodies.join("\n"), placed.join(" "))).unwrap();
        opened(&path, &cache);
        let fits = |x: Opened| x.fitted.iter().flatten().map(|f| Arc::as_ptr(f) as usize).collect::<std::collections::HashSet<_>>().len();
        for _ in 0..8 {
            let next = BodyCache::with_disk(dir.join("cache").join("fit-v2"));
            let kept = open_kept(&path, &options(), &next).unwrap();
            assert_eq!((kept.fitted.len(), fits(kept)), (24, 1));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_kept_is_shown_of_a_model_that_would_open_otherwise() {
        let (path, dir, cache) = design("traps");
        opened(&path, &cache);
        let kept = |o: &Options| open_kept(&path, o, &cache).is_some();
        assert!(kept(&options()));
        let file = |f: &str| dir.join(f);
        // A file it read, however deep, by its bytes and not its time.
        for f in ["main.ink", "lib/peg.ink", "lib/look.json"] {
            let was = std::fs::read(file(f)).unwrap();
            std::fs::write(file(f), [&was[..], b" "].concat()).unwrap();
            assert!(!kept(&options()), "{f} edited");
            std::fs::write(file(f), &was).unwrap();
            assert!(kept(&options()), "{f} written as it was");
            std::fs::rename(file(f), file("away")).unwrap();
            assert!(!kept(&options()), "{f} gone");
            std::fs::rename(file("away"), file(f)).unwrap();
        }
        // One it looked for, and did not find: a family's table beside its import would name parts there.
        std::fs::write(file("lib/families.json"), "{}").unwrap();
        assert!(!kept(&options()), "a table where there was none");
        std::fs::remove_file(file("lib/families.json")).unwrap();
        // The same bytes by another road: what they name beside them is read elsewhere.
        #[cfg(unix)]
        {
            std::fs::create_dir(file("other")).unwrap();
            std::fs::rename(file("lib/peg.ink"), file("other/peg.ink")).unwrap();
            std::os::unix::fs::symlink(file("other/peg.ink"), file("lib/peg.ink")).unwrap();
            assert!(!kept(&options()), "a link where there was a file");
            std::fs::remove_file(file("lib/peg.ink")).unwrap();
            std::fs::rename(file("other/peg.ink"), file("lib/peg.ink")).unwrap();
        }
        // Another question of the same files.
        assert!(!kept(&Options { target: Some("root/still".into()), ..options() }));
        assert!(!kept(&Options { params: vec![("d".into(), Given::from(1.0))], ..options() }));
        assert!(!kept(&Options { fit_grid: 70.0, ..options() }));
        assert!(!kept(&Options { pieces: false, ..options() }));
        assert!(kept(&options()));
        // Its fits gone, or half a file of it.
        let fits = dir.join("cache").join("fit-v2");
        std::fs::rename(&fits, file("fits")).unwrap();
        assert!(open_kept(&path, &options(), &BodyCache::with_disk(fits.clone())).is_none());
        std::fs::rename(file("fits"), &fits).unwrap();
        let of = std::fs::read_dir(dir.join("cache").join("open")).unwrap().next().unwrap().unwrap().path();
        let whole = std::fs::read(&of).unwrap();
        for n in [0, 9, whole.len() / 2, whole.len() - 1] {
            std::fs::write(&of, &whole[..n]).unwrap();
            assert!(!kept(&options()), "{n} bytes of {}", whole.len());
        }
        for at in [9, whole.len() / 3, whole.len() - 1] {
            let mut worn = whole.clone();
            worn[at] ^= 4;
            std::fs::write(&of, worn).unwrap();
            assert!(!kept(&options()), "a bit of byte {at} turned");
        }
        std::fs::write(&of, &whole).unwrap();
        assert!(kept(&options()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_oldest_kept_go_first() {
        let dir = std::env::temp_dir().join(format!("ink-kept-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = |i: u64| std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + i);
        for i in 0..MOST as u64 + 5 {
            let f = std::fs::File::create(dir.join(format!("{i}.open"))).unwrap();
            f.set_modified(at(i)).unwrap();
        }
        prune(&dir);
        assert!(!dir.join("4.open").exists() && dir.join("5.open").exists() && std::fs::read_dir(&dir).unwrap().count() == MOST);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
