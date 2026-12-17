//! A body whose shape is a still shape read through a turn of space about its own
//! origin (`(rotate-z shape angle)`, the angle moving) is that shape carried by the
//! turn: point for point the field a joint's placement gives. Planning reads the
//! item so, and every proof after it sees one writing of the motion, whichever the
//! model chose.
use super::*;

/// The coefficients a_j of n = a_0 x + a_1 y + a_2 z as it is written, each reading
/// no coordinate: sums, differences and negations of coordinates scaled by such
/// nodes, term by term, so the row is n as a function of real numbers. None for
/// any other writing (a constant added, a product of two coordinates).
///
/// Coefficients are summed and multiplied as real numbers (`Graph::bin_real`): a
/// result no float holds stays its operation, bounded outward, never the float
/// nearest it. z + ((1e16 z - z / 2) - 1e16 z) is z / 2, and floats make it z.
fn row(g: &mut ink_core::graph::Graph, n: u32) -> Option<[u32; 3]> {
    let (zero, one) = (g.constant(0.0), g.constant(1.0));
    match g.nodes[n as usize] {
        Node::Var(v) => {
            let mut r = [zero; 3];
            r[v.axis()?] = one;
            Some(r)
        }
        Node::Un(UnOp::Neg, a) => {
            let r = row(g, a)?;
            Some(r.map(|c| if c == zero { zero } else { g.un_real(UnOp::Neg, c) }))
        }
        Node::Bin(op @ (BinOp::Add | BinOp::Sub), a, b) => {
            let (ra, rb) = (row(g, a)?, row(g, b)?);
            Some(std::array::from_fn(|j| match (ra[j] == zero, rb[j] == zero) {
                (_, true) => ra[j],
                (true, false) if op == BinOp::Add => rb[j],
                (true, false) => g.un_real(UnOp::Neg, rb[j]),
                (false, false) => g.bin_real(op, ra[j], rb[j]),
            }))
        }
        Node::Bin(BinOp::Mul, a, b) => {
            let (k, of) = match (g.depends_on_spatial(a), g.depends_on_spatial(b)) {
                (false, _) => (a, b),
                (true, false) => (b, a),
                (true, true) => return None,
            };
            let r = row(g, of)?;
            Some(r.map(|c| {
                if c == zero {
                    zero
                } else if c == one {
                    k
                } else {
                    g.bin_real(BinOp::Mul, k, c)
                }
            }))
        }
        _ => None,
    }
}

/// The item with a moving turn its shape is read through taken into its placement,
/// innermost: the shape under the body's own names stands still, and the turn is one
/// more link. The item as it is where its shape is written no such way, or the turn is
/// not shown a rotation at every moment of the span (and over every band it reads).
pub(crate) fn carried_turn(v: &mut ModelView, it: crate::Item, span: (f64, f64)) -> crate::Item {
    carried(v, &it, span).unwrap_or(it)
}

fn carried(v: &mut ModelView, it: &crate::Item, span: (f64, f64)) -> Option<crate::Item> {
    let (child, xf) = it.instance.clone()?;
    // Names alone stand between the body's shape and what the turn reads.
    let mut warped = it.shape;
    let (inner, map) = loop {
        if let Some(&found) = v.doc.warps.get(&warped) {
            break found;
        }
        let Node::Tag(_, a) = v.doc.g.nodes[warped as usize] else { return None };
        warped = a;
    };
    // Read at other coordinates, a fraction folded to a float may be read as the fraction again
    // (`Graph::motion_sensitive_fractions`): such a shape is asked as it is written.
    if v.doc.g.motion_sensitive_fractions(&[it.shape]) || xf.motion_sensitive_fractions(&v.doc) {
        return None;
    }
    let g = &mut v.doc.g;
    let rows = [row(g, map[0])?, row(g, map[1])?, row(g, map[2])?];
    let zero = g.constant(0.0);
    // The shape reads R^T p (`Doc::inverse_map`): row i of the warp is column i of R.
    let turn = Xf { r: std::array::from_fn(|j| std::array::from_fn(|i| rows[i][j])), t: [zero; 3] };
    let entries: Vec<u32> = turn.r.iter().flatten().copied().collect();
    if !entries.iter().any(|&n| g.depends_on_t(n)) || g.depends_on_t(inner) {
        return None;
    }
    let over = Ctx { t: ink_core::eval::span_mid(span), t_span: Some(span), ..v.ctx.clone() };
    over_bands(v, &entries, |v, _| {
        let scope = Ctx { p_spans: v.ctx.p_spans.clone(), params: v.ctx.params.clone(), ..over.clone() };
        Isometry::over(&v.doc.g, &turn.r, &turn.t, &scope)
    })?;
    let shape = v.doc.g.replace(it.shape, &[(warped, inner)].into());
    let at = v.doc.compose(&turn, &xf);
    let mut links = it.links.clone();
    links.push(crate::Link { path: format!("{}/(turn)", it.label), at: turn, joint: None, on: Vec::new(), reads: Vec::new() });
    Some(crate::Item { shape, instance: Some((child, at)), links, ..it.clone() })
}
