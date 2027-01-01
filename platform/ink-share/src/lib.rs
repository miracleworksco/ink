use ink::InkError;
use ink::lang::command::{Args, Command, Opt, Run, bounds, n};
use ink::lang::{Assembly, Body, Doc, Value};
use ink::view::ModelView;
use ink_viewport::OpenOptions;
use ink_viewport::bundle::{Frame, encode};
use ink_viewport::ink_open::placed::{UNEVEN, attr_bool, is_reference};
use ink_viewport::ink_open::{BodyCache, CatalogPart, Opened, open_doc_cached};
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Bump when `ink share` native `.inkb` or `share.json` output changes so cached share artifacts rebuild.
pub const VERSION: u64 = 36;

const MIN_GRID: f64 = 1.0;
const MAX_GRID: f64 = 16_384.0;
const MAX_VERIFY_FILE_BYTES: u64 = 16 << 20;
const MAX_SOURCES_FILE_BYTES: u64 = 16 << 20;

mod package;
pub use package::Share;

static COMMANDS: [Command; 1] = [Command {
    name: "share",
    options: &[Opt::reads("target"), Opt::writes_or_own("out"), Opt::writes("meta"), Opt::reads("verify"), Opt::reads("grid"), Opt::reads("no-fit")],
    help: "Write a native compressed .inkb exact-SDF scene bundle and share metadata for the WebGPU viewer (zero GLB).\n                [--target T] [--out FILE.inkb] [--meta FILE.json] [--verify FILE.json] [--grid N] [--no-fit]",
    tool: r#"Writes a compressed native .inkb exact-SDF scene bundle and compact metadata (BOM, motion timeline, verification badge) for the WebGPU share viewer. {"out": "share.inkb", "meta": "share.json"}"#,
    run: Run::Model(|s, a| cmd_share(s, a).map_err(|e| share_error(e, a))),
}];

fn share_error(mut error: InkError, a: &Args) -> InkError {
    // A known path can contain spaces or punctuation, so replace it as a whole first.
    for path in [a.file.as_deref(), a.get("out"), a.get("meta"), a.get("verify")].into_iter().flatten() {
        if path.contains(['/', '\\']) {
            error.message = error.message.replace(path, &safe_filename(path, "<path>"));
        }
    }
    error.message = strip_host_paths(&error.message);
    error
}

fn check_share(a: &Args) -> Result<(), InkError> {
    if let Some(out) = a.get("out") {
        validate_out_path(out)?;
    }
    if let Some(meta) = a.get("meta") {
        validate_meta_path(meta)?;
    }
    let _ = a.flag("no-fit")?;
    if let Some(g) = a.f64("grid")? {
        let _ = validate_grid(g)?;
    }
    if let Some(verify) = a.get("verify") {
        let _ = read_verify_report(verify)?;
    }
    // A missing file otherwise fails in the CLI loader before the share handler can redact it.
    if let Some(file) = a.file.as_deref() {
        let path = Path::new(file);
        if let Err(e) = fs::metadata(path)
            && ink::lang::family::member_of(path).map_err(InkError::msg)?.is_none()
        {
            return Err(InkError::msg(format!("cannot read {file}: {e}")));
        }
    }
    Ok(())
}

fn validate_destination(flag: &str, path: &str) -> Result<(), InkError> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => Err(InkError::msg(format!("{flag} {path}: target path is a directory"))),
        Ok(m) if m.permissions().readonly() => Err(InkError::msg(format!("{flag} {path}: target is read-only"))),
        Ok(m) if !m.is_file() => Err(InkError::msg(format!("{flag} {path}: expected a regular file, not a symlink or device"))),
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(InkError::msg(format!("{flag} {path}: {e}"))),
        _ => Ok(()),
    }
}

fn validate_out_path(out: &str) -> Result<(), InkError> {
    let lower = out.to_ascii_lowercase();
    if lower.ends_with(".glb") || lower.ends_with(".gltf") {
        return Err(InkError::msg(format!("--out {out}: ink share writes a native .inkb exact-SDF scene bundle (legacy GLB export has been removed); name the file .inkb")));
    }
    if !lower.ends_with(".inkb") {
        return Err(InkError::msg(format!("--out {out}: share writes a native .inkb bundle; name the file .inkb")));
    }
    validate_destination("--out", out)
}

fn validate_meta_path(meta: &str) -> Result<(), InkError> {
    if !meta.to_ascii_lowercase().ends_with(".json") {
        return Err(InkError::msg(format!("--meta {meta}: share metadata is JSON; name the file .json")));
    }
    validate_destination("--meta", meta)
}

fn safe_filename(raw: &str, fallback: &str) -> String {
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if leaf.is_empty() || leaf == "." || leaf == ".." || leaf.chars().any(char::is_control) { fallback.to_string() } else { leaf.to_string() }
}

fn model_stem(s: &ModelView) -> String {
    let raw = s.path.as_deref().and_then(|p| p.to_str()).unwrap_or("");
    let leaf = safe_filename(raw, "design");
    let stem = leaf.rsplit_once('.').map(|(head, _)| head).unwrap_or(&leaf);
    if stem.is_empty() || stem == "." || stem == ".." { "design".to_string() } else { stem.to_string() }
}

fn read_verify_report(path: &str) -> Result<Verification, InkError> {
    let meta = std::fs::metadata(path).map_err(|e| InkError::msg(format!("--verify {path}: {e}")))?;
    if !meta.is_file() {
        return Err(InkError::msg(format!("--verify {path}: expected a regular JSON file")));
    }
    if meta.len() > MAX_VERIFY_FILE_BYTES {
        return Err(InkError::msg(format!("--verify {path}: report exceeds {} MiB limit", MAX_VERIFY_FILE_BYTES >> 20)));
    }
    let text = std::fs::read_to_string(path).map_err(|e| InkError::msg(format!("--verify {path}: {e}")))?;
    let report = serde_json::from_str::<J>(&text).map_err(|e| InkError::msg(format!("--verify {path}: invalid JSON: {e}")))?;
    verification_counts(&report)
        .ok_or_else(|| InkError::msg(format!("--verify {path}: expected an ink verify, ink require, or manifest report, or numeric passed and failed counts")))
}

fn validate_grid(g: f64) -> Result<f64, InkError> {
    if !(g.is_finite() && (MIN_GRID..=MAX_GRID).contains(&g)) {
        return Err(InkError::msg(format!("--grid {g}: grid must be finite and between {MIN_GRID} and {MAX_GRID}")));
    }
    Ok(g)
}

fn cmd_share(s: &mut ModelView, a: &Args) -> Result<J, InkError> {
    let t0 = Instant::now();
    let stem = model_stem(s);
    // A 255-byte .ink filename can be one byte too long with the .inkb extension.
    let out = a.get("out").map(str::to_string).unwrap_or_else(|| {
        let filename = &stem[..stem.floor_char_boundary(255 - ".inkb".len())];
        format!("out/{filename}.inkb")
    });
    validate_out_path(&out)?;

    let meta_out = a.get("meta").map(str::to_string);
    if let Some(m) = &meta_out {
        validate_meta_path(m)?;
    }

    let verify_report = match a.get("verify") {
        Some(p) => Some(read_verify_report(p)?),
        None => None,
    };

    let target = a.get("target").map(str::to_string);
    let no_fit = a.flag("no-fit")?;
    // (Past the fits' time limit, what is left is sent as its exact formulas.)
    let mut opts = OpenOptions { fit: !no_fit, fit_in_background: false, stand_ins: false, target, ..Default::default() };
    if let Some(g) = a.f64("grid")? {
        let g = validate_grid(g)?;
        opts.grid = g;
        opts.fit_grid = g;
    } else if !no_fit {
        (opts.web_share, opts.pieces) = (true, true);
    }

    let path = s.path.clone().ok_or_else(|| InkError::msg("share requires a .ink file on disk"))?;

    // Extract compact BOM/URL/mass and verification metadata from `s.doc` upfront so we can
    // drop or move the full kernel graph before `ink_open` allocates/fits bodies.
    let doc_meta = collect_doc_meta(&s.doc, &s.ctx, &path);
    let verification = build_verification_meta(&s.doc, verify_report);

    let mut opened = open_for_share(s, &path, &opts)?;
    let name = stem;
    let what = strip_host_paths(&std::mem::take(&mut opened.what));
    let mut labels = std::mem::take(&mut opened.labels);
    for label in &mut labels {
        *label = strip_host_paths(label);
    }
    let fitted_bodies = opened.fit.bodies;
    let body_info = std::mem::take(&mut opened.body_info);
    let products = std::mem::take(&mut opened.products);
    let left_out: Vec<String> = std::mem::take(&mut opened.left_out).into_iter().map(|s| strip_host_paths(&s)).collect();
    let warnings: Vec<String> = std::mem::take(&mut opened.notes).into_iter().map(|s| strip_host_paths(&s)).collect();
    let undrawn: Vec<String> = std::mem::take(&mut opened.undrawn).into_iter().map(|s| strip_host_paths(&s)).collect();
    let said: Vec<String> = std::mem::take(&mut opened.said).into_iter().map(|s| strip_host_paths(&s)).collect();
    let (scene, tables, motion) = opened.scene().map_err(InkError::msg)?;
    let open_ms = t0.elapsed().as_secs_f64() * 1e3;

    validate_scene_for_bundle(&scene, &tables, motion.as_ref())?;

    let t1 = Instant::now();
    let (bytes, geo_bytes) = encode(&name, &labels, &scene, &tables, motion.as_ref(), Frame::Gzipped).map_err(InkError::msg)?;
    let encode_ms = t1.elapsed().as_secs_f64() * 1e3;

    // (Its instances are those the bundle lists.)
    let listed: Vec<usize> = scene.listed().collect();
    let bom = build_bom(
        &doc_meta,
        &listed.iter().map(|&i| labels[i].clone()).collect::<Vec<_>>(),
        &listed.iter().map(|&i| scene.inst_body[i]).collect::<Vec<_>>(),
        &body_info,
        &listed.iter().map(|&i| products[i].clone()).collect::<Vec<_>>(),
    );
    let motion_meta = build_motion_meta(&scene, motion.as_ref());

    let mut metadata = json!({
        "format": "inkb",
        "version": VERSION,
        "name": name,
        "target": what,
        "bundle": safe_filename(&out, "share.inkb"),
        "preview": "preview.png",
        "bytes": bytes.len(),
        "geo_bytes": geo_bytes,
        "bodies": scene.shown.len(),
        "fitted_bodies": fitted_bodies,
        "instances": listed.len(),
        "boxes": scene.boxes,
        "marched": scene.marched,
        "bounds": [scene.lo, scene.hi],
        "motion": motion_meta,
        "bom": bom,
        "verification": verification,
    });
    if !left_out.is_empty() {
        metadata["left_out"] = json!(left_out);
    }
    if !said.is_empty() {
        metadata["said"] = json!(said);
    }
    if !undrawn.is_empty() {
        metadata["undrawn"] = json!(undrawn);
    }
    if !warnings.is_empty() {
        metadata["warnings"] = json!(warnings);
    }

    let meta_bytes = match &meta_out {
        Some(_) => Some(serde_json::to_vec(&metadata).map_err(|e| InkError::msg(format!("encoding metadata: {e}")))?),
        None => None,
    };

    write_output(&out, &bytes).map_err(|e| InkError::msg(format!("cannot write {out}: {e}")))?;
    if let (Some(m), Some(json_bytes)) = (&meta_out, &meta_bytes) {
        write_output(m, json_bytes).map_err(|e| InkError::msg(format!("cannot write {m}: {e}")))?;
    }

    let mut answer = metadata;
    answer["out"] = json!(out);
    if let Some(m) = meta_out {
        answer["meta"] = json!(m);
    }
    answer["open_ms"] = n(open_ms);
    answer["encode_ms"] = n(encode_ms);
    Ok(answer)
}

