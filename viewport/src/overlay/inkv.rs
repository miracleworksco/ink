//! The portable `.inkv` binary container (mirrors `INKB` framing):
//!   [0..4]   magic = b"INKV"
//!   [4..8]   version = 1u32 (LE)
//!   [8..12]  json_len: u32 (LE) — gzipped UTF-8 header JSON
//!   [12..16] bin_len: u32 (LE)  — gzipped packed little-endian f32 binary payload
//!   [16..16+json_len] gzipped header, zero-padded to 16-byte alignment
//!   [bin_start..bin_start+bin_len] gzipped float32 payload

use super::{Colormap, PolylineOverlay, ScalarFieldOverlay, ScalarVolume, SimOverlay, VectorOverlay, WitnessOverlay, is_false};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};

/// Binary container magic for portable simulation overlays (`.inkv`).
pub const INKV_MAGIC: [u8; 4] = *b"INKV";
/// Current `.inkv` binary format version.
pub const INKV_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct InkvHeader {
    id: String,
    title: String,
    visible: bool,
    scalar: Option<InkvScalarHeader>,
    vectors: Vec<VectorOverlay>,
    polylines: Vec<InkvPolylineHeader>,
    witnesses: Vec<WitnessOverlay>,
}

#[derive(Serialize, Deserialize)]
struct InkvScalarHeader {
    units: String,
    min: f32,
    max: f32,
    center: Option<f32>,
    colormap: Colormap,
    opacity: f32,
    volume: Option<InkvVolumeRef>,
    part_values: BTreeMap<String, f32>,
    part_filter: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    fluid: bool,
}

#[derive(Serialize, Deserialize)]
struct InkvVolumeRef {
    origin_mm: [f32; 3],
    step_mm: [f32; 3],
    dims: [u32; 3],
    float_offset: usize,
    float_len: usize,
}

#[derive(Serialize, Deserialize)]
struct InkvPolylineHeader {
    points_offset: usize,
    point_count: usize,
    values_offset: usize,
    value_count: usize,
    colormap: Colormap,
    min: f32,
    max: f32,
    color: [f32; 3],
    radius_mm: f32,
    directed: bool,
    animated: bool,
}

/// Encode a `SimOverlay` into compact `.inkv` binary framing.
pub fn encode_inkv(overlay: &SimOverlay) -> Result<Vec<u8>, String> {
    let mut floats: Vec<f32> = Vec::new();
    let scalar = overlay.scalar.as_ref().map(|s| {
        let volume = s.volume.as_ref().map(|v| {
            let offset = floats.len();
            floats.extend_from_slice(&v.values);
            InkvVolumeRef { origin_mm: v.origin_mm, step_mm: v.step_mm, dims: v.dims, float_offset: offset, float_len: v.values.len() }
        });
        InkvScalarHeader {
            units: s.units.clone(),
            min: s.min,
            max: s.max,
            center: s.center,
            colormap: s.colormap,
            opacity: s.opacity,
            volume,
            part_values: s.part_values.clone(),
            part_filter: s.part_filter.clone(),
            fluid: s.fluid,
        }
    });
    let polylines = overlay
        .polylines
        .iter()
        .map(|p| {
            let points_offset = floats.len();
            floats.extend(p.points_mm.iter().flatten());
            let values_offset = floats.len();
            floats.extend_from_slice(&p.values);
            InkvPolylineHeader {
                points_offset,
                point_count: p.points_mm.len(),
                values_offset,
                value_count: p.values.len(),
                colormap: p.colormap,
                min: p.min,
                max: p.max,
                color: p.color,
                radius_mm: p.radius_mm,
                directed: p.directed,
                animated: p.animated,
            }
        })
        .collect();

    let header = InkvHeader {
        id: overlay.id.clone(),
        title: overlay.title.clone(),
        visible: overlay.visible,
        scalar,
        vectors: overlay.vectors.clone(),
        polylines,
        witnesses: overlay.witnesses.clone(),
    };
    let json_bytes = serde_json::to_vec(&header).map_err(|e| format!("encoding INKV header: {e}"))?;
    let bin_bytes: Vec<u8> = floats.into_iter().flat_map(f32::to_le_bytes).collect();
    let (json_gz, bin_gz) = (gzip_one(&json_bytes)?, gzip_one(&bin_bytes)?);

    let mut out = Vec::with_capacity(16 + json_gz.len() + 16 + bin_gz.len());
    out.extend_from_slice(&INKV_MAGIC);
    out.extend_from_slice(&INKV_VERSION.to_le_bytes());
    out.extend_from_slice(&(json_gz.len() as u32).to_le_bytes());
    out.extend_from_slice(&(bin_gz.len() as u32).to_le_bytes());
    out.extend_from_slice(&json_gz);
    while !out.len().is_multiple_of(16) {
        out.push(0);
    }
    out.extend_from_slice(&bin_gz);
    Ok(out)
}

/// Decode a `.inkv` binary overlay (or fallback UTF-8 JSON if the bytes start with `{`).
pub fn decode_overlay(bytes: &[u8]) -> Result<SimOverlay, String> {
    if bytes.starts_with(&INKV_MAGIC) {
        return decode_inkv(bytes);
    }
    serde_json::from_slice(bytes).map_err(|e| format!("parsing SimOverlay JSON: {e}"))
}

