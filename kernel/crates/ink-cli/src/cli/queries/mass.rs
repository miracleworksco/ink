use super::target::reach_all;
use crate::{Args, CliView, InkError, J, Records, Session, Value, json, n, query, v3};

pub(crate) fn cmd_mass(s: &mut Session, a: &Args) -> Result<J, InkError> {
    use ink::interval::{I, mul_o};
    let items = s.items(a)?;
    let fixed = a.get("density").and_then(ink::lang::materials::density_option).transpose().map_err(|e| InkError::msg(format!("--density: {e}")))?;
    let asked = a.get("density").filter(|_| fixed.is_none());
    let res = a.cell("res")?;
    let shape = Records::new(a);
    let tensor = a.get("keys").is_some_and(|k| k.split(',').any(|x| TENSOR.contains(&x.trim())));
    let mut densities = Vec::with_capacity(items.len());
    for it in &items {
        let who = s.doc.named(it);
        let density = match fixed {
            Some(v) => Some((s.doc.g.constant(v), String::new())),
            None => ink::lang::materials::mass_density(&mut s.doc, &who, &it.attrs, asked)?,
        };
        if let (Some(key), Some((field, _))) = (asked, &density) {
            s.doc.check_density_attribute(key, &who, &it.attrs, it.shape, *field, &s.ctx)?;
        }
        densities.push(density);
    }
    let fields = reach_all(s, &items);
    let mut out = Vec::new();
    let mut target_info: Vec<(usize, usize, Option<f64>, Option<f64>, bool)> = Vec::new();
    let mut total: Option<ink::rigid::Moments> = None;
    let mut without: Vec<(String, Vec<String>)> = Vec::new();
    for (idx, (it, density)) in items.iter().zip(densities).enumerate() {
        let who = s.doc.named(it);
        let density_of = |attrs: &[(String, Value)], d: &mut ink::lang::Doc| -> Result<Option<(u32, String)>, InkError> {
            match fixed {
                Some(v) => Ok(Some((d.g.constant(v), String::new()))),
                None => ink::lang::materials::mass_density(d, &who, attrs, asked),
            }
        };
        let label = match (fixed, &density) {
            (Some(v), _) => json!(v),
            (None, Some((_, what))) => json!(what),
            (None, None) => J::Null,
        };
        let (local, reach) = s.item_reach(it);
        reach.check_stopped(&it.label)?;
        let whole = reach.whole;
        let stopped = |_| InkError::bounds_stopped(&it.label);
        let found = if let Some(l) = local {
            let rho = density.as_ref().map(|d| d.0);
            let body = s.moments_checked(l.shape, rho, res, tensor).map_err(stopped)?;
            let none = query::Measured {
                sums: vec![0.0; 11],
                about: [0.0; 3],
                lo: vec![0.0; 11],
                hi: vec![0.0; 11],
                res: 0.0,
                boxes: 0,
                settled: true,
                why: None,
                sampled: None,
                moved: vec![0.0; 11],
            };
            body.map_or(none, |mut b| {
                let m = l.at.moments(&b.moments());
                b.sums[..10].copy_from_slice(&m.m);
                b.about = m.about;
                b
            })
        } else {
            let (attrs, f) = (s.doc.placed_attrs(it), s.doc.placed_field(it));
            let rho = density_of(&attrs, &mut s.doc)?.map(|d| d.0);
            match s.moments_checked(f, rho, res, tensor).map_err(stopped)? {
                Some(r) => r,
                None => {
                    out.push(match whole {
                        true => json!({"target": it.label, "empty": true, "volume": {"estimate": 0}}),
                        false => json!({"target": it.label, "volume": {"estimate": null}, "unbounded": true}),
                    });
                    continue;
                }
            }
        };
        let reads = s.doc.placed_reads(std::slice::from_ref(it));
        let exact_shape = !s.inexact(&reads, &[]).any();
        let mut vol = I::new(found.lo[10], found.hi[10]);
        // A fine, explicit volume request can exhaust the whole-body box budget
        // on a long thin part. Bound each octant separately without retaining
        // eight frontiers or computing density and inertia a second time.
        if whole
            && !found.settled
            && shape.names_quietly("volume")
            && let Some(r) = res
            && let Some((t, (lo, hi, _))) = s.moment_region(fields[idx]).map_err(stopped)?
        {
            let mid: [f64; 3] = std::array::from_fn(|i| 0.5 * lo[i] + 0.5 * hi[i]);
            let mut sum = I::point(0.0);
            for j in 0..8 {
                if ink::stop::reached() {
                    return Err(InkError::time_limit("bounding volume"));
                }
                let l = std::array::from_fn(|i| if j & (1 << i) == 0 { lo[i] } else { mid[i] });
                let h = std::array::from_fn(|i| if j & (1 << i) == 0 { mid[i] } else { hi[i] });
                let m = query::measured(&t, &[None], false, &s.ctx, l, h, query::Until::Res(r));
                sum = ink::interval::add_o(sum, I::new(m.lo[0], m.hi[0]));
            }
            if sum.lo <= found.volume() && found.volume() <= sum.hi {
                vol = I::new(vol.lo.max(sum.lo), vol.hi.min(sum.hi));
            }
        }
        let volume = match (whole, exact_shape) {
            (true, true) => json!({"estimate": n(found.volume()), "bounds": [n(vol.lo), n(vol.hi)]}),
            // STEP compares the file with the field as drawn. Its integration
            // bounds say nothing about uncertainty in the source dimensions.
            (true, false) => json!({"estimate": n(found.volume()), "field_bounds": [n(vol.lo), n(vol.hi)]}),
            (false, _) => json!({"estimate": null}),
        };
        let mut own_mass_g = None;
        let mut own_pub_g = None;
        let is_published = fixed.is_none() && s.doc.density_by_mass(&it.attrs).is_some();
        let mut r = match density {
            Some((rho, _)) => {
                let mut own = found.moments();
                if fixed.is_none()
                    && own.m[0] > 0.0
                    && let Some(pub_mass) = s.doc.own_published_mass(&s.ctx, it, &it.attrs, rho)
                {
                    let to = pub_mass / own.m[0];
                    own.m.iter_mut().for_each(|v| *v *= to);
                    own_pub_g = Some(pub_mass);
                }
                if own.m[0] >= 0.0 {
                    own_mass_g = Some(own.m[0]);
                }
                total = Some(total.map_or(own, |t| t.plus(&own)));
                let mut m = mass_json(Some(&own), &shape);
                if whole && exact_shape {
                    let bounds = if !s.inexact(&[rho], &[]).any() { Some(I::new(found.lo[0], found.hi[0])) } else { s.doc.provided_bounds(rho, &s.ctx).map(|d| mul_o(d, vol)) };
                    if let Some(b) = bounds {
                        m["mass_bounds"] = json!([n(b.lo), n(b.hi)]);
                    }
                }
                m
            }
            None => {
                let body = it.instance.as_ref().map(|i| i.0.clone()).unwrap_or_else(|| it.label.clone());
                match without.iter_mut().find(|(b, _)| *b == body) {
                    Some((_, targets)) => targets.push(it.label.clone()),
                    None => without.push((body, vec![it.label.clone()])),
                }
                mass_json(None, &shape)
            }
        };
        r["target"] = json!(it.label);
        r["volume"] = volume;
        r["density"] = label;
        measured_json(&mut r, &found);
        if !whole {
            r["unbounded"] = json!(true);
        }
        target_info.push((out.len(), idx, own_mass_g, own_pub_g, is_published));
        out.push(r);
    }
    let mut omits_total = Vec::new();
    let mut scope = Vec::new();
    if fixed.is_none() {
        fn parent_of(label: &str) -> &str {
            label.rsplit_once('/').map_or("", |(p, _)| p)
        }
        for &(out_idx, item_idx, own_mass_g, own_pub_g, is_published) in &target_info {
            let Some(mg) = own_mass_g else { continue };
            let it = &items[item_idx];
            // For a multi-body product (e.g. sensor + mounting nuts, or stator + rotor), sum sibling bodies
            // from the same defining file under the same parent assembly.
            let product_mass_g = if !is_published && ink::lang::materials::spec_json(&it.attrs).is_some() {
                let file_of = |it: &ink::lang::Item| it.instance.as_ref().and_then(|(b, _)| s.doc.body(b)).or_else(|| s.doc.body(&it.label)).map(|b| b.file.as_ref());
                let parent = parent_of(&it.label);
                let this_file = file_of(it);
                let mut sum = mg;
                for &(_, other_idx, other_mg, _, _) in &target_info {
                    if other_idx == item_idx {
                        continue;
                    }
                    let Some(omg) = other_mg else { continue };
                    let other = &items[other_idx];
                    if parent_of(&other.label) == parent && this_file.is_some() && file_of(other) == this_file {
                        sum += omg;
                    }
                }
                sum
            } else {
                mg
            };
            if let Some(note) = ink::lang::materials::omitted_leads_for_mass(&s.doc, &s.ctx, it, mg, product_mass_g, own_pub_g, is_published) {
                omits_total.push(format!("{}: {note}", it.label));
                out[out_idx]["omits"] = json!(note);
            } else if asked.is_none_or(|k| k == "density")
                && let Some(note) = s.doc.model_mass_note(it, &items)?
            {
                out[out_idx]["mass_scope"] = json!(note);
                if !scope.contains(&note) {
                    scope.push(note);
                }
            }
        }
    }
    let mut total = match without.is_empty() {
        true if !s.refused.is_empty() => mass_json(None, &shape),
        true => mass_json(Some(&total.unwrap_or(ink::rigid::Moments { about: [0.0; 3], m: [0.0; 10] })), &shape),
        false => {
            let mut t = mass_json(None, &shape);
            t["without_mass"] = J::Object(without.into_iter().map(|(b, ts)| (b, json!(ts))).collect());
            t["no_mass"] = json!(NO_MASS);
            t
        }
    };
    if !omits_total.is_empty() {
        total["omits"] = json!(omits_total);
    }
    if !scope.is_empty() {
        total["mass_scope"] = json!(scope);
    }
    let out = shape.picked(out, &["target"], &["empty", "unsettled", "unbounded", "omits", "mass_scope"])?;
    let mut r = json!({"targets": out, "total": total, "sources": format!("{:032x}", s.doc.sources())});
    let warnings = s.doc.mass_warnings();
    if !warnings.is_empty() {
        r["warnings"] = json!(warnings);
    }
    Ok(r)
}