// Publish by rename: opening a previously checked destination for truncation could follow
// a link swapped in while fitting, or overwrite another file through a hard link.
fn write_output(path: &str, bytes: &[u8]) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dest = Path::new(path);
    let dir = dest.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".ink-share-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if let Ok(existing) = fs::symlink_metadata(dest) {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        // Replacing a private output must not broaden its permissions.
        options.mode(existing.permissions().mode() & 0o777);
    }
    let mut file = options.open(&tmp)?;
    let result = file.write_all(bytes).and_then(|()| fs::rename(&tmp, dest));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn apply_param_overrides(doc: &mut Doc, overrides: &[(String, ink::lang::Given)], params: &[f64]) {
    let mut applied = HashSet::with_capacity(overrides.len());
    for (name, _) in overrides {
        if let Some(k) = doc.param_index(name)
            && let Some(&val) = params.get(k)
            && val.is_finite()
        {
            doc.params[k].default = val;
            applied.insert(k);
        }
    }
    for (k, param) in doc.params.iter_mut().enumerate() {
        if !applied.contains(&k)
            && let Some(&val) = params.get(k)
            && val.is_finite()
            && overrides.iter().any(|(name, _)| name == &param.name)
        {
            param.default = val;
        }
    }
}

fn open_for_share(s: &mut ModelView, path: &Path, opts: &OpenOptions) -> Result<Opened, InkError> {
    let empty_doc = Doc::load_str_in(s.doc.registry, "", "", Path::new("."), &[])?;
    let mut doc = std::mem::replace(&mut s.doc, empty_doc);
    // Always reuse the already-loaded `Doc` (avoiding a second full parse/load from disk)
    // while still hitting the persistent `BodyCache` whenever fitting is enabled.
    if !s.overrides.is_empty() {
        apply_param_overrides(&mut doc, &s.overrides, &s.ctx.params);
    }
    let cache = opts.fit.then(BodyCache::persistent);
    open_doc_cached(doc, path, opts, cache.as_ref()).map_err(InkError::msg)
}

fn all_finite_f32(vals: &[f32]) -> bool {
    vals.iter().all(|v| v.is_finite())
}

fn all_finite_f64(vals: &[f64]) -> bool {
    vals.iter().all(|v| v.is_finite())
}

fn bounds_ordered_f32(lo: [f32; 3], hi: [f32; 3]) -> bool {
    all_finite_f32(&lo) && all_finite_f32(&hi) && (0..3).all(|k| lo[k] <= hi[k])
}

/// Validates geometry bounds, transforms, looks, and motion tables before `.inkb` encoding so
/// corrupt `NaN`/`Inf` floats or mismatched indices fail cleanly instead of panicking or
/// serializing `null` into the viewer manifest.
fn validate_scene_for_bundle(scene: &ink_viewport::scene::Scene, tables: &ink_viewport::lit::looks::Tables, motion: Option<&ink_viewport::motion::Table>) -> Result<(), InkError> {
    if !bounds_ordered_f32(scene.lo, scene.hi) {
        return Err(InkError::msg(format!("scene has invalid bounds: lo={:?}, hi={:?}", scene.lo, scene.hi)));
    }
    if !(scene.cell.is_finite() && scene.cell >= 0.0) {
        return Err(InkError::msg(format!("scene has an invalid cell size: {}", scene.cell)));
    }
    if scene.inst_body.len() != scene.xf.len() {
        return Err(InkError::msg(format!("scene instance/transform mismatch: {} instances vs {} transforms", scene.inst_body.len(), scene.xf.len())));
    }
    for (i, p) in scene.placing.iter().enumerate() {
        if !all_finite_f32(&p.n) || !all_finite_f32(&p.anchor) || !all_finite_f64(&p.lo) || !all_finite_f64(&p.unit) {
            return Err(InkError::msg(format!("body {i} has non-finite placement parameters")));
        }
        if !p.empty && !bounds_ordered_f32(p.bounds.0, p.bounds.1) {
            return Err(InkError::msg(format!("body {i} has invalid bounds: lo={:?}, hi={:?}", p.bounds.0, p.bounds.1)));
        }
    }
    for (i, (&body, xf)) in scene.inst_body.iter().zip(&scene.xf).enumerate() {
        if body as usize >= scene.placing.len() {
            return Err(InkError::msg(format!("instance {i} references out-of-range body {body} (of {})", scene.placing.len())));
        }
        if !all_finite_f32(xf) {
            return Err(InkError::msg(format!("instance {i} has non-finite transform")));
        }
    }
    for (i, look) in tables.looks.iter().enumerate() {
        if !all_finite_f32(look) {
            return Err(InkError::msg(format!("look {i} has non-finite material values")));
        }
    }
    if scene.piece_of.len() != scene.inst_body.len() || scene.piece_of.iter().flatten().any(|&of| scene.piece_of.get(of as usize).is_none_or(|o| o.is_some_and(|o| o != of))) {
        return Err(InkError::msg("a belt's piece is of no instance the scene lists"));
    }
    if let Some(m) = motion {
        validate_belts(scene, m)?;
        let mut prev = f64::NEG_INFINITY;
        for (i, &t) in m.times.iter().enumerate() {
            if !t.is_finite() || t < prev {
                return Err(InkError::msg(format!("motion table has invalid timestamp at frame {i}: {t}")));
            }
            prev = t;
        }
        let expected_xf = m.times.len().checked_mul(m.groups.len()).ok_or_else(|| InkError::msg("motion table transform count overflow"))?;
        if m.group_xf.len() != expected_xf {
            return Err(InkError::msg(format!("motion table group transform mismatch: got {}, expected {expected_xf}", m.group_xf.len())));
        }
        for (i, xf) in m.group_xf.iter().enumerate() {
            if !all_finite_f32(xf) {
                return Err(InkError::msg(format!("motion table has non-finite group transform at index {i}")));
            }
        }
        for (g, grp) in m.groups.iter().enumerate() {
            if grp.members.len() != grp.rel.len() {
                return Err(InkError::msg(format!("motion rigid group {g} member/offset mismatch: {} vs {}", grp.members.len(), grp.rel.len())));
            }
            for &member in &grp.members {
                // (Past the instances, the frames of the belts' paths.)
                if member >= m.base.len() {
                    return Err(InkError::msg(format!("motion rigid group {g} references out-of-range instance {member}")));
                }
            }
            for (j, rel) in grp.rel.iter().enumerate() {
                if !all_finite_f32(rel) {
                    return Err(InkError::msg(format!("motion rigid group {g} has non-finite relative transform at member {j}")));
                }
            }
        }
    }
    Ok(())
}

/// The same of the belts' and chains' pieces: what places each, along the path they ride (`ink_viewport::train`).
fn validate_belts(scene: &ink_viewport::scene::Scene, m: &ink_viewport::motion::Table) -> Result<(), InkError> {
    use ink_viewport::train::{At, Seg};
    if m.base.len() != scene.inst_body.len() + m.trains.frames || !m.base.iter().all(|x| all_finite_f32(x)) {
        return Err(InkError::msg(format!("motion table places {} bodies and {} frames of belts: not the scene's {}", m.base.len(), m.trains.frames, scene.inst_body.len())));
    }
    for (b, t) in m.trains.trains.iter().enumerate() {
        let n = t.segs.len();
        let segs = t.segs.iter().all(|s| match *s {
            Seg::Line => true,
            Seg::Arc { r, rho, way } => r.is_finite() && rho.is_finite() && rho > 0.0 && way.abs() == 1.0,
        });
        let path = n > 0 && t.first + t.n_frames() <= m.trains.frames && t.stretch.len() == n && t.stretch.iter().all(|s| s.is_finite() && *s > 0.0);
        let member = |&(i, at): &(usize, At)| {
            scene.piece_of.get(i).is_some_and(Option::is_some)
                && match at {
                    At::Material { u, chord } => u.is_finite() && chord.is_none_or(f64::is_finite),
                    At::Cover { seg, k, n: of, size } => seg < n && k < of && size.is_finite(),
                }
        };
        if !(path && segs && t.members.iter().all(member)) {
            return Err(InkError::msg(format!("belt {b} has a path or a piece that does not add up")));
        }
    }
    Ok(())
}

fn build_motion_meta(scene: &ink_viewport::scene::Scene, motion: Option<&ink_viewport::motion::Table>) -> J {
    let time_span = motion
        .and_then(|m| Some((*m.times.first()?, *m.times.last()?)))
        .or_else(|| scene.moving.as_ref().filter(|m| m.t0.is_finite() && m.t1.is_finite() && m.t1 > m.t0).map(|m| (m.t0, m.t1)));
    let Some((t0, t1)) = time_span else {
        return J::Null;
    };
    let samples = motion.map_or(0, |m| m.times.len());
    let moving_instances = motion.map_or(0, |m| m.moving().into_iter().filter(|&i| scene.piece_of[i].is_none()).count());
    let deforming_bodies = scene.moving.as_ref().map_or(0, |m| m.deforming().count());
    // Static formulas can carry a default time window without any animation.
    if !(t0.is_finite() && t1.is_finite() && t1 > t0) || (moving_instances == 0 && deforming_bodies == 0) {
        return J::Null;
    }
    json!({
        "span": bounds(t0, t1),
        "duration": n((t1 - t0).max(0.0)),
        "samples": samples,
        "moving_instances": moving_instances,
        "deforming_bodies": deforming_bodies,
    })
}

// As kernel-service's egress proxy refuses them (egress.rs public_v4), documentation ranges aside.
fn is_private_v4(v4: std::net::Ipv4Addr) -> bool {
    let [a, b, c, _] = v4.octets();
    a == 0                                      // this network
        || a == 10 || a == 172 && (16..=31).contains(&b) || a == 192 && b == 168 // RFC 1918
        || a == 127                             // loopback
        || a == 169 && b == 254                 // link-local
        || a == 100 && (64..=127).contains(&b)  // carrier-grade NAT
        || a == 192 && b == 0 && c == 0         // IETF protocol assignments
        || a == 198 && (18..=19).contains(&b)   // benchmarking
        || a >= 224 // multicast, reserved, broadcast
}

