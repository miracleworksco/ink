use super::mesh_output::not_shown;
use super::target::whole_placed_field;
use crate::{Arc, Args, CliView, InkError, J, Records, Session, Tape, V3, export, json, measured, n, query, union_bounds, v3};

/// Largest quadtree side whose `size *= 2` loop in `query::slice_checked` stays within `i64`.
const SLICE_CELLS: f64 = (1i64 << 62) as f64;

/// Material (mm) a cut may leave where the section has none: the fit's own precision.
const NARROWS: f64 = 1e-5;

pub(crate) fn cmd_slice(s: &mut Session, a: &Args) -> Result<J, InkError> {
    let cut_only = a.flag("cut-only")?;
    let items = s.items(a)?;
    let axis = match a.get("axis").unwrap_or("z") {
        "x" => 0,
        "y" => 1,
        "z" => 2,
        o => return Err(InkError::msg(format!("--axis must be x, y or z, got '{o}'"))),
    };
    let fields: Vec<u32> = items.iter().map(|it| whole_placed_field(s, it)).collect::<Result<_, _>>()?;
    let bounds: Vec<_> = fields.iter().zip(&items).map(|(&f, it)| s.bounds_checked(f).map_err(|_| InkError::bounds_stopped(&it.label))).collect::<Result<_, _>>()?;
    let all: Vec<(V3, V3, f64)> = bounds.iter().flatten().copied().collect();
    let Some((ulo, uhi)) = union_bounds(&all) else {
        if cut_only {
            return Err(InkError::msg("no material to cut. Check --target."));
        }
        return Ok(json!({"empty": true, "loops": []}));
    };
    let at = a.f64("at")?.unwrap_or((ulo[axis] + uhi[axis]) / 2.0);
    let (u, v) = query::slice_axes(axis);
    let names = ["x", "y", "z"];
    let shape = Records::new(a);
    let out = a.get("out");
    if let Some(o) = out.filter(|o| !o.ends_with(".dxf")) {
        return Err(InkError::msg(format!("--out {o}: a slice writes .dxf")));
    }
    let (mut total, mut lj, mut hmin, mut tmax) = (0.0, Vec::new(), f64::INFINITY, 0.0f64);
    let mut undecided: Vec<V3> = Vec::new();
    let mut cut: Vec<(String, Vec<[f64; 2]>, bool, bool)> = Vec::new();
    let drawn = shape.names("points") || out.is_some() || cut_only;
    // How far the drawn cut contours stray from the exact sections, all told.
    let (mut stray, mut fitted, mut warnings) = (query::Stray::default(), false, Vec::<String>::new());
    let mut keep_points = |r: &mut J, pts: Vec<[f64; 2]>, closed: bool, layer: &str, mark: bool| {
        if shape.names("points") {
            r["points"] = pts.iter().map(|p| json!([n(p[0]), n(p[1])])).collect();
        }
        cut.push((layer.to_string(), pts, closed, mark));
    };
    for ((it, &f), b) in items.iter().zip(&fields).zip(&bounds) {
        let Some((lo, hi, _)) = b else { continue };
        if at < lo[axis] || at > hi[axis] {
            continue;
        }
        let across = (hi[u] - lo[u]).max(hi[v] - lo[v]);
        let h = match a.cell("res")? {
            Some(h) => ink::lang::command::too_fine("--res", h, across + 2.0 * h, SLICE_CELLS, &format!("'{}'", it.label)).map(|_| h)?,
            None if out.is_some() => s.accuracy(),
            None => across / 400.0,
        };
        hmin = hmin.min(h);
        let tol = a.f64("accuracy")?.unwrap_or(h * 0.5);
        tmax = tmax.max(tol);
        let tape = s.clipped(f);
        let (mut loops, mut open) = query::slice_checked(&tape, &s.ctx, axis, at, *lo, *hi, h);
        if !open.is_empty() {
            // A grid line on a coplanar join can trace both sides of an internal seam.
            // Retry between grid lines at the same pitch, without moving the part.
            let mut shifted = *lo;
            shifted[u] -= h / 3.0;
            shifted[v] -= h / 2.0;
            let retry = query::slice_checked(&tape, &s.ctx, axis, at, shifted, *hi, h);
            let holes = |ls: &[query::Loop]| ls.iter().filter(|l| l.area < 0.0).count();
            if retry.1.is_empty() && retry.0.iter().all(|l| l.closed) && retry.0.len() == loops.len() && holes(&retry.0) == holes(&loops) {
                (loops, open) = retry;
            }
        }
        if !open.is_empty() && out.is_some() && !cut_only {
            return Err(InkError::msg("unresolved section may contain internal seams. Reduce --res before writing a DXF."));
        }
        undecided.extend(open);
        // Corners kept, and a loop smaller than `tol` still with sides enough to cut round.
        let simplified: Vec<Vec<[f64; 2]>> = loops
            .iter()
            .map(|l| {
                if !drawn {
                    return Vec::new();
                }
                if !l.closed {
                    return simplify_polyline(&l.pts, false, tol);
                }
                let sharp = query::sharpen(&tape, &s.ctx, axis, at, &l.pts, true, h);
                let mut t = tol;
                let mut pts = simplify_cornered(&sharp, t);
                while pts.len() < 4 && pts.len() < sharp.len() && t > 1e-9 * tol {
                    t *= 0.5;
                    pts = simplify_cornered(&sharp, t);
                }
                pts
            })
            .collect();
        let closed: Vec<usize> = (0..loops.len()).filter(|&k| drawn && loops[k].closed).collect();
        let shut: Vec<Vec<[f64; 2]>> = closed.iter().map(|&k| simplified[k].clone()).collect();
        let mut fits: Vec<Option<(Vec<[f64; 2]>, query::Stray)>> = vec![None; loops.len()];
        for (k, f) in closed.into_iter().zip(query::fit_cuts(&tape, &s.ctx, axis, at, &shut, tol, h / 8.0)) {
            fits[k] = Some(f);
        }
        for ((l, pts), fit) in loops.into_iter().zip(simplified).zip(fits) {
            total += l.area;
            let (mut b0, mut b1) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            for p in &l.pts {
                for k in 0..2 {
                    b0[k] = b0[k].min(p[k]);
                    b1[k] = b1[k].max(p[k]);
                }
            }
            let mut r = json!({"target": it.label, "kind": if l.area >= 0.0 {"outer"} else {"hole"}, "closed": l.closed,
                   "area": n(l.area), "perimeter": n(l.perimeter),
                   "min": json!([n(b0[0]), n(b0[1])]), "max": json!([n(b1[0]), n(b1[1])])});
            if !drawn {
                lj.push(r);
                continue;
            }
            let pts = match fit {
                None => pts,
                Some((pts, st)) => {
                    r["max_inward_intrusion_mm"] = n(st.intrusion);
                    r["max_outward_deviation_mm"] = n(st.overcut);
                    (stray.intrusion, stray.overcut, fitted) = (stray.intrusion.max(st.intrusion), stray.overcut.max(st.overcut), true);
                    // Any material left where the section has none is a fault, however small.
                    if st.intrusion > NARROWS || st.overcut > tol {
                        let narrows = if l.area < 0.0 && st.intrusion > NARROWS { ", narrowing the hole" } else { "" };
                        warnings.push(format!(
                            "the {} of '{}' at [{}, {}] leaves up to {} mm of material where the section has none{narrows} and cuts up to {} mm into it (--accuracy {}): give a finer --res",
                            if l.area >= 0.0 { "outline" } else { "hole" },
                            it.label,
                            measured(b0[0]),
                            measured(b0[1]),
                            measured(st.intrusion),
                            measured(st.overcut),
                            measured(tol)
                        ));
                    }
                    pts
                }
            };
            keep_points(&mut r, pts, l.closed, &it.label, false);
            lj.push(r);
        }
        if cut_only {
            continue;
        }
        let body = it.instance.as_ref().map_or(it.label.as_str(), |(b, _)| b.as_str());
        let marks = s.doc.body(body).map(|b| b.marks.clone()).unwrap_or_default();
        for (name, g, rg) in marks {
            let (g, rg) = (s.doc.place(g, it), s.doc.place(rg, it));
            let (gt, rt) = (Arc::new(Tape::new(&s.doc.g, g)), Tape::new(&s.doc.g, rg));
            let (loops, open) = query::slice_mark(&gt, &rt, &s.ctx, axis, at, *lo, *hi, h);
            undecided.extend(open);
            for l in loops {
                let mut r = json!({"target": it.label, "kind": "mark", "mark": name, "closed": l.closed, "length": n(l.perimeter)});
                if drawn {
                    keep_points(&mut r, simplify_polyline(&l.pts, l.closed, tol), l.closed, &name, true);
                }
                lj.push(r);
            }
        }
    }
    let mut r = json!({"axis": names[axis], "at": n(at), "plane_axes": [names[u], names[v]], "res": n(hmin),
              "area": if s.refused.is_empty() { n(total) } else { J::Null }, "loop_count": lj.len(), "loops": shape.shape(lj, &[])?});
    if cut_only {
        if !undecided.is_empty() || cut.iter().any(|(_, pts, closed, _)| !closed || pts.len() < 3) {
            return Err(InkError::msg("unresolved, open or collapsed cutting contour. Reduce --res and --accuracy or repair the profile."));
        }
        if cut.is_empty() || !(total > 0.0) {
            return Err(InkError::msg("no material to cut in this plane. Check --target, --axis and --at."));
        }
    }
    if fitted {
        r["max_inward_intrusion_mm"] = n(stray.intrusion);
        r["max_outward_deviation_mm"] = n(stray.overcut);
    }
    if !warnings.is_empty() {
        r["warnings"] = json!(warnings);
    }
    if let Some(p) = undecided.first() {
        r["unresolved"] = json!({"samples": undecided.len(), "at": v3(*p)});
    }
    if let Some(o) = out {
        let outlines: Vec<export::Outline> = cut.iter().map(|(l, p, c, m)| export::Outline { layer: l, pts: p, closed: *c, mark: *m }).collect();
        let gone = not_shown(s).map_or(String::new(), |gone| gone + ". ");
        let note = format!("{gone}ink {}: slice {}={} in {}{} mm, res {} accuracy {}", s.stem(), names[axis], measured(at), names[u], names[v], measured(hmin), measured(tmax));
        let hint = "DXF reads a layer's name in any case, its <>/\\\":;?*|=' and spaces as _: rename the mark, (mark NAME ...) with a NAME no target has";
        let bytes = export::dxf(&outlines, &note).map_err(|m| InkError { hint: Some(hint.into()), ..InkError::msg(m) })?;
        export::write(o, &bytes).map_err(|e| InkError::msg(format!("cannot write {o}: {e}")))?;
        r["out"] = json!(o);
        r["accuracy"] = json!(n(tmax));
    }
    Ok(r)
}

