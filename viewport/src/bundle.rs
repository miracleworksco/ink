//! Compact binary scene bundle (`.inkb`) exporter for the WebGPU browser player.
//!
//! Layout (`INKB` version 3 gzipped or 2 plain, a delta's `INKD` version 2 or 1 alike):
//!   [0..4]   magic = b"INKB"
//!   [4..8]   version = 3u32 (LE)
//!   [8..12]  json_len: u32 (LE), the (gzipped) manifest's bytes
//!   [12..16] bin_len: u32 (LE), the (gzipped) payload's bytes
//!   [16..16+json_len] the UTF-8 JSON manifest, (gzipped,) zero-padded to 16-byte alignment
//!   [bin_start..bin_start+bin_len] packed GPU buffers (geo, motion xf, motion moments), (gzipped)
//!
//! Gzipped (`Frame::Gzipped`) for a file or a reader across a network; plain (`Frame::Plain`)
//! for a reader on this machine, to whom deflating costs more time than the bytes it saves.
//! Each gzip is one member (`gzip`): browsers' `DecompressionStream('gzip')` refuses a second.

use crate::ink_open::{self, Options};
use crate::lit::looks::Tables;
use crate::motion::{IDENTITY, Table, mul34_f32};
use crate::scene::{GeoPatch, Scene};
use flate2::{Compress, Compression, Crc, FlushCompress, Status};
use rayon::prelude::*;
use serde_json::json;
use std::path::Path;

pub struct ExportSummary {
    pub name: String,
    pub bodies: usize,
    pub instances: usize,
    pub fitted_bodies: usize,
    pub boxes: usize,
    pub marched: usize,
    pub geo_bytes: usize,
    pub max_gpu_buffer_bytes: usize,
    pub total_bytes: usize,
    pub open_s: f64,
    pub encode_s: f64,
}

pub fn export_ink(path: &Path, options: &Options, out: &Path) -> Result<ExportSummary, String> {
    let t0 = std::time::Instant::now();
    let cache = ink_open::BodyCache::persistent();
    let opened = ink_open::open_cached(path, options, Some(&cache))?;
    let name = crate::load::name_of(path);
    let labels = opened.labels.clone();
    let fitted_bodies = opened.fit.bodies;
    let (scene, tables, motion) = opened.scene()?;
    let open_s = t0.elapsed().as_secs_f64();

    let t1 = std::time::Instant::now();
    let (bytes, geo_bytes) = encode(&name, &labels, &scene, &tables, motion.as_ref(), Frame::Gzipped)?;
    let encode_s = t1.elapsed().as_secs_f64();
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(out, &bytes).map_err(|e| format!("{}: {e}", out.display()))?;

    let max_gpu_buffer_bytes = geo_bytes.min(crate::frame::GEO_BANK0_MAX_WORDS as usize * 4);
    Ok(ExportSummary {
        name,
        bodies: scene.shown.len(),
        instances: scene.inst_body.len(),
        fitted_bodies,
        boxes: scene.boxes,
        marched: scene.marched,
        geo_bytes,
        max_gpu_buffer_bytes,
        total_bytes: bytes.len(),
        open_s,
        encode_s,
    })
}

/// A frame's sections gzipped or plain (the module's doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    /// Gzipped at the default balanced level (level 6), tuned for `.inkb` share bundles and
    /// network transfer with zero wire-format change (`INKB` v3, `INKD` v2).
    Gzipped,
    /// Gzipped at an explicit deflate level (`0..=9`, clamped).
    GzippedLevel(u32),
    /// Uncompressed (`INKB` v2, `INKD` v1), for local same-machine IPC.
    Plain,
}

impl Frame {
    fn compression(self) -> Option<Compression> {
        match self {
            Frame::Plain => None,
            Frame::Gzipped => Some(Compression::default()),
            Frame::GzippedLevel(level) => Some(Compression::new(level.min(9))),
        }
    }
}

pub fn encode(name: &str, labels: &[String], s: &Scene, tables: &Tables, motion: Option<&Table>, frame: Frame) -> Result<(Vec<u8>, usize), String> {
    let (manifest, tail_bin, geo_bytes, geo_padded) = bundle_parts_split(name, labels, s, tables, motion);
    let pad = [0u8; 16];
    let slices: [&[u8]; 5] = [bytemuck::cast_slice(&s.meta), bytemuck::cast_slice(&s.tree), bytemuck::cast_slice(&s.surf), &pad[..geo_padded - geo_bytes], &tail_bin];
    let out = framed(b"INKB", 2, &manifest, &slices, frame)?;
    Ok((out, geo_bytes))
}

fn bundle_parts_split(name: &str, labels: &[String], s: &Scene, tables: &Tables, motion: Option<&Table>) -> (serde_json::Map<String, serde_json::Value>, Vec<u8>, usize, usize) {
    let geo_bytes = geo_words(s) * 4;
    let geo_padded = geo_bytes.div_ceil(16) * 16;
    let ((mut manifest, tail_bin), fixed) = rayon::join(
        || {
            let mut tail_bin = Vec::new();
            let manifest = changing_at(name, labels, s, tables, motion, false, geo_padded, &mut tail_bin);
            (manifest, tail_bin)
        },
        || fixed_manifest(s),
    );
    manifest.extend(fixed);
    if !s.patch_ops.is_empty() {
        manifest.insert("patch_ops_offsets".into(), json!(s.patch_ops));
    }
    (manifest, tail_bin, geo_bytes, geo_padded)
}

#[cfg(test)]
fn bundle_parts(name: &str, labels: &[String], s: &Scene, tables: &Tables, motion: Option<&Table>) -> (serde_json::Map<String, serde_json::Value>, Vec<u8>, usize) {
    let (manifest, tail_bin, geo_bytes, geo_padded) = bundle_parts_split(name, labels, s, tables, motion);
    let mut bin = Vec::with_capacity(geo_padded + tail_bin.len());
    for words in [&s.meta[..], &s.tree, bytemuck::cast_slice(&s.surf)] {
        bin.extend_from_slice(bytemuck::cast_slice(words));
    }
    bin.resize(geo_padded, 0);
    bin.extend_from_slice(&tail_bin);
    (manifest, bin, geo_bytes)
}