const NO_MASS: &str = "these bodies (each with the targets placing it) have no density: none of their own, no material with one, and no \
    published mass. Give the body, in the file that defines it, (attr material NAME) or (attr density 7.85g/cm3); or give an assembly \
    that places it the published mass of what it places, (attr mass M). One target alone weighs at a density you choose with \
    --target T --density 7.85g/cm3; a shape that is no body, only so";

const TENSOR: [&str; 3] = ["inertia", "principal_moments", "principal_axes"];

fn mass_json(m: Option<&ink::rigid::Moments>, shape: &Records) -> J {
    let Some(m) = m else {
        let mut r = json!({"mass": null, "center_of_mass": null});
        for k in TENSOR.into_iter().filter(|k| shape.names(k)) {
            r[k] = J::Null;
        }
        return r;
    };
    let Some(p) = ink::rigid::mass_props(m) else { return json!({"mass": 0}) };
    let mut r = json!({"mass": n(p.mass), "center_of_mass": v3(p.center)});
    let tensor = [
        json!(p.inertia.iter().map(|r| v3(*r)).collect::<Vec<_>>()),
        json!(p.principal_moments.iter().map(|&v| n(v)).collect::<Vec<_>>()),
        json!(p.principal_axes.iter().map(|&a| v3(a)).collect::<Vec<_>>()),
    ];
    for (k, v) in TENSOR.into_iter().zip(tensor) {
        if shape.names(k) {
            r[k] = v;
        }
    }
    r
}

fn measured_json(r: &mut J, m: &query::Measured) {
    r["res"] = n(m.res);
    if m.sampled.is_some() {
        r["sampled"] = json!(true);
    }
    if let Some(why) = m.unsettled() {
        r["unsettled"] = json!(why);
    }
}
