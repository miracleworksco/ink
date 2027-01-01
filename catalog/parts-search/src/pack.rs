//! The catalog as bytes (`Catalog::pack`), read back in place (`Catalog::unpack`): ink-parts keeps
//! it on disk between processes. Each part's search data is its record's bytes as they lie
//! (record.rs), the index's too; a part's summary is the pieces of text it joins, each kept once,
//! joined only when the part is shown.
//!
//! MAGIC, LAYOUT, then the texts (their count, where each ends, the texts), the index's four runs
//! of bytes (each its length, then it), then the parts (their count, where each ends, the parts).
//! A part: its path, its record's family and its family file (each 0, or 1 and the text), its
//! product rank, its flags, its summary's pieces (their count, then each's place in the texts),
//! then its record. Numbers are u32, little-endian; a text, its length then its bytes.
use crate::part::{Head, Part};
use crate::query::Catalog;
use crate::record::{At, Bytes, Data, Index, put_n, put_str};
#[cfg(feature = "par")]
use rayon::prelude::*;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, OnceLock};

const MAGIC: &[u8; 8] = b"inkpack\0";
/// The layout above: changed, a pack another layout wrote reads as none.
const LAYOUT: u32 = 2;

/// FxHash: keys here are a catalog's own words, not an adversary's.
#[derive(Default)]
pub(crate) struct Fx(u64);

impl Hasher for Fx {
    fn write(&mut self, bytes: &[u8]) {
        for c in bytes.chunks(8) {
            let mut w = [0u8; 8];
            w[..c.len()].copy_from_slice(c);
            self.0 = (self.0.rotate_left(5) ^ u64::from_le_bytes(w)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

pub(crate) type Fast = BuildHasherDefault<Fx>;

/// A pack read back, which its parts and index read in place.
pub(crate) struct Pack {
    pub(crate) bytes: Vec<u8>,
    /// Where the texts' ends are, how many there are, and where the texts start.
    texts: (usize, usize, usize),
}

/// The u32 at byte `at` of `b`; 0 past its end.
fn u32_at(b: &[u8], at: usize) -> usize {
    at.checked_add(4).and_then(|end| b.get(at..end)).map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]) as usize)
}

impl Pack {
    /// Where text `i` is in the pack. Each text ends at or after the last, within the texts and at
    /// a whole character (`unpack`).
    fn span(&self, i: usize) -> Option<(usize, usize)> {
        let (ends, n, start) = self.texts;
        (i < n).then_some(())?;
        let end = |i: usize| start.checked_add(u32_at(&self.bytes, ends.checked_add(i.checked_mul(4)?)?));
        Some((if i == 0 { start } else { end(i - 1)? }, end(i)?))
    }

    fn text(&self, i: usize) -> &str {
        let (a, b) = self.span(i).unwrap_or_default();
        self.bytes.get(a..b).and_then(|t| std::str::from_utf8(t).ok()).unwrap_or_default()
    }

    /// The `n` texts whose places are at `at`, joined.
    pub(crate) fn joined(&self, at: usize, n: usize) -> String {
        (0..n).map(|k| k.checked_mul(4).and_then(|o| at.checked_add(o)).map_or("", |at| self.text(u32_at(&self.bytes, at)))).collect()
    }
}

#[derive(Default)]
struct Table<'a> {
    ids: HashMap<&'a str, u32, Fast>,
    all: Vec<&'a str>,
}

impl<'a> Table<'a> {
    fn id(&mut self, s: &'a str) -> u32 {
        let Table { ids, all } = self;
        let next = all.len() as u32;
        *ids.entry(s).or_insert_with(|| {
            all.push(s);
            next
        })
    }
}

const ACCESSORY: u8 = 1;
const DOWNSTREAM: u8 = 2;
const UNBRANDED: u8 = 4;
const HELD: u8 = 8;
/// Cap on a single part's expanded JSON summary (stops repeated-piece zip bombs in `unpack`).
const MAX_HEAD_BYTES: usize = 1 << 20;

