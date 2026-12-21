//! Static WGSL data-flow check of interval-bound arithmetic (CPU only, via naga).
//!
//! Float arithmetic on a bound may only be performed by `PRELUDE`'s primitives
//! (`prelude.wgsl` above `==== COMPOSITES ====`), which account for GPU rounding.
//! This test parses every assembled shader that contains formulas, tracks tainted
//! bound values forward to a fixed point across locals, globals, arguments, and
//! returns, and rejects any raw float arithmetic, math, conversion, or hand-built
//! interval outside `PRIMITIVES` and explicitly checked `ALLOWED` sites.
use ink_viewport::compiled::{Changing, PRELUDE, Step};
use ink_viewport::grids::Grid;
use ink_viewport::shapes::{Cross, Group, Moving, MovingPart};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// The primitives (`prelude.wgsl` above `==== COMPOSITES ====`): the only
/// functions whose float arithmetic is trusted (`tests/mechanism.rs` holds each on the GPU).
const PRIMITIVES: [&str; 23] = [
    "iv_add",
    "iv_sub",
    "iv_mul",
    "iv_div",
    "iv_sq",
    "iv_sqrt",
    "iv_exp",
    "iv_exp2",
    "iv_log",
    "iv_log2",
    "iv_neg",
    "iv_abs",
    "iv_min",
    "iv_max",
    "iv_hull",
    "iv_meet",
    "iv_floor",
    "iv_select",
    "iv_single",
    "iv_exact",
    "iv_coord",
    "iv_midrad",
    "iv_box",
];

/// Internal helpers callable only by `PRIMITIVES`: rounding, normalising, clamping, fence.
const INTERNAL: [&str; 7] = ["iv_norm", "iv_round", "iv_next_out", "iv_fix", "fz", "fz2", "fz3"];

