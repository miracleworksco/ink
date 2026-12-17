//! Blends, flanges and choices: material on a branch the readings do not follow.

use super::*;

/// std's smooth union of `a` and `b` over `k`.
fn smooth_union(g: &mut Graph, a: NodeId, b: NodeId, k: f64) -> NodeId {
    let (kk, quarter, unit, zero) = (g.constant(k), g.constant(0.25 * k), g.constant(1.0), g.constant(0.0));
    let m = g.min(a, b);
    let apart = g.sub(a, b);
    let apart = g.un(UnOp::Abs, apart);
    let apart = g.bin(BinOp::Div, apart, kk);
    let w = g.sub(unit, apart);
    let w = g.max(zero, w);
    let w = g.un(UnOp::Square, w);
    let w = g.mul(quarter, w);
    let blend = g.sub(m, w);
    g.min(m, blend)
}

// S1: material a blend alone makes, where its weight starts past the centre.
#[test]
fn a_fillet_past_where_a_blends_weight_starts_is_told() {
    // In samples: a = z, b = z + 14 + 512 (y - 1/8)^2, blended over 16. b is over a
    // everywhere; the blend adds a strip on a's face, 1/16 high and 1/8 wide, a 240th of
    // the sample, whose weight is 0 at the centre and at every point the count reads.
    let s = SIZE / K as f64;
    let mut g = Graph::new();
    let [_, y, z] = xyz(&mut g);
    let (face, ridge) = (MID[2] + 0.25 * s, MID[1] + 0.125 * s);
    let (zf, yr, more, bend) = (g.constant(face), g.constant(ridge), g.constant(14.0 * s), g.constant(512.0 / s));
    let a = g.sub(z, zf);
    let dy = g.sub(y, yr);
    let dy = g.un(UnOp::Square, dy);
    let dy = g.mul(bend, dy);
    let b = g.add(a, more);
    let b = g.add(b, dy);
    let root = smooth_union(&mut g, a, b, 16.0 * s);
    let p = told(&g, root, MID, None).expect("the strip");
    let (u, h) = ((p[1] - ridge) / s, (p[2] - face) / s);
    assert!(u.abs() < 1.0 / 16.0 && 0.0 < h && h < (2.0 - 512.0 * u * u).powi(2) / 64.0, "{p:?}: {u}, {h}");
    // The blend's own samples, their centres within its weight, follow it: nothing beyond.
    let inside = [MID[0], ridge, MID[2]];
    assert!(told(&g, root, inside, None).is_none(), "a centre the blend holds");
}

// S9: two parts of what the bounds are sure of, their common middle in the gap between.
#[test]
fn strips_either_side_of_a_samples_middle_are_each_given_a_point() {
    let s = SIZE / K as f64;
    let mut g = Graph::new();
    let [x, _, z] = xyz(&mut g);
    let (cx, top, steep) = (g.constant(MID[0]), g.constant(MID[2] + 0.2 * s), g.constant(1000.0));
    let part = g.sub(z, top);
    let dx = g.sub(x, cx);
    let dx = g.un(UnOp::Abs, dx);
    let wide = band(&mut g, dx, 0.15 * s, 0.35 * s);
    let high = band(&mut g, z, MID[2] + 0.19 * s, MID[2] + 0.22 * s);
    let strips = g.max(wide, high);
    let strips = g.mul(steep, strips);
    let root = g.min(part, strips);
    let in_strip = |p: &V3| {
        let (u, h) = (((p[0] - MID[0]) / s).abs(), (p[2] - MID[2]) / s);
        0.15 < u && u < 0.35 && 0.2 < h && h < 0.22
    };
    let tape = Arc::new(Tape::new(&g, root));
    let ctx = Ctx::new(0.0, Vec::new());
    let xis = [[0.0; 3]];
    let occ = occupied_spread(&tape, &ctx, &[MID], &xis, SIZE);
    let told = uncounted_in(&tape, &tape, &ctx, SIZE, &[MID], &xis, &occ);
    assert!(told.layer.as_ref().is_some_and(in_strip), "{:?}", told.layer);
    // Counted whole, no layer is told; each strip still has its point to follow.
    let mut all = occ.clone();
    all[0].0 = 0.999;
    let told = uncounted_in(&tape, &tape, &ctx, SIZE, &[MID], &xis, &all);
    assert!(told.layer.is_none() && told.unsettled.is_none());
    for side in [-1.0, 1.0] {
        assert!(told.apart.iter().any(|p| in_strip(p) && (p[0] - MID[0]) * side > 0.0), "{side}: {:?}", told.apart);
    }
}

