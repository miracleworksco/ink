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
use crate::scene::{GeoPatch, Placing, Scene};
use flate2::{Compress, Compression, Crc, FlushCompress, Status};
use rayon::prelude::*;
use serde::Serialize;
use serde_json::{Value, json};
use std::borrow::Cow;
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

    // (The player's Bank 0: web/src/geometry.ts.)
    let max_gpu_buffer_bytes = geo_bytes.min(128 << 20);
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

// A placement is the one manifest row repeated for every occurrence. Write
// it straight to the frame instead of building a JSON object and twelve
// numbers per row, then copying them all into the enclosing object.
#[derive(Serialize)]
struct Placement<'a> {
    path: Cow<'a, str>,
    body: u32,
    look: u32,
    clear: bool,
    // The old JSON values wrote each f32 as the exact value widened to f64.
    #[serde(serialize_with = "transform")]
    xf: &'a [f32; 12],
}

fn transform<S: serde::Serializer>(xf: &[f32; 12], serializer: S) -> Result<S::Ok, S::Error> {
    xf.map(f64::from).serialize(serializer)
}

#[derive(Serialize)]
struct Manifest<'a> {
    name: &'a str,
    lo: [f64; 3],
    hi: [f64; 3],
    cell: f64,
    clear_needs_formulas: bool,
    clear_has_formulas: bool,
    bodies: Vec<Value>,
    shown: Vec<u32>,
    instances: Vec<Placement<'a>>,
    #[serde(serialize_with = "looks")]
    looks: &'a [[f32; 8]],
    moving_parts: Vec<Value>,
    deforming_bodies: Vec<u32>,
    time_span: Option<[f64; 2]>,
    motion: Value,
    geo_bytes: usize,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

fn looks<S: serde::Serializer>(rows: &[[f32; 8]], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(rows.iter().map(|row| row.map(f64::from)))
}

pub fn encode(name: &str, labels: &[String], s: &Scene, tables: &Tables, motion: Option<&Table>, frame: Frame) -> Result<(Vec<u8>, usize), String> {
    let (manifest, tail_bin, geo_bytes, geo_padded) = bundle_parts_split(name, labels, s, tables, motion);
    let pad = [0u8; 16];
    // (On this machine the page is given the DAGs as it uploads them: of a printer it rewrote 55 MB each time.)
    let meta: &[u8] = bytemuck::cast_slice(&s.meta);
    let (at, ops) = s.ops_reg64().filter(|_| frame == Frame::Plain).unwrap_or((meta.len(), &[]));
    let slices: [&[u8]; 7] = [&meta[..at], ops, &meta[at + ops.len()..], bytemuck::cast_slice(&s.tree), bytemuck::cast_slice(&s.surf), &pad[..geo_padded - geo_bytes], &tail_bin];
    let out = framed(b"INKB", 2, &manifest, &slices, frame)?;
    Ok((out, geo_bytes))
}

fn bundle_parts_split<'a>(name: &'a str, labels: &'a [String], s: &'a Scene, tables: &'a Tables, motion: Option<&Table>) -> (Manifest<'a>, Vec<u8>, usize, usize) {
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
    manifest.extra.extend(fixed);
    if !s.patch_ops.is_empty() {
        manifest.extra.insert("patch_ops_offsets".into(), json!(s.patch_ops));
    }
    (manifest, tail_bin, geo_bytes, geo_padded)
}

#[cfg(test)]
fn fields(manifest: Manifest<'_>) -> serde_json::Map<String, Value> {
    let Value::Object(m) = json!(manifest) else { unreachable!() };
    m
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
    (fields(manifest), bin, geo_bytes)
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
        "compiled_ranges": s.moving.as_ref().filter(|_| s.marched > 0).and_then(|m| m.wgsl_ranges()),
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
fn delta_parts<'a>(
    base_revision: u64,
    revision: u64,
    patch: &GeoPatch,
    name: &'a str,
    labels: &'a [String],
    s: &'a Scene,
    tables: &'a Tables,
    motion: Option<&Table>,
    held: Option<Option<&Table>>,
) -> Result<(Manifest<'a>, Vec<u8>), String> {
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
    manifest.extra.extend(delta.as_object().unwrap().clone());
    if motion_kept {
        manifest.extra.insert("motion_kept".into(), json!(true));
    }
    Ok((manifest, bin))
}

