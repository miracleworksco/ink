//! WGSL aligns differently from Rust (a 3x3 matrix is 48 bytes, not 36): each shared record's layout is checked through naga.
use ink_viewport::frame::{self, FLay, FormulaJob, Hit, Meta, Round, Seen, Switches};
use ink_viewport::lit::shots::{Cam, Lit};
use ink_viewport::scene::{GpuInst, TNode};
use std::mem::{offset_of, size_of};

type Layout = (String, u32, Vec<(String, u32, u32)>);

fn layouts(text: &str) -> Vec<Layout> {
    let module = naga::front::wgsl::parse_str(text).unwrap_or_else(|e| panic!("{}", e.emit_to_string(text)));
    let mut layouter = naga::proc::Layouter::default();
    layouter.update(module.to_ctx()).unwrap();
    module
        .types
        .iter()
        .filter_map(|(_, t)| match &t.inner {
            naga::TypeInner::Struct { members, span } => {
                Some((t.name.clone().unwrap_or_default(), *span, members.iter().map(|m| (m.name.clone().unwrap_or_default(), m.offset, layouter[m.ty].size)).collect()))
            }
            _ => None,
        })
        .collect()
}

fn holds(what: &str, text: &str, name: &str, size: usize, members: &[(&str, usize, usize)]) {
    let all = layouts(text);
    let (_, span, got) = all.iter().find(|s| s.0 == name).unwrap_or_else(|| panic!("{what}: no struct {name}"));
    let want: Vec<(String, u32, u32)> = members.iter().map(|&(n, o, s)| (n.to_string(), o as u32, s as u32)).collect();
    assert_eq!(got, &want, "{what}: {name}'s members (name, offset, size), WGSL against Rust");
    assert_eq!(*span as usize, size, "{what}: {name}'s size, WGSL against Rust");
}

macro_rules! at {
    ($t:ty, $f:ident) => {
        offset_of!($t, $f)
    };
}