fn is_numeric_or_obfuscated_host(host: &str) -> bool {
    // Reject single-integer (2130706433), hex (0x7f000001), or octal-dotted (0177.0.0.1) IPv4 forms.
    host.split('.').all(|part| {
        !part.is_empty() && (part.bytes().all(|b| b.is_ascii_digit()) || part.strip_prefix("0x").is_some_and(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit())))
    })
}

fn is_private_host(host: &str) -> bool {
    // A trailing dot names the same host (`localhost.`, `127.0.0.1.`).
    let lower = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") || lower.ends_with(".local") || lower.ends_with(".internal") {
        return true;
    }
    if let Ok(ip) = lower.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => is_private_v4(v4),
            IpAddr::V6(v6) => {
                let s = v6.segments();
                // An IPv4 address carried whole: mapped (::ffff:a.b.c.d), compatible (::a.b.c.d) or NAT64 (64:ff9b::a.b.c.d).
                let carried = v6.to_ipv4().or_else(|| (s[..6] == [0x64, 0xff9b, 0, 0, 0, 0]).then(|| std::net::Ipv4Addr::from(((s[6] as u32) << 16) | s[7] as u32)));
                if let Some(v4) = carried.filter(|_| !v6.is_loopback() && !v6.is_unspecified()) {
                    return is_private_v4(v4);
                }
                // Only global unicast (2000::/3) is public, less 6to4 and Teredo, which carry IPv4 addresses too.
                v6.is_loopback() || v6.is_unspecified() || s[0] & 0xe000 != 0x2000 || s[0] == 0x2002 || s[0] == 0x2001 && s[1] == 0
            }
        };
    }
    // Public supplier/datasheet hosts must be multi-label domains and not obfuscated numeric IPs.
    !lower.contains('.') || is_numeric_or_obfuscated_host(&lower)
}

/// Parameter names that carry a credential, matched whole or as a suffix (`client_secret`, `x-amz-security-token`).
const SECRET_KEYS: &[&str] = &["key", "sig", "auth", "passwd", "pwd", "jwt", "session", "sessionid"];
const SECRET_KEY_SUFFIXES: &[&str] = &["token", "secret", "password", "signature", "credential", "api_key", "apikey", "private_key", "access_key"];

/// Bounds on what a link may make the checker do. Anything past them is refused rather than trusted.
/// Nesting needs no bound of its own: splitting on `?` flattens nested links, and a fully decoded part decodes no further.
const MAX_LINK_LEN: usize = 4096;
const MAX_DECODE_PASSES: usize = 8;

/// Decodes `%XX` escapes until the text stops changing, so `%252F` reads as the `/` a server may end up with.
/// `None` when it is still changing after `MAX_DECODE_PASSES`, which no honest link needs.
fn percent_decoded(raw: &str) -> Option<String> {
    let mut text = raw.to_string();
    for _ in 0..MAX_DECODE_PASSES {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            match (bytes[i], text.get(i + 1..i + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok())) {
                (b'%', Some(byte)) => {
                    out.push(byte);
                    i += 3;
                }
                (byte, _) => {
                    out.push(byte);
                    i += 1;
                }
            }
        }
        let next = String::from_utf8_lossy(&out).into_owned();
        if next == text {
            return Some(text);
        }
        text = next;
    }
    None
}

/// A host path anywhere a path could start, so `+/home/…` or `local:/Users/…` cannot hide one.
fn contains_host_path(text: &str) -> bool {
    text.char_indices().any(|(i, _)| is_path_boundary(text[..i].chars().next_back()) && is_host_path(&text[i..]))
}

/// A query or fragment parameter that names a secret, a local file or a private link.
/// Servers, browsers and hash routers (`#/callback?access_token=…`) decode and split these,
/// so split on every separator they use and check what they will read, encoded separators included.
fn has_private_param(params: &str) -> bool {
    const SEPARATORS: [char; 4] = ['?', '#', '&', ';'];
    params.split(SEPARATORS).any(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let (Some(key), Some(value), Some(whole)) = (percent_decoded(key), percent_decoded(value), percent_decoded(pair)) else {
            return true;
        };
        // Form decoding reads `+` as a space; trim so a leading one cannot shield a key or a path.
        let key = key.replace('+', " ").trim().to_ascii_lowercase();
        let value = value.replace('+', " ");
        let value = value.trim();
        let link = value.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://")) || value.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://"));
        SECRET_KEYS.contains(&key.as_str())
            || SECRET_KEY_SUFFIXES.iter().any(|s| key.ends_with(s))
            || contains_host_path(value)
            || (link && sanitize_url(value).is_none())
            || (whole != pair && whole.contains(SEPARATORS) && has_private_param(&whole))
    })
}

/// Accepts only public `http://` or `https://` URLs with no embedded credentials,
/// secret query parameters, control characters, whitespace, or loopback/private/link-local hosts.
fn sanitize_url(raw: &str) -> Option<String> {
    let s = raw.trim();
    let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://"))?;
    if rest.is_empty() || s.len() > MAX_LINK_LEN || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    // Keep only literal IPs and ASCII DNS names. Browser host normalization can
    // otherwise turn an apparently different authority into a private address.
    let (host, suffix) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (ip, suffix) = bracketed.split_once(']')?;
        ip.parse::<std::net::Ipv6Addr>().ok()?;
        (ip, suffix)
    } else {
        let (host, suffix) = authority.split_at(authority.find(':').unwrap_or(authority.len()));
        if !host.strip_suffix('.').unwrap_or(host).split('.').all(|label| !label.is_empty() && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) {
            return None;
        }
        (host, suffix)
    };
    if !suffix.is_empty() {
        suffix.strip_prefix(':')?.parse::<u16>().ok()?;
    }
    // Public links can still include a local source filename as a parameter.
    let params = s.find(['?', '#']).map_or("", |at| &s[at + 1..]);
    if is_private_host(host) || has_private_param(params) || s.split('=').skip(1).any(is_host_path) {
        return None;
    }
    Some(s.to_string())
}

#[derive(Default)]
struct BodyDocMeta {
    url: Option<String>,
    mass_g: Option<f64>,
    process: Option<String>,
    supplier: Option<String>,
    sku: Option<String>,
    mpn: Option<String>,
    manufacturer: Option<String>,
    description: Option<String>,
    def_name: Option<String>,
    /// No part to buy or make (`placed::is_reference`): drawn, and on no list.
    reference: bool,
    /// Outside the design, as a camera it carries. Not what a bought part's file marks `(attr bom "false")`, which is a
    /// piece of that part or comes with it, nor a wire's core.
    outside: bool,
    /// Its own `(attr mass ...)`, or its record's where that is not its file's.
    own_mass_g: Option<f64>,
    /// The record of its file, and how many bodies that weighs: as many of its own as the file's `root` or `drive`
    /// places with it. (No number of bodies that have a record of their own is that.)
    whole: Option<(CatalogPart, usize)>,
}

impl BodyDocMeta {
    fn is_direct_bought(&self) -> bool {
        self.process.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("buy")) || self.mpn.is_some() || self.sku.is_some() || self.supplier.is_some()
    }
}

#[derive(Default)]
struct DocMeta {
    bodies: HashMap<String, BodyDocMeta>,
    /// Catalog-keyed fallback URLs (`mpn`, `supplier`, `name`) indexed from all loaded body & assembly records.
    record_urls: HashMap<String, String>,
    /// Catalog-keyed fallback stated datasheet masses (grams) indexed from all loaded body & assembly records.
    record_mass_g: HashMap<String, f64>,
}

impl DocMeta {
    fn lookup_record_url(&self, cat: &CatalogPart) -> Option<String> {
        by_record(&self.record_urls, cat).cloned()
    }

    fn lookup_record_mass_g(&self, cat: &CatalogPart) -> Option<f64> {
        by_record(&self.record_mass_g, cat).copied()
    }
}

/// A catalog part's entry: by its MPN, else its supplier, else its name.
fn by_record<'a, T>(map: &'a HashMap<String, T>, cat: &CatalogPart) -> Option<&'a T> {
    [&cat.mpn, &cat.supplier, &cat.name].into_iter().flatten().find_map(|k| map.get(k.as_str()))
}

/// A body attribute holding a catalog record (`spec`, or `NAME.spec`).
fn spec_attr(k: &str) -> bool {
    k == "spec" || k.ends_with(".spec")
}

/// Directory-cached reader for sibling/parent `sources.json` files used by catalog records
/// whose `"sources"` array holds string keys (`"SCHURTER-DD11.0113.1111/datasheet"`).
/// Files are only resolved and parsed lazily when a record actually needs a source-key lookup.
struct SourcesCache {
    by_dir: HashMap<PathBuf, Option<J>>,
    dir_by_file: HashMap<String, Option<PathBuf>>,
    import_dirs: Option<Vec<PathBuf>>,
    model_path: PathBuf,
    loaded_files: Vec<PathBuf>,
}

impl SourcesCache {
    fn new(doc: &Doc, model_path: &Path) -> Self {
        // Keep only paths that actually existed on disk (`hash.is_some()`); `files_read()` also
        // records negative import probes (`None`) in earlier search directories.
        let loaded_files = doc.files_read().iter().filter_map(|(p, hash)| hash.map(|_| p.clone())).collect();
        Self { by_dir: HashMap::new(), dir_by_file: HashMap::new(), import_dirs: None, model_path: model_path.to_path_buf(), loaded_files }
    }

    fn resolve_dir(&mut self, raw_file: &str) -> Option<PathBuf> {
        let trimmed = raw_file.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(cached) = self.dir_by_file.get(trimmed) {
            return cached.clone();
        }
        let resolved = self.resolve_dir_uncached(trimmed);
        self.dir_by_file.insert(trimmed.to_string(), resolved.clone());
        resolved
    }

    fn resolve_dir_uncached(&mut self, trimmed: &str) -> Option<PathBuf> {
        let p = Path::new(trimmed);
        if p.is_absolute() || p.exists() {
            return p.parent().map(Path::to_path_buf);
        }
        let name = trimmed.replace('\\', "/");
        for loaded in &self.loaded_files {
            let norm = loaded.to_string_lossy().replace('\\', "/");
            // Whole path parts: `a.ink` is not `data.ink`.
            if norm.strip_suffix(name.as_str()).is_some_and(|rest| rest.is_empty() || rest.ends_with('/')) {
                return loaded.parent().map(Path::to_path_buf);
            }
        }
        let import_dirs = self.import_dirs.get_or_insert_with(|| {
            let mut dirs = ink::lang::import_dirs_for(&self.model_path);
            if let Some(parent) = self.model_path.parent()
                && !dirs.iter().any(|d| d == parent)
            {
                dirs.insert(0, parent.to_path_buf());
            }
            dirs
        });
        for dir in import_dirs.iter() {
            let cand = dir.join(p);
            if cand.exists() || cand.with_extension("json").exists() || cand.parent().is_some_and(|d| d.join("sources.json").is_file()) {
                return cand.parent().map(Path::to_path_buf);
            }
        }
        None
    }

