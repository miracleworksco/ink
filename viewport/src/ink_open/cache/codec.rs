use super::{Fitted, Key, Motion, Refused};
use crate::ink_open::{FORMULA_VERSION, Leaf, Made, program};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// One kind of value on disk: its file extension, and the magic its file starts with (bumped when
/// its layout or the meaning of its key changes).
pub(in crate::ink_open) struct Kind {
    ext: &'static str,
    pub(in crate::ink_open) magic: &'static [u8; 8],
}

impl Kind {
    // Cover the lookup key too, so a sound file under the wrong name is a miss.
    pub(in crate::ink_open) fn checksum(&self, key: &Key, body: &[u8]) -> [u8; 4] {
        let mut crc = flate2::Crc::new();
        crc.update(self.magic);
        crc.update(key);
        crc.update(body);
        crc.sum().to_le_bytes()
    }

    pub(in crate::ink_open) fn body<'a>(&self, key: &Key, raw: &'a [u8]) -> Option<&'a [u8]> {
        let (sum, body) = raw.strip_prefix(self.magic)?.split_at_checked(4)?;
        (sum == self.checksum(key, body)).then_some(body)
    }
}

pub(super) const FIT: &Kind = &Kind { ext: "fit", magic: b"INKFIT03" };
pub(super) const MADE: &Kind = &Kind { ext: "made", magic: b"INKMAD02" };
pub(super) const MOTION: &Kind = &Kind { ext: "motion", magic: b"INKMOT04" };
/// A whole open (`kept`), its layout said by its name.
pub(in crate::ink_open) const OPEN: &Kind = &Kind { ext: "open", magic: b"INKOPEN\0" };
pub(super) const PAINT: &Kind = &Kind { ext: "paint", magic: b"INKPNT02" };

