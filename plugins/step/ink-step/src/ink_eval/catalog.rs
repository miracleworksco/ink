//! Purchased catalog parts: std's folded timing-pulley teeth and belt pieces as exact outlines.

use super::*;

fn num_of(v: Option<&Val>, what: &str) -> Result<f64, String> {
    match v {
        Some(Val::Num(x, _)) => Ok(*x),
        Some(Val::Opaque(r)) => Err(format!("{what}: {} ({})", r.message, r.op)),
        Some(o) => Err(format!("{what} must be a number, got a {}", kinds(std::slice::from_ref(o)))),
        None => Err(format!("{what} is missing")),
    }
}

fn vec_of<'a>(v: Option<&'a Val>, what: &str) -> Result<&'a [Val], String> {
    match v {
        Some(Val::Vec(xs)) => Ok(xs),
        Some(Val::Opaque(r)) => Err(format!("{what}: {} ({})", r.message, r.op)),
        Some(o) => Err(format!("{what} must be a vec, got a {}", kinds(std::slice::from_ref(o)))),
        None => Err(format!("{what} is missing")),
    }
}

fn point_of(v: Option<&Val>, what: &str) -> Result<[f64; 3], String> {
    let xs = vec_of(v, what)?;
    if xs.len() != 3 {
        return Err(format!("{what} must be a 3-vec"));
    }
    Ok([num_of(xs.first(), what)?, num_of(xs.get(1), what)?, num_of(xs.get(2), what)?])
}

/// std's `(timing-teeth-2d n tip root groove turn)` (see `timing`).
pub(super) fn timing_teeth(args: &[Val]) -> Result<Val, String> {
    let n = num_of(args.first(), "teeth")?;
    let tip = num_of(args.get(1), "tip")?;
    let root = num_of(args.get(2), "root")?;
    let Some(Val::Profile(g)) = args.get(3) else { return Err("groove must be a 2D profile".into()) };
    if g.deferred_blend.is_some() || g.thread_base.is_some() {
        return Err("a blended or threaded groove is not replayed".into());
    }
    let turn = num_of(args.get(4), "turn")?;
    let regions = timing::timing_teeth_2d(n, tip, root, &g.regions, turn)?;
    let mut provenance = g.provenance.clone();
    provenance.push("timing-teeth-2d".into());
    Ok(Val::Profile(Profile2D { regions, provenance, ..Default::default() }))
}

fn tooth_segments(tooth_rows: &[Val]) -> Result<Vec<[f64; 5]>, String> {
    let mut segs = Vec::new();
    for row in tooth_rows {
        let r = vec_of(Some(row), "tooth segment")?;
        let mut s = [0.0; 5];
        for (k, x) in s.iter_mut().enumerate() {
            *x = num_of(r.get(k), "tooth segment")?;
        }
        segs.push(s);
    }
    Ok(segs)
}

pub(super) fn timing_tooth(args: &[Val]) -> Result<Val, String> {
    if level() != 0.0 && EXACT_CTX.get() != Skip {
        return Err("offset-shape rounds the backing corners of a timing tooth. Only ordinary tooth clearance is supported".into());
    }
    let segs = tooth_segments(vec_of(args.first(), "tooth")?)?;
    let height = num_of(args.get(1), "height")?;
    let back = num_of(args.get(2), "back")?;
    let regions = timing::timing_tooth_2d(&segs, height, back, level())?;
    Ok(Val::Profile(Profile2D { regions, provenance: vec!["timing-tooth-2d".into()], ..Default::default() }))
}

