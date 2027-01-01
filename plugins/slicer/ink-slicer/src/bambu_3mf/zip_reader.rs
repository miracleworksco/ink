//! Read the ZIP32 subset used by Ink's mesh and sliced 3MF exporters.

use crate::error::{Result, SlicerError};
use std::collections::BTreeMap;

/// Decode Ink's DEFLATE and legacy STORE 3MF members, checking both headers,
/// lengths, and CRCs. Print safety and G-code verification are separate.
pub fn read_ink_3mf(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    let bad = |msg: &str| {
        Err(SlicerError::VerificationFailed(format!(
            "invalid ZIP: {msg}"
        )))
    };
    if bytes.len() < 22 {
        return bad("archive shorter than EOCD");
    }
    // Ink emits a single disk without an archive comment. Read fixed-width
    // fields only after checking the full header fits in the input.
    let u16_at = |p: usize| u16::from_le_bytes(bytes[p..p + 2].try_into().unwrap()) as usize;
    let u32_at = |p: usize| u32::from_le_bytes(bytes[p..p + 4].try_into().unwrap());
    let eocd = bytes.len() - 22;
    let count = u16_at(eocd + 10);
    if &bytes[eocd..eocd + 4] != b"PK\x05\x06"
        || u32_at(eocd + 4) != 0
        || u16_at(eocd + 8) != count
        || u16_at(eocd + 20) != 0
    {
        return bad("invalid single-disk EOCD");
    }
    let cd_size = u32_at(eocd + 12) as usize;
    let cd_off = u32_at(eocd + 16) as usize;
    if cd_off.checked_add(cd_size) != Some(eocd) {
        return bad("central directory out of bounds");
    }

    let mut entries = BTreeMap::new();
    let mut pos = cd_off;
    let mut remaining = u32::MAX as usize;
    for _ in 0..count {
        if pos.saturating_add(46) > eocd || &bytes[pos..pos + 4] != b"PK\x01\x02" {
            return bad("malformed central directory entry");
        }
        let method = u16_at(pos + 10);
        if !matches!(method, 0 | 8) || !matches!(u16_at(pos + 8), 0 | 0x0800) {
            return bad("unsupported compression method or flags");
        }
        let expected_crc = u32_at(pos + 16);
        let comp_size = u32_at(pos + 20) as usize;
        let uncomp_size = u32_at(pos + 24) as usize;
        if method == 0 && comp_size != uncomp_size {
            return bad("STORE entry compressed/uncompressed size mismatch");
        }
        let name_len = u16_at(pos + 28);
        let extra_len = u16_at(pos + 30);
        let comment_len = u16_at(pos + 32);
        let local_off = u32_at(pos + 42) as usize;
        if pos.saturating_add(46 + name_len + extra_len + comment_len) > eocd {
            return bad("central directory name/extra out of bounds");
        }
        let name = std::str::from_utf8(&bytes[pos + 46..pos + 46 + name_len])
            .map_err(|_| SlicerError::VerificationFailed("non-UTF8 ZIP entry name".into()))?
            .to_string();

        if local_off.saturating_add(30) > cd_off
            || &bytes[local_off..local_off + 4] != b"PK\x03\x04"
        {
            return bad("malformed local file header");
        }
        let l_name_len = u16_at(local_off + 26);
        let l_extra_len = u16_at(local_off + 28);
        // The printer reads local headers. They must describe the same file
        // as the central directory used to find and verify these members.
        if bytes[local_off + 6..local_off + 10] != bytes[pos + 8..pos + 12]
            || bytes[local_off + 14..local_off + 26] != bytes[pos + 16..pos + 28]
            || bytes.get(local_off + 30..local_off + 30 + l_name_len) != Some(name.as_bytes())
        {
            return bad("local and central headers disagree");
        }
        pos += 46 + name_len + extra_len + comment_len;
        let data_start = local_off + 30 + l_name_len + l_extra_len;
        if data_start.saturating_add(comp_size) > cd_off {
            return bad("local file data out of bounds");
        }
        let payload = &bytes[data_start..data_start + comp_size];
        if uncomp_size > remaining {
            return bad("expanded archive exceeds ZIP32 limit");
        }
        remaining -= uncomp_size;
        let data = if method == 8 {
            miniz_oxide::inflate::decompress_to_vec_with_limit(payload, uncomp_size).map_err(
                |_| SlicerError::VerificationFailed(format!("invalid DEFLATE member: {name}")),
            )?
        } else {
            payload.to_vec()
        };
        if data.len() != uncomp_size || crc32fast::hash(&data) != expected_crc {
            return bad("entry length or CRC-32 mismatch");
        }
        if entries.insert(name, data).is_some() {
            return bad("duplicate ZIP entry");
        }
    }
    if pos != eocd {
        return bad("central directory entry count mismatch");
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_io::export::zip_3mf;

    #[test]
    fn parallel_deflate_preserves_toolpaths_across_chunk_boundary() {
        let gcode = b"G1 X21.0 E0.031\n".repeat(300_000);
        let bytes = zip_3mf(&[("plate", &gcode)]).unwrap();
        assert!(bytes.len() < gcode.len() / 10);
        assert_eq!(read_ink_3mf(&bytes).unwrap()["plate"], gcode);
    }

    #[test]
    fn reject_false_lengths_crcs_and_ambiguous_members() {
        let bytes = zip_3mf(&[("a", b"123456789")]).unwrap();
        let central = bytes.len() - 22 - 46 - 1;
        for offsets in [&[30][..], &[31], &[14, central + 16], &[22, central + 24]] {
            let mut corrupt = bytes.clone();
            for &i in offsets {
                corrupt[i] ^= 1;
            }
            assert!(read_ink_3mf(&corrupt).is_err(), "{offsets:?}");
        }
        assert!(read_ink_3mf(&zip_3mf(&[("a", b"x"), ("a", b"y")]).unwrap()).is_err());
        assert!(zip_3mf(&[(&"x".repeat(65536), b"")]).is_err());
    }

    #[test]
    fn legacy_store_with_utf8_flag() {
        // One uncompressed member "a" with the standard CRC-32 test vector.
        let bytes = b"PK\x03\x04\x14\0\0\x08\0\0\0\0!X\x26\x39\xf4\xcb\x09\0\0\0\x09\0\0\0\x01\0\0\0a123456789\
                     PK\x01\x02\x14\0\x14\0\0\x08\0\0\0\0!X\x26\x39\xf4\xcb\x09\0\0\0\x09\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0a\
                     PK\x05\x06\0\0\0\0\x01\0\x01\0/\0\0\0(\0\0\0\0\0";
        assert_eq!(read_ink_3mf(bytes).unwrap()["a"], b"123456789");
    }

    #[test]
    fn zip_roundtrip_and_crc32_known_vector() {
        assert_eq!(crc32fast::hash(b"123456789"), 0xCBF4_3926);
        let z = ink_io::export::zip_3mf(&[
            ("Metadata/plate_1.gcode", b"G28\nG1 X10 Y10 E1\n"),
            ("Metadata/plate_1.gcode.md5", b"ABCDEF"),
        ])
        .expect("build zip");
        let map = read_ink_3mf(&z).expect("read zip");
        assert_eq!(map.len(), 2);
        assert_eq!(
            map.get("Metadata/plate_1.gcode").unwrap(),
            b"G28\nG1 X10 Y10 E1\n"
        );
    }
}
