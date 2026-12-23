//! `ink magnetics`.

use super::picture::{Slice, draw};
use super::{MagneticsDef, NO_FIELD, NO_FORCE, R};
use crate::V3;
use ink_core::v3;
use ink_fem::magnetostatics::{Ranged, Rig, UNBOUNDED, Uniformity, length};
use ink_io::export;
use ink_lang::command::{Args, Command, Opt, bounds, form_named, inexact_reads, measured, n, option_number, parse_points, solved, v3 as triple};
use ink_lang::view::ModelView;
use ink_lang::{InkError, Quantity};
use serde_json::{Value as J, json};

pub(super) static COMMANDS: [Command; 1] = [Command {
    name: "magnetics",
    options: &[Opt::reads("name"), Opt::reads("points"), Opt::writes("out"), Opt::reads("plane"), Opt::reads("through"), Opt::reads("span"), Opt::reads("size")],
    help: "The field of the magnets and coils in a (magnetics ...): B over its region (least, largest, mean, how even,
                how tilted), its gradient, and the force and torque on each magnet and coil from the others.
                ink require decides claims on them. ink spec --section Magnetics: the forms.
                [--name NAME] (needed where the file has more than one)
                [--points '[[x,y,z]]'] (B and its gradient at points, mm)
                [--out FILE.png] (a slice of the field: |B| as colour, its direction as arrows)
                [--plane xz] (xy, xz or yz) [--through MM] (where the slice cuts the third axis; default the region's middle)
                [--span MM] (how much it shows; default the sources) [--size PX]
                example: ink magnetics examples/bias-stage.ink",
    tool: r#"The magnetic field of a model's permanent magnets and coils, a (magnetics ...): B over its region (uniformity, tilt), its gradient, and the forces between them; closed-form fields, no mesh. {"name": "bias", "points": [[0, 0, 5]], "out": "field.png", "plane": "xz", "through": 0, "span": 60}"#,
    run: ink_lang::command::Run::Model(cmd_magnetics),
}];

/// T/mm in T/m.
const PER_M: f64 = 1e3;

fn field_json(rig: &Rig, p: V3) -> J {
    match rig.field(p) {
        Ok(f) => {
            let size = length(f.b);
            json!({"point": triple(p), "b_t": triple(f.b), "magnitude_t": n(size), "magnitude_mt": measured(size * 1e3), "magnitude_gauss": measured(size * 1e4),
                "gradient_t_per_m": f.gradient.map(|r| triple(r.map(|g| g * PER_M))), "gradient_g_per_cm": f.gradient.map(|r| r.map(|g| measured(g * PER_M * 100.0))),
                "error_t": n(f.error[0]), "gradient_error_t_per_m": n(f.error[1] * PER_M)})
        }
        Err(r) => json!({"point": triple(p), "refused": r.why, "source": r.source, "hint": r.hint}),
    }
}

fn ranged(r: &Ranged, key: &str) -> J {
    let mut out = json!({key: n(r.value), "bounds": r.bounds.map(|(a, b)| bounds(a, b))});
    if key != "value" {
        out["at"] = triple(r.at);
    }
    out
}

fn over_json(u: &Uniformity) -> J {
    let variation = match &u.spread {
        Some(s) => json!({"fraction": n(s.value), "percent": measured(s.value * 100.0), "ppm": measured(s.value * 1e6), "bounds": s.bounds.map(|(a, b)| bounds(a, b))}),
        None => json!({"fraction": null, "percent": null, "ppm": null, "bounds": null, "undefined": NO_FIELD}),
    };
    let tilt = u.tilt.as_ref().map_or_else(|| json!({"deg": null, "bounds": null, "undefined": NO_FIELD}), |t| ranged(t, "deg"));
    json!({
        "magnitude_t": {"least": ranged(&u.least, "t"), "largest": ranged(&u.largest, "t"), "mean": ranged(&u.mean, "value")},
        "peak_to_peak_t": n(u.largest.value - u.least.value),
        "variation": variation,
        "tilt_deg": tilt,
        "points_read": u.points,
    })
}