#[test]
fn every_shared_record_has_the_rusts_layout() {
    let first = frame::first_hit(&Switches { changing: false, entry: true, ..Default::default() });
    let lamp = frame::lit_changing(false, include_str!("../src/lit/lamp.wgsl"), Some(&ink_viewport::shapes::none()));
    let sheets = frame::lit(false, include_str!("../src/lit/sheets.wgsl"));
    let parked = frame::lit_parked(false, include_str!("../src/lit/eye.wgsl"));
    let fmarch = frame::lit_formula_march(false, &ink_viewport::shapes::none(), ink_viewport::shapes::Cross::Proof, 1);
    let inst = [
        ("m0", at!(GpuInst, m), 16),
        ("m1", at!(GpuInst, m) + 16, 16),
        ("m2", at!(GpuInst, m) + 32, 16),
        ("n", at!(GpuInst, n), 16),
        ("root", at!(GpuInst, root), 4),
        ("depth", at!(GpuInst, depth), 4),
        ("la", at!(GpuInst, la), 4),
        ("body", at!(GpuInst, body), 4),
        ("anchor", at!(GpuInst, anchor), 16),
        ("s0", at!(GpuInst, s), 16),
        ("s1", at!(GpuInst, s) + 16, 16),
        ("s2", at!(GpuInst, s) + 32, 16),
        ("lo", at!(GpuInst, lo), 16),
        ("unit", at!(GpuInst, unit), 16),
    ];
    let hit = [("t", at!(Hit, t), 4), ("nx", at!(Hit, n), 4), ("ny", at!(Hit, n) + 4, 4), ("nz", at!(Hit, n) + 8, 4), ("cell", at!(Hit, cell), 4), ("inst", at!(Hit, inst), 4)];
    let meta = [
        ("aidx", at!(Meta, aidx), 4),
        ("ops", at!(Meta, ops), 4),
        ("prg_len", at!(Meta, prg_len), 4),
        ("cell", at!(Meta, cell), 4),
        ("tree", at!(Meta, tree), 4),
        ("surf", at!(Meta, surf), 4),
        ("irec", at!(Meta, irec), 4),
        ("looks", at!(Meta, looks), 4),
        ("sky", at!(Meta, sky), 4),
        ("sum_at", at!(Meta, sum_at), 4),
        ("spare0", at!(Meta, spare0), 4),
        ("geo_split", at!(Meta, geo_split), 4),
    ];
    let flay = [
        ("cap", at!(FLay, cap), 4),
        ("carry_cap", at!(FLay, carry_cap), 4),
        ("box_cap", at!(FLay, box_cap), 4),
        ("job_at", at!(FLay, job_at), 4),
        ("list_at", at!(FLay, list_at), 4),
        ("carry_at", at!(FLay, carry_at), 4),
        ("box_at", at!(FLay, box_at), 4),
        ("bin_at", at!(FLay, bin_at), 4),
    ];
    let cam = [
        ("eye", at!(Cam, eye), 16),
        ("right", at!(Cam, right), 16),
        ("up", at!(Cam, up), 16),
        ("fwd", at!(Cam, fwd), 16),
        ("scale", at!(Cam, scale), 4),
        ("aspect", at!(Cam, aspect), 4),
        ("width", at!(Cam, width), 4),
        ("height", at!(Cam, height), 4),
    ];
    let tnode = [("lo", at!(TNode, lo), 12), ("a", at!(TNode, a), 4), ("hi", at!(TNode, hi), 12), ("b", at!(TNode, b), 4)];
    for (what, text) in [("first hit", &first), ("lamp", &lamp), ("sheets", &sheets), ("parked eye", &parked), ("formula march", &fmarch)] {
        holds(what, text, "Inst", size_of::<GpuInst>(), &inst);
        holds(what, text, "Meta", size_of::<Meta>(), &meta);
        holds(what, text, "Hit", size_of::<Hit>(), &hit);
    }
    let fjob = [
        ("q", at!(FormulaJob, q), 4),
        ("unsure", at!(FormulaJob, unsure), 4),
        ("best", at!(FormulaJob, best), 4),
        ("near", at!(FormulaJob, near), 4),
        ("packed", at!(FormulaJob, packed), 4),
        ("dtin", at!(FormulaJob, dtin), 4),
        ("dinst", at!(FormulaJob, dinst), 4),
        ("drec", at!(FormulaJob, drec), 4),
        ("band", at!(FormulaJob, band), 4),
    ];
    for (what, text) in [("parked eye", &parked), ("formula march", &fmarch)] {
        holds(what, text, "FJob", size_of::<FormulaJob>(), &fjob);
        holds(what, text, "FLay", size_of::<FLay>(), &flay);
    }
    for (what, text) in [("first hit", &first), ("lamp", &lamp), ("parked eye", &parked), ("formula march", &fmarch)] {
        holds(what, text, "Cam", size_of::<Cam>(), &cam);
        holds(what, text, "TNode", size_of::<TNode>(), &tnode);
    }
    for (what, text) in [("lamp", &lamp), ("sheets", &sheets), ("parked eye", &parked), ("formula march", &fmarch)] {
        holds(
            what,
            text,
            "Round",
            size_of::<Round>(),
            &[
                ("y0", at!(Round, head), 4),
                ("rows", at!(Round, head) + 4, 4),
                ("listed", at!(Round, head) + 8, 4),
                ("first", at!(Round, head) + 12, 4),
                ("more", at!(Round, more), 16),
                ("pool", at!(Round, pool), 4),
                ("shares", at!(Round, shares), 4),
                ("spare", at!(Round, spare), 8),
            ],
        );
        holds(
            what,
            text,
            "G",
            size_of::<Seen>(),
            &[
                ("t", at!(Seen, t), 4),
                ("nx", at!(Seen, n), 4),
                ("ny", at!(Seen, n) + 4, 4),
                ("nz", at!(Seen, n) + 8, 4),
                ("inst", at!(Seen, inst), 4),
                ("look", at!(Seen, look), 4),
                ("flags", at!(Seen, flags), 4),
                ("sun", at!(Seen, sun), 4),
            ],
        );
        holds(
            what,
            text,
            "Lit",
            size_of::<Lit>(),
            &[
                ("sun", at!(Lit, sun), 16),
                ("sky_e", at!(Lit, sky_e), 16),
                ("centre", at!(Lit, centre), 16),
                ("exposure", at!(Lit, exposure), 4),
                ("eps", at!(Lit, eps), 4),
                ("flags", at!(Lit, flags), 4),
                ("row", at!(Lit, row), 4),
                ("solid", at!(Lit, solid), 4),
                ("clear", at!(Lit, clear), 4),
                ("sample", at!(Lit, sample), 4),
                ("spare", at!(Lit, spare), 4),
                ("slice", at!(Lit, slice), 16),
            ],
        );
    }
    use ink_viewport::viewer::sim_overlay::{OverlayUniform, SIM_OVERLAY_WGSL, WitnessGpu};
    holds(
        "sim_overlay.wgsl",
        SIM_OVERLAY_WGSL,
        "OverlayUniform",
        size_of::<OverlayUniform>(),
        &[
            ("win", at!(OverlayUniform, win), 16),
            ("seen", at!(OverlayUniform, seen), 16),
            ("origin", at!(OverlayUniform, origin), 16),
            ("step", at!(OverlayUniform, step), 16),
            ("dims", at!(OverlayUniform, dims), 16),
            ("info", at!(OverlayUniform, info), 16),
        ],
    );
    holds(
        "sim_overlay.wgsl",
        SIM_OVERLAY_WGSL,
        "WitnessGpu",
        size_of::<WitnessGpu>(),
        &[("a", at!(WitnessGpu, a), 16), ("b", at!(WitnessGpu, b), 16), ("color", at!(WitnessGpu, color), 16), ("info", at!(WitnessGpu, info), 16)],
    );
}

#[test]
#[should_panic(expected = "members")]
fn a_mismatch_is_seen() {
    #[repr(C)]
    struct R {
        m: [f32; 9],
        k: u32,
    }
    holds("made up", "struct R { m: mat3x3f, k: u32 }\n@group(0) @binding(0) var<storage> r: R;", "R", size_of::<R>(), &[("m", offset_of!(R, m), 36), ("k", offset_of!(R, k), 4)]);
}