/// Fixed manifest fields for a whole scene (`encode`): generated in parallel with `changing_at`.
fn fixed_manifest(s: &Scene) -> serde_json::Map<String, serde_json::Value> {
    let prg_len = s.meta.len() as u32;
    let tree_at = prg_len;
    let surf_at = tree_at + s.tree.len() as u32;
    let geo_offset = 0u32;

    // With an interpreter, the formulas a native shader holds well go in
    // groups and the interpreter marches the rest beside them (`hybrid`);
    // without, every formula a box names goes in groups.
    let held = if s.interp.is_ok() { crate::shapes::Held::Native } else { crate::shapes::Held::Sampled };
    let (compiled_groups, compiled_paint): (Vec<String>, Option<String>) = rayon::join(
        || {
            s.moving
                .as_ref()
                .filter(|_| s.marched > 0)
                .and_then(|m| {
                    m.groups(crate::shapes::SAMPLED_GROUP_STEPS, crate::shapes::SHADER_STEPS, held).ok().and_then(|gs| {
                        // Skip emitting dozens of compiled groups when the fast interpreter is available.
                        if s.interp.is_ok() && gs.len() > 32 {
                            return None;
                        }
                        Some(gs.par_iter().map(|g| m.wgsl_sampled(g)).collect())
                    })
                })
                .unwrap_or_default()
        },
        || s.moving.as_ref().and_then(|m| m.wgsl_paint_bounded(s.interp.is_ok().then_some(128_000))),
    );
    let (hybrid_json, compiled_empty) = rayon::join(
        || {
            s.moving.as_ref().filter(|_| !compiled_groups.is_empty() && held == crate::shapes::Held::Native).and_then(|m| {
                let (ids, steps) = m.interpreted_with_steps();
                if ids.is_empty() {
                    return None;
                }
                // Match the interpreter's group exactly. Only moving frames may use this shader:
                // rounding at a grazing edge can differ by a pixel between the two evaluators.
                let moving = (steps <= crate::shapes::SAMPLED_GROUP_STEPS).then(|| {
                    let group = crate::shapes::Group { code: ids.clone(), mine: ids.clone() };
                    m.wgsl_sampled(&group)
                });
                let t = crate::interp::Text::of_ids(&s.meta, &ids);
                Some(json!({ "ids": ids, "wide": t.wide, "slots": t.slots, "slope_slots": t.slope_slots, "moving": moving }))
            })
        },
        || s.moving.as_ref().filter(|_| !compiled_groups.is_empty()).map(|m| m.wgsl_sampled(&crate::shapes::Group::default())),
    );
    let interp_json = if s.moving.is_some() && s.interp.is_ok() {
        json!({
            "wide": s.interp_text.wide,
            "slots": s.interp_text.slots,
            "slope_slots": s.interp_text.slope_slots,
            "paint_wide": s.interp_text.paint_wide,
            "paint_regs": s.interp_text.paint_regs,
            "paint_slots": s.interp_text.paint_slots,
            "paint_grids": s.interp_text.paint_grids,
        })
    } else {
        serde_json::Value::Null
    };
    let fixed = json!({
        "meta_aidx": s.meta_aidx,
        "meta_ops": s.meta_ops,
        "prg_len": prg_len,
        "tree_at": tree_at,
        "surf_at": surf_at,
        "moment_at": s.moment_at,
        "moment_words": s.moving.as_ref().map_or(0, |m| m.moment_words()),
        "grids_at": s.grids_at,
        "fence_at": s.fence_at,
        "has_moving": s.moving.is_some(),
        "marched": s.marched,
        "interp": interp_json,
        "compiled_groups": compiled_groups,
        "hybrid": hybrid_json,
        "compiled_empty": compiled_empty,
        "compiled_paint": compiled_paint,
        "geo_offset": geo_offset,
    });
    let serde_json::Value::Object(m) = fixed else { unreachable!() };
    m
}

/// A delta (`INKD`, the header and layout of `encode`'s) from the scene a client holds as
/// `base_revision` to `s` (that scene after `patch`, `Scene::patch`) as `revision`: what changes
/// (the patch's words, the bodies, instances, looks, motion and bounds, as `encode` writes them),
/// and none of what a patch keeps (the scene's words before, its formulas' shader code).
///
/// `held`: the motion table the client holds as `base_revision`'s, where it keeps its motion's
/// tables across a delta that says `motion_kept`. Where `motion` is the same and every moment
/// comes from the manifest's program (no sampled rows), the delta carries no motion tables.
#[allow(clippy::too_many_arguments)]
pub fn encode_delta(
    base_revision: u64,
    revision: u64,
    patch: &GeoPatch,
    name: &str,
    labels: &[String],
    s: &Scene,
    tables: &Tables,
    motion: Option<&Table>,
    held: Option<Option<&Table>>,
    frame: Frame,
) -> Result<Vec<u8>, String> {
    let (manifest, bin) = delta_parts(base_revision, revision, patch, name, labels, s, tables, motion, held)?;
    framed(b"INKD", 1, &manifest, &[&bin], frame)
}

/// A delta's manifest and payload (`encode_delta`).
#[allow(clippy::too_many_arguments)]
fn delta_parts(
    base_revision: u64,
    revision: u64,
    patch: &GeoPatch,
    name: &str,
    labels: &[String],
    s: &Scene,
    tables: &Tables,
    motion: Option<&Table>,
    held: Option<Option<&Table>>,
) -> Result<(serde_json::Map<String, serde_json::Value>, Vec<u8>), String> {
    let geo_bytes = geo_words(s) * 4;
    if patch.at as usize + patch.words.len() != geo_words(s) {
        return Err(format!("a patch of {} words at {}: not the end of the scene's {} words", patch.words.len(), patch.at, geo_words(s)));
    }
    let mut bin: Vec<u8> = bytemuck::cast_slice(&patch.words).to_vec();
    pad16(&mut bin);
    let motion_kept = held == Some(motion) && !samples_moments(s);
    let mut manifest = changing(name, labels, s, tables, motion, motion_kept, &mut bin);
    let delta = json!({
        "base_revision": base_revision,
        "revision": revision,
        "geo_mode": if patch.words.is_empty() { "unchanged" } else { "append" },
        "base_geo_words": patch.at,
        "patch_geo_offset": 0,
        "patch_geo_bytes": patch.words.len() * 4,
        "patch_ops_offsets": patch.ops,
    });
    manifest.extend(delta.as_object().unwrap().clone());
    if motion_kept {
        manifest.insert("motion_kept".into(), json!(true));
    }
    manifest.insert("geo_bytes".into(), json!(geo_bytes));
    Ok((manifest, bin))
}