// S2: a layer level across its sample is told, whatever stands in the next sample's column.
#[test]
fn a_layer_beside_a_flange_is_told_and_a_wedge_into_a_body_is_its_edge() {
    let s = SIZE / K as f64;
    let (face, edge) = (MID[2] + 0.25 * s, MID[0] + 0.5 * s);
    // The part under z = face; a flange two samples thick on it from the sample's +x face on.
    let build = |skin: &dyn Fn(&mut Graph, NodeId, NodeId) -> NodeId, nested: bool| {
        let mut g = Graph::new();
        let [x, _, z] = xyz(&mut g);
        let (zf, steep) = (g.constant(face), g.constant(1000.0));
        let part = g.sub(z, zf);
        let across = band(&mut g, x, edge, edge + 2.0 * s);
        let up = band(&mut g, z, face - s, face + 2.0 * s);
        let flange = g.max(across, up);
        let skin = skin(&mut g, x, z);
        let skin = g.mul(steep, skin);
        let root = if nested {
            let more = g.min(skin, flange);
            g.min(part, more)
        } else {
            let both = g.min(part, skin);
            g.min(both, flange)
        };
        (g, root)
    };
    // A skin a 128th of a sample thick on the part's face across the sample, lapping the flange.
    let level = |g: &mut Graph, x: NodeId, z: NodeId| {
        let (wide, high) = (band(g, x, edge - s, edge + 0.5 * s), band(g, z, face, face + s / 128.0));
        g.max(wide, high)
    };
    for nested in [false, true] {
        let (g, root) = build(&level, nested);
        let p = told(&g, root, MID, None).expect("the skin");
        assert!(face < p[2] && p[2] < face + s / 128.0 && p[0] < edge, "nested {nested}: {p:?}");
    }
    // A wedge on the face rising to the flange's top over three samples: a body's thin edge,
    // which is followed and not told.
    let wedge = |g: &mut Graph, x: NodeId, z: NodeId| {
        // Over the part's face and under the plane rising 2 in 3 from the face at 3 samples
        // short of the flange.
        let (k, x0, zf) = (g.constant(2.0 / 3.0), g.constant(edge - 3.0 * s), g.constant(face));
        let run = g.sub(x, x0);
        let rise = g.mul(k, run);
        let h = g.sub(z, zf);
        let over = g.sub(h, rise);
        let (wide, low) = (band(g, x, edge - 3.0 * s, edge + 0.5 * s), g.sub(zf, z));
        let w = g.max(over, wide);
        g.max(w, low)
    };
    // The sample its tip lies in: none of it at one side, a third of a sample at the other.
    let tip = [MID[0] - 2.0 * s, MID[1], MID[2]];
    let (g, root) = build(&wedge, false);
    let tape = Arc::new(Tape::new(&g, root));
    let ctx = Ctx::new(0.0, Vec::new());
    let xis = [[0.0; 3]];
    let occ = occupied_spread(&tape, &ctx, &[tip], &xis, SIZE);
    let out = uncounted_in(&tape, &tape, &ctx, SIZE, &[tip], &xis, &occ);
    assert!(out.layer.is_none() && out.unsettled.is_none(), "a wedge's tip: {:?} {:?}", out.layer, out.unsettled);
}

// S1, S10: which choices are followed, and which only lower the field.
#[test]
fn a_choice_is_followed_where_the_fields_sign_can_be() {
    // How many of a field's choices of a kind can add material, of how many.
    let followed = |g: &Graph, root: NodeId, pick: &dyn Fn(Op) -> bool| -> [usize; 2] {
        let tape = Tape::new(g, root);
        let across = eval::eval_interval_every(&tape, &Ctx::new(0.0, Vec::new()), cell_box([0.3, 0.2, 0.02], 0.25));
        let ways = ways(&tape, &across);
        let of: Vec<usize> = (0..tape.len()).filter(|&j| pick(tape.ssa[j].op)).collect();
        [of.iter().filter(|&&j| adds(&tape, &ways, j)).count(), of.len()]
    };
    let min = |op: Op| matches!(op, Op::Bin(BinOp::Min));
    let max = |op: Op| matches!(op, Op::Bin(BinOp::Max));
    let mut g = Graph::new();
    let (part, layer) = parts(&mut g);
    let [x, y, z] = xyz(&mut g);
    // A union, and one under a floor. (The layer's own band is a maximum: an intersection.)
    let plain = g.min(part, layer);
    assert_eq!(followed(&g, plain, &min), [1, 1]);
    assert_eq!(followed(&g, plain, &max), [0, 1], "the layer's band");
    let floored = g.un(UnOp::Floor, plain);
    assert_eq!(followed(&g, floored, &min), [1, 1], "under a floor");
    // An intersection only lowers what either of its terms holds.
    let both = g.max(part, layer);
    assert_eq!(followed(&g, both, &max), [0, 2], "an intersection");
    // A blend's weight, the union it takes and the union under it; and under a blend of a
    // blend, where the field goes with the first blend's terms only by the second's own way.
    let wall = g.sub(x, y);
    let once = smooth_union(&mut g, plain, wall, 0.2);
    assert_eq!(followed(&g, once, &min), [3, 3], "the unions of a blend, and the one under it");
    assert_eq!(followed(&g, once, &max), [1, 2], "a blend's weight, and not the layer's band");
    let far = g.add(z, y);
    let twice = smooth_union(&mut g, once, far, 0.2);
    assert_eq!(followed(&g, twice, &min), [5, 5], "the unions under a blend of a blend");
    assert_eq!(followed(&g, twice, &max), [2, 3], "each blend's weight");
    // A segment's clamp inside its distance is the distance's own: the field neither rises
    // nor falls with it, and reads it only through a sum of squares.
    let (zero, one, r) = (g.constant(0.0), g.constant(1.0), g.constant(0.1));
    let s = g.max(x, zero);
    let s = g.min(s, one);
    let along = g.sub(x, s);
    let (a2, y2, z2) = (g.un(UnOp::Square, along), g.un(UnOp::Square, y), g.un(UnOp::Square, z));
    let sum = g.add(a2, y2);
    let sum = g.add(sum, z2);
    let len = g.un(UnOp::Sqrt, sum);
    let capsule = g.sub(len, r);
    assert_eq!(followed(&g, capsule, &|op| min(op) || max(op)), [0, 2], "a segment's clamp");
}