fn valid_head(s: &str) -> bool {
    s.len() <= MAX_HEAD_BYTES && serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(s).is_ok()
}

impl Catalog {
    /// None where a pack would pass 4 GiB, past what its u32 places say.
    pub fn pack(&self) -> Option<Vec<u8>> {
        each!(self.parts).all(|p| valid_head(p.head())).then_some(())?;
        let mut texts = Table::default();
        // Keep only the small text IDs until the table is written. Write the
        // records straight into the pack, filling in each end as we go.
        let heads: Vec<Vec<u32>> = self.parts.iter().map(|p| p.head.pieces().into_iter().map(|x| texts.id(x)).collect()).collect();
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&LAYOUT.to_le_bytes());
        put_n(&mut out, texts.all.len());
        let mut end = 0;
        for t in &texts.all {
            end += t.len();
            put_n(&mut out, end);
        }
        texts.all.iter().for_each(|t| out.extend_from_slice(t.as_bytes()));
        for run in [&self.words.text, &self.words.ends, &self.words.has_ends, &self.words.has] {
            put_n(&mut out, run.get().len());
            out.extend_from_slice(run.get());
        }
        put_n(&mut out, self.parts.len());
        let mut end_at = out.len();
        let start = end_at.checked_add(self.parts.len().checked_mul(4)?)?;
        out.resize(start, 0);
        for (p, head) in self.parts.iter().zip(heads) {
            let r = &mut out;
            put_str(r, &p.rel);
            for o in [&p.record_family, &p.family_template] {
                r.push(o.is_some().into());
                o.iter().for_each(|s| put_str(r, s));
            }
            put_n(r, p.product_rank);
            let flags = [(p.is_accessory, ACCESSORY), (p.is_downstream, DOWNSTREAM), (p.is_unbranded_variant, UNBRANDED), (p.held, HELD)];
            r.push(flags.iter().filter(|(on, _)| *on).map(|(_, f)| f).sum());
            put_n(r, head.len());
            head.iter().for_each(|x| r.extend_from_slice(&x.to_le_bytes()));
            r.extend_from_slice(p.data.bytes());
            let end = u32::try_from(r.len() - start).ok()?;
            r[end_at..end_at + 4].copy_from_slice(&end.to_le_bytes());
            end_at += 4;
        }
        // Each place and count is within the pack: it fits a u32 if the pack does.
        (u32::try_from(out.len()).is_ok()).then_some(out)
    }

    /// A pack's catalog, as `Catalog::new` made it of the parts packed; none if `bytes` is not
    /// a whole pack of this layout, each of its places and texts where and as it says.
    pub fn unpack(bytes: Vec<u8>) -> Option<Catalog> {
        Catalog::opened(bytes, true)
    }

    /// `unpack`, of bytes known to be ones `pack` made (it packs no summary that does not parse):
    /// each summary's text is not parsed again.
    pub fn unpack_known(bytes: Vec<u8>) -> Option<Catalog> {
        Catalog::opened(bytes, false)
    }

    fn opened(bytes: Vec<u8>, heads: bool) -> Option<Catalog> {
        let mut r = At { b: &bytes, at: 0 };
        (r.take(8)? == MAGIC && r.take(4)? == LAYOUT.to_le_bytes()).then_some(())?;
        let n_texts = r.n()?;
        let text_ends = r.at;
        let ends = spans(r.take(n_texts.checked_mul(4)?)?)?;
        let text_at = r.at;
        let texts = std::str::from_utf8(r.take(ends.last().map_or(0, |e| e.1))?).ok()?;
        ends.iter().all(|&(_, end)| texts.is_char_boundary(end)).then_some(())?;
        let mut runs = [(0, 0); 4];
        for run in &mut runs {
            let n = r.n()?;
            let start = r.at;
            r.take(n)?;
            *run = (start, r.at);
        }
        let n_parts = r.n()?;
        let parts = spans(r.take(n_parts.checked_mul(4)?)?)?;
        let part_at = r.at;
        r.take(parts.last().map_or(0, |e| e.1))?;
        (r.at == bytes.len()).then_some(())?;
        let read: Vec<Read> = {
            #[cfg(feature = "par")]
            {
                use rayon::prelude::*;
                parts.par_iter().map_init(String::new, |buf, &(x, y)| read(&bytes[..part_at + y], part_at + x, texts, &ends, heads, buf)).collect::<Option<_>>()?
            }
            #[cfg(not(feature = "par"))]
            {
                let mut buf = String::new();
                parts.iter().map(|&(x, y)| read(&bytes[..part_at + y], part_at + x, texts, &ends, heads, &mut buf)).collect::<Option<_>>()?
            }
        };
        let pack = Arc::new(Pack { bytes, texts: (text_ends, n_texts, text_at) });
        let run = |(x, y): (usize, usize)| Bytes::Packed(pack.clone(), x, y);
        let words = Index { text: run(runs[0]), ends: run(runs[1]), has_ends: run(runs[2]), has: run(runs[3]) };
        words.whole(n_parts).then_some(())?;
        // Made in turn: a part each core made would share the pack's count between cores.
        let parts = read.into_iter().enumerate().map(|(index, r)| Part {
            rel: r.rel,
            data: Data(Bytes::Packed(pack.clone(), r.record, r.end)),
            head: Head::Packed(pack.clone(), r.pieces, r.n, OnceLock::new()),
            product_rank: r.product_rank,
            record_family: r.record_family,
            is_accessory: r.flags & ACCESSORY != 0,
            is_downstream: r.flags & DOWNSTREAM != 0,
            is_unbranded_variant: r.flags & UNBRANDED != 0,
            family_template: r.family_template,
            held: r.flags & HELD != 0,
            index,
        });
        Some(Catalog { parts: parts.collect(), words })
    }
}