fn geo_words(s: &Scene) -> usize {
    s.meta.len() + s.tree.len() + s.surf.len()
}

/// `[magic | version | json_len | bin_len | json, padded to 16 | bin]`, each section gzipped
/// (as the version after `plain`, the plain frame's) or not; `bin` is `slices` end to end, never
/// copied into one.
fn framed(magic: &[u8; 4], plain: u32, manifest: &Manifest<'_>, slices: &[&[u8]], frame: Frame) -> Result<Vec<u8>, String> {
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
fn changing<'a>(name: &'a str, labels: &'a [String], s: &'a Scene, tables: &'a Tables, motion: Option<&Table>, kept: bool, bin: &mut Vec<u8>) -> Manifest<'a> {
    changing_at(name, labels, s, tables, motion, kept, 0, bin)
}

#[allow(clippy::too_many_arguments)]
fn changing_at<'a>(
    name: &'a str,
    labels: &'a [String],
    s: &'a Scene,
    tables: &'a Tables,
    motion: Option<&Table>,
    kept: bool,
    base_offset: usize,
    bin: &mut Vec<u8>,
) -> Manifest<'a> {
    let moving_parts: Vec<_> = s
        .moving
        .as_ref()
        .map(|m| m.parts.iter().filter(|p| p.bodies.len() > 1).map(|p| json!({ "body": p.body, "bodies": p.bodies, "ranged": p.ranged().then_some(p.first) })).collect())
        .unwrap_or_default();

    // (Bodies whose shape changes with time: the browser's history cannot carry them rigidly.)
    let deforming_bodies: Vec<u32> = s.moving.as_ref().map(|m| m.deforming().collect()).unwrap_or_default();

    let time_span = motion.and_then(|m| Some((*m.times.first()?, *m.times.last()?))).or_else(|| s.moving.as_ref().filter(|m| m.t1 > m.t0).map(|m| (m.t0, m.t1)));

    let moment_words = s.moving.as_ref().map_or(0, |m| m.moment_words()) as u32;
    let program = s.moving.as_deref().filter(|_| moment_words > 0).and_then(moment_program);
    // (Sampled rows' words: none where the program gives every moment.)
    let row_words = if program.is_some() { 0 } else { moment_words };

    let told = Told::of(s);
    let belts = belts(s, motion, &told, base_offset, bin);
    let motion_json = if let Some((t0, t1)) = time_span {
        let (times, moving_instances, xf_offset, rigid_groups, group_xf_offset, member_rel_offset) = if let Some(m) = motion {
            let moving: Vec<usize> = m.moving().into_iter().filter(|&i| s.piece_of[i].is_none()).collect();
            let nt = m.n_frames();
            // (A belt's frames ride the groups.)
            if !m.trains.trains.is_empty() || !m.groups.is_empty() && m.groups.len() * nt + moving.len() < moving.len() * nt {
                let (g_off, mut r_off) = ((base_offset + bin.len()) as u32, (base_offset + bin.len()) as u32);
                if !kept {
                    bin.extend_from_slice(bytemuck::cast_slice(&m.group_xf));
                    pad16(bin);
                    r_off = (base_offset + bin.len()) as u32;
                    for g in &m.groups {
                        for (_, rel) in g.members.iter().zip(&g.rel).filter(|(i, _)| told.part(**i).is_some()) {
                            bin.extend_from_slice(bytemuck::cast_slice(rel));
                        }
                    }
                    pad16(bin);
                }
                let groups: Vec<Vec<usize>> = m.groups.iter().map(|g| g.members.iter().filter_map(|&i| told.part(i)).collect()).collect();
                (m.times.clone(), told.parts_of(&moving), 0u32, Some(groups), Some(g_off), Some(r_off))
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
                (m.times.clone(), told.parts_of(&moving), off, None, None, None)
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

    let body = |p: &Placing| {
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
    };
    let mut bodies: Vec<_> = s.placing.iter().map(body).collect();

    // (A belt told of by one of its pieces has no body of its own: one with nothing in it, as large as they reach.)
    let mut shown = s.shown.clone();
    let mut stands = |i: usize| {
        shown.push(bodies.len() as u32);
        bodies.push(body(&Placing { empty: true, bounds: told.reach(s, i), ..s.placing[s.shown[s.inst_body[i] as usize] as usize] }));
        (shown.len() as u32 - 1, &IDENTITY)
    };
    let instances: Vec<_> = told
        .instances
        .iter()
        .map(|&i| {
            let (body, xf) = if s.piece_of[i].is_some() { stands(i) } else { (s.inst_body[i], &s.xf[i]) };
            let irec = tables.irec.get(i).copied().unwrap_or([0, s.inst_body[i], u32::MAX, 0]);
            let path = labels.get(i).map_or_else(|| Cow::Owned(format!("part {i}")), |p| Cow::Borrowed(p.as_str()));
            Placement { path, body, look: irec[1], clear: (irec[0] & 1) != 0, xf }
        })
        .collect();

    // (Whether a clear body is drawn from formulas, `clear_has_formulas`, or painted by one too.)
    let clear_formulas = |paint: bool| s.inst_body.iter().enumerate().any(|(i, &b)| tables.irec.get(i).is_some_and(|r| (r[0] & 1) != 0) && by_formula(s, b, paint));
    let (clear_needs_formulas, clear_has_formulas) = (clear_formulas(true), clear_formulas(false));
    // (The wires wherever they hang along the timeline: the floor is under them all along.)
    let (mut lo, mut hi) = (s.lo, s.hi);
    for (h, p) in s.hung.iter().flat_map(|h| h.at.iter().map(move |p| (h, p))) {
        for k in 0..3 {
            (lo[k], hi[k]) = (lo[k].min(p[k] - h.radius), hi[k].max(p[k] + h.radius));
        }
    }
    Manifest {
        name,
        lo: lo.map(f64::from),
        hi: hi.map(f64::from),
        cell: s.cell.into(),
        clear_needs_formulas,
        clear_has_formulas,
        bodies,
        shown,
        instances,
        looks: &tables.looks,
        moving_parts,
        deforming_bodies,
        time_span: time_span.map(|(a, b)| [a, b]),
        motion: motion_json,
        geo_bytes: geo_words(s) * 4,
        extra: belts.into_iter().map(|b| ("belts".to_string(), b)).collect(),
    }
}

/// Whether slot `b`'s body is drawn from a formula (its refused boxes, a part's windows), or `paint`ed by one.
fn by_formula(s: &Scene, b: u32, paint: bool) -> bool {
    s.fitted_refused.iter().any(|&(_, of)| of == b)
        || s.moving.as_ref().is_some_and(|m| m.parts.iter().any(|p| p.body == b && (!p.bodies.is_empty() || paint && p.paint.is_some())))
}

/// The instances a manifest lists: one a part, a belt's many pieces told as the belt alone (`belts` says them).
struct Told {
    /// The scene's instance of each.
    instances: Vec<usize>,
    /// Each scene instance's own among them, if it is one a part.
    part: Vec<Option<usize>>,
}

impl Told {
    fn of(s: &Scene) -> Told {
        let instances: Vec<usize> = s.listed().collect();
        let mut part = vec![None; s.inst_body.len()];
        for (k, &i) in instances.iter().enumerate() {
            part[i] = Some(k);
        }
        Told { instances, part }
    }

    /// (A frame of a belt's path, past the instances, is none.)
    fn part(&self, i: usize) -> Option<usize> {
        self.part.get(i).copied().flatten()
    }

    fn parts_of(&self, instances: &[usize]) -> Vec<usize> {
        instances.iter().filter_map(|&i| self.part(i)).collect()
    }

    /// The box about every piece `i` stands for, where they are first placed. A wire's is about where it hangs there.
    fn reach(&self, s: &Scene, i: usize) -> ([f32; 3], [f32; 3]) {
        if let Some(h) = s.hung.iter().find(|h| s.piece_of[h.first] == Some(i as u32)) {
            return h.reach();
        }
        let mut reach = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for j in (0..s.inst_body.len()).filter(|&j| s.piece_of[j] == Some(i as u32)) {
            let (lo, hi) = s.placing[s.shown[s.inst_body[j] as usize] as usize].bounds;
            for corner in 0..8 {
                let p: [f32; 3] = std::array::from_fn(|k| if corner >> k & 1 == 1 { hi[k] } else { lo[k] });
                for r in 0..3 {
                    let v = (0..3).map(|c| s.xf[j][r * 4 + c] * p[c]).sum::<f32>() + s.xf[j][r * 4 + 3];
                    (reach.0[r], reach.1[r]) = (reach.0[r].min(v), reach.1[r].max(v));
                }
            }
        }
        if reach.0[0] <= reach.1[0] { reach } else { ([0.0; 3], [0.0; 3]) }
    }
}

/// The belts and chains drawn as their pieces (`ink_open::Options::pieces`), which the player places (web/src/nav/belts.ts,
/// train.rs), or none:
///
/// - `frames`: the frames their paths are made of. `xf`, or where `group` is a number, that rigid group's times it.
/// - `belts`: `stands_for`, the instance listed for each, never drawn itself; `members`, a piece each,
///   `[slot in shown, ...where]`, and the `path` they ride (`train::Train`): the first of its `frames`; its `segs`, a run
///   `[]` or a wrap `[r, rho, way]`; `stretch`; `closed`. Where on it (`train::At`): `u`, or `u, chord`, or
///   `seg, k, n, size`. With no path the belt is still for now, and where is the 12 words of a placement. A `strand` (a wire
///   that hangs, strands.rs `Hanging`) has its centre line in place of both: from `offset` in the payload `members + 1`
///   places of 3 f32 for each of its `times`, or, of none, for where it stays; its `radius`, of rods
///   `strands::ROD` large; and the parts its two ends are `on`, by path.
/// - `formulas`: whether anything drawn is marched by a formula, a belt kept whole beside its pieces aside.
fn belts(s: &Scene, motion: Option<&Table>, told: &Told, base_offset: usize, bin: &mut Vec<u8>) -> Option<serde_json::Value> {
    use crate::train::{At, Seg};
    let stand = |i: usize| s.piece_of[i].map(|of| of as usize);
    if s.piece_of.iter().all(Option::is_none) {
        return None;
    }
    let (mut frames, mut belts) = (Vec::new(), Vec::new());
    if let Some(m) = motion {
        let n = m.n_instances();
        let mut rides = vec![None; m.trains.frames];
        for (g, grp) in m.groups.iter().enumerate() {
            for (&i, rel) in grp.members.iter().zip(&grp.rel).filter(|(i, _)| **i >= n) {
                rides[i - n] = Some(json!({ "xf": rel, "group": g }));
            }
        }
        frames = rides.into_iter().enumerate().map(|(f, ride)| ride.unwrap_or_else(|| json!({ "xf": m.base[n + f] }))).collect();
        for t in m.trains.trains.iter().filter(|t| !t.members.is_empty()) {
            let members: Vec<_> = t
                .members
                .iter()
                .map(|&(i, at)| {
                    let slot = s.inst_body[i];
                    match at {
                        At::Material { u, chord: None } => json!([slot, u]),
                        At::Material { u, chord: Some(half) } => json!([slot, u, half]),
                        At::Cover { seg, k, n, size } => json!([slot, seg, k, n, size]),
                    }
                })
                .collect();
            let segs: Vec<_> = t.segs.iter().map(|seg| if let Seg::Arc { r, rho, way } = seg { json!([r, rho, way]) } else { json!([]) }).collect();
            belts.push(json!({
                "stands_for": stand(t.members[0].0).and_then(|of| told.part(of)),
                "path": { "first": t.first, "segs": segs, "stretch": t.stretch, "closed": t.closed },
                "members": members,
            }));
        }
    }
    // (Sent whole each time, also in a delta that keeps the motion's tables.)
    for h in s.hung.iter() {
        let offset = base_offset + bin.len();
        bin.extend_from_slice(bytemuck::cast_slice(&h.at));
        pad16(bin);
        belts.push(json!({
            "stands_for": stand(h.first).and_then(|of| told.part(of)),
            "strand": { "radius": h.radius, "times": h.times, "offset": offset, "on": h.on },
            "members": (h.first..h.first + crate::strands::PIECES).map(|i| [s.inst_body[i]]).collect::<Vec<_>>(),
        }));
    }
    // What rides nothing stands where it is: every belt of a model that is still.
    let mut riding: std::collections::HashSet<usize> = motion.iter().flat_map(|m| &m.trains.trains).flat_map(|t| t.members.iter().map(|m| m.0)).collect();
    riding.extend(s.hung.iter().flat_map(|h| h.first..h.first + crate::strands::PIECES));
    let mut members: Vec<Vec<serde_json::Value>> = vec![Vec::new(); told.instances.len()];
    for i in (0..s.inst_body.len()).filter(|i| !riding.contains(i)) {
        if let Some(k) = stand(i).and_then(|of| told.part(of)) {
            members[k].push(json!(std::iter::once(s.inst_body[i] as f64).chain(s.xf[i].iter().map(|&v| v as f64)).collect::<Vec<_>>()));
        }
    }
    belts.extend(members.into_iter().enumerate().filter(|(_, m)| !m.is_empty()).map(|(k, m)| json!({ "stands_for": k, "members": m })));
    let whole: std::collections::HashSet<usize> = (0..s.piece_of.len()).filter_map(|i| stand(i).filter(|&of| s.piece_of[of].is_none())).collect();
    let formulas = s.inst_body.iter().enumerate().any(|(i, &b)| !whole.contains(&i) && by_formula(s, b, false));
    Some(json!({ "frames": frames, "belts": belts, "formulas": formulas }))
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
        let manifest = fields(changing("drive", &labels, &s, &tables, motion.as_ref(), false, &mut bin));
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
    fn placement_and_paint_keep_their_json_numbers() {
        let (mut s, mut t, _, labels) = opened("moving.ink");
        s.xf[0][3] = 0.1;
        t.looks[0][7] = f32::from_bits(3);
        let manifest = changing("paint", &labels, &s, &t, None, false, &mut Vec::new());
        let expected = json!({ "path": labels[0], "body": s.inst_body[0], "look": t.irec[0][1], "clear": (t.irec[0][0] & 1) != 0, "xf": s.xf[0] });
        assert_eq!(serde_json::to_vec(&manifest.instances[0]).unwrap(), serde_json::to_vec(&expected).unwrap());
        let got = fields(manifest);
        assert_eq!(got["looks"], json!(t.looks));
    }

    #[test]
    fn a_bundle_decodes_to_its_manifest_and_payload_exactly_gzipped_or_plain() {
        for (name, listed) in [("moving.ink", false), ("press-and-star.ink", true)] {
            let (s, t, m, labels) = opened(name);
            let (manifest, bin, _) = bundle_parts("moving", &labels, &s, &t, m.as_ref());
            let json = serde_json::to_vec(&manifest).unwrap();
            let mut sizes = Vec::new();
            for (frame, version) in [(Frame::Gzipped, 3), (Frame::Plain, 2)] {
                let (bytes, geo_bytes) = encode("moving", &labels, &s, &t, m.as_ref(), frame).unwrap();
                let (magic, got_version, got, got_bin) = decode(&bytes).unwrap();
                assert_eq!((&magic, got_version), (b"INKB", version));
                assert_eq!(got, serde_json::Value::Object(manifest.clone()));
                let mut geo = bytemuck::cast_slice::<u32, u8>(&[&s.meta[..], &s.tree, bytemuck::cast_slice(&s.surf)].concat()).to_vec();
                assert!(bin[..geo_bytes] == geo);
                if frame == Frame::Plain {
                    // As it is uploaded, so that the page has no DAG left to rewrite.
                    let ops = &mut geo[..s.meta.len() * 4];
                    let left = |ops: &[u8]| crate::scene::build_ops_reg64(ops, s.meta_ops, s.meta.len() as u32, &[]).unwrap().len();
                    assert_eq!((left(ops) > 0, s.upload_reg64(ops), left(ops)), (listed, true, 0));
                }
                assert!(got_bin[..geo_bytes] == geo && got_bin[geo_bytes..] == bin[geo_bytes..], "the payload byte for byte");
                assert!(got["motion"].is_object() && s.meta_ops > s.meta_aidx);
                sizes.push(bytes.len());
            }
            assert_eq!(sizes[1], (16 + json.len()).div_ceil(16) * 16 + bin.len(), "plain: the header, the manifest padded, the payload");
            assert!(sizes[0] < sizes[1], "gzipped smaller than plain");
        }
    }

    #[test]
    fn a_delta_decodes_to_its_manifest_and_patch_exactly() {
        let (s, t, m, labels) = opened("moving.ink");
        let words = geo_words(&s);
        // (The scene's last words as the patch: the end of its geometry.)
        let patch = GeoPatch { at: (words - s.surf.len().min(64)) as u32, words: bytemuck::cast_slice(&s.surf[s.surf.len() - s.surf.len().min(64)..]).to_vec(), ops: Vec::new() };
        let (manifest, bin) = delta_parts(5, 6, &patch, "moving", &labels, &s, &t, m.as_ref(), None).unwrap();
        let manifest = fields(manifest);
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
        let parts = |held| {
            let (manifest, bin) = delta_parts(5, 6, &patch, "moving", &labels, &s, &t, Some(&m), held).unwrap();
            (fields(manifest), bin)
        };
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
        // (Its two, placed twice: a table's instances are the scene's.)
        let (mut s, t, _, labels) = opened("moving.ink");
        (s.inst_body, s.xf, s.piece_of) = (s.inst_body.repeat(2), s.xf.repeat(2), s.piece_of.repeat(2));
        let mut bin = Vec::new();
        let manifest = fields(changing("rigid", &labels, &s, &t, Some(&table), false, &mut bin));
        let motion = &manifest["motion"];
        assert_eq!(motion["rigid_groups"], json!([[0, 1, 2], [3]]));
        let go = motion["group_xf_offset"].as_u64().unwrap() as usize;
        let ro = motion["member_rel_offset"].as_u64().unwrap() as usize;
        assert_eq!(bin[go..go + 11 * 2 * 48], *bytemuck::cast_slice::<[f32; 12], u8>(&table.group_xf));
        let rels: Vec<[f32; 12]> = table.groups.iter().flat_map(|g| g.rel.iter().copied()).collect();
        assert_eq!(bin[ro..ro + 4 * 48], *bytemuck::cast_slice::<[f32; 12], u8>(&rels));
    }

    /// The guess a moving wire is first drawn by is as far on as its time let it come. Once it is found where it hangs,
    /// nothing of the guess is told: a model is told the same to the byte however busy the machine was.
    #[test]
    fn a_wire_found_is_told_the_same_whatever_was_guessed_first() {
        use crate::strands::{How, Make, Piece, Run, Strand};
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/moving.ink");
        let told = |guess: f64| {
            let ends = |t: f64| [[-20.0, 0.0, 0.0], [10.0 * t, 0.0, 0.0]];
            let make = Make(std::sync::Arc::new(move |_| {
                vec![Run {
                    strands: vec![Strand { path: "root/wire".into(), on: None, radius: 0.5, color: [0.2; 3], roughness: 0.5 }],
                    settle: Box::new(move |pose, how, _| {
                        let ([from, to], low) = (ends(pose.t), if how == How::Whole { -12.0 } else { guess });
                        let middle = [0.5 * (from[0] + to[0]), 0.0, low];
                        Ok(vec![vec![Piece { from, to: middle, bend: None }, Piece { from: middle, to, bend: None }]])
                    }),
                    ends: Box::new(move |pose| vec![ends(pose.t)]),
                }]
            }));
            let mut opened = ink_open::open(&file, &Options { grid: 60.0, fit_grid: 60.0, fit_in_background: false, strands: Some(make), ..Options::default() }).unwrap();
            let (labels, strands) = (opened.labels.clone(), opened.strands.clone().unwrap());
            opened.hang_strands(true, &|| false);
            let (mut s, tables, motion) = opened.scene().unwrap();
            s.hung = strands.rest(&|| false, &mut |_| ()).0.into();
            encode("moving", &labels, &s, &tables, motion.as_ref(), Frame::Plain).unwrap().0
        };
        assert!(told(-30.0) == told(-5.0));
    }

    #[test]
    fn a_wires_box_follows_its_first_settled_pose_even_if_the_preview_differs() {
        use crate::strands::{Make, Piece, Run, Strand};
        use std::sync::Arc;

        let ends = |t: f64| [[0., t * 20., 0.], [64., t * 20., 0.]];
        let make = Make(Arc::new(move |_| {
            vec![Run {
                strands: vec![Strand { path: "root/wire".into(), on: None, radius: 1., color: [1., 0., 0.], roughness: 0.5 }],
                ends: Box::new(move |p| vec![ends(p.t)]),
                settle: Box::new(move |p, _, _| {
                    let [from, to] = ends(p.t);
                    Ok(vec![vec![Piece { from, to, bend: None }]])
                }),
            }]
        }));
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/moving.ink");
        let opened = ink_open::open(&file, &Options { strands: Some(make), grid: 60., fit_grid: 60., ..Options::default() }).unwrap();
        let (mut s, _, _) = opened.scene().unwrap();
        let told = Told::of(&s);
        let i = s.hung[0].first;
        let bounds = told.reach(&s, i);
        s.xf[i][3] += 100.;
        assert_eq!(told.reach(&s, i), bounds);
        assert_eq!(bounds, ([-1., -1., -1.], [65., 1., 1.]));
        Arc::make_mut(&mut s.hung)[0].at[0][2] = 5.;
        assert_eq!(told.reach(&s, i).1[2], 6.);
    }

    /// tests/ink/belts.ink as a page's bundle tells it (`keep`, the whole belts beside their pieces) and as the app's
    /// engine does: a part each belt, its pieces and the path they ride apart. INK_WRITE_BELTS=web/test writes the
    /// player's fixture: the app's bundle, and where every piece is at moments of it (`Table::at`), which
    /// web/test/belts.test.ts places them by.
    #[test]
    fn a_belt_is_told_as_one_part_and_its_pieces_apart() {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/belts.ink");
        for keep in [false, true] {
            let options = Options { grid: 200.0, fit_grid: 200.0, fit_in_background: false, pieces: true, web_share: keep, ..Options::default() };
            let opened = ink_open::open(&file, &options).unwrap();
            let labels = opened.labels.clone();
            let (s, tables, motion) = opened.scene().unwrap();
            let motion = motion.unwrap();
            // Its box is of what is drawn, not how far a belt has run: all but the last mm that of the belts drawn whole.
            let whole = ink_open::open(&file, &Options { pieces: false, web_share: false, ..options }).unwrap().dump;
            assert!((0..3).all(|k| (s.lo[k] - whole.lo[k]).abs() < 1.0 && (s.hi[k] - whole.hi[k]).abs() < 1.0), "{:?} {:?}, not {:?} {:?}", s.lo, s.hi, whole.lo, whole.hi);
            let (bytes, _) = encode("belts", &labels, &s, &tables, Some(&motion), Frame::Gzipped).unwrap();
            let (_, _, m, bin) = decode(&bytes).unwrap();
            let paths: Vec<&str> = m["instances"].as_array().unwrap().iter().map(|i| i["path"].as_str().unwrap()).collect();
            assert_eq!(paths.len(), 11, "{paths:?}");
            assert_eq!(paths.iter().filter(|p| p.ends_with("/belt")).count(), 3, "{paths:?}");
            let slots = m["shown"].as_array().unwrap().len() as u64;
            let belts = m["belts"]["belts"].as_array().unwrap();
            let told: Vec<&str> = belts.iter().map(|b| paths[b["stands_for"].as_u64().unwrap() as usize]).collect();
            assert_eq!(told, ["root/loop/belt", "root/held/belt", "root/chained/belt"]);
            let members: Vec<_> = belts.iter().flat_map(|b| b["members"].as_array().unwrap()).collect();
            assert!(members.len() == s.piece_of.iter().flatten().count() && members.iter().all(|b| b[0].as_u64().unwrap() < slots));
            assert_eq!(m["belts"]["formulas"], json!(false));
            // Only a whole one kept is marched; the app is sent no formula at all. Its own body is an empty box about it.
            assert_eq!((m["marched"].as_u64().unwrap() > 0, m["has_moving"] == json!(true)), (keep, keep));
            for b in belts {
                let slot = m["instances"][b["stands_for"].as_u64().unwrap() as usize]["body"].as_u64().unwrap() as usize;
                let body = &m["bodies"][m["shown"][slot].as_u64().unwrap() as usize];
                assert_eq!(body["empty"], json!(!keep));
                assert!((0..3).all(|k| body["bounds_lo"][k].as_f64() < body["bounds_hi"][k].as_f64()), "{body}");
            }
            // The groups name the instances listed, their offsets no more than those.
            let groups = m["motion"]["rigid_groups"].as_array().unwrap();
            let listed: usize = groups.iter().map(|g| g.as_array().unwrap().iter().inspect(|i| assert!(i.as_u64().unwrap() < paths.len() as u64)).count()).sum();
            assert!(bin.len() >= m["motion"]["member_rel_offset"].as_u64().unwrap() as usize + listed * 48);
            // Still, each piece is where it is first placed.
            let mut still = Vec::new();
            let first = fields(changing("belts", &labels, &s, &tables, None, false, &mut still));
            let at: Vec<[f32; 12]> = first["belts"]["belts"][0]["members"].as_array().unwrap().iter().map(|b| std::array::from_fn(|k| b[k + 1].as_f64().unwrap() as f32)).collect();
            let stand = s.piece_of.iter().flatten().next().copied();
            assert_eq!(at, s.piece_of.iter().zip(&s.xf).filter(|(of, _)| **of == stand).map(|(_, xf)| *xf).collect::<Vec<_>>());
            if let (false, Some(dir)) = (keep, std::env::var_os("INK_WRITE_BELTS")) {
                let short = |xf: [f32; 12]| xf.map(|v| (v as f64 * 1e4).round() / 1e4);
                let at = [0.37, 1.113].map(|t| {
                    let xf = motion.at(t).1;
                    let members: Vec<_> = motion.trains.trains.iter().flat_map(|b| &b.members).map(|m| short(xf[m.0])).collect();
                    json!({ "t": t, "members": members })
                });
                std::fs::write(Path::new(&dir).join("belts.inkb"), &bytes).unwrap();
                std::fs::write(Path::new(&dir).join("belts.json"), serde_json::to_vec(&at).unwrap()).unwrap();
            }
        }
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