fn cmd_magnetics(s: &mut ModelView, a: &Args) -> Result<J, InkError> {
    solved(s)?;
    let name = form_named::<MagneticsDef>(s, "magnetics", a, "name")?;
    let placed = s.doc.form::<MagneticsDef>(&name).expect("a named form").placed(&s.doc, &s.ctx)?;
    let (rig, mut warnings) = (&placed.rig, placed.warnings.clone());
    let sources: Vec<J> = rig
        .sources
        .iter()
        .enumerate()
        .map(|(i, src)| {
            let mut o = json!({"path": src.name, "is": src.kind.name(), "at": triple(src.at.origin), "z": triple(src.at.axes[2]), "moment_a_m2": src.moment().map(triple)});
            if rig.sources.len() > 1 {
                match rig.force(i) {
                    Some(f) => {
                        o["force_n"] = triple(f.force);
                        o["torque_nmm"] = triple(f.torque);
                        o["force_error_n"] = f.error.map_or(J::Null, |e| n(e[0]));
                        o["torque_error_nmm"] = f.error.map_or(J::Null, |e| n(e[1]));
                        if f.error.is_none() {
                            o["force_estimate"] = json!(UNBOUNDED);
                        }
                        o["as_a_dipole"] = f.dipole.map_or(J::Null, |[p, t]| json!({"force_n": triple(p), "torque_nmm": triple(t), "off_by_n": n(length(v3::sub(p, f.force)))}));
                    }
                    None => o["force_unavailable"] = json!(NO_FORCE),
                }
            }
            o
        })
        .collect();
    let mut out = json!({"magnetics": name, "sources": sources});
    if let Some((region, at)) = &placed.region {
        let u = rig.over(region, at).map_err(|r| InkError { hint: Some(r.hint.clone()), ..InkError::msg(format!("'{name}': its region: {}: {}", r.source, r.why)) })?;
        if let Some(why) = &u.unbounded {
            warnings.push(format!(
                "its region's values are those at the {} points read, and nothing bounds the field between them: {why}. A smaller region, or one farther off, is bounded",
                u.points
            ));
        }
        out["region"] = over_json(&u);
        out["centre"] = field_json(rig, at.origin);
    }
    if a.get("points").is_some() {
        out["probes"] = J::Array(parse_points(a)?.into_iter().map(|p| field_json(rig, p)).collect());
    }
    if let Some(path) = a.get("out") {
        slice(&placed, a, path, &mut out)?;
    } else if let Some(k) = ["plane", "through", "span", "size"].iter().find(|k| a.get(k).is_some()) {
        return Err(InkError::msg(format!("--{k} is of a picture: give --out FILE.png too")));
    }
    out["accuracy"] = J::Null;
    out["estimate"] = json!(
        "the field is in closed form, right to rounding (error_t) for ideal sources: magnets magnetized evenly and as much in any field, coils of thin wire. \
         A real magnet's remanence varies by a few percent, and iron and steel nearby are not modelled"
    );
    out["warnings"] = json!(warnings);
    if let Some(e) = s.doc.ext.iter().find(|e| e.name == name) {
        let roots = s.doc.form_inputs(e);
        inexact_reads(s, &mut out, &roots);
    }
    Ok(out)
}

fn slice(placed: &super::Placed, a: &Args, path: &str, out: &mut J) -> R<()> {
    let axes = match a.get("plane").unwrap_or("xz") {
        "xy" => [0, 1, 2],
        "xz" => [0, 2, 1],
        "yz" => [1, 2, 0],
        other => return Err(InkError::msg(format!("--plane is xy, xz or yz, got '{other}'"))),
    };
    let asked = |k: &str| a.get(k).map(|v| option_number(v, Quantity::Length, &format!("--{k}"), v)).transpose();
    // A box about every source.
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for (f, half) in placed.rig.sources.iter().map(|s| s.extent()) {
        for k in 0..3 {
            let reach: f64 = (0..3).map(|j| (f.axes[j][k] * half[j]).abs()).sum();
            (lo[k], hi[k]) = (lo[k].min(f.origin[k] - reach), hi[k].max(f.origin[k] + reach));
        }
    }
    let mut centre = v3::mid(lo, hi);
    let middle = placed.region.as_ref().map_or(centre, |(_, f)| f.origin);
    centre[axes[2]] = asked("through")?.unwrap_or(middle[axes[2]]);
    let span = match asked("span")? {
        Some(s) if !(s > 0.0 && s.is_finite()) => return Err(InkError::msg(format!("--span is a length above 0, got {s}"))),
        // Asked closer in: about the region.
        Some(s) => {
            (centre[axes[0]], centre[axes[1]]) = (middle[axes[0]], middle[axes[1]]);
            s
        }
        None => 1.25 * (hi[axes[0]] - lo[axes[0]]).max(hi[axes[1]] - lo[axes[1]]).max(1e-3),
    };
    let size = (a.f64("size")?.unwrap_or(1024.0) as usize).clamp(128, 4096);
    let p = draw(&placed.rig, placed.region.as_ref(), &Slice { axes, centre, span, size });
    export::write(path, &export::png(p.width, p.height, &p.rgb)).map_err(|e| InkError::msg(format!("cannot write {path}: {e}")))?;
    out["out"] = json!(path);
    out["slice"] = json!({"centre": triple(centre), "span_mm": n(span), "range_t": bounds(p.range.0, p.range.1),
        "reads": "colour |B| on a log scale, blue (low) to red (high), values past range_t in its end's colour; arrows B's direction, as long as its share in the plane; \
                  an outline white and dark a magnet, dark dots and lines conductors, a thin white outline the region, grey no value"});
    Ok(())
}
