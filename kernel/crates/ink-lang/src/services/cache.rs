use super::*;

pub(super) mod f32_blob {
    use serde::{Deserializer, Serializer, de};

    const ENC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub(super) fn serialize<S: Serializer>(values: &[f32], s: S) -> Result<S::Ok, S::Error> {
        let n = values.len();
        let mut raw = vec![0u8; n * 4];
        let (p0, rest) = raw.split_at_mut(n);
        let (p1, rest) = rest.split_at_mut(n);
        let (p2, p3) = rest.split_at_mut(n);
        for (i, &v) in values.iter().enumerate() {
            let b = v.to_le_bytes();
            (p0[i], p1[i], p2[i], p3[i]) = (b[0], b[1], b[2], b[3]);
        }
        let mut out = String::with_capacity(raw.len().div_ceil(3) * 4);
        let mut push_tri = |x: u32, count: usize| {
            for k in 0..4 {
                out.push(if k < count { ENC[((x >> (18 - 6 * k)) & 63) as usize] as char } else { '=' });
            }
        };
        let (chunks, rem) = raw.as_chunks::<3>();
        for c in chunks {
            push_tri(((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32), 4);
        }
        match rem {
            [a] => push_tri((*a as u32) << 16, 2),
            [a, b] => push_tri(((*a as u32) << 16) | ((*b as u32) << 8), 3),
            _ => {}
        }
        s.serialize_str(&out)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<f32>, D::Error> {
        let b64: std::borrow::Cow<'de, str> = serde::Deserialize::deserialize(d)?;
        let bytes = b64.as_bytes();
        if !bytes.len().is_multiple_of(4) {
            return Err(de::Error::custom("bad f32_blob length"));
        }
        const DEC: [u8; 256] = {
            let mut t = [255u8; 256];
            let mut i = 0;
            while i < 64 {
                t[ENC[i] as usize] = i as u8;
                i += 1;
            }
            t
        };
        let mut raw = Vec::with_capacity((bytes.len() / 4) * 3);
        for c in bytes.as_chunks::<4>().0 {
            let (a, b) = (DEC[c[0] as usize], DEC[c[1] as usize]);
            if a == 255 || b == 255 {
                return Err(de::Error::custom("bad f32_blob byte"));
            }
            let c2 = if c[2] == b'=' { 0 } else { DEC[c[2] as usize] };
            let c3 = if c[3] == b'=' { 0 } else { DEC[c[3] as usize] };
            if (c[2] != b'=' && c2 == 255) || (c[3] != b'=' && c3 == 255) {
                return Err(de::Error::custom("bad f32_blob byte"));
            }
            let x = ((a as u32) << 18) | ((b as u32) << 12) | ((c2 as u32) << 6) | (c3 as u32);
            raw.push((x >> 16) as u8);
            if c[2] != b'=' {
                raw.push((x >> 8) as u8);
            }
            if c[3] != b'=' {
                raw.push(x as u8);
            }
        }
        if !raw.len().is_multiple_of(4) {
            return Err(de::Error::custom("f32_blob not multiple of 4 bytes"));
        }
        let n = raw.len() / 4;
        let (p0, rest) = raw.split_at(n);
        let (p1, rest) = rest.split_at(n);
        let (p2, p3) = rest.split_at(n);
        Ok((0..n).map(|i| f32::from_le_bytes([p0[i], p1[i], p2[i], p3[i]])).collect())
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Snap {
    pub(super) origin: V3,
    pub(super) h: f64,
    pub(super) dims: [usize; 3],
    #[serde(with = "f32_blob")]
    pub(super) values: Vec<f32>,
    pub(super) band: Option<(f64, Option<f64>)>,
    pub(super) measured: Option<(f64, usize)>,
    pub(super) note: Option<String>,
    pub(super) cut: Option<(V3, V3)>,
    pub(super) open: bool,
    #[serde(default)]
    pub(super) slab_z: Option<(f64, f64)>,
}

static KEPT: std::sync::Mutex<(usize, Vec<(u128, Arc<Snap>)>)> = std::sync::Mutex::new((0, Vec::new()));
const KEPT_BYTES: usize = 1 << 29;

static MESH_CACHE: std::sync::Mutex<Vec<(u128, Arc<crate::grid::MeshDistance>)>> = std::sync::Mutex::new(Vec::new());
const MESH_CACHE_MAX: usize = 4;

static SLAB_GRIDS: std::sync::Mutex<Vec<(std::sync::Weak<crate::grid::GridData>, (f64, f64, f64))>> = std::sync::Mutex::new(Vec::new());

pub(super) fn record_slab_grid(data: &Arc<crate::grid::GridData>, z0: f64, z1: f64, h: f64) {
    let mut list = SLAB_GRIDS.lock().unwrap();
    list.retain(|(w, _)| w.strong_count() > 0);
    list.push((Arc::downgrade(data), (z0, z1, h)));
}

pub(super) fn lookup_slab_grid(data: &Arc<crate::grid::GridData>) -> Option<(f64, f64, f64)> {
    let list = SLAB_GRIDS.lock().unwrap();
    list.iter().find_map(|(w, info)| w.upgrade().is_some_and(|a| Arc::ptr_eq(&a, data)).then_some(*info))
}

pub(super) fn cached_stl_mesh(stl: &[u8]) -> Option<Result<Arc<crate::grid::MeshDistance>, String>> {
    let mut fp = crate::graph::Fingerprint::default();
    fp.word(stl.len() as u64).raw(stl);
    let key = fp.value();
    if let Some(md) = MESH_CACHE.lock().unwrap().iter().find(|k| k.0 == key).map(|k| k.1.clone()) {
        return Some(Ok(md));
    }
    let tris = match crate::grid::read_stl(stl) {
        Ok(t) => t,
        Err(e) => return Some(Err(e)),
    };
    if tris.is_empty() {
        return Some(Err("STL has no triangles".into()));
    }
    let md = crate::grid::MeshDistance::in_time(&tris)?;
    if md.triangles() == 0 {
        return Some(Err(format!("STL has no triangles of nonzero area ({} degenerate facet{})", tris.len(), if tris.len() == 1 { "" } else { "s" })));
    }
    let md = Arc::new(md);
    let mut cache = MESH_CACHE.lock().unwrap();
    if !cache.iter().any(|k| k.0 == key) {
        if cache.len() >= MESH_CACHE_MAX {
            cache.remove(0);
        }
        cache.push((key, md.clone()));
    }
    Some(Ok(md))
}

impl Snap {
    pub(super) fn kept(key: u128) -> Option<Snap> {
        KEPT.lock().unwrap().1.iter().find(|k| k.0 == key).map(|k| (*k.1).clone())
    }

    pub(super) fn keep(key: u128, s: &Snap) {
        let mut kept = KEPT.lock().unwrap();
        let bytes = 4 * s.values.len();
        if kept.0 + bytes <= KEPT_BYTES && !kept.1.iter().any(|k| k.0 == key) {
            kept.0 += bytes;
            kept.1.push((key, Arc::new(s.clone())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f32_blob_roundtrips_bit_identically() {
        #[derive(serde::Serialize, serde::Deserialize)]
        struct Boxed(#[serde(with = "f32_blob")] Vec<f32>);
        for len in [0, 1, 2, 3, 4, 17, 1025] {
            let vals: Vec<f32> = (0..len)
                .map(|i| match i {
                    0 => -0.0,
                    1 => f32::MAX,
                    2 => -f32::MIN_POSITIVE,
                    _ => (i as f32 - 50.5) * 0.125,
                })
                .collect();
            let json = serde_json::to_vec(&Boxed(vals.clone())).unwrap();
            let back: Boxed = serde_json::from_slice(&json).unwrap();
            assert_eq!(back.0.len(), vals.len());
            for (a, b) in back.0.iter().zip(&vals) {
                assert_eq!(a.to_bits(), b.to_bits());
            }
        }
    }
}