fn geo_words(s: &Scene) -> usize {
    s.meta.len() + s.tree.len() + s.surf.len()
}

/// `[magic | version | json_len | bin_len | json, padded to 16 | bin]`, each section gzipped
/// (as the version after `plain`, the plain frame's) or not; `bin` is `slices` end to end, never
/// copied into one.
fn framed(magic: &[u8; 4], plain: u32, manifest: &serde_json::Map<String, serde_json::Value>, slices: &[&[u8]], frame: Frame) -> Result<Vec<u8>, String> {
    let json_bytes = serde_json::to_vec(manifest).map_err(|e| format!("encoding manifest: {e}"))?;
    let gzipped;
    let gzipped_slice;
    let (version, json, body_slices): (u32, &[u8], &[&[u8]]) = match frame.compression() {
        None => (plain, &json_bytes[..], slices),
        Some(level) => {
            gzipped = rayon::join(|| gzip_slices(&[&json_bytes], level), || gzip_slices(slices, level));
            gzipped_slice = [gzipped.1.as_slice()];
            (plain + 1, &gzipped.0[..], &gzipped_slice)
        }
    };
    let bin_len: usize = body_slices.iter().map(|s| s.len()).sum();
    let json_len_u32 = u32::try_from(json.len()).map_err(|_| format!("bundle manifest exceeds 4 GiB ({} bytes)", json.len()))?;
    let bin_len_u32 = u32::try_from(bin_len).map_err(|_| format!("bundle payload exceeds 4 GiB ({bin_len} bytes)"))?;
    let mut out = Vec::with_capacity(16 + json.len() + 16 + bin_len);
    out.extend_from_slice(magic);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&json_len_u32.to_le_bytes());
    out.extend_from_slice(&bin_len_u32.to_le_bytes());
    out.extend_from_slice(json);
    pad16(&mut out);
    for s in body_slices {
        out.extend_from_slice(s);
    }
    Ok(out)
}

/// A bundle's or a delta's `(magic, version, manifest, payload)`, gzipped or plain: `framed` undone.
pub fn decode(bytes: &[u8]) -> Result<([u8; 4], u32, serde_json::Value, Vec<u8>), String> {
    use std::io::Read;
    let word = |at: usize| bytes.get(at..at + 4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).ok_or("a bundle shorter than its header");
    let (version, json_len, bin_len) = (word(4)?, word(8)? as usize, word(12)? as usize);
    let magic: [u8; 4] = bytes[..4].try_into().unwrap();
    let bin_at = (16 + json_len).div_ceil(16) * 16;
    let (Some(json_gz), Some(bin_gz)) = (bytes.get(16..16 + json_len), bytes.get(bin_at..bin_at + bin_len)) else {
        return Err(format!("a bundle of {} bytes, shorter than its header says", bytes.len()));
    };
    let gzipped = match (&magic, version) {
        (b"INKB", 3) | (b"INKD", 2) => true,
        (b"INKB", 2) | (b"INKD", 1) => false,
        _ => return Err(format!("{} version {version}: neither a bundle nor a delta this reads", String::from_utf8_lossy(&magic))),
    };
    let gunzip = |gz: &[u8]| {
        if !gzipped {
            return Ok(gz.to_vec());
        }
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(gz).read_to_end(&mut out).map(|_| out).map_err(|e| format!("inflating a bundle: {e}"))
    };
    let manifest = serde_json::from_slice(&gunzip(json_gz)?).map_err(|e| format!("a bundle's manifest: {e}"))?;
    Ok((magic, version, manifest, gunzip(bin_gz)?))
}

/// The bytes one compressor takes (`gzip`): 256 KiB is 8x the 32 KiB deflate sliding window
/// (preserving compression ratio within ~0.2% of 1 MiB) while letting 2-15 MB bundles saturate
/// multi-core CPUs during level-6 encode.
const GZIP_CHUNK: usize = 256 << 10;

/// Group `slices` into zero-copy multi-slice chunks of at most `chunk_size` bytes so tiny
/// adjacent slices (like 16-byte alignment pads) share a deflate stream instead of emitting
/// redundant sync-flushed blocks.
fn chunk_slices<'a>(slices: &[&'a [u8]], chunk_size: usize) -> Vec<Vec<&'a [u8]>> {
    let mut chunks: Vec<Vec<&'a [u8]>> = Vec::new();
    let mut cur: Vec<&'a [u8]> = Vec::new();
    let mut cur_len = 0usize;
    for &s in slices {
        let mut rem = s;
        while !rem.is_empty() {
            let take = (chunk_size - cur_len).min(rem.len());
            cur.push(&rem[..take]);
            cur_len += take;
            rem = &rem[take..];
            if cur_len == chunk_size {
                chunks.push(std::mem::take(&mut cur));
                cur_len = 0;
            }
        }
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}

