//! A cached solution's long arrays, each one base64 string of its values' bits: read back as
//! decimal text, a truss's four grids (3.4 GB of JSON) took 6 s of a warm claim's 29 parsing
//! numbers and 4 s inflating them. Bits round-trip exactly, and the text is half as long.

use crate::cells::SimCell;
use crate::laminate::Laminate;
use rayon::prelude::*;
use serde::de::{Error, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A value of fixed width, written as its little-endian bytes.
pub(crate) trait Bits: Sized + Send {
    const N: usize;
    fn put(&self, out: &mut Vec<u8>);
    fn get(b: &[u8]) -> Self;
}

macro_rules! bits {
    ($($t:ty),*) => {$(
        impl Bits for $t {
            const N: usize = std::mem::size_of::<$t>();
            fn put(&self, out: &mut Vec<u8>) {
                out.extend_from_slice(&self.to_le_bytes());
            }
            fn get(b: &[u8]) -> Self {
                <$t>::from_le_bytes(b.try_into().expect("width"))
            }
        }
    )*};
}
bits!(f64, u64, i64, u32, u16, u8);

impl Bits for bool {
    const N: usize = 1;
    fn put(&self, out: &mut Vec<u8>) {
        out.push(u8::from(*self));
    }
    fn get(b: &[u8]) -> Self {
        b[0] != 0
    }
}

impl<T: Bits, const K: usize> Bits for [T; K] {
    const N: usize = K * T::N;
    fn put(&self, out: &mut Vec<u8>) {
        self.iter().for_each(|v| v.put(out));
    }
    fn get(b: &[u8]) -> Self {
        std::array::from_fn(|k| T::get(&b[k * T::N..(k + 1) * T::N]))
    }
}

impl<A: Bits, B: Bits> Bits for (A, B) {
    const N: usize = A::N + B::N;
    fn put(&self, out: &mut Vec<u8>) {
        self.0.put(out);
        self.1.put(out);
    }
    fn get(b: &[u8]) -> Self {
        (A::get(&b[..A::N]), B::get(&b[A::N..]))
    }
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

thread_local! {
    static ALONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `write` with this thread packing what it writes by itself, asking rayon for nothing. For a
/// thread a rayon worker may wait on (`solve::settle::kept`'s, beside a solve on the pool's own
/// threads): what it asked of the pool, the workers waiting on it would never run.
pub(crate) fn alone<R>(write: impl FnOnce() -> R) -> R {
    ALONE.set(true);
    let out = write();
    ALONE.set(false);
    out
}

fn encode(bytes: &[u8]) -> String {
    let group = |c: &[u8], out: &mut [u8]| {
        let w = c.iter().enumerate().fold(0u32, |w, (k, &v)| w | (u32::from(v) << (16 - 8 * k)));
        out.iter_mut().enumerate().for_each(|(k, o)| *o = ALPHABET[(w >> (18 - 6 * k) & 63) as usize]);
    };
    let (whole, tail) = bytes.as_chunks::<3>();
    let mut out = vec![0u8; whole.len() * 4 + if tail.is_empty() { 0 } else { tail.len() + 1 }];
    let (body, end) = out.as_chunks_mut::<4>();
    if ALONE.get() {
        body.iter_mut().zip(whole).for_each(|(o, c)| group(c, o));
    } else {
        body.par_chunks_mut(RUN).zip(whole.par_chunks(RUN)).for_each(|(o, b)| o.iter_mut().zip(b).for_each(|(o, c)| group(c, o)));
    }
    group(tail, end);
    String::from_utf8(out).expect("base64 is ascii")
}

/// Groups stand alone, so a long array is read and written in parallel runs of this many.
const RUN: usize = 1 << 14;

fn decode(text: &[u8]) -> Option<Vec<u8>> {
    const BAD: u8 = 255;
    const INVERSE: [u8; 256] = {
        let mut t = [BAD; 256];
        let mut i = 0;
        while i < 64 {
            t[ALPHABET[i] as usize] = i as u8;
            i += 1;
        }
        t
    };
    // Bytes from up to four characters, false where one is not of the alphabet.
    let group = |c: &[u8], out: &mut [u8]| -> bool {
        let mut w = 0u32;
        for (k, &ch) in c.iter().enumerate() {
            let v = INVERSE[ch as usize];
            if v == BAD {
                return false;
            }
            w |= u32::from(v) << (18 - 6 * k);
        }
        out.copy_from_slice(&w.to_be_bytes()[1..c.len()]);
        true
    };
    let (whole, tail) = text.as_chunks::<4>();
    if tail.len() == 1 {
        return None;
    }
    let mut out = vec![0u8; whole.len() * 3 + tail.len().saturating_sub(1)];
    let (body, end) = out.as_chunks_mut::<3>();
    let ok = body.par_chunks_mut(RUN).zip(whole.par_chunks(RUN)).all(|(o, t)| o.iter_mut().zip(t).all(|(o, c)| group(c, o)));
    (ok && (tail.is_empty() || group(tail, end))).then_some(out)
}

fn to_text<T: Bits>(v: &[T]) -> String {
    let mut bytes = Vec::with_capacity(v.len() * T::N);
    v.iter().for_each(|x| x.put(&mut bytes));
    encode(&bytes)
}

fn from_text<T: Bits, E: Error>(text: &[u8]) -> Result<Vec<T>, E> {
    let bytes = decode(text).ok_or_else(|| E::custom("not base64"))?;
    if !bytes.len().is_multiple_of(T::N) {
        return Err(E::custom("a packed array's length is not a whole number of values"));
    }
    Ok(bytes.par_chunks_exact(T::N).map(T::get).collect())
}

/// `#[serde(with = "packed::vec")]`.
pub(crate) mod vec {
    use super::*;

    pub(crate) fn serialize<T: Bits, S: Serializer>(v: &[T], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&to_text(v))
    }

    pub(crate) fn deserialize<'de, T: Bits, D: Deserializer<'de>>(d: D) -> Result<Vec<T>, D::Error> {
        struct Text<T>(std::marker::PhantomData<T>);
        impl<T: Bits> Visitor<'_> for Text<T> {
            type Value = Vec<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a base64 string of packed values")
            }
            fn visit_str<E: Error>(self, v: &str) -> Result<Vec<T>, E> {
                from_text(v.as_bytes())
            }
        }
        d.deserialize_str(Text(std::marker::PhantomData))
    }
}

