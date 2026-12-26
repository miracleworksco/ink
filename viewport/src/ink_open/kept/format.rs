//! What a kept model is on disk (`kept`): every value of it, by its name and its type, in the order written.
//!
//! No number says which layout this is, to be forgotten when it changes. A file is found by `meaning`, which holds this
//! text and the codecs' (cache/codec.rs), and each value is read here by a type written here: a field that is added,
//! renamed or of another type does not compile until this text says so, and then the files of before are not found.
use crate::compiled::{self, Changing, Step};
use crate::ink_open::cache::codec::{Reader, decode_motion, decode_paint, encode_motion, encode_paint};
use crate::ink_open::cache::{self, Key, Keyed, Motion};
use crate::ink_open::*;
use crate::lit::looks::Finish;
use crate::paint::{Cells, Paint};
use crate::scene::Instance;
use crate::shapes::Part;
use crate::strands::Hanging;
use crate::train::{At, Seg, Train, Trains};
use std::path::PathBuf;

use super::Hangs;

/// What a file kept has to have been written by for this build to read it as it was meant: this text and the codecs',
/// and what the numbers in it stand for. Every build with the same reads the others' files.
pub(super) fn meaning() -> Key {
    let steps = format!("{:?} {:?} {}", compiled::UNARY, compiled::BINARY, compiled::GRID);
    Keyed::new("ink-open-kept")
        .bytes(include_bytes!("format.rs"))
        .bytes(include_bytes!("../cache/codec.rs"))
        .bytes(steps.as_bytes())
        .bytes(FORMULA_VERSION.as_bytes())
        .bytes(format!("{:?}", looks::GRAINS).as_bytes())
        .bytes(FIT_VERSION.as_bytes())
        .bytes(refine::TIME_SLOPES)
        .u64(crate::strands::PIECES as u64)
        .done()
}

/// What is deflated at a time, so that as many threads read it as there are.
const CHUNK: usize = 1 << 22;

pub(super) fn deflated(body: &[u8]) -> Vec<Bytes> {
    use rayon::prelude::*;
    use std::io::Write;
    let one = |chunk: &[u8]| {
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        Bytes(z.write_all(chunk).and_then(|()| z.finish()).expect("written to memory"))
    };
    body.par_chunks(CHUNK).map(one).collect()
}

/// (None too where `stop` is set first.)
pub(super) fn inflated(chunks: &[Bytes], stop: &AtomicBool) -> Option<Vec<u8>> {
    use rayon::prelude::*;
    use std::io::Read;
    let one = |chunk: &Bytes| {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let mut out = Vec::new();
        flate2::read::DeflateDecoder::new(&chunk.0[..]).take(CHUNK as u64 + 1).read_to_end(&mut out).ok()?;
        (out.len() <= CHUNK).then_some(out)
    };
    Some(chunks.par_iter().map(one).collect::<Option<Vec<_>>>()?.concat())
}

/// A value as it is kept: written, and read back only whole.
pub(super) trait Pack: Sized {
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
    ($t:ident { $($f:ident: $is:ty),* $(,)? }) => {
        impl Pack for $t {
            fn put(&self, out: &mut Vec<u8>) {
                let $t { $($f),* } = self;
                $($f.put(out);)*
            }
            fn get(r: &mut Reader) -> Option<Self> {
                $(let $f = <$is>::get(r)?;)*
                Some($t { $($f),* })
            }
        }
    };
}

/// Each fitted body's fit: its key, the digest its packed words are kept by, and its boxes.
pub(super) type Fits = Vec<Option<([u8; 32], [u8; 32], u32)>>;

/// Each file it came from, once, with its bytes' key and its real path (none: looked for, and absent).
pub(super) type Rests = Vec<(PathBuf, Option<(u128, PathBuf)>)>;

/// A file kept.
pub(super) struct Kept {
    pub rests: Rests,
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    pub cell: f32,
    pub bodies: Vec<Body>,
    pub instances: Vec<Instance>,
    pub fits: Fits,
    pub hangs: Option<Hangs>,
    /// Its motion was followed no farther than there was time for.
    pub cut: bool,
    /// The rest of it (`pack`), deflated: the packed words of its bodies are read by the above while that is inflated.
    pub rest: Vec<Bytes>,
}