/// Where each of a run of things starts and ends, of where each ends (u32s): none unless each
/// ends at or after the last.
fn spans(ends: &[u8]) -> Option<Vec<(usize, usize)>> {
    let mut start = 0;
    ends.as_chunks::<4>()
        .0
        .iter()
        .map(|e| {
            let end = u32::from_le_bytes(*e) as usize;
            (end >= start).then(|| (std::mem::replace(&mut start, end), end))
        })
        .collect()
}

/// A part as a pack has it, up to its place in it.
struct Read {
    rel: String,
    record_family: Option<String>,
    family_template: Option<String>,
    product_rank: usize,
    flags: u8,
    /// Where its summary's pieces' places are, and how many.
    pieces: usize,
    n: usize,
    /// Where its record starts and ends.
    record: usize,
    end: usize,
}

fn read(b: &[u8], start: usize, texts: &str, ends: &[(usize, usize)], heads: bool, buf: &mut String) -> Option<Read> {
    let mut r = At { b, at: start };
    let rel = r.str()?.to_string();
    let mut text = || match r.u8()? {
        0 => Some(None),
        1 => Some(Some(r.str()?.to_string())),
        _ => None,
    };
    let (record_family, family_template) = (text()?, text()?);
    let (product_rank, flags, n) = (r.n()?, r.u8()?, r.n()?);
    let pieces = r.at;
    let raw_pieces = r.take(n.checked_mul(4)?)?;
    let mut expanded = 0usize;
    for chunk in raw_pieces.as_chunks::<4>().0 {
        let id = u32::from_le_bytes(*chunk) as usize;
        let &(a, z) = ends.get(id)?;
        expanded = expanded.checked_add(z - a)?;
        if expanded > MAX_HEAD_BYTES {
            return None;
        }
    }
    if heads {
        buf.clear();
        buf.reserve(expanded);
        for chunk in raw_pieces.as_chunks::<4>().0 {
            let id = u32::from_le_bytes(*chunk) as usize;
            let (a, z) = ends[id];
            buf.push_str(&texts[a..z]);
        }
        valid_head(buf).then_some(())?;
    }
    Data::whole(&b[r.at..]).then_some(())?;
    Some(Read { rel, record_family, family_template, product_rank, flags, pieces, n, record: r.at, end: b.len() })
}