/// `slices` gzipped (RFC 1952) as one member without concatenating them first, each `GZIP_CHUNK`
/// deflated in parallel: raw deflate streams ending on a sync flush (byte-aligned, not final)
/// except the last, their CRCs combined.
fn gzip_slices(slices: &[&[u8]], level: Compression) -> Vec<u8> {
    let total_len: usize = slices.iter().map(|s| s.len()).sum();
    let chunks = chunk_slices(slices, GZIP_CHUNK);
    let n = chunks.len();
    let deflated: Vec<(Vec<u8>, Crc)> = if n == 0 {
        vec![deflate_chunk(&[], level, true)]
    } else if n == 1 {
        vec![deflate_chunk(&chunks[0], level, true)]
    } else {
        chunks.into_par_iter().enumerate().map(|(i, parts)| deflate_chunk(&parts, level, i + 1 == n)).collect()
    };
    let mut out = Vec::with_capacity(18 + deflated.iter().map(|d| d.0.len()).sum::<usize>());
    // (No name, no time, OS unknown.)
    out.extend_from_slice(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff]);
    let mut crc = Crc::new();
    for (d, c) in &deflated {
        out.extend_from_slice(d);
        crc.combine(c);
    }
    out.extend_from_slice(&crc.sum().to_le_bytes());
    out.extend_from_slice(&(total_len as u32).to_le_bytes());
    out
}

/// `parts` as one raw deflate stream: ended (`last`), or on a sync flush another may follow.
fn deflate_chunk(parts: &[&[u8]], level: Compression, last: bool) -> (Vec<u8>, Crc) {
    let total: usize = parts.iter().map(|p| p.len()).sum();
    let mut crc = Crc::new();
    let mut c = Compress::new(level, false);
    // A non-final chunk must have room for the entire sync flush. When
    // miniz exhausts the output it can return on the next call after just
    // draining a pending block, without ever writing the sync marker. Use
    // extra space for incompressible data and block headers.
    let mut out = Vec::with_capacity(if last { total / 2 + 64 } else { total + total.div_ceil(8) + 64 });
    let mut fed = 0u64;
    for &part in parts {
        crc.update(part);
        let target = fed + part.len() as u64;
        while c.total_in() < target {
            if out.len() == out.capacity() {
                out.reserve(out.capacity().max(4096));
            }
            let off = (c.total_in() - fed) as usize;
            c.compress_vec(&part[off..], &mut out, FlushCompress::None).expect("deflating to memory");
        }
        fed = target;
    }
    let flush = if last { FlushCompress::Finish } else { FlushCompress::Sync };
    loop {
        if out.len() == out.capacity() {
            out.reserve(out.capacity().max(4096));
        }
        let status = c.compress_vec(&[], &mut out, flush).expect("deflating to memory");
        // (Flushed once the output kept room: zlib's `deflate` contract.)
        let flushed = if last { status == Status::StreamEnd } else { out.len() < out.capacity() };
        if flushed {
            return (out, crc);
        }
    }
}

/// Whether a bundle of `s` samples its moments in rows (`changing`): only where no program can
/// give them (`moment_program`).
fn samples_moments(s: &Scene) -> bool {
    s.moving.as_deref().is_some_and(|m| m.moment_words() > 0 && moment_program(m).is_none())
}

/// Only the ancestors of the uploaded words, in Moving::moment order: the player evaluates them
/// at any time. None where a step reads a grid (the browser has no native f64 grid sampler):
/// then the moments are sampled in rows at the motion's times.
fn moment_program(moving: &crate::shapes::Moving) -> Option<serde_json::Value> {
    use crate::compiled::{GRID, arity};
    let mut steps = Vec::new();
    let mut outputs = Vec::new();
    for (f, roots) in moving.moment_formulas() {
        let frontier = || f.moment_frontier(roots).map(|i| i as usize);
        if frontier().next().is_none() {
            continue;
        }
        let mut needed = vec![false; f.code.len()];
        for i in frontier() {
            needed[i] = true;
        }
        for (i, s) in f.code.iter().enumerate().rev() {
            if needed[i] {
                for &j in &[s.a, s.b, s.c][..arity(s.op)] {
                    needed[j as usize] = true;
                }
            }
        }
        let mut slot = vec![0; f.code.len()];
        for (i, s) in f.code.iter().enumerate().filter(|(i, _)| needed[*i]) {
            slot[i] = steps.len();
            let step = match s.op {
                GRID => return None,
                0 if !s.v.is_finite() => return None,
                0 => json!([0, s.v]),
                op => {
                    let mut row = vec![op as usize];
                    row.extend([s.a, s.b, s.c][..arity(op)].iter().map(|&j| slot[j as usize]));
                    json!(row)
                }
            };
            steps.push(step);
        }
        outputs.extend(frontier().map(|i| slot[i]));
    }
    Some(json!({ "steps": steps, "outputs": outputs }))
}

/// The manifest's fields a patch may change (`encode_delta`), the motion's tables appended to
/// `bin` unless the client keeps those it holds (`kept`: no table offset then means anything).
fn changing(name: &str, labels: &[String], s: &Scene, tables: &Tables, motion: Option<&Table>, kept: bool, bin: &mut Vec<u8>) -> serde_json::Map<String, serde_json::Value> {
    changing_at(name, labels, s, tables, motion, kept, 0, bin)
}