    fn load_dir(&mut self, dir: &Path) -> Option<&J> {
        let key = dir.to_path_buf();
        if !self.by_dir.contains_key(&key) {
            let file = dir.join("sources.json");
            let parsed = std::fs::metadata(&file)
                .ok()
                .filter(|m| m.is_file() && m.len() <= MAX_SOURCES_FILE_BYTES)
                .and_then(|_| std::fs::read(&file).ok())
                .and_then(|bytes| serde_json::from_slice::<J>(&bytes).ok())
                .filter(J::is_object);
            self.by_dir.insert(key.clone(), parsed);
        }
        self.by_dir.get(&key).and_then(Option::as_ref)
    }

    fn lookup(&mut self, dir: Option<&Path>, source_key: &str) -> Option<String> {
        let mut cur = dir;
        for _ in 0..3 {
            let d = cur?;
            if let Some(entry) = self.load_dir(d).and_then(|obj| obj.get(source_key))
                && let Some(url) = entry.get("url").and_then(J::as_str).or_else(|| entry.as_str()).and_then(sanitize_url)
            {
                return Some(url);
            }
            cur = d.parent();
        }
        None
    }
}

fn attr_str(body: &Body, key: &str) -> Option<String> {
    body.attrs.iter().find_map(|(k, v)| match v {
        Value::Str(s) if k == key => non_empty_trimmed(Some(s)),
        _ => None,
    })
}

fn positive_finite(v: f64) -> Option<f64> {
    (v.is_finite() && v > 0.0).then_some(v)
}

fn own_mass_g(doc: &Doc, ctx: &ink::eval::Ctx, body: &Body) -> Option<f64> {
    body.attrs.iter().find_map(|(k, v)| match v {
        Value::Field(f, _) if k == "mass" && !doc.g.depends_on_spatial(*f) => positive_finite(doc.scalar(*f, ctx)),
        _ => None,
    })
}

fn body_stated_mass_g(doc: &Doc, body: &Body) -> Option<f64> {
    for (k, v) in body.attrs.iter() {
        if spec_attr(k)
            && let Value::Data(d) = v
            && let Some(m) = record_mass_g(d.value(), Some(&body.name))
        {
            return Some(m);
        }
    }
    doc.body_record(body).and_then(|r| record_mass_g(r, Some(&body.name)))
}

fn record_mass_g(v: &J, body_name: Option<&str>) -> Option<f64> {
    if let Some(m) = v.get("mass-g").and_then(J::as_f64).and_then(positive_finite) {
        return Some(m);
    }
    if let Some(cfgs) = v.get("configurations").and_then(J::as_object) {
        if let Some(leaf) = body_name.map(short_name)
            && let Some(m) = cfgs.get(&leaf).and_then(|c| c.get("mass-g")).and_then(J::as_f64).and_then(positive_finite)
        {
            return Some(m);
        }
        if let Some(m) = cfgs.get("board").and_then(|c| c.get("mass-g")).and_then(J::as_f64).and_then(positive_finite) {
            return Some(m);
        }
        if cfgs.len() == 1
            && let Some(only) = cfgs.values().next()
            && let Some(m) = only.get("mass-g").and_then(J::as_f64).and_then(positive_finite)
        {
            return Some(m);
        }
    }
    None
}

fn index_record(meta: &mut DocMeta, record: &J, raw_file: &str, sources: &mut SourcesCache) {
    let Some(cat) = CatalogPart::of_record(record) else {
        return;
    };
    let keys: Vec<&str> = [cat.mpn.as_deref(), cat.supplier.as_deref(), cat.name.as_deref()].into_iter().flatten().map(str::trim).filter(|s| !s.is_empty()).collect();
    if keys.is_empty() {
        return;
    }
    let need_url = keys.iter().any(|k| !meta.record_urls.contains_key(*k));
    let need_mass = keys.iter().any(|k| !meta.record_mass_g.contains_key(*k));
    if !need_url && !need_mass {
        return;
    }
    let url = need_url.then(|| spec_url_for_file(record, raw_file, sources)).flatten();
    let mass = need_mass.then(|| record_mass_g(record, None)).flatten();
    for key in keys {
        if let Some(u) = &url {
            meta.record_urls.entry(key.to_string()).or_insert_with(|| u.clone());
        }
        if let Some(m) = mass {
            meta.record_mass_g.entry(key.to_string()).or_insert(m);
        }
    }
}

fn collect_doc_meta(doc: &Doc, ctx: &ink::eval::Ctx, model_path: &Path) -> DocMeta {
    let mut meta = DocMeta::default();
    let mut sources = SourcesCache::new(doc, model_path);
    let mut seen_record_files: HashSet<u32> = HashSet::new();

    let mut whole: HashMap<&str, usize> = HashMap::new();
    for asm in &doc.assemblies {
        let scope = asm.scope();
        if matches!(asm.name.rsplit('.').next(), Some("root" | "drive")) {
            let mut placed = Vec::new();
            own_bodies_placed(doc, asm, scope.file, &mut placed);
            for body in &placed {
                let fewest = whole.entry(body).or_insert(usize::MAX);
                *fewest = placed.len().min(*fewest);
            }
        }
        if seen_record_files.insert(scope.file)
            && let Some(record) = doc.record_of(scope)
        {
            index_record(&mut meta, record, &asm.file, &mut sources);
        }
    }

    for body in &doc.bodies {
        let scope = body.scope();
        if seen_record_files.insert(scope.file)
            && let Some(record) = doc.body_record(body)
        {
            index_record(&mut meta, record, &body.file, &mut sources);
        }
        for (k, v) in body.attrs.iter() {
            if spec_attr(k)
                && let Value::Data(d) = v
            {
                index_record(&mut meta, d.value(), &body.file, &mut sources);
            }
        }
        let url = body_source_url_of(doc, body, &mut sources);
        let own = own_mass_g(doc, ctx, body);
        let mass_g = own.or_else(|| body_stated_mass_g(doc, body));
        let of_file = doc.body_record(body).and_then(CatalogPart::of_record);
        let of_a_part = of_file.is_some();
        let (own_mass_g, whole) = match CatalogPart::of_body(doc, Some(body), &body.attrs) == of_file {
            true => (own, whole.get(body.of.as_ref().unwrap_or(&body.name).as_str()).copied()),
            false => (mass_g, Some(usize::MAX)),
        };
        let whole = of_file.zip(whole);
        let def_name = body.of.as_deref().map(strip_host_paths);
        meta.bodies.insert(
            body.name.clone(),
            BodyDocMeta {
                url,
                mass_g,
                process: attr_str(body, "process"),
                supplier: attr_str(body, "supplier"),
                sku: attr_str(body, "sku"),
                mpn: attr_str(body, "mpn"),
                manufacturer: attr_str(body, "manufacturer"),
                description: attr_str(body, "description"),
                def_name,
                reference: is_reference(doc, &body.attrs),
                outside: !(of_a_part && attr_bool(doc, &body.attrs, "bom") == Some(false) || body.attrs.iter().any(|(k, _)| k == "section-mm")),
                own_mass_g,
                whole,
            },
        );
    }

    meta
}

/// The definition of each body of `file` that `asm` places.
fn own_bodies_placed<'a>(doc: &'a Doc, asm: &'a Assembly, file: u32, out: &mut Vec<&'a str>) {
    for i in &asm.instances {
        match doc.body(&i.child) {
            Some(b) if b.scope().file == file && !is_reference(doc, &b.attrs) => out.push(b.of.as_ref().unwrap_or(&b.name)),
            Some(_) => {}
            None => own_bodies_placed(doc, doc.assembly(&i.child).expect("a body or an assembly"), file, out),
        }
    }
}

fn body_source_url_of(doc: &Doc, body: &Body, sources: &mut SourcesCache) -> Option<String> {
    for (k, v) in body.attrs.iter() {
        if spec_attr(k)
            && let Value::Data(d) = v
            && let Some(url) = spec_url_for_file(d.value(), &body.file, sources)
        {
            return Some(url);
        }
    }
    for (k, v) in body.attrs.iter() {
        if matches!(k.as_str(), "datasheet" | "url")
            && let Value::Str(t) = v
            && let Some(url) = sanitize_url(t)
        {
            return Some(url);
        }
    }
    doc.body_record(body).and_then(|r| spec_url_for_file(r, &body.file, sources))
}

fn spec_url_inline(v: &J) -> Option<String> {
    if let Some(u) = v.get("url").and_then(J::as_str).and_then(sanitize_url) {
        return Some(u);
    }
    if let Some(arr) = v.get("sources").and_then(J::as_array) {
        for item in arr {
            if let Some(u) = item.get("url").and_then(J::as_str).and_then(sanitize_url) {
                return Some(u);
            }
        }
    }
    if let Some(arr) = v.get("sources").and_then(|s| s.get("files")).and_then(J::as_array) {
        for item in arr {
            if let Some(u) = item.get("url").and_then(J::as_str).and_then(sanitize_url) {
                return Some(u);
            }
        }
    }
    if let Some(arr) = v.get("suppliers").and_then(J::as_array) {
        for item in arr {
            if let Some(u) = item.get("url").and_then(J::as_str).and_then(sanitize_url) {
                return Some(u);
            }
        }
    }
    None
}

fn spec_url_for_file(v: &J, raw_file: &str, sources: &mut SourcesCache) -> Option<String> {
    if let Some(u) = spec_url_inline(v) {
        return Some(u);
    }
    let arr = v.get("sources").and_then(J::as_array)?;
    let mut dir: Option<Option<PathBuf>> = None;
    for item in arr {
        if let Some(key) = item.as_str() {
            if let Some(u) = sanitize_url(key) {
                return Some(u);
            }
            let resolved = dir.get_or_insert_with(|| sources.resolve_dir(raw_file));
            if let Some(u) = sources.lookup(resolved.as_deref(), key) {
                return Some(u);
            }
        }
    }
    None
}

const UNIX_HOST_PREFIXES: &[&str] = &[
    "/home/",
    "/Users/",
    "/root/",
    "/tmp/",
    "/var/",
    "/private/",
    "/opt/",
    "/data/",
    "/mnt/",
    "/Volumes/",
    "/etc/",
    "/usr/",
    "/srv/",
    "/workspace/",
    // The hosted sandbox's root (kernel-service: one /work/<uid>/ directory a call).
    "/work/",
    "/run/",
    "/app/",
    "/proc/",
    "/sys/",
    "/nix/",
    "/builds/",
    "/github/",
    "~/",
];

fn is_path_boundary(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => c.is_whitespace() || matches!(c, '"' | '\'' | '(' | '[' | '{' | ',' | ';' | '=' | ':' | '`' | '<' | '|'),
    }
}