fields!(Kept {
    rests: Vec<(PathBuf, Option<(u128, PathBuf)>)>,
    lo: [f32; 3],
    hi: [f32; 3],
    cell: f32,
    bodies: Vec<Body>,
    instances: Vec<Instance>,
    fits: Vec<Option<([u8; 32], [u8; 32], u32)>>,
    hangs: Option<Hangs>,
    cut: bool,
    rest: Vec<Bytes>,
});
fields!(Hangs { hung: Vec<Hanging>, said: Vec<String>, found: bool });
fields!(Hanging { first: usize, on: Option<[String; 2]>, radius: f32, times: Vec<f64>, at: Vec<[f32; 3]> });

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
pub(super) struct Bytes(Vec<u8>);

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

impl<T: Pack + Default, const N: usize> Pack for [T; N] {
    fn put(&self, out: &mut Vec<u8>) {
        self.iter().for_each(|v| v.put(out));
    }
    fn get(r: &mut Reader) -> Option<Self> {
        let mut out = std::array::from_fn(|_| T::default());
        for v in &mut out {
            *v = T::get(r)?;
        }
        Some(out)
    }
}

/// Values each kept with its length, to be read side by side (`get_apart`).
fn put_apart<T: Pack>(values: &[T], out: &mut Vec<u8>) {
    values.len().put(out);
    for v in values {
        let at = out.len();
        0u64.put(out);
        v.put(out);
        let n = (out.len() - at - 8) as u64;
        out[at..at + 8].copy_from_slice(&n.to_le_bytes());
    }
}

fn get_apart<T: Pack + Send>(r: &mut Reader) -> Option<Vec<T>> {
    use rayon::prelude::*;
    let each = (0..usize::get(r)?)
        .map(|_| {
            let n = usize::get(r)?;
            r.take(n)
        })
        .collect::<Option<Vec<&[u8]>>>()?;
    let one = |bytes: &&[u8]| {
        let mut r = Reader(bytes);
        T::get(&mut r).filter(|_| r.0.is_empty())
    };
    each.par_iter().with_max_len(1).map(one).collect()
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

fields!(Part {
    body: u32,
    name: String,
    lo: [f32; 3],
    hi: [f32; 3],
    formula: Changing,
    paint: Option<Paint>,
    own: Vec<Changing>,
    named: Vec<Vec<u32>>,
    windows: Vec<Vec<([f32; 3], [f32; 3], f32, u32)>>,
    sets: Vec<Vec<u32>>,
});
fields!(CatalogPart { mpn: Option<String>, manufacturer: Option<String>, name: Option<String>, supplier: Option<String> });
fields!(Product { id: String, placed: Option<String>, catalog: CatalogPart, undrawn: Vec<String>, uneven: bool });
fields!(BodyInfo { name: String, def_key: String, material: Option<String>, density_kg_m3: Option<f64>, catalog: Option<CatalogPart>, frames: Vec<String>, guess: Option<String> });
fields!(Train { first: usize, segs: Vec<Seg>, stretch: Vec<f64>, closed: bool, members: Vec<(usize, At)> });
fields!(Trains { trains: Vec<Train>, frames: usize });
fields!(Finish { grain: u32, axis: u32, steep: u32, glow: f32 });
fields!(Body { start: u32, count: u32, full: u32, lo: [f32; 3], hi: [f32; 3] });
fields!(Instance { body: u32, xf: [f32; 12] });

impl Pack for Seg {
    fn put(&self, out: &mut Vec<u8>) {
        match *self {
            Seg::Line => None,
            Seg::Arc { r, rho, way } => Some((r, rho, way)),
        }
        .put(out);
    }
    fn get(r: &mut Reader) -> Option<Self> {
        Some(Option::<(f64, f64, f64)>::get(r)?.map_or(Seg::Line, |(r, rho, way)| Seg::Arc { r, rho, way }))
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
            let (u, chord) = <(f64, Option<f64>)>::get(r)?;
            At::Material { u, chord }
        } else {
            let (seg, k, n, size) = <(usize, usize, usize, f64)>::get(r)?;
            At::Cover { seg, k, n, size }
        })
    }
}