/// Same cache format for immutable arrays shared by solutions.
pub(crate) mod shared {
    use super::*;
    pub(crate) use vec::serialize;

    pub(crate) fn deserialize<'de, T: Bits, D: Deserializer<'de>>(d: D) -> Result<std::sync::Arc<Vec<T>>, D::Error> {
        vec::deserialize(d).map(std::sync::Arc::new)
    }
}

#[derive(Serialize, Deserialize)]
struct Packed<T: Bits>(#[serde(with = "vec")] Vec<T>);

/// `#[serde(with = "packed::vecs")]`: one string each.
pub(crate) mod vecs {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(v: &[Vec<f64>], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(v.iter().map(|x| to_text(x)))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Vec<f64>>, D::Error> {
        Ok(Vec::<Packed<f64>>::deserialize(d)?.into_iter().map(|p| p.0).collect())
    }
}

/// The cells by column, the few that carry material moments or a laminate listed by index.
#[derive(Serialize, Deserialize)]
struct Columns {
    #[serde(with = "vec")]
    idx: Vec<[i64; 3]>,
    #[serde(with = "vec")]
    nodes: Vec<[u32; 8]>,
    /// frac, coef, mult, nu.
    #[serde(with = "vec")]
    values: Vec<[f64; 4]>,
    #[serde(with = "vec")]
    cut: Vec<u32>,
    #[serde(with = "vec")]
    mask: Vec<u64>,
    #[serde(with = "vec")]
    level: Vec<u8>,
    #[serde(with = "vec")]
    sub: Vec<[u16; 3]>,
    #[serde(with = "vec")]
    material: Vec<(u32, [f64; 27])>,
    lam: Vec<(u32, Laminate)>,
}

/// `#[serde(with = "packed::cells")]`.
pub(crate) mod cells {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(cells: &[SimCell], s: S) -> Result<S::Ok, S::Error> {
        let at = |i: usize| u32::try_from(i).expect("cells fit u32");
        Columns {
            idx: cells.iter().map(|c| c.idx).collect(),
            nodes: cells.iter().map(|c| c.nodes).collect(),
            values: cells.iter().map(|c| [c.frac, c.coef, c.mult, c.nu]).collect(),
            cut: cells.iter().map(|c| c.cut).collect(),
            mask: cells.iter().map(|c| c.mask).collect(),
            level: cells.iter().map(|c| c.level).collect(),
            sub: cells.iter().map(|c| c.sub).collect(),
            material: cells.iter().enumerate().filter_map(|(i, c)| c.material.as_deref().map(|m| (at(i), *m))).collect(),
            lam: cells.iter().enumerate().filter_map(|(i, c)| c.lam.as_deref().map(|l| (at(i), l.clone()))).collect(),
        }
        .serialize(s)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<SimCell>, D::Error> {
        let c = Columns::deserialize(d)?;
        let n = c.idx.len();
        if [c.nodes.len(), c.values.len(), c.cut.len(), c.mask.len(), c.level.len(), c.sub.len()].iter().any(|&m| m != n) {
            return Err(D::Error::custom("cell columns of different lengths"));
        }
        let mut cells: Vec<SimCell> = (0..n)
            .into_par_iter()
            .map(|i| {
                let [frac, coef, mult, nu] = c.values[i];
                SimCell {
                    idx: c.idx[i],
                    nodes: c.nodes[i],
                    frac,
                    coef,
                    cut: c.cut[i],
                    tape: None,
                    mult,
                    nu,
                    mat: 0,
                    material: None,
                    mask: c.mask[i],
                    level: c.level[i],
                    sub: c.sub[i],
                    lam: None,
                }
            })
            .collect();
        for (i, m) in c.material {
            cells.get_mut(i as usize).ok_or_else(|| D::Error::custom("material of no cell"))?.material = Some(Box::new(m));
        }
        for (i, l) in c.lam {
            cells.get_mut(i as usize).ok_or_else(|| D::Error::custom("laminate of no cell"))?.lam = Some(Box::new(l));
        }
        Ok(cells)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_come_back_to_the_bit() {
        let v: Vec<(u32, [f64; 3])> = vec![(0, [0.0, -0.0, f64::MIN_POSITIVE]), (u32::MAX, [f64::NAN, f64::INFINITY, 1.0 / 3.0]), (7, [-1e300, 5e-324, f64::NEG_INFINITY])];
        for len in 0..=v.len() {
            let text = to_text(&v[..len]);
            let back: Vec<(u32, [f64; 3])> = from_text::<_, serde_json::Error>(text.as_bytes()).unwrap();
            assert_eq!(back.len(), len);
            for (a, b) in back.iter().zip(&v) {
                assert!(a.0 == b.0 && a.1.map(f64::to_bits) == b.1.map(f64::to_bits));
            }
        }
        // Every tail length, including across a parallel run boundary.
        for n in (0..7).chain(3 * RUN - 3..=3 * RUN + 5) {
            let bytes: Vec<u8> = (0..n).map(|k| (k * 97 + (k >> 8) + 13) as u8).collect();
            assert_eq!(decode(encode(&bytes).as_bytes()).unwrap(), bytes);
        }
        assert!(from_text::<f64, serde_json::Error>(b"AAAA").is_err() && decode(b"A!AA").is_none() && decode(b"AAAAA").is_none());
        // Packed alone, with nothing asked of rayon, the text is the same.
        let long: Vec<u8> = (0..3 * RUN + 5).map(|k| (k * 31 + 7) as u8).collect();
        assert!(alone(|| encode(&long)) == encode(&long) && alone(|| to_text(&v)) == to_text(&v));
    }
}