/// A closed loop simplified between its corners, which stay.
fn simplify_cornered(pts: &[([f64; 2], bool)], tol: f64) -> Vec<[f64; 2]> {
    let Some(first) = pts.iter().position(|p| p.1) else {
        return simplify_polyline(&pts.iter().map(|p| p.0).collect::<Vec<_>>(), true, tol);
    };
    let ring: Vec<([f64; 2], bool)> = pts[first..].iter().chain(&pts[..first]).copied().chain([pts[first]]).collect();
    let mut out = Vec::new();
    let mut start = 0;
    for k in 1..ring.len() {
        if ring[k].1 {
            let run: Vec<[f64; 2]> = ring[start..=k].iter().map(|p| p.0).collect();
            out.extend(simplify_polyline(&run, false, tol).split_last().map_or(&[][..], |(_, r)| r));
            start = k;
        }
    }
    out
}

fn simplify_polyline(pts: &[[f64; 2]], closed: bool, tol: f64) -> Vec<[f64; 2]> {
    if pts.len() < 4 {
        return pts.to_vec();
    }
    fn rdp(p: &[[f64; 2]], tol: f64, out: &mut Vec<[f64; 2]>) {
        let (a, b) = (p[0], p[p.len() - 1]);
        let d = [b[0] - a[0], b[1] - a[1]];
        let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
        let dist = |q: [f64; 2]| {
            if len == 0.0 { ((q[0] - a[0]).powi(2) + (q[1] - a[1]).powi(2)).sqrt() } else { ((q[0] - a[0]) * d[1] - (q[1] - a[1]) * d[0]).abs() / len }
        };
        let (k, m) = (1..p.len() - 1).map(|k| (k, dist(p[k]))).fold((0, 0.0), |b, x| if x.1 > b.1 { x } else { b });
        if m > tol {
            rdp(&p[..=k], tol, out);
            out.pop();
            rdp(&p[k..], tol, out);
        } else {
            out.push(a);
            out.push(b);
        }
    }
    let mut out = Vec::new();
    if closed {
        let far = (1..pts.len())
            .max_by(|&i, &j| {
                let d = |k: usize| (pts[k][0] - pts[0][0]).powi(2) + (pts[k][1] - pts[0][1]).powi(2);
                d(i).total_cmp(&d(j))
            })
            .unwrap();
        let mut ring = pts.to_vec();
        ring.push(pts[0]);
        rdp(&ring[..=far], tol, &mut out);
        out.pop();
        rdp(&ring[far..], tol, &mut out);
        out.pop();
    } else {
        rdp(pts, tol, &mut out);
    }
    out
}