pub(super) fn key_path(dir: &Path, k: &Key, kind: &Kind) -> PathBuf {
    let mut hex = String::with_capacity(64);
    for b in k {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    dir.join(&hex[..2]).join(format!("{hex}.{}", kind.ext))
}

fn write_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn write_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

pub(crate) fn write_pod_vec<T: bytemuck::Pod>(out: &mut Vec<u8>, v: &[T]) {
    write_u64(out, v.len() as u64);
    out.extend_from_slice(bytemuck::cast_slice(v));
}

fn write_program(out: &mut Vec<u8>, p: &program::Program) {
    write_u64(out, p.code.len() as u64);
    for n in &p.code {
        out.push(n.op);
        write_u32(out, n.a as u32);
        write_u32(out, n.b as u32);
        write_u32(out, n.c as u32);
        out.extend_from_slice(&n.v.to_le_bytes());
    }
}

pub(super) fn encode_fitted(f: &Fitted) -> Option<Vec<u8>> {
    let Fitted { store, boxes, refused, formulas } = f;
    let mut buf = Vec::with_capacity(65536);
    write_u64(&mut buf, *boxes as u64);
    write_u64(&mut buf, *refused as u64);
    buf.extend_from_slice(bytemuck::bytes_of(&store.lo));
    buf.extend_from_slice(bytemuck::bytes_of(&store.hi));
    buf.extend_from_slice(&store.cell.to_le_bytes());
    write_u64(&mut buf, store.compiled.len() as u64);
    for (&id, &(a, b)) in &store.compiled {
        write_u32(&mut buf, id);
        write_u32(&mut buf, a);
        write_u32(&mut buf, b);
    }
    write_pod_vec(&mut buf, &store.bodies);
    write_pod_vec(&mut buf, &store.instances);
    write_pod_vec(&mut buf, &store.cells);
    write_pod_vec(&mut buf, &store.programs);
    write_pod_vec(&mut buf, &store.quads);
    write_pod_vec(&mut buf, &store.atoms);
    write_pod_vec(&mut buf, &store.atom_idx);
    write_pod_vec(&mut buf, &store.ops);
    match formulas {
        None => buf.push(0),
        Some(r) => {
            // Only a partial fit stores formulas specialized by the kernel's interval bounds.
            buf.push(2);
            buf.extend_from_slice(FORMULA_VERSION.as_bytes());
            write_program(&mut buf, &r.whole);
            write_u64(&mut buf, r.own.len() as u64);
            for p in &r.own {
                write_program(&mut buf, p);
            }
            write_u64(&mut buf, r.sets.len() as u64);
            for s in &r.sets {
                write_pod_vec(&mut buf, s);
            }
        }
    }
    Some(buf)
}

/// A made body's windows on disk: only one read from no grid, as a grid's samples are not kept.
pub(super) fn encode_made(m: &Made) -> Option<Vec<u8>> {
    if !m.grids.is_empty() || m.paint.iter().flatten().any(|c| !c.2.is_empty()) {
        return None;
    }
    let mut buf = Vec::with_capacity(65536);
    buf.extend_from_slice(&m.s.to_le_bytes());
    write_program(&mut buf, &m.whole);
    write_u64(&mut buf, m.own.len() as u64);
    for (h, p, n) in &m.own {
        write_u64(&mut buf, *h);
        write_program(&mut buf, p);
        write_u64(&mut buf, *n as u64);
    }
    match &m.paint {
        None => buf.push(0),
        Some(channels) => {
            buf.push(1);
            write_u64(&mut buf, channels.len() as u64);
            for (k, p, _) in channels {
                write_u64(&mut buf, *k as u64);
                write_program(&mut buf, p);
            }
        }
    }
    write_u64(&mut buf, m.leaves.len() as u64);
    for w in &m.leaves {
        write_u64(&mut buf, w.len() as u64);
        for l in w {
            for v in l.lo.iter().chain(&l.hi) {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            match l.hash {
                None => buf.push(0),
                Some(h) => {
                    buf.push(1);
                    write_u64(&mut buf, h);
                }
            }
            buf.extend_from_slice(&l.slope.to_le_bytes());
            write_u32(&mut buf, l.mask);
        }
    }
    write_u64(&mut buf, m.sets.len() as u64);
    for s in &m.sets {
        write_pod_vec(&mut buf, s);
    }
    Some(buf)
}

pub(super) fn decode_made(raw: &[u8]) -> Option<Made> {
    let mut r = Reader(raw);
    // (One kept has no grids, `encode_made`: none of its programs reads one; each has a root,
    // `Program::from_tape`, which `parts::merge` takes for a paint channel's.)
    let program = |r: &mut Reader| r.program().filter(|p| !p.code.is_empty() && p.code.iter().all(|n| n.op as u32 != crate::compiled::GRID));
    let s = r.f64()?;
    let whole = program(&mut r)?;
    let own = (0..r.len()?).map(|_| Some((r.u64()?, program(&mut r)?, usize::try_from(r.u64()?).ok()?))).collect::<Option<_>>()?;
    // (A paint's channels: its six roots, `parts::merge`.)
    let channel = |r: &mut Reader| usize::try_from(r.u64()?).ok().filter(|&k| k < 6);
    let paint = match r.u8()? {
        0 => None,
        1 => Some((0..r.len()?).map(|_| Some((channel(&mut r)?, program(&mut r)?, Vec::new()))).collect::<Option<_>>()?),
        _ => return None,
    };
    let leaves = (0..r.len()?)
        .map(|_| {
            (0..r.len()?)
                .map(|_| {
                    let lo = [r.f64()?, r.f64()?, r.f64()?];
                    let hi = [r.f64()?, r.f64()?, r.f64()?];
                    let hash = match r.u8()? {
                        0 => None,
                        1 => Some(r.u64()?),
                        _ => return None,
                    };
                    Some(Leaf { lo, hi, hash, slope: r.f64()?, mask: r.u32()? })
                })
                .collect()
        })
        .collect::<Option<_>>()?;
    let sets = (0..r.len()?).map(|_| r.pod_vec()).collect::<Option<_>>()?;
    r.0.is_empty().then_some(Made { s, whole, grids: Vec::new(), own, paint, leaves, sets })
}

/// `INKMOT04`: the table as it is kept, rigid groups and their leaders' tracks, never expanded.
pub(in crate::ink_open) fn encode_motion(m: &Motion) -> Vec<u8> {
    let t = &m.table;
    let mut buf = Vec::with_capacity(t.heap_bytes() + 64);
    write_pod_vec(&mut buf, &t.times);
    write_pod_vec(&mut buf, &t.base);
    write_u64(&mut buf, t.groups.len() as u64);
    for g in &t.groups {
        let members: Vec<u32> = g.members.iter().map(|&i| i as u32).collect();
        write_pod_vec(&mut buf, &members);
        write_pod_vec(&mut buf, &g.rel);
    }
    write_pod_vec(&mut buf, &t.group_xf);
    buf.extend_from_slice(&m.off.0.to_le_bytes());
    write_u64(&mut buf, m.off.1 as u64);
    buf
}

pub(in crate::ink_open) fn decode_motion(raw: &[u8]) -> Option<Motion> {
    let mut r = Reader(raw);
    let times: Vec<f64> = r.pod_vec()?;
    let base: Vec<[f32; 12]> = r.pod_vec()?;
    let n_groups = r.len()?;
    let mut groups = Vec::with_capacity(n_groups);
    for _ in 0..n_groups {
        let members: Vec<u32> = r.pod_vec()?;
        let rel: Vec<[f32; 12]> = r.pod_vec()?;
        if members.is_empty() || members.len() != rel.len() || members.iter().any(|&i| i as usize >= base.len()) {
            return None;
        }
        groups.push(crate::motion::RigidGroup { members: members.into_iter().map(|i| i as usize).collect(), rel });
    }
    let group_xf: Vec<[f32; 12]> = r.pod_vec()?;
    let off = (r.f64()?, usize::try_from(r.u64()?).ok()?);
    (r.0.is_empty() && !times.is_empty() && group_xf.len() == times.len().checked_mul(n_groups)?)
        .then(|| Motion { table: crate::motion::Table::from_rigid_groups(times, base, groups, group_xf), off })
}

pub(in crate::ink_open) fn encode_paint(cells: &Option<Arc<crate::paint::Cells>>) -> Option<Vec<u8>> {
    let mut buf = Vec::with_capacity(4096);
    match cells {
        None => buf.push(0),
        Some(c) => {
            if c.leaves.iter().any(|(f, _)| !f.grids.is_empty()) {
                return None;
            }
            buf.push(1);
            write_u64(&mut buf, c.nodes.len() as u64);
            for n in &c.nodes {
                match *n {
                    crate::paint::Node::Split { axis, at, left } => {
                        buf.push(0);
                        buf.push(axis);
                        buf.extend_from_slice(&at.to_le_bytes());
                        write_u32(&mut buf, left);
                    }
                    crate::paint::Node::Leaf(id) => {
                        buf.push(1);
                        write_u32(&mut buf, id);
                    }
                }
            }
            write_u64(&mut buf, c.leaves.len() as u64);
            for (f, roots) in &c.leaves {
                write_u64(&mut buf, f.code.len() as u64);
                for s in &f.code {
                    write_u32(&mut buf, s.op);
                    write_u32(&mut buf, s.a);
                    write_u32(&mut buf, s.b);
                    write_u32(&mut buf, s.c);
                    buf.extend_from_slice(&s.v.to_le_bytes());
                }
                for &rt in roots {
                    write_u32(&mut buf, rt as u32);
                }
            }
        }
    }
    Some(buf)
}

pub(in crate::ink_open) fn decode_paint(raw: &[u8]) -> Option<Option<Arc<crate::paint::Cells>>> {
    let mut r = Reader(raw);
    match r.u8()? {
        0 => r.0.is_empty().then_some(None),
        1 => {
            let n_nodes = r.len_of(5)?;
            let mut nodes = Vec::with_capacity(n_nodes);
            for _ in 0..n_nodes {
                match r.u8()? {
                    0 => nodes.push(crate::paint::Node::Split { axis: r.u8()?, at: r.f32()?, left: r.u32()? }),
                    1 => nodes.push(crate::paint::Node::Leaf(r.u32()?)),
                    _ => return None,
                }
            }
            let n_leaves = r.len_of(32)?;
            // As `paint::Build` makes a tree: a root, each split's children after it, every leaf
            // one of `leaves` (`paint_programs` walks it, `table_cached` indexes by it).
            let sound = |i: usize, n: &crate::paint::Node| match *n {
                crate::paint::Node::Split { axis, left, .. } => axis < 3 && (left as usize) > i && (left as usize) + 1 < n_nodes,
                crate::paint::Node::Leaf(id) => (id as usize) < n_leaves,
            };
            if nodes.is_empty() || !nodes.iter().enumerate().all(|(i, n)| sound(i, n)) {
                return None;
            }
            let empty_grids = Arc::new(Vec::new());
            let mut leaves = Vec::with_capacity(n_leaves);
            for _ in 0..n_leaves {
                let n_steps = r.len_of(24)?;
                let mut code = Vec::with_capacity(n_steps);
                for _ in 0..n_steps {
                    code.push(crate::compiled::Step { op: r.u32()?, a: r.u32()?, b: r.u32()?, c: r.u32()?, v: r.f64()? });
                }
                let roots = [r.u32()? as i32, r.u32()? as i32, r.u32()? as i32, r.u32()? as i32, r.u32()? as i32, r.u32()? as i32];
                if roots.iter().any(|&rt| usize::try_from(rt).is_ok_and(|rt| rt >= code.len())) {
                    return None;
                }
                let changing = crate::compiled::Changing::read_paint_leaf(code, empty_grids.clone()).ok()?;
                leaves.push((changing, roots));
            }
            r.0.is_empty().then(|| Some(Arc::new(crate::paint::Cells { nodes, leaves })))
        }
        _ => None,
    }
}

pub(super) fn save_disk(dir: &Path, k: &Key, kind: &Kind, body: &[u8]) -> std::io::Result<()> {
    save_file(dir, k, kind, &[kind.magic, &kind.checksum(k, body), body])
}

/// Written whole under a name of its own, then renamed in place, so a reader never sees half a file.
pub(super) fn save_file(dir: &Path, k: &Key, kind: &Kind, parts: &[&[u8]]) -> std::io::Result<()> {
    use std::io::Write;
    let path = key_path(dir, k, kind);
    if path.exists() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{seq}", std::process::id()));
    let write_res = std::fs::File::create(&tmp).and_then(|mut f| parts.iter().try_for_each(|part| f.write_all(part)));
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(())
}

pub(crate) struct Reader<'a>(pub(crate) &'a [u8]);
impl<'a> Reader<'a> {
    pub(crate) fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn len(&mut self) -> Option<usize> {
        let n = usize::try_from(self.u64()?).ok()?;
        (n <= self.0.len()).then_some(n)
    }
    fn len_of(&mut self, min_item_bytes: usize) -> Option<usize> {
        let n = usize::try_from(self.u64()?).ok()?;
        (n <= self.0.len() / min_item_bytes).then_some(n)
    }
    pub(crate) fn pod_vec<T: bytemuck::Pod>(&mut self) -> Option<Vec<T>> {
        let n = usize::try_from(self.u64()?).ok()?;
        let bytes = n.checked_mul(size_of::<T>())?;
        let raw = self.take(bytes)?;
        let mut out = vec![T::zeroed(); n];
        bytemuck::cast_slice_mut(&mut out).copy_from_slice(raw);
        Some(out)
    }
    /// A program as `write_program` wrote it, refused unless each step is of a known kind and reads
    /// only steps before it (as every program is made): a pack or a project's cache is anyone's.
    fn program(&mut self) -> Option<program::Program> {
        let n = self.len_of(21)?;
        let mut code = Vec::with_capacity(n);
        for i in 0..n {
            let node = program::Node { op: self.u8()?, a: self.u32()? as usize, b: self.u32()? as usize, c: self.u32()? as usize, v: self.f64()? };
            if node.op as u32 > crate::compiled::GRID {
                return None;
            }
            let (args, arity) = node.args();
            if args[..arity].iter().any(|&j| j >= i) {
                return None;
            }
            code.push(node);
        }
        Some(program::Program { code })
    }
}

pub(super) fn decode_fitted_disk(raw: &[u8]) -> Option<Fitted> {
    let mut r = Reader(raw);
    let boxes = usize::try_from(r.u64()?).ok()?;
    let refused = usize::try_from(r.u64()?).ok()?;
    let lo = [r.f32()?, r.f32()?, r.f32()?];
    let hi = [r.f32()?, r.f32()?, r.f32()?];
    let cell = r.f32()?;
    let comp_len = r.len_of(12)?;
    let mut compiled = HashMap::with_capacity(comp_len);
    for _ in 0..comp_len {
        compiled.insert(r.u32()?, (r.u32()?, r.u32()?));
    }
    let store = Box::new(crate::scene::Dump {
        lo,
        hi,
        cell,
        compiled,
        bodies: r.pod_vec()?,
        instances: r.pod_vec()?,
        cells: r.pod_vec()?,
        programs: r.pod_vec()?,
        quads: r.pod_vec()?,
        atoms: r.pod_vec()?,
        atom_idx: r.pod_vec()?,
        ops: r.pod_vec()?,
    });
    // (A fitted body reads no grid, `fit_pass::fit_bodies`; each formula has a root.)
    let program = |r: &mut Reader| r.program().filter(|p| !p.code.is_empty() && p.code.iter().all(|n| n.op as u32 != crate::compiled::GRID));
    let formulas = match r.u8()? {
        0 => None,
        // Tag 1 predates formula versioning and may have pruned real material.
        2 if r.take(FORMULA_VERSION.len())? == FORMULA_VERSION.as_bytes() => {
            let whole = program(&mut r)?;
            let own_len = r.len_of(8)?;
            let own = (0..own_len).map(|_| program(&mut r)).collect::<Option<_>>()?;
            let sets_len = r.len_of(8)?;
            let sets = (0..sets_len).map(|_| r.pod_vec()).collect::<Option<_>>()?;
            Some(Refused { whole, own, sets })
        }
        _ => return None,
    };
    // Each refused box marched by the body's formula (0) or one of its own (`cells::refused_formulas`).
    let marched = store.compiled.values().all(|&(j, _)| formulas.as_ref().is_some_and(|f| j as usize <= f.own.len()));
    (r.0.is_empty() && refused <= boxes && boxes <= store.cells.len() && marched && store.sound()).then_some(Fitted { store, boxes, refused, formulas })
}

/// Packed geometry and interpreter code are local derivatives. Never consume
/// executable tables from a project's or catalog's cache. Bind the checksum to
/// the lookup key so a valid file under the wrong name is also a miss.
pub(crate) struct Blob<'a> {
    dir: &'a Path,
    key: Key,
}

const GPU: &Kind = &Kind { ext: "gpu", magic: b"INKGPU01" };

impl<'a> Blob<'a> {
    pub(crate) fn new(dir: &'a Path, key: Key) -> Self {
        Self { dir, key }
    }

    fn checksum(&self, bytes: &[u8]) -> Key {
        super::Keyed::new("gpu-file-v1").bytes(&self.key).bytes(bytes).done()
    }

    pub(crate) fn read<T>(&self, decode: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
        let path = key_path(self.dir, &self.key, GPU);
        let raw = std::fs::read(&path).ok()?;
        let value = raw.strip_prefix(GPU.magic).and_then(|s| s.split_at_checked(32)).and_then(|(digest, bytes)| {
            if digest != self.checksum(bytes) {
                return None;
            }
            decode(bytes)
        });
        if value.is_none() {
            let _ = std::fs::remove_file(path);
        }
        value
    }

    pub(crate) fn save(&self, bytes: &[u8]) {
        let _ = save_file(self.dir, &self.key, GPU, &[GPU.magic, &self.checksum(bytes), bytes]);
    }
}