/// std's `(belt-along-pieces b pitches P width side shift)`, and `belt-parts` of whole teeth, on a closed loop in a plane square
/// to +z (see `timing`): the belt is its outline extruded `width` about the path's plane.
pub(super) fn belt_along(args: &[Val]) -> Result<Val, String> {
    let Some(Val::Map(b)) = args.first() else { return Err("belt profile must be a record".into()) };
    let field = |k: &str| num_of(b.get(k), k);
    // `belt-parts` adds the phase its last tooth stops at: 0 for a loop of whole teeth.
    let end_phase = match args.get(6) {
        Some(Val::Vec(end)) if !end.is_empty() => Some(num_of(end.first(), "end phase")?),
        _ => None,
    };
    if end_phase.is_some_and(|phase| phase.abs() > 1e-9) {
        return Err("a belt loop cut through a tooth (its count is not whole) is not replayed: give a whole number of teeth".into());
    }
    let (pitch, pld, back, height) = (field("pitch")?, field("pitch-line-differential")?, field("back")?, field("tooth-height")?);
    let tooth_rows = vec_of(b.get("tooth"), "tooth")?;
    if tooth_rows.is_empty() {
        return Err("a belt drawn by \"tooth-polygon\" is not replayed".into());
    }
    let segs = tooth_segments(tooth_rows)?;
    let tooth = timing::belt_tooth_2d(&segs, height, back)?;
    let half_width = segs.last().map_or(0.0, |s| s[0]);
    let pitches = vec_of(args.get(1), "pitches")?.iter().map(|x| num_of(Some(x), "pitch")).collect::<Result<Vec<_>, _>>()?;
    let path = vec_of(args.get(2), "path")?;
    let width = num_of(args.get(3), "width")?;
    let side = num_of(args.get(4), "side")?;
    let shift = num_of(args.get(5), "shift")?;
    let up = point_of(path.get(1), "path up")?;
    if (up[2] - 1.0).abs() > 1e-9 || up[0].abs() > 1e-9 || up[1].abs() > 1e-9 {
        return Err("a belt path whose up is not +z is not replayed".into());
    }
    let closed_num = num_of(path.get(2), "path closed")?;
    if closed_num != 0.0 && closed_num != 1.0 {
        return Err(format!("belt path closed flag must be 0 or 1, got {closed_num}"));
    }
    let closed = closed_num != 0.0;
    let s0 = vec_of(path.get(3), "path stations")?.iter().map(|x| num_of(Some(x), "station")).collect::<Result<Vec<_>, _>>()?;
    let mut pieces = Vec::new();
    let mut zs = Vec::new();
    for p in vec_of(path.first(), "path pieces")? {
        let p = vec_of(Some(p), "path piece")?;
        if num_of(p.first(), "piece kind")? == 0.0 {
            let (a, bb) = (point_of(p.get(2), "line start")?, point_of(p.get(3), "line end")?);
            zs.extend([a[2], bb[2]]);
            pieces.push(timing::Piece::Line { a: [a[0], a[1]], b: [bb[0], bb[1]] });
        } else {
            let c = point_of(p.get(2), "arc centre")?;
            let u = point_of(p.get(3), "arc axis")?;
            let r = num_of(p.get(4), "arc radius")?;
            let f = point_of(p.get(5), "arc start")?;
            let sweep = num_of(p.get(6), "arc sweep")?;
            let rho = num_of(p.get(7), "arc stations")?;
            if u[0].abs() > 1e-9 || u[1].abs() > 1e-9 || (u[2].abs() - 1.0).abs() > 1e-9 || f[2].abs() > 1e-9 {
                return Err("a belt path arc out of its plane is not replayed".into());
            }
            zs.push(c[2]);
            pieces.push(timing::Piece::Arc { c: [c[0], c[1]], r, f: [f[0], f[1]], sweep: sweep * u[2].signum(), rho });
        }
    }
    let z = zs.first().copied().unwrap_or(0.0);
    if zs.iter().any(|zz| (zz - z).abs() > 1e-9) {
        return Err("a belt path off one plane is not replayed".into());
    }
    let (z0, z1) = (z - 0.5 * width, z + 0.5 * width);
    let (body, regions, dev) = timing::extrude_belt_along_pieces(&tooth, half_width, pitch, pld, back, &pitches, &pieces, &s0, side, shift, closed, end_phase, z0, z1)?;
    if dev > 4e-3 {
        return Err(format!("the belt band's piece overlaps stand {:.1} um off its arcs (past 4 um)", dev * 1e3));
    }
    Ok(Val::Solid(SolidVal {
        prism: regions.map(|r| Rc::new((r, z0, z1))),
        ..SolidVal::single(body, vec![format!("belt-along-pieces (band piece overlaps within {:.2} um)", dev * 1e3)], vec![])
    }))
}