/// Decode a `.inkv` binary container into a `SimOverlay`.
pub fn decode_inkv(bytes: &[u8]) -> Result<SimOverlay, String> {
    if bytes.len() < 16 {
        return Err("INKV payload shorter than 16-byte header".into());
    }
    if bytes[..4] != INKV_MAGIC {
        return Err("invalid INKV magic".into());
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    if version != INKV_VERSION {
        return Err(format!("unsupported INKV version {version} (expected {INKV_VERSION})"));
    }
    let json_len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let bin_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let bin_start = (16 + json_len).div_ceil(16) * 16;
    let (Some(json_gz), Some(bin_gz)) = (bytes.get(16..16 + json_len), bytes.get(bin_start..bin_start + bin_len)) else {
        return Err("INKV payload truncated".into());
    };
    let (json_raw, bin_raw) = (gunzip_one(json_gz)?, gunzip_one(bin_gz)?);
    if !bin_raw.len().is_multiple_of(4) {
        return Err("INKV float payload byte length not divisible by 4".into());
    }
    let floats: Vec<f32> = bin_raw.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect();
    let header: InkvHeader = serde_json::from_slice(&json_raw).map_err(|e| format!("parsing INKV header: {e}"))?;

    let slice = |off: usize, len: usize| -> Result<&[f32], String> {
        let end = off.checked_add(len).ok_or("INKV float slice overflow")?;
        floats.get(off..end).ok_or_else(|| format!("INKV float slice {off}..{end} out of range (len {})", floats.len()))
    };

    let scalar = header
        .scalar
        .map(|s| -> Result<_, String> {
            let volume =
                s.volume.map(|v| slice(v.float_offset, v.float_len).map(|f| ScalarVolume { origin_mm: v.origin_mm, step_mm: v.step_mm, dims: v.dims, values: f.to_vec() }));
            Ok(ScalarFieldOverlay {
                units: s.units,
                min: s.min,
                max: s.max,
                center: s.center,
                colormap: s.colormap,
                opacity: s.opacity,
                volume: volume.transpose()?,
                part_values: s.part_values,
                part_filter: s.part_filter,
                fluid: s.fluid,
            })
        })
        .transpose()?;

    let mut polylines = Vec::with_capacity(header.polylines.len());
    for p in header.polylines {
        let pts_flat = slice(p.points_offset, p.point_count.checked_mul(3).ok_or("INKV point count overflow")?)?;
        let points_mm = pts_flat.as_chunks::<3>().0.to_vec();
        let values = slice(p.values_offset, p.value_count)?.to_vec();
        polylines.push(PolylineOverlay {
            points_mm,
            values,
            colormap: p.colormap,
            min: p.min,
            max: p.max,
            color: p.color,
            radius_mm: p.radius_mm,
            directed: p.directed,
            animated: p.animated,
        });
    }

    Ok(SimOverlay { id: header.id, title: header.title, visible: header.visible, scalar, vectors: header.vectors, polylines, witnesses: header.witnesses })
}

fn gzip_one(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::new(4));
    enc.write_all(bytes).map_err(|e| format!("gzip write: {e}"))?;
    enc.finish().map_err(|e| format!("gzip finish: {e}"))
}

fn gunzip_one(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut dec = GzDecoder::new(bytes);
    let mut out = Vec::new();
    dec.read_to_end(&mut out).map_err(|e| format!("gunzip: {e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{FocusTarget, WitnessGeometry, WitnessSeverity};

    #[test]
    fn inkv_round_trip_preserves_nan_volumes_polylines_and_witnesses() {
        let overlay = SimOverlay {
            id: "thermal-1".into(),
            title: "Temperature".into(),
            visible: true,
            scalar: Some(ScalarFieldOverlay {
                units: "°C".into(),
                min: 25.0,
                max: 58.4,
                center: None,
                colormap: Colormap::Inferno,
                opacity: 1.0,
                volume: Some(ScalarVolume { origin_mm: [-20.0, -20.0, 0.0], step_mm: [10.0, 10.0, 10.0], dims: [2, 2, 1], values: vec![25.0, 40.0, f32::NAN, 58.4] }),
                part_values: BTreeMap::from([("root/heatsink".into(), 52.0)]),
                part_filter: vec![],
                fluid: false,
            }),
            vectors: vec![VectorOverlay { origin_mm: [0.0, 0.0, 4.0], vector_mm: [0.0, 0.0, 10.0], color: [1.0, 0.6, 0.1] }],
            polylines: vec![PolylineOverlay {
                points_mm: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 5.0], [20.0, 0.0, 10.0]],
                values: vec![0.1, 0.5, 0.9],
                colormap: Colormap::Viridis,
                min: 0.0,
                max: 1.0,
                color: [0.2, 0.6, 0.9],
                radius_mm: 0.5,
                directed: true,
                animated: false,
            }],
            witnesses: vec![WitnessOverlay {
                id: "hotspot".into(),
                label: "Peak 58.4 °C".into(),
                detail: "Under chip".into(),
                severity: WitnessSeverity::Warning,
                geometry: WitnessGeometry::Point { at_mm: [0.0, 0.0, 1.0] },
                radius_mm: 4.0,
                parts: vec!["root/heatsink".into()],
                camera_focus: Some(FocusTarget { target_mm: [0.0, 0.0, 1.0], radius_mm: 4.0, direction: None }),
            }],
        };

        let bytes = encode_inkv(&overlay).unwrap();
        assert_eq!(&bytes[..4], &INKV_MAGIC);
        let back = decode_overlay(&bytes).unwrap();
        assert_eq!(back.id, overlay.id);
        assert_eq!(back.title, overlay.title);
        let v0 = &overlay.scalar.as_ref().unwrap().volume.as_ref().unwrap().values;
        let v1 = &back.scalar.as_ref().unwrap().volume.as_ref().unwrap().values;
        assert_eq!(v0.len(), v1.len());
        assert!(v1[2].is_nan());
        assert_eq!((v1[0], v1[1], v1[3]), (25.0, 40.0, 58.4));
        assert_eq!(back.polylines, overlay.polylines);
        assert_eq!(back.witnesses, overlay.witnesses);
    }
}