#[allow(clippy::too_many_arguments)]
fn changing_at(
    name: &str,
    labels: &[String],
    s: &Scene,
    tables: &Tables,
    motion: Option<&Table>,
    kept: bool,
    base_offset: usize,
    bin: &mut Vec<u8>,
) -> serde_json::Map<String, serde_json::Value> {
    let moving_parts: Vec<_> =
        s.moving.as_ref().map(|m| m.parts.iter().filter(|p| p.bodies.len() > 1).map(|p| json!({ "body": p.body, "bodies": p.bodies })).collect()).unwrap_or_default();

    // (Bodies whose shape changes with time: the browser's history cannot carry them rigidly.)
    let deforming_bodies: Vec<u32> = s.moving.as_ref().map(|m| m.deforming().collect()).unwrap_or_default();

    let time_span = motion.and_then(|m| Some((*m.times.first()?, *m.times.last()?))).or_else(|| s.moving.as_ref().filter(|m| m.t1 > m.t0).map(|m| (m.t0, m.t1)));

    let moment_words = s.moving.as_ref().map_or(0, |m| m.moment_words()) as u32;
    let program = s.moving.as_deref().filter(|_| moment_words > 0).and_then(moment_program);
    // (Sampled rows' words: none where the program gives every moment.)
    let row_words = if program.is_some() { 0 } else { moment_words };

    let motion_json = if let Some((t0, t1)) = time_span {
        let (times, moving_instances, xf_offset, rigid_groups, group_xf_offset, member_rel_offset) = if let Some(m) = motion {
            let moving: Vec<usize> = m.moving();
            let nt = m.n_frames();
            if !m.groups.is_empty() && m.groups.len() * nt + moving.len() < moving.len() * nt {
                let (g_off, mut r_off) = ((base_offset + bin.len()) as u32, (base_offset + bin.len()) as u32);
                if !kept {
                    bin.extend_from_slice(bytemuck::cast_slice(&m.group_xf));
                    pad16(bin);
                    r_off = (base_offset + bin.len()) as u32;
                    for g in &m.groups {
                        bin.extend_from_slice(bytemuck::cast_slice(&g.rel));
                    }
                    pad16(bin);
                }
                let groups: Vec<Vec<usize>> = m.groups.iter().map(|g| g.members.clone()).collect();
                (m.times.clone(), moving, 0u32, Some(groups), Some(g_off), Some(r_off))
            } else {
                // (Each moving instance's group and offset, in `moving`'s order.)
                let mut of = vec![(0usize, IDENTITY); m.n_instances()];
                for (g, grp) in m.groups.iter().enumerate() {
                    for (&i, rel) in grp.members.iter().zip(&grp.rel) {
                        of[i] = (g, *rel);
                    }
                }
                let ng = m.groups.len();
                let off = (base_offset + bin.len()) as u32;
                for k in (0..nt).filter(|_| !kept) {
                    for &inst in &moving {
                        let (g, rel) = &of[inst];
                        let lead = &m.group_xf[k * ng + g];
                        let xf = if *rel == IDENTITY { *lead } else { mul34_f32(lead, rel) };
                        bin.extend_from_slice(bytemuck::cast_slice(&xf));
                    }
                }
                pad16(bin);
                (m.times.clone(), moving, off, None, None, None)
            }
        } else {
            let n = 120usize;
            let times: Vec<f64> = (0..=n).map(|i| t0 + (t1 - t0) * (i as f64 / n as f64)).collect();
            (times, Vec::new(), 0u32, None, None, None)
        };

        // (`kept` never samples: `encode_delta`.)
        let moments_offset = if row_words > 0
            && let Some(mv) = &s.moving
        {
            let off = bin.len();
            // Each time is independent. Write its row in place so even long
            // motion tables need no second copy before compression.
            let stride = row_words as usize * 4;
            bin.resize(off + times.len() * stride, 0);
            bin[off..].par_chunks_mut(stride).zip(&times).for_each(|(row, &t)| {
                row.copy_from_slice(bytemuck::cast_slice(&mv.moment(t)));
            });
            pad16(bin);
            (base_offset + off) as u32
        } else {
            0u32
        };

        let mut obj = json!({
            "times": times,
            "moving_instances": moving_instances,
            "xf_offset": xf_offset,
            "moments_offset": moments_offset,
            "moment_words": row_words,
        });
        if let Some(program) = program {
            obj["moment_program"] = program;
        }
        if let (Some(rg), Some(go), Some(ro)) = (rigid_groups, group_xf_offset, member_rel_offset) {
            obj["rigid_groups"] = json!(rg);
            obj["group_xf_offset"] = json!(go);
            obj["member_rel_offset"] = json!(ro);
        }
        obj
    } else {
        serde_json::Value::Null
    };

    let bodies: Vec<_> = s
        .placing
        .iter()
        .map(|p| {
            json!({
                "n": p.n,
                "anchor": p.anchor,
                "lo": p.lo,
                "unit": p.unit,
                "root": p.root,
                "depth": p.depth,
                "la": p.la,
                "empty": p.empty,
                "bounds_lo": p.bounds.0,
                "bounds_hi": p.bounds.1,
            })
        })
        .collect();

    let instances: Vec<_> = s
        .inst_body
        .iter()
        .enumerate()
        .map(|(i, &body)| {
            let irec = tables.irec.get(i).copied().unwrap_or([0, body, u32::MAX, 0]);
            json!({
                "path": labels.get(i).cloned().unwrap_or_else(|| format!("part {i}")),
                "body": body,
                "look": irec[1],
                "clear": (irec[0] & 1) != 0,
                "xf": s.xf[i],
            })
        })
        .collect();

    // (Whether a clear body is drawn from formulas, `clear_has_formulas`, or painted by one too.)
    let clear_formulas = |paint: bool| {
        s.inst_body.iter().enumerate().any(|(i, &b)| {
            let is_clear = tables.irec.get(i).is_some_and(|r| (r[0] & 1) != 0);
            if !is_clear {
                return false;
            }
            let has_refused = s.fitted_refused.iter().any(|&(_, rb)| rb == b);
            let has_moving_part = s.moving.as_ref().is_some_and(|m| m.parts.iter().any(|p| p.body == b && (!p.bodies.is_empty() || paint && p.paint.is_some())));
            has_refused || has_moving_part
        })
    };
    let (clear_needs_formulas, clear_has_formulas) = (clear_formulas(true), clear_formulas(false));
    let manifest = json!({
        "name": name,
        "lo": s.lo,
        "hi": s.hi,
        "cell": s.cell,
        "clear_needs_formulas": clear_needs_formulas,
        "clear_has_formulas": clear_has_formulas,
        "bodies": bodies,
        "shown": s.shown,
        "instances": instances,
        "looks": tables.looks,
        "moving_parts": moving_parts,
        "deforming_bodies": deforming_bodies,
        "time_span": time_span.map(|(a, b)| [a, b]),
        "motion": motion_json,
        "geo_bytes": geo_words(s) * 4,
    });
    let serde_json::Value::Object(m) = manifest else { unreachable!() };
    m
}