/// The table as the motion cache writes it, and what is placed along paths in it, which that cache leaves out.
impl Pack for Table {
    fn put(&self, out: &mut Vec<u8>) {
        Bytes(encode_motion(&Motion { table: self.clone(), off: Default::default() })).put(out);
        self.trains.put(out);
    }
    fn get(r: &mut Reader) -> Option<Self> {
        let table = decode_motion(&Bytes::get(r)?.0)?.table;
        Some(Table { trains: Arc::new(Trains::get(r)?), ..table })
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

// Parts keep their own formulas. Their paint trees follow separately, once per shared tree,
// so the interpreter still emits just one copy of each tree's programs after a reopen.
impl Pack for Paint {
    fn put(&self, out: &mut Vec<u8>) {
        self.f.put(out);
        self.roots.put(out);
    }
    fn get(r: &mut Reader) -> Option<Self> {
        let (f, roots) = <(Changing, [i32; 6])>::get(r)?;
        Some(Paint { f, roots, cells: None })
    }
}

impl Pack for Arc<Cells> {
    fn put(&self, out: &mut Vec<u8>) {
        Bytes(encode_paint(&Some(self.clone())).unwrap_or_default()).put(out);
    }
    fn get(r: &mut Reader) -> Option<Self> {
        let len = usize::get(r)?;
        decode_paint(r.take(len)?)?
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

/// Everything of an open but its files, its times, its bodies' boxes and places, and its fits, by whose keys they are found.
pub(super) fn pack(x: &Opened, out: &mut Vec<u8>) {
    (x.shapes.t0, x.shapes.t1).put(out);
    put_apart(&x.shapes.parts, out);
    let mut trees = Vec::new();
    let mut shared = std::collections::HashMap::new();
    let mut indices = Vec::new();
    for p in x.shapes.parts.iter().filter_map(|p| p.paint.as_ref()) {
        let index = p.cells.as_ref().map(|cells| {
            *shared.entry(Arc::as_ptr(cells)).or_insert_with(|| {
                trees.push(cells.clone());
                trees.len() - 1
            })
        });
        indices.push(index);
    }
    put_apart(&trees, out);
    for index in indices {
        index.put(out);
    }
    x.cut_variants.put(out);
    x.looks.put(out);
    x.finishes.put(out);
    (x.labels.clone(), x.placed_on.clone(), x.products.clone(), x.undrawn.clone()).put(out);
    x.piece_of.put(out);
    x.body_info.put(out);
    x.motion.put(out);
    (x.motion_off, x.what.clone(), x.left_out.clone(), x.windowed.clone()).put(out);
    (x.notes.clone(), x.said.clone(), x.box_mm, x.sources).put(out);
    (x.studies.clone(), x.document_studies.clone(), x.live_params.clone()).put(out);
    (x.keys.bodies.clone(), x.keys.rest).put(out);
    (x.fit.bodies, x.fit.boxes, x.fit.refused, x.fit.mm).put(out);
}

/// (Its bodies and their fits are `open`'s to add.)
pub(super) fn unpack(r: &mut Reader) -> Option<Opened> {
    let (t0, t1) = <(f64, f64)>::get(r)?;
    let mut parts = get_apart::<Part>(r)?;
    let trees = get_apart::<Arc<Cells>>(r)?;
    for paint in parts.iter_mut().filter_map(|p| p.paint.as_mut()) {
        if let Some(i) = Option::<usize>::get(r)? {
            paint.cells = Some(trees.get(i)?.clone());
        }
    }
    let shapes = Shapes { t0, t1, parts, grids: Default::default() };
    let cut_variants = Vec::<u32>::get(r)?;
    let looks = Vec::<[f32; 6]>::get(r)?;
    let finishes = Vec::<Finish>::get(r)?;
    let (labels, placed_on, products, undrawn) = <(Vec<String>, Vec<Vec<String>>, Vec<Option<Product>>, Vec<String>)>::get(r)?;
    let piece_of = Vec::<Option<u32>>::get(r)?;
    let body_info = Vec::<BodyInfo>::get(r)?;
    let motion = Option::<Table>::get(r)?;
    let (motion_off, what, left_out, windowed) = <((f64, usize), String, Vec<String>, Vec<String>)>::get(r)?;
    let (notes, said, box_mm, sources) = <(Vec<String>, Vec<String>, f64, u128)>::get(r)?;
    let (studies, document_studies, live_params) = <(Vec<String>, Vec<DocumentStudy>, Vec<String>)>::get(r)?;
    let (bodies, rest) = <(Vec<Option<([u8; 32], bool)>>, Option<[u8; 32]>)>::get(r)?;
    let (n, boxes, refused, mm) = <(usize, usize, usize, f64)>::get(r)?;
    let fit = FitInfo { bodies: n, boxes, refused, mm, ..FitInfo::default() };
    Some(Opened {
        gpu_cache: None,
        ready: None,
        dump: Dump::default(),
        fitted: Vec::new(),
        fit_keys: Vec::new(),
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
        motion_cut: false,
        settings: None,
        motion,
        what,
        left_out,
        windowed,
        motion_off,
        notes,
        said,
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
        older: false,
        guessed: 0,
        laying: 0,
        kept: Keeping::New,
        strands: None,
        hung: Default::default(),
        hangs: None,
        live_params,
    })
}