/// Raw float operations left in bound code, each with why it is sound:
/// `(function, collapsed expression text, justification)`.
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "lip_of",
        "bitcast<f32>(select(w, 0u, (w & 0x7f800000u) == 0x7f800000u || (w & 0x80000000u) != 0u))",
        "a box's stored slope bound read as its single, an infinity, NaN or negative made 0 by its bits first",
    ),
    (
        "changing_cross_once",
        "fr.x * 0.5 + fr.y * 0.5",
        "a value within the range, a hint of its sign: every decision on it is taken with the range's ends (shallow, the band, confirming)",
    ),
    ("changing_cross_once", "lo + 0.5 * (hi - lo)", "control: where to look next or how wide a stretch to ask about, a choice; no stretch is passed on it but by a proof"),
    (
        "changing_cross_once",
        "lo + (hi - lo) * max(blo, 0.0) / max(max(blo, 0.0) - bhi, 1e-30)",
        "the crossing reported, inside its bracket [lo, hi] at most CHANGING_CLOSE wide (clamped after)",
    ),
    (
        "changing_cross_once",
        "lo + (hi - lo) * max(flo, 0.0) / max(max(flo, 0.0) - fhi, 1e-30)",
        "the crossing reported, inside its bracket [lo, hi] at most CHANGING_CLOSE wide (clamped after)",
    ),
    ("changing_cross_once", "neg + ahead", "control: where to look next or how wide a stretch to ask about, a choice; no stretch is passed on it but by a proof"),
    (
        "changing_cross_once",
        "x + CHANGING_BRACKET",
        "a point CHANGING_BRACKET (0.008 mm) on what is proved, a choice: a crossing found between them is within 0.008 mm of the first, the depth budget's first term",
    ),
    ("changing_cross_once", "x + CHANGING_CLOSE", "a look CHANGING_CLOSE (0.1 micrometre) on, not proved: the disclosed exclusion of sheets under 0.1 micrometre"),
    ("changing_cross_once", "x + over * step", "control: where to look next or how wide a stretch to ask about, a choice; no stretch is passed on it but by a proof"),
    ("changing_cross_once", "xp + CHANGING_CLOSE", "a look CHANGING_CLOSE (0.1 micrometre) on, not proved: the disclosed exclusion of sheets under 0.1 micrometre"),
    ("changing_cross_once", "x + w", "control: where to look next or how wide a stretch to ask about, a choice; no stretch is passed on it but by a proof"),
    ("changing_cross_once", "y + CHANGING_SAMPLE", "control: where to look next or how wide a stretch to ask about, a choice; no stretch is passed on it but by a proof"),
    (
        "changing_cross_once",
        "clamp(lo + (hi - lo) * max(blo, 0.0) / max(max(blo, 0.0) - bhi, 1e-30), lo, hi)",
        "the crossing reported, clamped into its bracket [lo, hi] at most CHANGING_CLOSE wide (the depth budget's closing to 1e-4)",
    ),
    (
        "changing_cross_once",
        "clamp(lo + (hi - lo) * max(flo, 0.0) / max(max(flo, 0.0) - fhi, 1e-30), lo, hi)",
        "the crossing reported, clamped into its bracket [lo, hi] at most CHANGING_CLOSE wide (the depth budget's closing to 1e-4)",
    ),
    ("changing_cross_once", "clamp(w, stop, span - x)", "clamp chooses one of its operands: exact; control choice"),
    (
        "changing_cross_once",
        "(hi - lo) * max(blo, 0.0) / max(max(blo, 0.0) - bhi, 1e-30)",
        "the crossing reported, inside its bracket [lo, hi] at most CHANGING_CLOSE wide (clamped after)",
    ),
    (
        "changing_cross_once",
        "(hi - lo) * max(flo, 0.0) / max(max(flo, 0.0) - fhi, 1e-30)",
        "the crossing reported, inside its bracket [lo, hi] at most CHANGING_CLOSE wide (clamped after)",
    ),
    ("changing_cross_once", "max(blo, 0.0)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "max(CHANGING_EYE_STOP, span * CROSS_GRAIN)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "max(CHANGING_NEAR, span * CROSS_GRAIN)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "max(CHANGING_NEAR, stop)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "max(flo, 0.0)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "max(max(blo, 0.0) - bhi, 1e-30)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "max(max(flo, 0.0) - fhi, 1e-30)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "max(quick_done, pr_on(x, max(step, 0.0)))", "the larger of two ends each proved by pr_on: exact"),
    ("changing_cross_once", "max(step, 0.0)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "max(w, 2.0 * sl)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "min(2.0 * ahead, CHANGING_CONFIRM)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "min(pr_reach_at(fe, rr.z), w)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "min(select(x + CHANGING_CLOSE, pr_on(x, step), step >= CHANGING_CLOSE), span)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "min(select(xp + CHANGING_CLOSE, pr_on(xp, sp), sp >= CHANGING_CLOSE), span)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "min(span, far)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "min(w, span - x)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "min(x + w, span)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "min(x + CHANGING_CLOSE, lim)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "min(y + CHANGING_SAMPLE, span)", "min or max chooses one of its operands: exact; control choice"),
    ("changing_cross_once", "0.25 * w", "control: where to look next or how wide a stretch to ask about"),
    ("changing_cross_once", "0.5 * (hi - lo)", "control: where to look next or how wide a stretch to ask about"),
    ("changing_cross_once", "0.5 * w", "control: where to look next or how wide a stretch to ask about"),
    ("changing_cross_once", "2.0 * ahead", "control: where to look next or how wide a stretch to ask about"),
    ("changing_cross_once", "2.0 * s", "control: where to look next or how wide a stretch to ask about"),
    ("changing_cross_once", "2.0 * sl", "control: where to look next or how wide a stretch to ask about"),
    ("changing_cross_once", "2.0 * w", "control: where to look next or how wide a stretch to ask about"),
    ("changing_cross_once", "fr.x * 0.5", "a value within the range, a hint of its sign: every decision on it is taken with the range's ends"),
    ("changing_cross_once", "fr.y * 0.5", "a value within the range, a hint of its sign: every decision on it is taken with the range's ends"),
    ("changing_cross_once", "(hi - lo) * max(blo, 0.0)", "the crossing reported, inside its bracket [lo, hi] at most CHANGING_CLOSE wide (clamped after)"),
    ("changing_cross_once", "(hi - lo) * max(flo, 0.0)", "the crossing reported, inside its bracket [lo, hi] at most CHANGING_CLOSE wide (clamped after)"),
    ("changing_cross_once", "over * step", "control: where to look next or how wide a stretch to ask about"),
    ("changing_cross_once", "-rr.z * 0.25", "whether the value's reach is worth asking for (a choice); the reach itself is pr_reach_at's"),
    ("changing_cross_once", "-rr.z * 0.25 * w", "whether the value's reach is worth asking for (a choice); the reach itself is pr_reach_at's"),
    ("changing_cross_once", "span * CROSS_GRAIN", "control: where to look next or how wide a stretch to ask about"),
    ("changing_cross_once", "-f", "a negation: exact"),
    ("changing_cross_once", "-fhi", "a negation: exact"),
    ("changing_cross_once", "-lo0", "a negation: exact"),
    ("changing_cross_once", "-rr.z", "a negation: exact"),
    ("changing_cross_once", "-v", "a negation: exact"),
    ("changing_cross_once", "-vhi", "a negation: exact"),
    ("changing_cross_once", "hi - lo", "control: where to look next or how wide a stretch to ask about"),
    ("changing_cross_once", "max(blo, 0.0) - bhi", "control: where to look next or how wide a stretch to ask about"),
    ("changing_cross_once", "max(flo, 0.0) - fhi", "control: where to look next or how wide a stretch to ask about"),
    ("changing_cross_once", "span - x", "control: where to look next or how wide a stretch to ask about"),
    ("changing_cross_once", "x - start", "whether a point clearly inside is within CHANGING_BRACKET of what is proved"),
    ("changing_cross_once", "y - x", "the stretch looked at, for the unsure flag: exact (Sterbenz) or below CHANGING_CLOSE"),
    ("cross_end", "cb_p + cb_md * cross_hit", "the hit's point for its normal (shading), no bound"),
    ("cross_end", "cross_tin + cross_band", "where a band begins, a rounded sum: under 0.0005 mm where a depth can be sure (DEPTH_ROUNDING makes one past about 4 m unsure)"),
    ("cross_end", "min(band_from, cross_tin + cross_band)", "min or max chooses one of its operands: exact"),
    ("cross_end", "min(best, defer_from)", "min or max chooses one of its operands: exact"),
    ("cross_end", "min(defer_from, cross_tin)", "min or max chooses one of its operands: exact"),
    ("cross_end", "min(unsure_from, cross_tin)", "min or max chooses one of its operands: exact"),
    ("cross_end", "min(unsure_from, t)", "min or max chooses one of its operands: exact"),
    ("cross_end", "cb_md * cross_hit", "the hit's point for its normal (shading), no bound"),
    ("cross_found", "at / max(span, 1e-20)", "the answer as a fraction of the span for the pass's flags; the depth is made from cross_hit (depth_of)"),
    ("cross_found", "max(span, 1e-20)", "the answer as a fraction of the span for the pass's flags; the depth is made from cross_hit (depth_of)"),
    ("depth_from", "a + at", "the formula pass's own piece start plus crossing (lit/formula_march.wgsl `a + cross_hit`), one rounding, which depth_of's iv_single(c, 1) accounts"),
    ("dr_powi", "f32(n)", "a whole exponent under 64 (compiled.rs emits iv_powi only then): exact"),
    ("grid_index", "f32(i)", "a grid index of at most 2^24 (grids.rs MOST_POINTS: a longer axis is unsound, unread by the bounds): exact"),
    ("pixel_dir", "dot(cam.fwd.xyz, cam.right.xyz)", "parallel camera ray origin before the box ray is held, no bound"),
    ("pixel_dir", "dot(cam.fwd.xyz, cam.up.xyz)", "parallel camera ray origin before the box ray is held, no bound"),
    ("pixel_dir", "px + dot(cam.fwd.xyz, cam.right.xyz)", "parallel camera ray origin before the box ray is held, no bound"),
    ("pixel_dir", "py + dot(cam.fwd.xyz, cam.up.xyz)", "parallel camera ray origin before the box ray is held, no bound"),
    ("pixel_dir", "cam.right.xyz * x", "parallel camera ray origin before the box ray is held, no bound"),
    ("pixel_dir", "cam.up.xyz * y", "parallel camera ray origin before the box ray is held, no bound"),
    ("pixel_dir", "cam.right.xyz * x + cam.up.xyz * y", "parallel camera ray origin before the box ray is held, no bound"),
    ("pixel_dir", "(cam.right.xyz * x + cam.up.xyz * y) * cam.eye.w", "parallel camera ray origin before the box ray is held, no bound"),
    ("pixel_dir", "cross(cam.up.xyz, cam.right.xyz)", "parallel camera ray direction before the box ray is held, no bound"),
    ("pixel_dir", "normalize(cross(cam.up.xyz, cam.right.xyz))", "parallel camera ray direction before the box ray is held, no bound"),
    ("pixel_dir", "f32(cam.height)", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "f32(cam.width)", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "f32(p.x)", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "f32(p.y)", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "cam.fwd.xyz + cam.right.xyz * px", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "cam.fwd.xyz + cam.right.xyz * px + cam.up.xyz * py", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "f32(p.x) + 0.5", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "f32(p.y) + 0.5", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "1.0 / sqrt(dot(dd, dd))", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "2.0 * (f32(p.x) + 0.5) / f32(cam.width)", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "2.0 * (f32(p.y) + 0.5) / f32(cam.height)", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "dot(dd, dd)", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "(1.0 - 2.0 * (f32(p.y) + 0.5) / f32(cam.height)) * cam.scale", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "2.0 * (f32(p.x) + 0.5)", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "(2.0 * (f32(p.x) + 0.5) / f32(cam.width) - 1.0) * cam.aspect", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "(2.0 * (f32(p.x) + 0.5) / f32(cam.width) - 1.0) * cam.aspect * cam.scale", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "2.0 * (f32(p.y) + 0.5)", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "cam.right.xyz * px", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "cam.up.xyz * py", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "dd * (1.0 / sqrt(dot(dd, dd)))", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "sqrt(dot(dd, dd))", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "1.0 - 2.0 * (f32(p.y) + 0.5) / f32(cam.height)", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("pixel_dir", "2.0 * (f32(p.x) + 0.5) / f32(cam.width) - 1.0", "the eye's ray from the camera: the guarantee starts at the box ray as held"),
    ("settle", "tin + bd", "where unsure or a band begins, a rounded sum: under 0.0005 mm where a depth can be sure"),
    ("settle", "tin + c", "which box's crossing is first, by rounded sums; the winner's depth is depth_of(tin, c)"),
    ("settle", "tin + u", "where unsure or a band begins, a rounded sum: under 0.0005 mm where a depth can be sure"),
    ("settle", "min(band_from, tin + bd)", "min or max chooses one of its operands: exact"),
    ("settle", "min(unsure, at_cut)", "min or max chooses one of its operands: exact"),
    ("settle", "min(unsure, hit)", "min or max chooses one of its operands: exact"),
    ("settle", "min(unsure, tin + u)", "min or max chooses one of its operands: exact"),
    ("settle", "min(tin, at_cut)", "min or max chooses one of its operands: exact"),
    ("settle", "min(refused_from, earliest)", "min or max chooses one of its operands: exact"),
    ("settle", "min(hit, j.best)", "min or max chooses one of its operands: exact"),
    ("settle", "-d.x", "a negation: exact"),
    ("settle", "-d.y", "a negation: exact"),
    ("settle", "-d.z", "a negation: exact"),
    ("settle", "-lit.slice.x", "a negation: exact, the cut cap's normal"),
    ("settle", "-lit.slice.y", "a negation: exact, the cut cap's normal"),
    ("settle", "-lit.slice.z", "a negation: exact, the cut cap's normal"),
    ("slice_span", "-h0", "a negation: exact, ray-cut intersection before bounds"),
    ("slice_span", "-h0 / dn", "ray-cut plane distance: ray geometry outside interval bounds, like pixel_dir"),
    ("slice_span", "dot(d, n)", "ray-cut plane dot product: ray geometry outside interval bounds, like pixel_dir"),
    ("slice_span", "dot(o, n)", "ray-cut plane dot product: ray geometry outside interval bounds, like pixel_dir"),
    ("slice_span", "dot(o, n) + lit.slice.w", "ray-cut plane height: ray geometry outside interval bounds, like pixel_dir"),
    ("slice_span", "min(-h0 / dn, 1e30)", "min or max chooses one of its operands: exact"),
];

/// Formulas that exercise every variant `compiled.rs` generates.
fn formulas() -> (Vec<Changing>, std::sync::Arc<Vec<Grid>>) {
    let grids = std::sync::Arc::new(vec![Grid::new([0.0; 3], 0.5, [3, 3, 3], (0..27).map(|i| i as f32 * 0.1).collect())]);
    let st = |op, a, b, c, v| Step { op, a, b, c, v };
    let base = || {
        vec![
            st(1, 0, 0, 0, 0.0),
            st(2, 0, 0, 0, 0.0),
            st(3, 0, 0, 0, 0.0),
            st(4, 0, 0, 0, 0.0),
            st(0, 0, 0, 0, 0.5),
            st(17, 0, 4, 0, 0.0),
            st(15, 5, 1, 0, 0.0), // 6: 0.5 x + y
            st(0, 0, 0, 0, 1.0),
            st(15, 3, 7, 0, 0.0), // 8: t + 1
            st(0, 0, 0, 0, 2.5),  // 9
            st(14, 0, 0, 0, 0.0), // 10: floor x
            st(24, 1, 2, 0, 0.0), // 11: select(y, z, x)
        ]
    };
    let mut out = Vec::new();
    let finish = |mut c: Vec<Step>, last: u32| {
        c.push(st(16, 2, last, 0, 0.0));
        c
    };
    for op in 5..=23u32 {
        let n = ink_viewport::compiled::arity(op);
        for (a, b) in [(6, 1), (6, 9), (9, 6), (8, 6), (10, 11), (6, 8), (11, 10)] {
            if n == 1 && b != 1 {
                continue;
            }
            let mut c = base();
            c.push(st(op, a, b, 0, 0.0));
            let last = c.len() as u32 - 1;
            out.push(finish(c, last));
        }
    }
    for k in [2.0, 3.0, -1.0, -4.0, 0.0, 2.5] {
        let mut c = base();
        c.push(st(0, 0, 0, 0, k));
        let kk = c.len() as u32 - 1;
        c.push(st(22, 6, kk, 0, 0.0));
        let last = c.len() as u32 - 1;
        out.push(finish(c, last));
    }
    for (a, b, cc) in [(6, 0, 1), (10, 11, 6), (8, 6, 9), (6, 9, 8)] {
        let mut c = base();
        c.push(st(24, a, b, cc, 0.0));
        let last = c.len() as u32 - 1;
        out.push(finish(c, last));
    }
    for m in 0..8u32 {
        let mut c = base();
        c.push(st(25, 0, 1, if m % 2 == 0 { 2 } else { 8 }, m as f64));
        let last = c.len() as u32 - 1;
        out.push(finish(c, last));
    }
    for op in [19u32, 20] {
        let mut c = base();
        let p1 = c.len() as u32;
        c.push(st(16, 2, 6, 0, 0.0));
        c.push(st(16, 0, 10, 0, 0.0));
        c.push(st(16, 1, 11, 0, 0.0));
        c.push(st(op, p1, p1 + 1, 0, 0.0));
        let u = c.len() as u32 - 1;
        c.push(st(op, u, p1 + 2, 0, 0.0));
        out.push(c);
    }
    let mut c = base();
    c.push(st(0, 0, 0, 0, f64::NAN));
    c.push(st(15, 6, 12, 0, 0.0));
    let last = c.len() as u32 - 1;
    out.push(finish(c, last));
    let mut c = base();
    c.push(st(0, 0, 0, 0, -1.8258329e26));
    c.push(st(21, 1, 12, 0, 0.0));
    let last = c.len() as u32 - 1;
    out.push(finish(c, last));
    (out.into_iter().map(|c| Changing::with_grids(c, grids.clone())).collect(), grids)
}

/// Every shader `ink-viewport` assembles with formulas in it.
fn shaders() -> Vec<(String, String)> {
    let eye = ink_viewport::frame::eye_text();
    let (fs, grids) = formulas();
    let n = fs.len() as u32;
    let parts: Vec<MovingPart> = fs
        .into_iter()
        .enumerate()
        .map(|(k, f)| MovingPart { body: k as u32, bodies: vec![k as u32], formula: f, name: format!("p{k}"), paint: None, own: vec![], first: k as u32 })
        .collect();
    let moving = Moving { t0: 0.0, t1: 1.0, parts, grids, boxed: vec![] };
    let (at, grids_at, fence_at) = (1000, 100_000, 99_999);
    let all: Vec<u32> = (0..n).collect();
    let group = moving.wgsl_group(at, grids_at, fence_at, &Group { code: all.clone(), mine: all });
    let whole = moving.wgsl(at, grids_at, fence_at);
    let mut out = Vec::new();
    use ink_viewport::frame;
    for fused in [false, true] {
        for (march, stage) in [(Cross::Quick, 0), (Cross::Proof, 1), (Cross::Sampling, 0)] {
            out.push((format!("formula pass {march:?} stage {stage} fused {fused}"), frame::lit_formula_march(fused, &group, march, stage)));
        }
        for (pass, own) in [("eye", eye.as_str()), ("sheets", include_str!("../src/lit/sheets.wgsl")), ("lamp", include_str!("../src/lit/lamp.wgsl"))] {
            for march in [Cross::Quick, Cross::Proof, Cross::Sampling] {
                out.push((format!("lit {pass} {march:?} fused {fused}"), frame::lit_changing_for(fused, own, Some(&whole), march)));
            }
        }
        out.push((format!("lit ao Sampling fused {fused}"), frame::lit_changing_for(fused, include_str!("../src/lit/ao.wgsl"), Some(&whole), Cross::Sampling)));
    }
    for march in [Cross::Quick, Cross::Proof, Cross::Sampling] {
        let s = frame::Switches { changing: true, ..Default::default() };
        out.push((format!("first hit {march:?}"), frame::first_hit(&s) + &frame::compiled_for(&group, march)));
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
enum Fun {
    F(naga::Handle<naga::Function>),
    Entry(usize),
}

fn function(m: &naga::Module, f: Fun) -> &naga::Function {
    match f {
        Fun::F(h) => &m.functions[h],
        Fun::Entry(i) => &m.entry_points[i].function,
    }
}

fn name(m: &naga::Module, f: Fun) -> String {
    match f {
        Fun::F(h) => m.functions[h].name.clone().unwrap_or_default(),
        Fun::Entry(i) => m.entry_points[i].name.clone(),
    }
}

fn operands(e: &naga::Expression) -> Vec<naga::Handle<naga::Expression>> {
    use naga::Expression as E;
    match e {
        E::Access { base, index } => vec![*base, *index],
        E::AccessIndex { base, .. } => vec![*base],
        E::Splat { value, .. } => vec![*value],
        E::Swizzle { vector, .. } => vec![*vector],
        E::Compose { components, .. } => components.clone(),
        E::Load { pointer } => vec![*pointer],
        E::Unary { expr, .. } => vec![*expr],
        E::Binary { op, left, right } => {
            use naga::BinaryOperator as B;
            if matches!(op, B::Add | B::Subtract | B::Multiply | B::Divide | B::Modulo | B::And | B::ExclusiveOr | B::InclusiveOr | B::ShiftLeft | B::ShiftRight) {
                vec![*left, *right]
            } else {
                vec![]
            }
        }
        E::Select { accept, reject, .. } => vec![*accept, *reject],
        E::Math { arg, arg1, arg2, arg3, .. } => [Some(*arg), *arg1, *arg2, *arg3].into_iter().flatten().collect(),
        E::As { expr, .. } => vec![*expr],
        E::Derivative { expr, .. } => vec![*expr],
        _ => vec![],
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Var {
    Local(naga::Handle<naga::LocalVariable>),
    Global(naga::Handle<naga::GlobalVariable>),
    Arg(u32),
}

fn root(f: &naga::Function, mut p: naga::Handle<naga::Expression>) -> Option<Var> {
    use naga::Expression as E;
    loop {
        match &f.expressions[p] {
            E::Access { base, .. } | E::AccessIndex { base, .. } => p = *base,
            E::LocalVariable(l) => return Some(Var::Local(*l)),
            E::GlobalVariable(g) => return Some(Var::Global(*g)),
            E::FunctionArgument(i) => return Some(Var::Arg(*i)),
            _ => return None,
        }
    }
}

fn statements<'a>(b: &'a naga::Block, out: &mut Vec<&'a naga::Statement>) {
    use naga::Statement as S;
    for s in b.iter() {
        out.push(s);
        match s {
            S::Block(b) => statements(b, out),
            S::If { accept, reject, .. } => {
                statements(accept, out);
                statements(reject, out);
            }
            S::Switch { cases, .. } => cases.iter().for_each(|c| statements(&c.body, out)),
            S::Loop { body, continuing, .. } => {
                statements(body, out);
                statements(continuing, out);
            }
            _ => {}
        }
    }
}

fn float_type(m: &naga::Module, ty: naga::Handle<naga::Type>) -> bool {
    use naga::{ScalarKind, TypeInner};
    match m.types[ty].inner {
        TypeInner::Scalar(s) | TypeInner::Vector { scalar: s, .. } | TypeInner::Matrix { scalar: s, .. } => s.kind == ScalarKind::Float,
        _ => false,
    }
}

fn whole_call(text: &str, r: std::ops::Range<usize>) -> String {
    let rest = &text[r.end..];
    let gap = rest.len() - rest.trim_start().len();
    if !rest.trim_start().starts_with('(') {
        return text[r].to_string();
    }
    let mut depth = 0;
    for (i, c) in rest.char_indices().skip(gap) {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return text[r.start..r.end + i + 1].to_string();
                }
            }
            _ => {}
        }
    }
    text[r].to_string()
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn faults_of(what: &str, text: &str, called: &mut BTreeSet<String>) -> Vec<(String, String, String)> {
    use naga::{Expression as E, ScalarKind, Statement as S, TypeInner};
    let module = naga::front::wgsl::parse_str(text).unwrap_or_else(|e| panic!("{what}: {}", e.emit_to_string(text)));
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap_or_else(|e| panic!("{what}: {e:?}"));
    let funs: Vec<Fun> = module.functions.iter().map(|(h, _)| Fun::F(h)).chain((0..module.entry_points.len()).map(Fun::Entry)).collect();
    let fi = |f: Fun| match f {
        Fun::F(h) => &info[h],
        Fun::Entry(i) => info.get_entry_point(i),
    };
    let trusted = |f: Fun| {
        let n = name(&module, f);
        PRIMITIVES.contains(&n.as_str()) || INTERNAL.contains(&n.as_str())
    };
    let primitive = |h: naga::Handle<naga::Function>| PRIMITIVES.contains(&module.functions[h].name.as_deref().unwrap_or(""));
    let calls_of = |f: Fun| {
        let mut st = Vec::new();
        statements(&function(&module, f).body, &mut st);
        st.iter().filter_map(|s| if let S::Call { function, .. } = s { Some(*function) } else { None }).collect::<Vec<_>>()
    };
    let interval = |ty: naga::Handle<naga::Type>| matches!(module.types[ty].inner, TypeInner::Vector { size: naga::VectorSize::Bi | naga::VectorSize::Quad, scalar } if scalar.kind == ScalarKind::Float);
    let returns_interval = |h: naga::Handle<naga::Function>| module.functions[h].result.as_ref().is_some_and(|r| interval(r.ty));
    let mut bound_fns: HashSet<naga::Handle<naga::Function>> = HashSet::new();
    let mut ret: HashSet<naga::Handle<naga::Function>> = HashSet::new();
    let mut args: HashSet<(Fun, u32)> = HashSet::new();
    let mut globals: HashSet<naga::Handle<naga::GlobalVariable>> = HashSet::new();
    let mut taint: BTreeMap<Fun, Vec<bool>> = BTreeMap::new();
    loop {
        let before = (bound_fns.len(), ret.len(), args.len(), globals.len());
        for (h, _) in module.functions.iter() {
            if !trusted(Fun::F(h)) && calls_of(Fun::F(h)).into_iter().any(|c| primitive(c) || ret.contains(&c)) {
                bound_fns.insert(h);
            }
        }
        loop {
            let more: Vec<_> = bound_fns
                .iter()
                .flat_map(|&b| calls_of(Fun::F(b)))
                .filter(|&c| !trusted(Fun::F(c)) && !bound_fns.contains(&c) && module.functions[c].result.as_ref().is_some_and(|r| float_type(&module, r.ty)))
                .collect();
            if more.is_empty() {
                break;
            }
            bound_fns.extend(more);
        }
        loop {
            let mut changed = false;
            for &f in &funs {
                if trusted(f) {
                    continue;
                }
                let fun = function(&module, f);
                let mut st = Vec::new();
                statements(&fun.body, &mut st);
                let mut t = vec![false; fun.expressions.len()];
                let mut locals: HashSet<naga::Handle<naga::LocalVariable>> = HashSet::new();
                loop {
                    let mut more = false;
                    for (h, e) in fun.expressions.iter() {
                        if t[h.index()] {
                            continue;
                        }
                        let v = match e {
                            E::FunctionArgument(i) => args.contains(&(f, *i)),
                            E::CallResult(g) => primitive(*g) || ret.contains(g),
                            E::Load { pointer } => match root(fun, *pointer) {
                                Some(Var::Local(l)) => locals.contains(&l),
                                Some(Var::Global(g)) => globals.contains(&g),
                                Some(Var::Arg(i)) => args.contains(&(f, i)),
                                None => t[pointer.index()],
                            },
                            _ => operands(e).iter().any(|o| t[o.index()]),
                        };
                        if v {
                            t[h.index()] = true;
                            more = true;
                        }
                    }
                    for s in &st {
                        match s {
                            S::Store { pointer, value } if t[value.index()] => match root(fun, *pointer) {
                                Some(Var::Local(l)) => more |= locals.insert(l),
                                Some(Var::Global(g)) if interval(module.global_variables[g].ty) => changed |= globals.insert(g),
                                _ => {}
                            },
                            S::Call { function: g, arguments, .. } if bound_fns.contains(g) => {
                                for (i, a) in arguments.iter().enumerate() {
                                    if t[a.index()] && interval(module.functions[*g].arguments[i].ty) {
                                        changed |= args.insert((Fun::F(*g), i as u32));
                                    }
                                }
                            }
                            S::Return { value: Some(v) } if t[v.index()] => {
                                if let Fun::F(h) = f
                                    && returns_interval(h)
                                {
                                    changed |= ret.insert(h);
                                }
                            }
                            _ => {}
                        }
                    }
                    if !more {
                        break;
                    }
                }
                if taint.get(&f) != Some(&t) {
                    taint.insert(f, t);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        if before == (bound_fns.len(), ret.len(), args.len(), globals.len()) {
            break;
        }
    }
    let mut out = Vec::new();
    for &f in &funs {
        let fun = function(&module, f);
        let mut st = Vec::new();
        statements(&fun.body, &mut st);
        let calls: Vec<naga::Handle<naga::Function>> = st.iter().filter_map(|s| if let S::Call { function, .. } = s { Some(*function) } else { None }).collect();
        for c in &calls {
            called.insert(module.functions[*c].name.clone().unwrap_or_default());
        }
        if trusted(f) {
            continue;
        }
        let n = name(&module, f);
        for c in &calls {
            if INTERNAL.contains(&module.functions[*c].name.as_deref().unwrap_or("")) {
                out.push((n.clone(), String::new(), format!("calls the primitives' own {}", module.functions[*c].name.clone().unwrap_or_default())));
            }
        }
        let t = &taint[&f];
        let bound_code = matches!(f, Fun::F(h) if bound_fns.contains(&h)) || calls.iter().any(|&c| primitive(c) || ret.contains(&c));
        let returns_bound = matches!(f, Fun::F(h) if ret.contains(&h));
        let info = fi(f);
        let float = |e: naga::Handle<E>| match info[e].ty.inner_with(&module.types) {
            TypeInner::Scalar(s) | TypeInner::Vector { scalar: s, .. } | TypeInner::Matrix { scalar: s, .. } => s.kind == ScalarKind::Float || s.kind == ScalarKind::AbstractFloat,
            _ => false,
        };
        let scalar = |e: naga::Handle<E>| matches!(info[e].ty.inner_with(&module.types), TypeInner::Scalar(_));
        let constant = |e: naga::Handle<E>| matches!(fun.expressions[e], E::Literal(_) | E::Constant(_) | E::ZeroValue(_));
        let memory = |e: naga::Handle<E>| match fun.expressions[e] {
            E::Load { .. } | E::AtomicResult { .. } => true,
            E::CallResult(fh) => module.functions[fh].name.as_deref() == Some("geo_word"),
            _ => false,
        };
        for (h, e) in fun.expressions.iter() {
            let on_bound = operands(e).iter().any(|o| t[o.index()]);
            let raw = match e {
                E::Binary { op, .. }
                    if float(h)
                        && matches!(
                            op,
                            naga::BinaryOperator::Add
                                | naga::BinaryOperator::Subtract
                                | naga::BinaryOperator::Multiply
                                | naga::BinaryOperator::Divide
                                | naga::BinaryOperator::Modulo
                        ) =>
                {
                    Some(format!("{op:?}"))
                }
                E::Unary { op: naga::UnaryOperator::Negate, .. } if float(h) => Some("negation".into()),
                E::Math { fun: mf, arg, .. } if float(*arg) || float(h) => Some(format!("{mf:?}")),
                E::As { expr, kind: ScalarKind::Float, convert } if !(convert.is_none() && memory(*expr) && !t[expr.index()]) => {
                    Some(if convert.is_some() { "a conversion to float".into() } else { "a bitcast to float".into() })
                }
                _ => None,
            };
            let made = match e {
                E::Select { .. } if returns_bound && float(h) && scalar(h) => Some("a select of one float".to_string()),
                E::Compose { components, .. } if returns_bound && float(h) && components.iter().any(|c| scalar(*c) && !constant(*c)) => {
                    Some("an interval made of single floats".into())
                }
                E::Splat { value, .. } if returns_bound && float(h) && !constant(*value) => Some("an interval made of one float".into()),
                _ => None,
            };
            let what = match (raw, made) {
                (Some(w), _) if bound_code || on_bound => Some(w),
                (_, Some(w)) => Some(w),
                _ => None,
            };
            if let Some(w) = what {
                let snippet = fun.expressions.get_span(h).to_range().map(|r| collapse(&whole_call(text, r))).unwrap_or_default();
                out.push((n.clone(), snippet, w));
            }
        }
    }
    out
}

#[test]
fn bound_code_does_no_arithmetic_but_the_primitives_own() {
    let mut faults: BTreeMap<(String, String, String), Vec<String>> = BTreeMap::new();
    let mut called = BTreeSet::new();
    let texts = shaders();
    for (what, text) in &texts {
        for (f, snippet, kind) in faults_of(what, text, &mut called) {
            faults.entry((f, snippet, kind)).or_default().push(what.clone());
        }
    }
    let mut used = vec![false; ALLOWED.len()];
    let mut left = Vec::new();
    for ((f, snippet, kind), whr) in &faults {
        match ALLOWED.iter().position(|(af, asn, _)| af == f && collapse(asn) == *snippet) {
            Some(i) => used[i] = true,
            None => left.push(format!("{f}: {kind} `{snippet}` (in {} shaders, e.g. {})", whr.len(), whr[0])),
        }
    }
    for (i, (f, s, _)) in ALLOWED.iter().enumerate() {
        if !used[i] {
            left.push(format!("ALLOWED ({f}, `{s}`) matches no site: delete it"));
        }
    }
    let defined: Vec<String> = [PRELUDE, &ink_viewport::grids::wgsl(0)]
        .iter()
        .flat_map(|t| t.lines().filter_map(|l| l.strip_prefix("fn ").map(|r| r.split('(').next().unwrap().trim().to_string())).collect::<Vec<_>>())
        .collect();
    let never: Vec<&String> = defined.iter().filter(|d| !called.contains(*d) && !["fence_word"].contains(&d.as_str())).collect();
    eprintln!("{} shaders read; {} sites listed; functions never called: {never:?}", texts.len(), ALLOWED.len());
    for l in &left {
        eprintln!("FAULT {l}");
    }
    assert!(left.is_empty(), "{} faults, e.g. {}", left.len(), left[0]);
    assert!(never.is_empty(), "never called, so never read: {never:?}");
    let gpu_test = include_str!("mechanism.rs");
    let prims = &gpu_test[gpu_test.find("fn run_prims").unwrap()..];
    for p in PRIMITIVES.iter().filter(|p| !["iv_exact", "iv_coord", "iv_meet"].contains(p)) {
        assert!(prims.contains(&format!("\"{p}(")), "{p} is a primitive the GPU test does not run");
    }
}
