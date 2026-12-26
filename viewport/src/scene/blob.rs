//! A body's final GPU sections, with addresses relative to this body. Only
//! placement, section bases and formula IDs depend on the rest of the scene.
use super::{Anchor, Body, Dump, Placing};
use crate::ink_open::cache::{Blob, Key, Keyed, Reader, write_pod_vec};
use bytemuck::{Pod, Zeroable, bytes_of, cast_slice};
use std::path::Path;

pub(super) struct BuiltBody {
    pub tree: Vec<u32>,
    pub nodes: Vec<[u8; 2]>,
    pub progs: Vec<u32>,
    pub aidx: Vec<u32>,
    pub surf: Vec<u32>,
    pub offsets: Vec<u32>,
    pub ops: Vec<u8>,
    pub reg64: Vec<u8>,
    pub placing: Placing,
    pub marched: usize,
    pub refused: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Header {
    unit: [f64; 3],
    n: [f32; 4],
    anchor: [f32; 4],
    root: u32,
    depth: u32,
    la: u32,
    boxes: u32,
    marched: u32,
    refused: u32,
}

fn schema() -> Key {
    static SCHEMA: std::sync::OnceLock<Key> = std::sync::OnceLock::new();
    *SCHEMA.get_or_init(|| {
        Keyed::new("packed-body-v1")
            .bytes(include_bytes!("blob.rs"))
            .bytes(include_bytes!("body.rs"))
            .bytes(include_bytes!("build.rs"))
            .bytes(include_bytes!("mod.rs"))
            .bytes(include_bytes!("pack.rs"))
            .bytes(include_bytes!("patch.rs"))
            .bytes(include_bytes!("ops.rs"))
            .u64(cfg!(target_endian = "little") as u64)
            .done()
    })
}

pub(super) fn key(d: &Dump, body: &Body, Anchor::Block(level): Anchor, align: bool, fit: Option<Key>) -> Key {
    let mut h = Keyed::new("body");
    h.bytes(&schema()).u64(level as u64).u64(align as u64).bytes(bytes_of(&body.lo)).bytes(bytes_of(&body.hi));
    let start = body.start as usize;
    let digest = fit.unwrap_or_else(|| d.geometry_key(start..start + body.count as usize));
    h.bytes(&digest).done()
}

impl Dump {
    /// The exact inputs read by build_body, independent of a HashMap's iteration order.
    pub(crate) fn geometry_key(&self, range: std::ops::Range<usize>) -> Key {
        let mut h = Keyed::new("geometry-v1");
        h.bytes(cast_slice(&self.cells[range]))
            .bytes(cast_slice(&self.programs))
            .bytes(cast_slice(&self.quads))
            .bytes(cast_slice(&self.atoms))
            .bytes(cast_slice(&self.atom_idx))
            .bytes(&self.ops);
        let mut compiled: Vec<_> = self.compiled.iter().map(|(&k, &(a, b))| [k, a, b]).collect();
        compiled.sort_unstable();
        h.bytes(cast_slice(&compiled)).done()
    }
}

impl BuiltBody {
    pub(super) fn get(dir: Option<&Path>, d: &Dump, body: &Body, anchor: Anchor, align: bool, fit: Option<Key>) -> Result<Self, String> {
        let blob = dir.filter(|_| body.count != 0).map(|p| Blob::new(p, key(d, body, anchor, align, fit)));
        if let Some(b) = blob.as_ref().and_then(|file| file.read(|raw| Self::decode(raw, body))) {
            return Ok(b);
        }
        let built = super::body::build_body_aligned(d, body, anchor, align)?;
        let packed = Self::pack(&built, d, body);
        if let Some(file) = blob {
            file.save(&packed.encode());
        }
        Ok(packed)
    }

    /// `get`, of what is kept alone: of a fit by its `digest`, and with none of it read.
    pub(super) fn kept(dir: &Path, d: &Dump, body: &Body, anchor: Anchor, digest: Key) -> Option<Self> {
        Blob::new(dir, key(d, body, anchor, true, Some(digest))).read(|raw| Self::decode(raw, body))
    }

    fn encode(&self) -> Vec<u8> {
        let p = &self.placing;
        let head = Header {
            unit: p.unit,
            n: p.n,
            anchor: p.anchor,
            root: p.root,
            depth: p.depth,
            la: p.la,
            boxes: p.boxes as u32,
            marched: self.marched as u32,
            refused: self.refused as u32,
        };
        let mut out = bytes_of(&head).to_vec();
        write_pod_vec(&mut out, &self.tree);
        write_pod_vec(&mut out, &self.nodes);
        write_pod_vec(&mut out, &self.progs);
        write_pod_vec(&mut out, &self.aidx);
        write_pod_vec(&mut out, &self.surf);
        write_pod_vec(&mut out, &self.offsets);
        write_pod_vec(&mut out, &self.ops);
        // Truth tables need no alternate encoding.
        if self.reg64 != self.ops {
            write_pod_vec(&mut out, &self.reg64);
        }
        out
    }

    pub(super) fn decode(raw: &[u8], body: &Body) -> Option<Self> {
        let mut r = Reader(raw);
        let h: Header = bytemuck::pod_read_unaligned(r.take(size_of::<Header>())?);
        let placing = Placing {
            unit: h.unit,
            n: h.n,
            anchor: h.anchor,
            root: h.root,
            depth: h.depth,
            la: h.la,
            boxes: h.boxes as usize,
            empty: h.boxes == 0,
            deforming: false,
            lo: body.lo.map(f64::from),
            bounds: (body.lo, body.hi),
        };
        let mut b = Self {
            tree: r.pod_vec()?,
            nodes: r.pod_vec()?,
            progs: r.pod_vec()?,
            aidx: r.pod_vec()?,
            surf: r.pod_vec()?,
            offsets: r.pod_vec()?,
            ops: r.pod_vec()?,
            reg64: Vec::new(),
            placing,
            marched: h.marched as usize,
            refused: h.refused as usize,
        };
        b.reg64 = if r.0.is_empty() { b.ops.clone() } else { r.pod_vec()? };
        r.0.is_empty().then_some(b)
    }

    pub(super) fn relocate_tree(&mut self, tree: u32, prog: u32) {
        self.placing.root += tree;
        let mut at = 0;
        for &[header, count] in &self.nodes {
            at += header as usize;
            let end = at + count as usize;
            for w in &mut self.tree[at..end] {
                *w += if *w & super::NODE != 0 { tree } else { prog };
            }
            at = end;
        }
        debug_assert_eq!(at, self.tree.len());
    }
}