// S1: a centre a union's two terms tie at takes neither for its own.
#[test]
fn a_layer_whose_face_a_samples_centre_lies_on_is_told() {
    let mut g = Graph::new();
    let (part, layer) = parts(&mut g);
    let root = g.min(part, layer);
    // The part's face and the layer's on z = 0, where both fields are 0.
    let on_face = [MID[0], MID[1], 0.0];
    assert!(in_layer(told(&g, root, on_face, None)));
    assert!(told(&g, part, on_face, None).is_none(), "the part alone");
}

/// What is told of the sample at `MID`, counted as the field's own readings count it.
fn all_told(g: &Graph, root: NodeId) -> Told {
    let tape = Arc::new(Tape::new(g, root));
    let ctx = Ctx::new(0.0, Vec::new());
    let xis = [[0.0; 3]];
    let occ = occupied_spread(&tape, &ctx, &[MID], &xis, SIZE);
    uncounted_in(&tape, &tape, &ctx, SIZE, &[MID], &xis, &occ)
}

// A morph of two shapes is one shape: its clamps to them choose nothing.
#[test]
fn a_mix_of_two_parts_clamped_to_them_is_one_shape() {
    let mut g = Graph::new();
    let [x, y, z] = xyz(&mut g);
    // Two faces through the sample, a 50th of it apart at its centre and turned to each other.
    let (lower, upper, tilt) = (g.constant(MID[2] - 0.001), g.constant(MID[2] + 0.00025), g.constant(0.05));
    let a = g.sub(z, lower);
    let lean = g.mul(tilt, y);
    let b = g.sub(z, upper);
    let b = g.add(b, lean);
    // std's blend, by a share that rises along x from 0.16 to 0.41 across the cell.
    let share = g.sub(x, lower);
    let (least, most) = (g.min(a, b), g.max(a, b));
    let way = g.sub(a, b);
    let part = g.mul(share, way);
    let mix = g.add(b, part);
    let over = g.max(mix, least);
    let blend = g.min(over, most);
    let told = all_told(&g, blend);
    assert!(told.layer.is_none() && told.unsettled.is_none() && told.apart.is_empty(), "{:?} {:?} {:?}", told.layer, told.unsettled, told.apart);
    // Not clamped, the same: a mix has no choice of its own.
    let told = all_told(&g, mix);
    assert!(told.layer.is_none() && told.unsettled.is_none() && told.apart.is_empty());
}

// A centre two terms tie at with one slope reads both alike: no join, where their slopes
// part further off, which is as a curve between readings.
#[test]
fn terms_of_one_value_and_slope_at_a_centre_are_read_alike() {
    let mut g = Graph::new();
    let [x, _, z] = xyz(&mut g);
    let (face, off, zero) = (g.constant(MID[2] - 0.004), g.constant(MID[0] + 0.01), g.constant(0.0));
    let flat = g.sub(z, face);
    let past = g.sub(x, off);
    let past = g.max(past, zero);
    // Two fields the same up to x = 0.31, then parting: one rising past it, one falling.
    let (up, down) = (g.add(flat, past), g.sub(flat, past));
    let root = g.min(up, down);
    let tape = Arc::new(Tape::new(&g, root));
    let ctx = Ctx::new(0.0, Vec::new());
    let xis = [[0.0; 3]];
    let at = [MID[0], MID[1], MID[2] - 0.004];
    let occ = occupied_spread(&tape, &ctx, &[at], &xis, SIZE);
    let told = uncounted_in(&tape, &tape, &ctx, SIZE, &[at], &xis, &occ);
    assert!(told.layer.is_none() && told.unsettled.is_none(), "{:?} {:?}", told.layer, told.unsettled);
}