fn is_host_path(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    rest.starts_with("file://")
        || (rest.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/'))
        || (rest.starts_with("\\\\") && rest.len() > 2)
        || UNIX_HOST_PREFIXES.iter().any(|p| rest.starts_with(p))
}

fn path_token_end(rest: &str) -> usize {
    let mut end = rest.len();
    for (idx, ch) in rest.char_indices() {
        // An unquoted directory can contain a space (e.g. C:\Users\Jane Doe\CAD).
        if ch == ' '
            && let Some(word) = rest[idx + 1..].split_whitespace().next()
            && word.contains(['/', '\\'])
            && !word.starts_with(['/', '\\'])
            && !word.contains(':')
        {
            continue;
        }
        if ch.is_whitespace() || matches!(ch, '"' | '\'' | ')' | ']' | '}' | ',' | ';' | '`' | '>' | '|') {
            end = idx;
            break;
        }
        // Stop before a trailing colon followed by whitespace/end (e.g. `"/path/foo.ink: error"`),
        // while keeping Windows drive colons (`C:\...`).
        if ch == ':' && idx > 1 {
            let after = rest[idx + 1..].chars().next();
            if after.is_none_or(char::is_whitespace) {
                end = idx;
                break;
            }
        }
    }
    end
}

fn path_leaf(token: &str) -> &str {
    let trimmed = token.trim_end_matches(['/', '\\']);
    let leaf = trimmed.rsplit(['/', '\\']).next().unwrap_or("");
    if leaf.is_empty() || leaf == "." || leaf == ".." || leaf.ends_with(':') { "<path>" } else { leaf }
}

/// Replaces private host filesystem paths (file URLs, home directories, `C:\...`,
/// `\\server\...`, `~/...`) with just their basename while leaving assembly instance paths
/// (`root/xy/beam`), s-expressions (`(/ t 1s)`), and public URLs untouched.
fn strip_host_paths(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < text.len() {
        let prev = text[..i].chars().next_back();
        let rest = &text[i..];
        // Descriptions, labels and verification summaries can also contain links.
        if rest.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://")) || rest.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://")) {
            let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | ')' | '}' | '|')).unwrap_or(rest.len());
            let url = &rest[..end];
            if sanitize_url(url).is_none() {
                out.push_str("<link>");
                i += end;
                continue;
            }
        }
        if is_path_boundary(prev) && is_host_path(rest) {
            let closing = match prev {
                Some(c @ ('"' | '\'' | '`')) => Some(c),
                Some('<') => Some('>'),
                _ => None,
            };
            let end = closing.and_then(|c| rest.find(c)).unwrap_or_else(|| path_token_end(rest));
            let token = &rest[..end];
            let stripped = token.strip_prefix("file://").unwrap_or(token);
            out.push_str(path_leaf(stripped));
            i += end;
        } else {
            let ch = rest.chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn non_empty_trimmed(s: Option<&str>) -> Option<String> {
    s.map(str::trim).filter(|t| !t.is_empty()).map(strip_host_paths)
}

fn round_grams(g: f64) -> f64 {
    let scale = if g > 0.0 && g < 0.01 { 10.0_f64.powf(-g.log10().floor()) } else { 100.0 };
    let rounded = if scale.is_finite() { (g * scale).round() / scale } else { g };
    if rounded == 0.0 { 0.0 } else { rounded }
}

struct BomRow {
    id: String,
    name: String,
    bought: bool,
    mpn: Option<String>,
    manufacturer: Option<String>,
    supplier: Option<String>,
    material: Option<String>,
    url: Option<String>,
    unit_mass_g: Option<f64>,
    unit_ids: BTreeSet<String>,
    /// What each weighs, where they need not weigh alike: one of which only a piece is here weighs what that states.
    weights: BTreeMap<String, Option<f64>>,
    uneven: bool,
    instances: Vec<String>,
    instance_indices: Vec<usize>,
}

impl BomRow {
    fn backfill(&mut self, cat: Option<&CatalogPart>, material: Option<String>, url: Option<String>, unit_mass_g: Option<f64>) {
        if let Some(c) = cat {
            if self.mpn.is_none() {
                self.mpn = non_empty_trimmed(c.mpn.as_deref());
            }
            if self.manufacturer.is_none() {
                self.manufacturer = non_empty_trimmed(c.manufacturer.as_deref());
            }
            if self.supplier.is_none() {
                self.supplier = non_empty_trimmed(c.supplier.as_deref());
            }
        }
        if self.material.is_none() {
            self.material = material;
        }
        if self.url.is_none() {
            self.url = url;
        }
        if self.unit_mass_g.is_none() {
            self.unit_mass_g = unit_mass_g.and_then(positive_finite);
        }
    }
}

fn catalog_key(cat: &CatalogPart, fallback: &str) -> (String, String) {
    let pn = non_empty_trimmed(cat.part_number());
    let name = non_empty_trimmed(cat.name.as_deref());
    let fb = non_empty_trimmed(Some(fallback)).unwrap_or_else(|| "part".to_string());
    let id = pn.clone().or_else(|| name.clone()).unwrap_or_else(|| fb.clone());
    let display = name.or(pn).unwrap_or_else(|| short_name(&fb));
    (id, display)
}

fn format_supplier_sku(supplier: Option<&str>, sku: Option<&str>) -> Option<String> {
    match (supplier, sku) {
        (Some(sup), Some(sku)) => {
            if sku.to_ascii_lowercase().starts_with(&sup.to_ascii_lowercase()) {
                Some(sku.to_string())
            } else {
                Some(format!("{sup} {sku}"))
            }
        }
        (None, Some(sku)) => Some(sku.to_string()),
        (Some(sup), None) => Some(sup.to_string()),
        (None, None) => None,
    }
}

fn direct_bought_key(bm: &BodyDocMeta, fallback: &str) -> (String, String, Option<String>) {
    let sup_sku = format_supplier_sku(bm.supplier.as_deref(), bm.sku.as_deref());
    let id = match (&bm.mpn, &bm.sku, &sup_sku) {
        (Some(mpn), Some(sku), _) if mpn == sku => mpn.clone(),
        (_, Some(_), Some(ss)) => ss.clone(),
        (_, Some(sku), None) => sku.clone(),
        (Some(mpn), None, _) => mpn.clone(),
        (None, None, Some(ss)) => ss.clone(),
        (None, None, None) => bm.def_name.clone().unwrap_or_else(|| fallback.to_string()),
    };
    let display = bm.description.clone().or_else(|| bm.def_name.as_deref().map(short_name)).unwrap_or_else(|| short_name(&id));
    (id, display, sup_sku)
}

fn short_name(name: &str) -> String {
    let leaf = name.rsplit('.').next().unwrap_or(name).trim();
    if leaf.is_empty() { "part".to_string() } else { leaf.to_string() }
}

/// Where `bodies`, placed loose as the part `cat`, are only some of what its record weighs, what they state of themselves.
fn piece_mass_g(cat: &CatalogPart, bodies: &[Option<&BodyDocMeta>]) -> Option<Option<f64>> {
    let mut whole = bodies.iter().flatten().filter_map(|m| m.whole.as_ref()).filter(|(of, _)| of == cat).peekable();
    let piece = whole.peek().is_some() && whole.all(|(_, n)| bodies.len() < *n);
    piece.then(|| bodies.iter().map(|m| m.as_ref()?.own_mass_g).sum())
}

/// What the design places that is wholly outside it, each by the name it is placed under: a camera, not its lens and case.
/// `aside` and `listed` are the paths of the bodies marked so, and of those on the list.
fn not_included(aside: &[&str], listed: &[&str]) -> Vec<String> {
    let mut holds: HashSet<&str> = HashSet::new();
    for path in listed {
        let mut p = *path;
        while let Some(k) = p.rfind('/') {
            p = &p[..k];
            holds.insert(p);
        }
    }
    let whole = |path: &str| {
        let mut end = path.len();
        while let Some(k) = path[..end].rfind('/').filter(|&k| path[..k].contains('/') && !holds.contains(&path[..k])) {
            end = k;
        }
        end
    };
    let things: BTreeSet<&str> = aside.iter().map(|p| &p[..whole(p)]).collect();
    let mut names: BTreeMap<&str, usize> = BTreeMap::new();
    for thing in things {
        let name = thing.rsplit('/').next().unwrap_or(thing);
        // One of several alike is numbered: `wall-1`. `rail-2020` is a size.
        let name = name.rsplit_once('-').filter(|(n, k)| !n.is_empty() && k.len() < 3 && k.parse::<u8>().is_ok()).map_or(name, |(n, _)| n);
        *names.entry(name).or_default() += 1;
    }
    names.into_iter().map(|(name, n)| if n > 1 { format!("{name} ×{n}") } else { name.to_string() }).collect()
}

fn build_bom(doc_meta: &DocMeta, labels: &[String], inst_body: &[u32], body_info: &[ink_viewport::ink_open::BodyInfo], products: &[Option<ink_viewport::ink_open::Product>]) -> J {
    let mut rows: BTreeMap<(bool, String), BomRow> = BTreeMap::new();
    let meta_of = |body_idx: u32| doc_meta.bodies.get(body_info.get(body_idx as usize).map(|b| b.name.as_str()).filter(|s| !s.trim().is_empty()).unwrap_or("part"));
    let mut aside = Vec::new();
    let mut unit: HashMap<&str, Vec<Option<&BodyDocMeta>>> = HashMap::new();
    for (prod, &body) in products.iter().zip(inst_body).filter_map(|(p, b)| Some((p.as_ref()?, b))) {
        // (What comes with it counts for nothing.)
        let bodies = unit.entry(&prod.id).or_default();
        bodies.extend(Some(meta_of(body)).filter(|m| m.is_none_or(|m| !m.reference)));
    }

    for (idx, &body_idx) in inst_body.iter().enumerate() {
        let label = labels.get(idx).map(|s| s.trim()).filter(|s| !s.is_empty()).map(strip_host_paths).unwrap_or_else(|| format!("part-{idx}"));
        let info = body_info.get(body_idx as usize);
        let raw_body_name = info.map(|b| b.name.as_str()).filter(|s| !s.trim().is_empty()).unwrap_or("part");
        let body_name = strip_host_paths(raw_body_name);
        let material = info.and_then(|b| non_empty_trimmed(b.material.as_deref()));
        let bm = meta_of(body_idx);
        if let Some(m) = bm.filter(|m| m.reference) {
            if m.outside && !matches!(products.get(idx), Some(Some(p)) if p.placed.is_some()) {
                aside.push(idx);
            }
            continue;
        }
        let body_url = bm.and_then(|m| m.url.clone());
        let body_mass = bm.and_then(|m| m.mass_g);

        if let Some(Some(prod)) = products.get(idx) {
            let (id, name) = catalog_key(&prod.catalog, &body_name);
            let url = body_url.or_else(|| doc_meta.lookup_record_url(&prod.catalog));
            // Where its record gives no weight, it weighs what all its bodies state, not what one of them does.
            let bodies = &unit[prod.id.as_str()];
            let unit_mass_g = doc_meta.lookup_record_mass_g(&prod.catalog).or_else(|| bodies.iter().map(|m| m.as_ref()?.mass_g).sum());
            let key = (true, id.clone());
            let row = rows.entry(key).or_insert_with(|| BomRow {
                id,
                name,
                bought: true,
                mpn: non_empty_trimmed(prod.catalog.mpn.as_deref()),
                manufacturer: non_empty_trimmed(prod.catalog.manufacturer.as_deref()),
                supplier: non_empty_trimmed(prod.catalog.supplier.as_deref()),
                material: material.clone(),
                url: url.clone(),
                unit_mass_g,
                unit_ids: BTreeSet::new(),
                weights: BTreeMap::new(),
                uneven: false,
                instances: Vec::new(),
                instance_indices: Vec::new(),
            });
            row.backfill(Some(&prod.catalog), material, url, unit_mass_g);
            let unit_id = non_empty_trimmed(Some(&prod.id)).unwrap_or_else(|| format!("#{idx}"));
            row.uneven |= prod.uneven;
            let piece = if prod.placed.is_none() { piece_mass_g(&prod.catalog, bodies) } else { None };
            row.weights.insert(unit_id.clone(), piece.unwrap_or(unit_mass_g));
            row.unit_ids.insert(unit_id);
            row.instances.push(label);
            row.instance_indices.push(idx);
        } else if let Some(cat) = info.and_then(|b| b.catalog.as_ref()) {
            let (id, name) = catalog_key(cat, &body_name);
            let url = body_url.or_else(|| doc_meta.lookup_record_url(cat));
            let unit_mass_g = doc_meta.lookup_record_mass_g(cat).or(body_mass);
            let key = (true, id.clone());
            let row = rows.entry(key).or_insert_with(|| BomRow {
                id,
                name,
                bought: true,
                mpn: non_empty_trimmed(cat.mpn.as_deref()),
                manufacturer: non_empty_trimmed(cat.manufacturer.as_deref()),
                supplier: non_empty_trimmed(cat.supplier.as_deref()),
                material: material.clone(),
                url: url.clone(),
                unit_mass_g,
                unit_ids: BTreeSet::new(),
                weights: BTreeMap::new(),
                uneven: false,
                instances: Vec::new(),
                instance_indices: Vec::new(),
            });
            row.backfill(Some(cat), material, url, unit_mass_g);
            // Each non-product catalog instance is its own unit even if two instances share a label.
            row.unit_ids.insert(format!("#{idx}"));
            if let Some(mass) = piece_mass_g(cat, &[bm]) {
                row.weights.insert(format!("#{idx}"), mass);
            }
            row.instances.push(label);
            row.instance_indices.push(idx);
        } else if let Some(bm) = bm.filter(|m| m.is_direct_bought()) {
            let (id, name, sup_sku) = direct_bought_key(bm, &body_name);
            let key = (true, id.clone());
            let row = rows.entry(key).or_insert_with(|| BomRow {
                id,
                name,
                bought: true,
                mpn: bm.mpn.clone(),
                manufacturer: bm.manufacturer.clone(),
                supplier: sup_sku.clone(),
                material: material.clone(),
                url: body_url.clone(),
                unit_mass_g: body_mass,
                unit_ids: BTreeSet::new(),
                weights: BTreeMap::new(),
                uneven: false,
                instances: Vec::new(),
                instance_indices: Vec::new(),
            });
            if row.mpn.is_none() {
                row.mpn = bm.mpn.clone();
            }
            if row.manufacturer.is_none() {
                row.manufacturer = bm.manufacturer.clone();
            }
            if row.supplier.is_none() {
                row.supplier = sup_sku;
            }
            row.backfill(None, material, body_url, body_mass);
            row.unit_ids.insert(format!("#{idx}"));
            row.instances.push(label);
            row.instance_indices.push(idx);
        } else {
            let id = if body_name.contains('/')
                && let Some(def_key) = info.and_then(|b| non_empty_trimmed(Some(&b.def_key)))
            {
                def_key
            } else {
                body_name
            };
            let key = (false, id.clone());
            let row = rows.entry(key).or_insert_with(|| BomRow {
                name: short_name(&id),
                id,
                bought: false,
                mpn: None,
                manufacturer: None,
                supplier: None,
                material: material.clone(),
                url: body_url.clone(),
                unit_mass_g: body_mass,
                unit_ids: BTreeSet::new(),
                weights: BTreeMap::new(),
                uneven: false,
                instances: Vec::new(),
                instance_indices: Vec::new(),
            });
            row.backfill(None, material, body_url, body_mass);
            row.unit_ids.insert(format!("#{idx}"));
            row.instances.push(label);
            row.instance_indices.push(idx);
        }
    }

    let mut list: Vec<BomRow> = rows.into_values().collect();
    list.sort_by(|a, b| b.bought.cmp(&a.bought).then_with(|| b.unit_ids.len().cmp(&a.unit_ids.len())).then_with(|| a.id.cmp(&b.id)));
    let on_list: Vec<usize> = list.iter().flat_map(|r| r.instance_indices.iter().copied()).collect();

    let mut total_parts = 0usize;
    let mut bought_count = 0usize;
    let mut custom_count = 0usize;
    let mut known_mass_g = 0.0f64;
    let mut mass_known_parts = 0usize;
    let items: Vec<J> = list
        .into_iter()
        .map(|r| {
            let count = r.unit_ids.len();
            total_parts += count;
            if r.bought {
                bought_count += count;
            } else {
                custom_count += count;
            }
            let mut obj = json!({
                "id": r.id,
                "name": r.name,
                "count": count,
                "kind": if r.bought { "bought" } else { "custom" },
                "instances": r.instances,
                "instance_indices": r.instance_indices,
            });
            if let Some(mpn) = r.mpn {
                obj["mpn"] = json!(mpn);
            }
            if let Some(mfg) = r.manufacturer {
                obj["manufacturer"] = json!(mfg);
            }
            if let Some(sup) = r.supplier {
                obj["supplier"] = json!(sup);
            }
            if let Some(mat) = r.material {
                obj["material"] = json!(mat);
            }
            if let Some(url) = r.url {
                obj["url"] = json!(url);
            }
            if r.uneven {
                obj["note"] = json!(UNEVEN);
            }
            let whole = r.unit_mass_g.and_then(positive_finite);
            let weights: Vec<f64> = r.unit_ids.iter().filter_map(|u| r.weights.get(u).copied().unwrap_or(whole)).collect();
            if let Some(&unit_g) = weights.first() {
                // (Of one weight as a product, not a sum.)
                let one = weights.iter().all(|w| *w == unit_g);
                let known_g = if one { unit_g * weights.len() as f64 } else { weights.iter().sum() };
                known_mass_g += known_g;
                mass_known_parts += weights.len();
                if one {
                    obj["unit_mass_g"] = n(round_grams(unit_g));
                }
                if weights.len() == count {
                    obj["total_mass_g"] = n(round_grams(known_g));
                }
            }
            obj
        })
        .collect();

    let mut out = json!({
        "total_parts": total_parts,
        "total_instances": inst_body.len(),
        "unique_parts": items.len(),
        "bought_count": bought_count,
        "custom_count": custom_count,
        "items": items,
    });
    let path = |idx: &usize| labels[*idx].trim();
    let on_list: Vec<&str> = on_list.iter().map(path).collect();
    let named = not_included(&aside.iter().map(path).collect::<Vec<_>>(), &on_list);
    if !named.is_empty() {
        out["not_included"] = json!(named);
    }
    if mass_known_parts > 0 {
        let rounded = round_grams(known_mass_g);
        out["known_mass_g"] = n(rounded);
        out["mass_known_parts"] = json!(mass_known_parts);
        if mass_known_parts == total_parts {
            out["total_mass_g"] = n(rounded);
        }
    }
    out
}

#[derive(Debug, PartialEq)]
struct Verification {
    passed: u64,
    failed: u64,
    unsettled: u64,
    complete: bool,
}

impl Verification {
    fn counts(passed: u64, failed: u64) -> Self {
        Self { passed, failed, unsettled: 0, complete: true }
    }
}

// A verifier verdict describes one run. Other commands (including help and info)
// also return a boolean passed, so require the corresponding report fields.
fn verification_counts(report: &J) -> Option<Verification> {
    if !report.is_object() || report["ok"] == false || matches!(report["execution_status"].as_str(), Some("stopped" | "error")) {
        return None;
    }
    if report.get("error").is_some_and(|v| !v.is_null()) || report.get("usage").is_some_and(|v| !v.is_null()) || report["code"] == "no_gates" || report["stopped"] == json!(true) {
        return None;
    }
    // Each yes needs its own scope and strength. The aggregate also covers
    // questions absent from the rows, such as parameter cases that did not load.
    if let Some(rows) = report.get("requirements") {
        let reqs = rows.as_array()?;
        if report["ok"] != true || !report["all_yes"].is_boolean() || reqs.is_empty() {
            return None;
        }
        let mut checks = Verification::counts(0, 0);
        checks.complete = report["all_yes"] == true && report["all_proven"] == true;
        for req in reqs {
            match req["verdict"].as_str() {
                Some("yes") if req["proven"] == true => checks.passed += 1,
                Some("no") => checks.failed += 1,
                Some("yes" | "not settled" | "not available" | "unknown") => checks.unsettled += 1,
                _ => return None,
            }
        }
        return Some(checks);
    }
    let unsettled = || Some(Verification { unsettled: 1, complete: false, ..Verification::counts(0, 0) });
    // `ink interfere`: it passes where everything asked was proven, and nowhere else.
    if report["all_pairs_proven_clear"].is_boolean() {
        return match report["verdict"].as_str() {
            Some("passed") => Some(Verification::counts(1, 0)),
            Some("failed") => Some(Verification::counts(0, 1)),
            _ => unsettled(),
        };
    }
    if let Some(ok) = report["passed"].as_bool() {
        let cmd = report["command"].as_str();
        let dfm = cmd == Some("dfm") && report["process"].is_string() && report["diagnostics"].is_array();
        let wall = cmd == Some("wall") && (report["min_thickness_mm"].is_number() || report["parts"].is_array() || report["part"].is_string());
        let swept = cmd == Some("swept") && (report["n_pairs_checked"].is_number() || report["pairs"].is_array());
        let cables = cmd == Some("cables") && (report["cables"].is_array() || report["n_cables"].is_number());
        let tool_access = cmd == Some("tool-access") && (report["fasteners"].is_array() || report["results"].is_array() || report["tool"].is_string());
        let manifest = report["assembly"].is_string() && report["wall_results"].is_array();
        if !(dfm || wall || swept || cables || tool_access || manifest) {
            return None;
        }
        return if report["verdict"] == "incomplete" { unsettled() } else { Some(Verification::counts(u64::from(ok), u64::from(!ok))) };
    }
    let counts = if report.get("passed").is_some() || report.get("failed").is_some() { report } else { &report["summary"] };
    let (passed, failed) = (counts["passed"].as_u64()?, counts["failed"].as_u64()?);
    passed.checked_add(failed)?;
    Some(Verification::counts(passed, failed))
}

fn build_verification_meta(doc: &Doc, report: Option<Verification>) -> J {
    let own_asserts: Vec<_> = doc.asserts.iter().filter(|a| doc.is_own(a)).collect();
    let own_requires: Vec<_> = doc.requires.iter().filter(|r| doc.is_own_file(&r.file)).collect();

    if let Some(Verification { passed: p, failed: f, unsettled, complete }) = report {
        let status = if f > 0 {
            "failed"
        } else if unsettled > 0 || !complete {
            "partial"
        } else if p > 0 {
            "verified"
        } else {
            "none"
        };
        return json!({
            "status": status,
            "passed": p,
            "failed": f,
            "unsettled": unsettled,
            "total": p + f + unsettled,
            "asserts_declared": own_asserts.len(),
            "requires_declared": own_requires.len(),
        });
    }

    // `(require NAME CLAIM)` registers both an `AssertDef` and a `Require` (`within: None`).
    // Deduplicate by name so each requirement is counted and listed once, with its summary.
    let claim_requires: HashSet<&str> = own_requires.iter().filter(|r| r.within.is_none()).map(|r| r.name.as_str()).collect();
    let mut emitted_requires: HashSet<&str> = HashSet::with_capacity(claim_requires.len());
    let mut checks = Vec::with_capacity(own_asserts.len() + own_requires.iter().filter(|r| r.within.is_some()).count());

    for a in &own_asserts {
        let is_require = claim_requires.contains(a.name.as_str());
        if is_require {
            emitted_requires.insert(a.name.as_str());
        }
        checks.push(json!({
            "name": strip_host_paths(&a.name),
            "kind": if is_require { "require" } else { "assert" },
            "summary": strip_host_paths(&a.text),
        }));
    }
    for r in &own_requires {
        if r.within.is_none() && emitted_requires.contains(r.name.as_str()) {
            continue;
        }
        let mut entry = json!({
            "name": strip_host_paths(&r.name),
            "kind": "require",
        });
        if let Some(within) = &r.within {
            entry["within"] = json!(strip_host_paths(within));
        }
        checks.push(entry);
    }

    let status = if checks.is_empty() { "none" } else { "declared" };
    json!({
        "status": status,
        "asserts_declared": own_asserts.len(),
        "requires_declared": own_requires.len(),
        "total": checks.len(),
        "checks": checks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_viewport::ink_open::{BodyInfo, Product};
    use ink_viewport::lit::looks::Tables;
    use ink_viewport::motion::{IDENTITY, RigidGroup, Table};
    use ink_viewport::scene::Scene;

    fn minimal_scene() -> (Scene, Tables) {
        let doc = ink::load_str("(import \"std\")\n(body b (shape (box 10 10 10)))\n", "minimal.ink", Path::new(".")).unwrap();
        let opts = OpenOptions { fit: false, fit_in_background: false, grid: 60.0, fit_grid: 60.0, ..Default::default() };
        let opened = open_doc_cached(doc, Path::new("minimal.ink"), &opts, None).unwrap();
        let (scene, tables, _) = opened.scene().unwrap();
        (scene, tables)
    }

    #[test]
    fn rejects_legacy_glb_and_non_inkb_extensions() {
        let glb_err = validate_out_path("out/model.glb").unwrap_err().message;
        assert!(glb_err.contains("GLB") && glb_err.contains(".inkb"), "{glb_err}");
        let gltf_err = validate_out_path("model.GLTF").unwrap_err().message;
        assert!(gltf_err.contains(".inkb"), "{gltf_err}");
        let stl_err = validate_out_path("model.stl").unwrap_err().message;
        assert!(stl_err.contains(".inkb"), "{stl_err}");
        assert!(validate_out_path("out/model.inkb").is_ok());
        assert!(validate_out_path("share.INKB").is_ok());
    }

    #[test]
    fn rejects_invalid_or_extreme_grid_values() {
        for bad in [0.0, -10.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.5, 1e-300, 1e6, 1e300] {
            assert!(validate_grid(bad).is_err(), "expected error for grid={bad}");
        }
        for ok in [1.0, 60.0, 800.0, 16_384.0] {
            assert_eq!(validate_grid(ok).unwrap(), ok);
        }
    }

    #[test]
    fn only_verification_results_count_as_checks() {
        let interfere = |verdict: &str| verification_counts(&json!({"ok":true,"all_pairs_proven_clear":verdict == "passed","verdict":verdict,"pairs":[]}));
        let open = Some(Verification { unsettled: 1, complete: false, ..Verification::counts(0, 0) });
        assert_eq!(interfere("passed"), Some(Verification::counts(1, 0)));
        assert_eq!(interfere("failed"), Some(Verification::counts(0, 1)));
        assert_eq!(interfere("incomplete"), open, "what is not proven is not verified");
        assert_eq!(verification_counts(&json!({"assembly":"motor","passed":false,"verdict":"incomplete","wall_results":[]})), open);
        assert_eq!(verification_counts(&json!({"command":"dfm","passed":true,"process":"3d-print","diagnostics":[]})), Some(Verification::counts(1, 0)));
        assert_eq!(verification_counts(&json!({"command":"dfm","passed":false,"process":"cnc","diagnostics":[{"severity":"error"}]})), Some(Verification::counts(0, 1)));
        assert_eq!(verification_counts(&json!({"command":"wall","passed":true,"min_thickness_mm":1.2})), Some(Verification::counts(1, 0)));
        assert_eq!(verification_counts(&json!({"command":"swept","passed":false,"n_pairs_checked":4})), Some(Verification::counts(0, 1)));
        assert_eq!(verification_counts(&json!({"command":"cables","passed":true,"cables":[]})), Some(Verification::counts(1, 0)));
        assert_eq!(verification_counts(&json!({"command":"tool-access","passed":true,"fasteners":[]})), Some(Verification::counts(1, 0)));
        assert_eq!(verification_counts(&json!({"assembly":"motor","passed":true,"wall_results":[]})), Some(Verification::counts(1, 0)));
        assert_eq!(verification_counts(&json!({"passed":4,"failed":0,"error":null,"usage":null})), Some(Verification::counts(4, 0)));
        assert_eq!(
            verification_counts(&json!({
                "ok": true,
                "all_yes": false,
                "requirements": [
                    {"name": "a", "verdict": "yes", "proven": true, "status": "holds"},
                    {"name": "b", "verdict": "no", "status": "fails"},
                    {"name": "c", "verdict": "yes", "proven": true, "status": "holds"}
                ]
            })),
            Some(Verification { complete: false, ..Verification::counts(2, 1) })
        );
        for bad in [
            json!(null),
            json!([1, 2]),
            json!({"command":"dfm","passed":true,"process":"cnc","diagnostics":[],"usage":"dfm FILE"}),
            json!({"command":"dfm","passed":false,"process":"cnc","diagnostics":[],"error":"no model"}),
            json!({"command":"info","passed":true}),
            json!({"command":"doctor","passed":true}),
            json!({"command":"dfm","passed":true}),
            json!({"ok":true,"all_yes":true,"stopped":true,"requirements":[{"verdict":"yes"}]}),
            json!({"ok":true,"all_yes":false,"requirements":[{"verdict":"stopped"}]}),
            json!({"ok":false,"passed":2,"failed":0}),
            json!({"ok":true,"all_yes":true,"requirements":[]}),
            json!({"passed":u64::MAX,"failed":1}),
            json!({"passed":3,"summary":{"failed":0}}),
        ] {
            assert_eq!(verification_counts(&bad), None, "{bad}");
        }
    }

    #[test]
    fn verification_badge_deduplicates_declared_requires_and_summarizes_reports() {
        let doc = ink::load_str("(import \"std\")\n(body b (shape (box 10 10 10)))\n", "plain.ink", Path::new(".")).unwrap();
        let none = build_verification_meta(&doc, None);
        assert_eq!(none["status"], "none");
        assert_eq!(none["total"], 0);

        let passed = json!({ "passed": 7, "failed": 0 });
        let verified = build_verification_meta(&doc, verification_counts(&passed));
        assert_eq!(verified["status"], "verified");
        assert_eq!(verified["passed"], 7);
        assert_eq!(verified["failed"], 0);

        let legacy = json!({"ok":true,"all_yes":true,"all_proven":true,"requirements":[{"verdict":"yes","strength":"proven"}]});
        let partial = build_verification_meta(&doc, verification_counts(&legacy));
        assert_eq!(partial["status"], "partial");
        assert_eq!(partial["unsettled"], 1);

        let failing = json!({ "summary": { "passed": 5, "failed": 2 } });
        let failed = build_verification_meta(&doc, verification_counts(&failing));
        assert_eq!(failed["status"], "failed");
        assert_eq!(failed["failed"], 2);

        // `(require ...)` populates both `doc.asserts` and `doc.requires`; it must be counted once.
        let req_doc = ink::load_str(
            "(import \"std\")\n(param w 10)\n(body b (shape (box w 10 10)))\n(require wide (value w > 5))\n(require tall (value w < 20))\n",
            "reqs.ink",
            Path::new("."),
        )
        .unwrap();
        let declared = build_verification_meta(&req_doc, None);
        assert_eq!(declared["status"], "declared");
        assert_eq!(declared["asserts_declared"], 2);
        assert_eq!(declared["requires_declared"], 2);
        assert_eq!(declared["total"], 2, "requires must not be double-counted: {declared}");
        let checks = declared["checks"].as_array().unwrap();
        assert_eq!(checks.len(), 2);
        assert_eq!(checks[0]["name"], "wide");
        assert_eq!(checks[0]["kind"], "require");
        assert!(checks[0]["summary"].as_str().unwrap().contains("w"));
    }

    #[test]
    fn a_record_file_matches_a_loaded_file_by_whole_path_parts() {
        let loaded_files = ["/x/data.ink", "/y/parts/a.ink"].map(PathBuf::from).to_vec();
        let mut s = SourcesCache { by_dir: HashMap::new(), dir_by_file: HashMap::new(), import_dirs: Some(Vec::new()), model_path: PathBuf::from("/nowhere/m.ink"), loaded_files };
        assert_eq!(s.resolve_dir_uncached("a.ink"), Some(PathBuf::from("/y/parts")));
        assert_eq!(s.resolve_dir_uncached("parts/a.ink"), Some(PathBuf::from("/y/parts")));
        assert_eq!(s.resolve_dir_uncached("ta.ink"), None);
    }

    #[test]
    fn bom_counts_duplicate_labels_direct_bought_wires_and_mass_without_double_counting() {
        let mut doc_meta = DocMeta::default();
        doc_meta.bodies.insert("screw".to_string(), BodyDocMeta { url: Some("https://www.mcmaster.com/91290A113/".to_string()), mass_g: Some(1.25), ..Default::default() });
        doc_meta.bodies.insert("plate".to_string(), BodyDocMeta { mass_g: Some(40.0), ..Default::default() });
        doc_meta.record_urls.insert("NEMA17".to_string(), "https://www.ldomotors.com/nema17.pdf".to_string());
        doc_meta.record_mass_g.insert("NEMA17".to_string(), 280.0);
        for wire_body in ["out-wire", "enclosure/out-wire-1"] {
            doc_meta.bodies.insert(
                wire_body.to_string(),
                BodyDocMeta {
                    process: Some("buy".into()),
                    supplier: Some("DigiKey".into()),
                    sku: Some("3055-16-BK-ND".into()),
                    mpn: Some("3055".into()),
                    manufacturer: Some("Alpha Wire".into()),
                    description: Some("16 AWG load wire".into()),
                    def_name: Some("load-out-wire".into()),
                    ..Default::default()
                },
            );
        }

        let body_info = vec![
            BodyInfo { name: "plate".into(), def_key: "plate".into(), material: None, density_kg_m3: None, catalog: None, frames: Vec::new(), guess: None },
            BodyInfo { name: "plate".into(), def_key: "plate".into(), material: Some("6061-T6".into()), density_kg_m3: None, catalog: None, frames: Vec::new(), guess: None },
            BodyInfo {
                name: "screw".into(),
                def_key: "screw".into(),
                material: Some("304-SS".into()),
                density_kg_m3: None,
                catalog: Some(CatalogPart { mpn: None, manufacturer: None, name: Some("M3x8".into()), supplier: Some("McMaster-Carr 91290A113".into()) }),
                frames: Vec::new(),
                guess: None,
            },
            BodyInfo { name: "motor-stator".into(), def_key: "motor-stator".into(), material: None, density_kg_m3: None, catalog: None, frames: Vec::new(), guess: None },
            BodyInfo {
                name: "motor-rotor".into(),
                def_key: "motor-rotor".into(),
                material: Some("steel".into()),
                density_kg_m3: None,
                catalog: None,
                frames: Vec::new(),
                guess: None,
            },
            BodyInfo {
                name: "out-wire".into(),
                def_key: "load-out-wire(index=0)".into(),
                material: Some("pvc".into()),
                density_kg_m3: None,
                catalog: None,
                frames: Vec::new(),
                guess: None,
            },
            BodyInfo {
                name: "enclosure/out-wire-1".into(),
                def_key: "load-out-wire(index=1)".into(),
                material: Some("pvc".into()),
                density_kg_m3: None,
                catalog: None,
                frames: Vec::new(),
                guess: None,
            },
        ];
        let motor_prod = Product {
            id: "root/motor".into(),
            placed: Some("root/motor".into()),
            catalog: CatalogPart { mpn: Some("NEMA17".into()), manufacturer: Some("LDO".into()), name: Some("Stepper".into()), supplier: None },
            undrawn: Vec::new(),
            uneven: false,
        };
        // Two custom plates share an identical label ("root/plate") and must still count as 2;
        // two motor bodies share one product id ("root/motor") and must count as 1 bought unit (280 g once, never 560 g);
        // two direct-buy wire bodies sharing SKU must group into 1 bought row with count 2.
        let labels = vec![
            "root/plate".into(),
            "root/plate".into(),
            "root/s".into(),
            "root/s".into(),
            "root/motor/stator".into(),
            "root/motor/rotor".into(),
            "root/out-wire-0".into(),
            "root/out-wire-1".into(),
        ];
        let inst_body = vec![0, 1, 2, 2, 3, 4, 5, 6];
        let products = vec![None, None, None, None, Some(motor_prod.clone()), Some(motor_prod), None, None];

        let bom = build_bom(&doc_meta, &labels, &inst_body, &body_info, &products);
        assert_eq!(bom["total_instances"], 8);
        assert_eq!(bom["total_parts"], 7);
        assert_eq!(bom["bought_count"], 5);
        assert_eq!(bom["custom_count"], 2);
        // Known mass: 2*40 (plate) + 2*1.25 (screw) + 1*280 (motor) = 362.5 g across 5 known parts (2 wires unweighed).
        assert_eq!(bom["known_mass_g"], 362.5);
        assert_eq!(bom["mass_known_parts"], 5);
        assert!(bom.get("total_mass_g").is_none(), "partial mass must not claim total_mass_g");

        let items = bom["items"].as_array().unwrap();
        let plate = items.iter().find(|r| r["id"] == "plate").unwrap();
        assert_eq!(plate["count"], 2);
        assert_eq!(plate["material"], "6061-T6");
        assert_eq!(plate["unit_mass_g"], 40.0);
        assert_eq!(plate["total_mass_g"], 80.0);

        let screw = items.iter().find(|r| r["id"] == "McMaster-Carr 91290A113").unwrap();
        assert_eq!(screw["count"], 2);
        assert_eq!(screw["url"], "https://www.mcmaster.com/91290A113/");
        assert_eq!(screw["total_mass_g"], 2.5);

        let motor = items.iter().find(|r| r["id"] == "NEMA17").unwrap();
        assert_eq!(motor["count"], 1);
        assert_eq!(motor["material"], "steel");
        assert_eq!(motor["url"], "https://www.ldomotors.com/nema17.pdf");
        assert_eq!(motor["unit_mass_g"], 280.0);
        assert_eq!(motor["total_mass_g"], 280.0);

        let wire = items.iter().find(|r| r["id"] == "DigiKey 3055-16-BK-ND").unwrap();
        assert_eq!(wire["kind"], "bought");
        assert_eq!(wire["count"], 2);
        assert_eq!(wire["mpn"], "3055");
        assert_eq!(wire["manufacturer"], "Alpha Wire");
        assert_eq!(wire["name"], "16 AWG load wire");
    }

    #[test]
    fn sources_cache_resolves_catalog_source_keys_and_filters_private_urls() {
        let dir = std::env::temp_dir().join(format!("ink-share-sources-{}", std::process::id()));
        let sub = dir.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(
            dir.join("sources.json"),
            r#"{
                "PART/datasheet": {"url": "https://example.com/part.pdf"},
                "PART/private": {"url": "http://127.0.0.1/secret.pdf"},
                "PART/signed": {"url": "https://example.com/part.pdf?token=secret123"}
            }"#,
        )
        .unwrap();
        let doc = ink::load_str("(import \"std\")\n(body b (shape (box 1 1 1)))\n", "m.ink", &sub).unwrap();
        let model = sub.join("m.ink");
        let mut cache = SourcesCache::new(&doc, &model);
        assert_eq!(
            spec_url_for_file(&json!({"sources": ["PART/private", "PART/signed", "PART/datasheet"]}), model.to_str().unwrap(), &mut cache).as_deref(),
            Some("https://example.com/part.pdf")
        );
        assert_eq!(spec_url_for_file(&json!({"sources": ["PART/private", "PART/signed"]}), model.to_str().unwrap(), &mut cache), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_belt_is_checked_piece_by_piece_and_listed_once() {
        use ink_viewport::train::{At, Seg, Train};
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../viewport/tests/ink/belts.ink");
        let doc = ink::load_str(&std::fs::read_to_string(&file).unwrap(), "belts.ink", Path::new(".")).unwrap();
        let opts = OpenOptions { fit_in_background: false, grid: 60.0, fit_grid: 60.0, web_share: true, pieces: true, ..Default::default() };
        let opened = open_doc_cached(doc, &file, &opts, None).unwrap();
        let (scene, tables, motion) = opened.scene().unwrap();
        let motion = motion.unwrap();
        let check = |scene: &Scene, motion: &Table| validate_scene_for_bundle(scene, &tables, Some(motion));
        check(&scene, &motion).unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(scene.listed().count(), 11);
        assert_eq!(build_motion_meta(&scene, Some(&motion))["deforming_bodies"], json!(3));

        let broken = |change: &dyn Fn(&mut Train)| {
            let mut m = motion.clone();
            change(&mut std::sync::Arc::make_mut(&mut m.trains).trains[0]);
            assert!(check(&scene, &m).is_err());
        };
        broken(&|t| t.first = 1000);
        broken(&|t| t.segs.clear());
        broken(&|t| t.segs[0] = Seg::Arc { r: 1.0, rho: 0.0, way: 1.0 });
        broken(&|t| t.stretch[0] = 0.0);
        broken(&|t| _ = t.stretch.pop());
        broken(&|t| t.members[0].0 = 1_000_000);
        broken(&|t| t.members[0].1 = At::Material { u: f64::NAN, chord: None });
        broken(&|t| t.members[0].1 = At::Cover { seg: 1000, k: 0, n: 1, size: 1.0 });
        broken(&|t| t.members[0].1 = At::Cover { seg: 0, k: 1, n: 1, size: 1.0 });
        let mut m = motion.clone();
        m.base.last_mut().unwrap()[3] = f32::INFINITY;
        assert!(check(&scene, &m).is_err());
        for of in [u32::MAX, scene.piece_of.iter().position(|of| of.is_some_and(|of| of != 0)).unwrap() as u32] {
            let mut s = scene.clone();
            s.piece_of[0] = Some(of);
            assert!(check(&s, &motion).is_err());
        }
    }

    #[test]
    fn validate_scene_catches_nan_inf_inverted_bounds_and_index_mismatches() {
        let (base_scene, base_tables) = minimal_scene();
        assert!(validate_scene_for_bundle(&base_scene, &base_tables, None).is_ok());

        let mut s = base_scene.clone();
        s.lo[0] = f32::NAN;
        assert!(validate_scene_for_bundle(&s, &base_tables, None).is_err());

        let mut s = base_scene.clone();
        s.lo[1] = 10.0;
        s.hi[1] = -10.0;
        assert!(validate_scene_for_bundle(&s, &base_tables, None).is_err());

        let mut s = base_scene.clone();
        s.xf[0][3] = f32::INFINITY;
        assert!(validate_scene_for_bundle(&s, &base_tables, None).is_err());

        let mut s = base_scene.clone();
        s.xf.clear();
        assert!(validate_scene_for_bundle(&s, &base_tables, None).is_err());

        let mut s = base_scene.clone();
        s.inst_body[0] = 99;
        assert!(validate_scene_for_bundle(&s, &base_tables, None).is_err());

        let mut t = base_tables.clone();
        t.looks[0][2] = f32::NAN;
        assert!(validate_scene_for_bundle(&base_scene, &t, None).is_err());

        let bad_motion = Table::from_rigid_groups(vec![0.0, f64::INFINITY], vec![IDENTITY], vec![RigidGroup { members: vec![0], rel: vec![IDENTITY] }], vec![IDENTITY, IDENTITY]);
        assert!(validate_scene_for_bundle(&base_scene, &base_tables, Some(&bad_motion)).is_err());
        assert!(build_motion_meta(&base_scene, Some(&bad_motion)).is_null());
    }

    #[test]
    fn open_for_share_reuses_loaded_doc_without_reloading_from_disk() {
        let dir = std::env::temp_dir().join(format!("ink-share-single-load-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let model = dir.join("single.ink");
        std::fs::write(&model, "(import \"std\")\n(body b (shape (box 10 10 10)))\n(assembly root (instance b b))\n").unwrap();
        let mut mv = ModelView::load_in(ink::registry(), &model, &[], 0.0).unwrap();
        // Remove the source file after ModelView already loaded it: a second load from disk fails immediately.
        std::fs::remove_file(&model).unwrap();
        let opts = OpenOptions { fit: true, fit_in_background: false, stand_ins: false, web_share: true, pieces: true, ..Default::default() };
        let opened = open_for_share(&mut mv, &model, &opts);
        let _ = std::fs::remove_dir_all(&dir);
        let opened = opened.expect("open_for_share must reuse s.doc instead of reloading the .ink file from disk");
        assert_eq!(opened.labels.len(), 1);
    }
}