fn pad16(v: &mut Vec<u8>) {
    v.resize(v.len().next_multiple_of(16), 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gzip_of_many_chunks_is_one_member_any_inflater_reads() {
        use std::io::Read;
        // (Words with long runs and noise: chunks that compress, over three chunk bounds.)
        let bytes: Vec<u8> = (0..(3 * GZIP_CHUNK + 12345) as u32).map(|i| if i % 97 < 60 { (i / 4096) as u8 } else { (i.wrapping_mul(2_654_435_761) >> 13) as u8 }).collect();
        for b in [&bytes[..], &bytes[..10], &[]] {
            let gz = gzip_slices(&[b], Compression::default());
            let (mut one, mut many) = (Vec::new(), Vec::new());
            flate2::read::GzDecoder::new(&gz[..]).read_to_end(&mut one).unwrap();
            assert_eq!(one, b, "one member: {} bytes", b.len());
            let mut d = flate2::read::MultiGzDecoder::new(&gz[..]);
            d.read_to_end(&mut many).unwrap();
            assert_eq!(many, b);
        }
        assert!(gzip_slices(&[&bytes], Compression::default()).len() < bytes.len() / 2);
    }

    /// A scene of `tests/ink`, opened.
    fn opened(name: &str) -> (Scene, Tables, Option<Table>, Vec<String>) {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink").join(name);
        let opened = ink_open::open(&file, &Options { grid: 60.0, fit_grid: 60.0, ..Options::default() }).unwrap();
        let labels = opened.labels.clone();
        let (s, t, m) = opened.scene().unwrap();
        (s, t, m, labels)
    }

    /// `tests/ink/OWN`, and the models a checkout adds in the environment variable VAR (paths
    /// as PATH separates them, relative to this crate): the same test on designs of its own.
    fn models(own: &str, var: &str) -> Vec<std::path::PathBuf> {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let more = std::env::var_os(var).map(|v| std::env::split_paths(&v).map(|p| here.join(p)).collect::<Vec<_>>()).unwrap_or_default();
        std::iter::once(here.join("tests/ink").join(own)).chain(more).collect()
    }

    /// A timing belt's moments (tests/ink/belt-drive.ink: a tooth wraps every 1/7.5 s over 16 s),
    /// and those of the drives INK_TEST_DRIVES names.
    #[test]
    fn drive_moments_between_rigid_frames_match_native_through_every_tooth_wrap() {
        for file in models("belt-drive.ink", "INK_TEST_DRIVES") {
            drive_moments_match_native(&file);
        }
    }

    fn drive_moments_match_native(file: &Path) {
        use crate::compiled::{Changing, Step, moment_word};
        let opened = ink_open::open(file, &Options { fit: false, boxes: 0, seconds: 0.0, ..Default::default() }).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let labels = opened.labels.clone();
        let (s, tables, motion) = opened.scene().unwrap();
        let mut bin = Vec::new();
        let manifest = changing("drive", &labels, &s, &tables, motion.as_ref(), false, &mut bin);
        let program = &manifest["motion"]["moment_program"];
        // (The program gives every moment: no row sampled beside it.)
        assert_eq!((manifest["motion"]["moment_words"].as_u64(), manifest["motion"]["moments_offset"].as_u64()), (Some(0), Some(0)), "{}", file.display());
        assert!(!samples_moments(&s), "{}", file.display());
        // Replay the wire operands with the kernel's scalar rules.
        let steps = program["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                let index = |j: usize| row[j].as_u64().unwrap_or_default() as u32;
                Step { op: index(0), a: index(1), b: index(2), c: index(3), v: row[1].as_f64().unwrap_or_default() }
            })
            .collect();
        let compact = Changing::new(steps);
        let outputs = program["outputs"].as_array().unwrap();
        let native = s.moving.unwrap();
        assert!(!outputs.is_empty(), "{}", file.display());
        let wraps = (1..=120).flat_map(|i| {
            let t = i as f64 / 7.5;
            [t.next_down(), t, t.next_up().min(16.0)]
        });
        for t in (0..=1024).map(|i| i as f64 / 64.0).chain(wraps) {
            let values = compact.values(t, [0.0; 3]);
            let words: Vec<_> = outputs.iter().map(|j| moment_word(values[j.as_u64().unwrap() as usize]).to_bits()).collect();
            assert_eq!(words, native.moment(t), "{}: t = {t}", file.display());
        }
    }

    /// Every formula shader text a scene makes: the bundle's (`fixed_manifest`) and a native
    /// viewer's (lit/compile.rs: each held set's groups, the clear walls', the paints').
    fn formula_texts(s: &Scene) -> Vec<String> {
        use crate::shapes::{Group, Held};
        let m = s.moving.as_ref().expect("formulas");
        let mut out = vec![s.changing_wgsl(), m.wgsl_paint()];
        let manifest = fixed_manifest(s);
        let strings = |v: &serde_json::Value| -> Vec<String> {
            match v {
                serde_json::Value::String(t) => vec![t.clone()],
                serde_json::Value::Array(a) => a.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect(),
                _ => Vec::new(),
            }
        };
        for key in ["compiled_groups", "compiled_paint", "compiled_empty"] {
            out.extend(strings(&manifest[key]));
        }
        out.extend(strings(&manifest["hybrid"]["moving"]));
        for held in [Held::Ranged, Held::Sampled, Held::Native] {
            for g in m.groups(crate::shapes::GROUP_STEPS, usize::MAX, held).unwrap() {
                out.push(m.wgsl_group(&g));
                out.push(m.wgsl_sampled(&g));
            }
        }
        let ids = m.ids();
        let painted: Vec<usize> = (0..m.parts.len()).collect();
        out.push(m.wgsl_clear(&Group { code: ids.clone(), mine: ids }, &painted));
        out
    }

    /// A whole build's formula shader text is its formulas' alone: two builds of
    /// tests/ink/mixed.ink (a formula, a paint, a grid) whose still twin differs, so that more
    /// of the scene's words come before its formulas', make the same text byte for byte. A
    /// browser's pipelines (keyed by their text: web/src/pipelines.ts) and a native viewer's are
    /// then kept across the rebuild, so a fitted body that changes never recompiles them.
    #[test]
    fn a_whole_build_keeps_its_formulas_text_when_a_fitted_body_changes() {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/mixed.ink");
        let plain = std::fs::read_to_string(&file).unwrap();
        let cut = plain.replace("(body twin (shape (box 10 10 10))", "(body twin (shape (subtract (box 10 10 10) (cylinder-z 3 20) (move (box 4 4 4) 5 5 5)))");
        assert_ne!(plain, cut);
        let options = Options { grid: 60.0, fit_grid: 60.0, fit_in_background: false, ..Options::default() };
        let build = |source: &str| {
            let doc = ink::load_str(source, "mixed", file.parent().unwrap()).unwrap();
            ink_open::open_doc(doc, &file, &options).unwrap().scene().unwrap().0
        };
        let (a, b) = (build(&plain), build(&cut));
        let m = a.moving.as_ref().unwrap();
        assert!(!m.grids.is_empty() && m.parts.iter().any(|p| p.paint.is_some()) && a.interp.is_ok() && a.marched > 0, "a formula, a paint and a grid");
        assert_ne!(a.moment_at, b.moment_at, "the twin's words come before the formulas'");
        let (ta, tb) = (formula_texts(&a), formula_texts(&b));
        assert_eq!(ta.len(), tb.len());
        for (k, (x, y)) in ta.iter().zip(&tb).enumerate() {
            assert!(x == y, "text {k} differs ({} and {} bytes)", x.len(), y.len());
        }
    }

    #[test]
    fn a_bundle_decodes_to_its_manifest_and_payload_exactly_gzipped_or_plain() {
        let (s, t, m, labels) = opened("moving.ink");
        let (manifest, bin, _) = bundle_parts("moving", &labels, &s, &t, m.as_ref());
        let json = serde_json::to_vec(&manifest).unwrap();
        let mut sizes = Vec::new();
        for (frame, version) in [(Frame::Gzipped, 3), (Frame::Plain, 2)] {
            let (bytes, geo_bytes) = encode("moving", &labels, &s, &t, m.as_ref(), frame).unwrap();
            let (magic, got_version, got, got_bin) = decode(&bytes).unwrap();
            assert_eq!((&magic, got_version), (b"INKB", version));
            assert_eq!(got, serde_json::Value::Object(manifest.clone()));
            assert!(got_bin == bin, "the payload byte for byte");
            assert_eq!(got_bin[..geo_bytes], *bytemuck::cast_slice::<u32, u8>(&[&s.meta[..], &s.tree, bytemuck::cast_slice(&s.surf)].concat()));
            assert!(got["motion"].is_object() && s.meta_ops > s.meta_aidx);
            sizes.push(bytes.len());
        }
        assert_eq!(sizes[1], (16 + json.len()).div_ceil(16) * 16 + bin.len(), "plain: the header, the manifest padded, the payload");
        assert!(sizes[0] < sizes[1], "gzipped smaller than plain");
    }

    #[test]
    fn a_delta_decodes_to_its_manifest_and_patch_exactly() {
        let (s, t, m, labels) = opened("moving.ink");
        let words = geo_words(&s);
        // (The scene's last words as the patch: the end of its geometry.)
        let patch = GeoPatch { at: (words - s.surf.len().min(64)) as u32, words: bytemuck::cast_slice(&s.surf[s.surf.len() - s.surf.len().min(64)..]).to_vec(), ops: Vec::new() };
        let (manifest, bin) = delta_parts(5, 6, &patch, "moving", &labels, &s, &t, m.as_ref(), None).unwrap();
        for (frame, version) in [(Frame::Gzipped, 2), (Frame::Plain, 1)] {
            let bytes = encode_delta(5, 6, &patch, "moving", &labels, &s, &t, m.as_ref(), None, frame).unwrap();
            let (magic, got_version, got, got_bin) = decode(&bytes).unwrap();
            assert_eq!((&magic, got_version), (b"INKD", version));
            assert_eq!(got, serde_json::Value::Object(manifest.clone()));
            assert!(got_bin == bin);
            assert_eq!(got_bin[..patch.words.len() * 4], *bytemuck::cast_slice::<u32, u8>(&patch.words));
        }
    }

    #[test]
    fn a_delta_to_a_client_holding_the_same_motion_carries_no_motion_table() {
        let (s, t, m, labels) = opened("moving.ink");
        let m = m.expect("moving.ink's motion table");
        assert!(!samples_moments(&s), "moving.ink's moments come from a program");
        let patch = GeoPatch { at: geo_words(&s) as u32, words: Vec::new(), ops: Vec::new() };
        let parts = |held| delta_parts(5, 6, &patch, "moving", &labels, &s, &t, Some(&m), held).unwrap();
        let (sent, sent_bin) = parts(None);
        let (kept, kept_bin) = parts(Some(Some(&m)));
        assert!(sent.get("motion_kept").is_none() && sent_bin.len() >= m.group_xf.len() * 48, "{} bytes", sent_bin.len());
        assert_eq!((kept["motion_kept"].as_bool(), kept_bin.len()), (Some(true), 0), "kept: no table, no word");
        // (Everything else the same: the times, instances, groups and program the client reads.)
        let strip = |mut j: serde_json::Map<String, serde_json::Value>| {
            j.remove("motion_kept");
            for k in ["xf_offset", "group_xf_offset", "member_rel_offset", "moments_offset"] {
                j["motion"].as_object_mut().unwrap().remove(k);
            }
            j
        };
        assert_eq!(strip(kept), strip(sent));
        // A client holding other motion, or none, is sent the tables.
        let mut other = m.clone();
        other.times[0] -= 1.0;
        for held in [Some(None), Some(Some(&other))] {
            let (got, bin) = parts(held);
            assert!(got.get("motion_kept").is_none() && bin == sent_bin);
        }
        // Framed and read back.
        let (_, _, got, got_bin) = decode(&encode_delta(5, 6, &patch, "moving", &labels, &s, &t, Some(&m), Some(Some(&m)), Frame::Plain).unwrap()).unwrap();
        assert_eq!((got["motion_kept"].as_bool(), got_bin.len()), (Some(true), 0));
    }

    #[test]
    fn rigid_group_motion_compression_matches_per_instance_blend_at_midframes() {
        let rot_z = |ang: f32, tx: f32, ty: f32, tz: f32| -> [f32; 12] {
            let (s, c) = ang.sin_cos();
            [c, -s, 0.0, tx, s, c, 0.0, ty, 0.0, 0.0, 1.0, tz]
        };
        let rel1 = [1.0f32, 0.0, 0.0, 12.5, 0.0, 1.0, 0.0, -7.25, 0.0, 0.0, 1.0, 3.0];
        let rel2 = rot_z(0.7, -4.0, 9.0, -2.0);
        let frames: Vec<Vec<[f32; 12]>> = (0..=10)
            .map(|k| {
                let u = k as f32 / 10.0;
                let lead_a = rot_z(u * 1.2, 50.0 * u, -20.0 * u, 5.0 * u);
                let lead_b = rot_z(-u * 2.5, 0.0, 0.0, 10.0);
                vec![lead_a, mul34_f32(&lead_a, &rel1), mul34_f32(&lead_a, &rel2), lead_b]
            })
            .collect();
        let times: Vec<f64> = (0..=10).map(|k| k as f64 * 0.1).collect();
        let table = Table::made(times, frames.clone());
        let groups: Vec<&[usize]> = table.groups.iter().map(|g| &g.members[..]).collect();
        assert_eq!(groups, [&[0, 1, 2][..], &[3]], "4 moving instances collapse to 2 rigid groups");
        for s in [0.25f64, 0.5, 0.75] {
            let (_, got) = table.at(0.3 + s * 0.1);
            for inst in 0..4 {
                // (Each instance blended on its own track, as before the table kept groups.)
                let (a, b) = (frames[3][inst].map(|v| v as f64), frames[4][inst].map(|v| v as f64));
                let expected = crate::blend::blend(&a, &b, s).0;
                for c in 0..12 {
                    assert!((got[inst][c] as f64 - expected[c]).abs() < 1e-3, "inst {inst} comp {c}: {} vs {}", got[inst][c], expected[c]);
                }
            }
        }
        let (s, t, _, labels) = opened("moving.ink");
        let mut bin = Vec::new();
        let manifest = changing("rigid", &labels, &s, &t, Some(&table), false, &mut bin);
        let motion = &manifest["motion"];
        assert_eq!(motion["rigid_groups"], json!([[0, 1, 2], [3]]));
        let go = motion["group_xf_offset"].as_u64().unwrap() as usize;
        let ro = motion["member_rel_offset"].as_u64().unwrap() as usize;
        assert_eq!(bin[go..go + 11 * 2 * 48], *bytemuck::cast_slice::<[f32; 12], u8>(&table.group_xf));
        let rels: Vec<[f32; 12]> = table.groups.iter().flat_map(|g| g.rel.iter().copied()).collect();
        assert_eq!(bin[ro..ro + 4 * 48], *bytemuck::cast_slice::<[f32; 12], u8>(&rels));
    }

    #[test]
    fn a_full_output_buffer_does_not_swallow_the_chunk_boundary() {
        // A run followed by noise fills the output as miniz consumes the
        // final input. The second chunk must start on a byte boundary.
        let mut x = 11u32;
        let mut bytes: Vec<u8> = (0..=GZIP_CHUNK)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        bytes[..109_600].fill(0);
        let gz = gzip_slices(&[&bytes], Compression::default());
        let mut decoded = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&gz[..]), &mut decoded).unwrap();
        assert_eq!(decoded, bytes);
    }

    #[test]
    fn gzip_slices_round_trips_empty_small_and_multi_chunk_inputs() {
        use std::io::Read;
        let big: Vec<u8> = (0..(GZIP_CHUNK + 12345)).map(|i| (i.wrapping_mul(31) & 0xff) as u8).collect();
        let cases: &[&[&[u8]]] = &[&[], &[&[], &[]], &[b"x"], &[b"x", b"", b"y"], &[&big[..GZIP_CHUNK], b"x", b""], &[b"hello ", b"", b"world"], &[&big[..], &[0u8; 12], b"tail"]];
        for level in [Compression::fast(), Compression::default(), Compression::best()] {
            for slices in cases {
                let expected: Vec<u8> = slices.iter().flat_map(|s| s.iter().copied()).collect();
                let gz = gzip_slices(slices, level);
                let mut decoded = Vec::new();
                let mut stream = &gz[..];
                flate2::bufread::GzDecoder::new(&mut stream).read_to_end(&mut decoded).unwrap();
                assert!(stream.is_empty(), "trailing data after the first member");
                let mut crc = Crc::new();
                crc.update(&expected);
                assert_eq!(&gz[gz.len() - 8..gz.len() - 4], &crc.sum().to_le_bytes());
                assert_eq!(&gz[gz.len() - 4..], &(expected.len() as u32).to_le_bytes());
                assert_eq!(decoded, expected);
            }
        }
    }

    #[test]
    fn configurable_compression_levels_decode_identically_and_default_beats_fast() {
        let (s, t, m, labels) = opened("moving.ink");
        let (plain_bytes, _) = encode("moving", &labels, &s, &t, m.as_ref(), Frame::Plain).unwrap();
        let (_, _, plain_manifest, plain_bin) = decode(&plain_bytes).unwrap();
        let (fast_bytes, _) = encode("moving", &labels, &s, &t, m.as_ref(), Frame::GzippedLevel(1)).unwrap();
        let (default_bytes, _) = encode("moving", &labels, &s, &t, m.as_ref(), Frame::Gzipped).unwrap();
        let (lvl6_bytes, _) = encode("moving", &labels, &s, &t, m.as_ref(), Frame::GzippedLevel(6)).unwrap();
        let (clamped_bytes, _) = encode("moving", &labels, &s, &t, m.as_ref(), Frame::GzippedLevel(99)).unwrap();
        assert_eq!(default_bytes, lvl6_bytes, "Frame::Gzipped defaults to level 6");
        assert!(default_bytes.len() <= fast_bytes.len(), "level 6 ({}) should be no larger than level 1 ({})", default_bytes.len(), fast_bytes.len());
        for bytes in [&fast_bytes, &default_bytes, &clamped_bytes] {
            let (magic, ver, manifest, bin) = decode(bytes).unwrap();
            assert_eq!((&magic, ver), (b"INKB", 3));
            assert_eq!(manifest, plain_manifest);
            assert_eq!(bin, plain_bin);
        }
    }
}
