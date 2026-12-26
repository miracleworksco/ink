//! At one resolved pose, measure jacket-to-mechanism distance. A guide
//! removes only the part inside a proven tunnel, never a whole conductor,
//! and only from a moving part shown to stay out of that tunnel: its two
//! ends are open.
use super::*;
use crate::{Item, Value};
use ink_core::graph::{BinOp, Graph, Node, UnOp};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Serialize)]
pub struct CableReport {
    pub time_s: f64,
    pub required_mm: f64,
    pub cables: Vec<String>,
    pub moving_parts: Vec<String>,
    pub guides: Vec<String>,
    pub seats: Vec<(String, String)>,
    pub findings: Vec<CableFinding>,
}

#[derive(Debug, Serialize)]
pub struct CableFinding {
    pub cable: String,
    pub hazard: String,
    pub status: &'static str,
    pub required_mm: f64,
    pub lower_mm: f64,
    pub clearance_mm: Option<f64>,
    pub cable_point_mm: Option<V3>,
    pub hazard_point_mm: Option<V3>,
    pub guidance: &'static str,
}

fn attr<'a>(it: &'a Item, key: &str) -> Option<&'a Value> {
    it.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

// A shaft can carry a pulley via a re-exported frame, even with a
// constant joint angle. Resolve the same relative paths as frame-of.
fn moving_links(items: &[Item]) -> HashSet<&str> {
    let mut moving = HashSet::new();
    for link in items.iter().flat_map(|it| &it.links) {
        if link.joint.is_some()
            || link.on.iter().any(|r| {
                let Some((mut prefix, _)) = link.path.rsplit_once('/') else { return false };
                for _ in 0..r.up {
                    let Some((parent, _)) = prefix.rsplit_once('/') else { return false };
                    prefix = parent;
                }
                let mut path = prefix.to_owned();
                r.path.split('/').any(|name| {
                    path.push('/');
                    path.push_str(name);
                    moving.contains(path.as_str())
                })
            })
        {
            moving.insert(link.path.as_str());
        }
    }
    moving
}

// Width, height, length, centred on local Z. Prove that all four
// longitudinal faces are inside the guide material, including the corners.
// Specify the envelope slightly inside the wall, away from the bore surface.
fn tunnel(v: &mut ModelView, it: &Item, dims: &Value) -> Result<u32, InkError> {
    let bad = || InkError::msg(format!("{}: cable-guide needs (vec width height length) enclosed on four sides by solid material", it.label));
    let Value::Vec(dims) = dims else { return Err(bad()) };
    let mut half = [0.; 3];
    if dims.len() != 3 {
        return Err(bad());
    }
    for (h, val) in half.iter_mut().zip(dims.iter()) {
        let Value::Field(d, _) = val else { return Err(bad()) };
        *h = v.doc.g.as_const(*d).ok_or_else(bad)? * 0.5;
        if !(*h > 0. && h.is_finite()) {
            return Err(bad());
        }
    }
    v.want(&[it.shape])?;
    if v.inexact(&[it.shape], &v.certified()).any() {
        return Err(bad());
    }
    let tape = Tape::new(&v.doc.g, it.shape);
    for k in 0..2 {
        for sign in [-1., 1.] {
            let mut face = half.map(|h| I::new(-h, h));
            face[k] = I::point(sign * half[k]);
            if !(eval_interval(&tape, &v.ctx, face, None).hi < 0.) {
                return Err(bad());
            }
        }
    }
    let g = &mut v.doc.g;
    let mut bore = g.constant(f64::NEG_INFINITY);
    for (axis, h) in [Var::X, Var::Y, Var::Z].into_iter().zip(half) {
        let x = g.var(axis);
        let x = g.un(UnOp::Abs, x);
        let h = g.constant(h);
        let slab = g.sub(x, h);
        bore = g.max(bore, slab);
    }
    Ok(v.doc.place(bore, it))
}

pub(crate) fn routed(g: &Graph, f: u32) -> bool {
    // cable-shape is the union of the tagged jackets. A tool that cuts
    // a wire's shape out of a guide must not turn the guide into a cable.
    let mut pending = vec![f];
    let mut unions = HashSet::new();
    while let Some(n) = pending.pop() {
        match g.nodes[n as usize] {
            Node::Tag(t, _) if g.tag_names[t as usize] == "routed-cable" => {}
            Node::Tag(_, a) | Node::Lipschitz(a, _, _) => pending.push(a),
            Node::Bin(BinOp::Min, a, b) => {
                if unions.insert(n) {
                    pending.extend([a, b]);
                }
            }
            _ => return false,
        }
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CableRole {
    Cable,
    MovingHazard,
    Other,
}

/// Interpret cable markers once at the requested pose. A malformed marker must
/// neither hide a clearance pair nor silently put a wire on a print plate.
pub fn cable_role(doc: &crate::Doc, ctx: &Ctx, it: &Item) -> Result<CableRole, InkError> {
    let marked = |key: &str| {
        let flag = match attr(it, key) {
            None => Some(false),
            Some(Value::Field(f, _)) if !doc.g.depends_on_spatial(*f) => match doc.scalar(*f, ctx) {
                0. => Some(false),
                1. => Some(true),
                _ => None,
            },
            Some(Value::Str(s)) => match s.trim().to_ascii_lowercase().as_str() {
                "yes" | "true" | "1" => Some(true),
                "no" | "false" | "0" => Some(false),
                _ => None,
            },
            Some(Value::Data(d)) => d.value().as_bool(),
            _ => None,
        };
        flag.ok_or_else(|| InkError::msg(format!("{}: {key} expects true or false at the selected pose", it.label)))
    };
    match (marked("flexible-cable")? || routed(&doc.g, it.shape), marked("moving-hazard")?) {
        (true, true) => Err(InkError::msg(format!("{}: a cable cannot also be a moving-hazard", it.label))),
        (true, false) => Ok(CableRole::Cable),
        (false, true) => Ok(CableRole::MovingHazard),
        (false, false) => Ok(CableRole::Other),
    }
}

pub fn cable_clearance(v: &mut ModelView, items: &[Item], margin: f64) -> Result<CableReport, InkError> {
    if !(margin.is_finite() && margin > 0.) {
        return Err(InkError::msg("cable clearance must be positive and finite"));
    }
    let mut report = CableReport { time_s: v.ctx.t, required_mm: margin, cables: vec![], moving_parts: vec![], guides: vec![], seats: vec![], findings: vec![] };
    let moving = moving_links(items);
    let mut plugs = vec![];
    let mut seats = vec![];
    let mut cables = vec![];
    let mut hazards = vec![];
    let mut bores = vec![];
    for it in items {
        let role = cable_role(&v.doc, &v.ctx, it)?;
        if role == CableRole::Cable {
            report.cables.push(it.label.clone());
            plugs.push(attr(it, "cable-plug"));
            cables.push(v.doc.placed_field(it));
            continue;
        }
        let moves = role == CableRole::MovingHazard
            || attr(it, "carried").is_some()
            || it.links.iter().any(|l| moving.contains(l.path.as_str()))
            || it.instance.as_ref().is_some_and(|(_, xf)| reads_t(v, &xf.entries()))
            || reads_t(v, &[it.shape]);
        if let Some(dims) = attr(it, "cable-guide") {
            if moves {
                return Err(InkError::msg(format!("{}: cable-guide must be fixed", it.label)));
            }
            bores.push(tunnel(v, it, dims)?);
            report.guides.push(it.label.clone());
        }
        if moves {
            report.moving_parts.push(it.label.clone());
            hazards.push(v.doc.placed_field(it));
            let seat = match attr(it, "cable-seat") {
                None => None,
                Some(Value::Vec(pair)) if let [Value::Str(id), Value::Field(zone, _)] = pair.as_slice() => {
                    let zone = v.doc.place(*zone, it);
                    if !v.whole(zone) {
                        return Err(InkError::msg("a cable-seat needs a bounded zone"));
                    }
                    Some((id, zone))
                }
                _ => return Err(InkError::msg("expected (attr cable-seat (vec \"plug-id\" zone))")),
            };
            seats.push(seat);
        }
    }
    if cables.is_empty() || hazards.is_empty() {
        return Ok(report);
    }
    let mut fields = [cables.as_slice(), hazards.as_slice(), bores.as_slice()].concat();
    fields.extend(seats.iter().flatten().map(|(_, zone)| *zone));
    v.want(&fields)?;
    if v.inexact(&fields, &v.certified()).any() {
        return Err(InkError::msg("cable clearance needs exact geometry for the cables, seats and moving parts"));
    }
    v.bounds_all(&fields);
    // A bore hides the jacket inside it only from a hazard shown disjoint from the bore, as a disjoint claim
    // shows it: one that may reach in through an open end is measured against the jacket there. Disjoint, not
    // farther than the margin: a part running past the guide's wall stays exempt from what the wall encloses.
    let tol = v.accuracy();
    let outside: Vec<Vec<usize>> = hazards.iter().map(|&h| (0..bores.len()).filter(|&k| shape::apart(v, bores[k], h, 0.0, None, tol).status == Status::Holds).collect()).collect();
    let springs = v.doc.spring_motion_for(items.iter().map(|i| i.label.as_str()));
    let mut cut: HashMap<(usize, Vec<usize>), u32> = HashMap::new();
    for (((i, &whole), cable), plug) in cables.iter().enumerate().zip(&report.cables).zip(plugs) {
        for (((j, &b), hazard), seat) in hazards.iter().enumerate().zip(&report.moving_parts).zip(&seats) {
            let a = *cut.entry((i, outside[j].clone())).or_insert_with(|| outside[j].iter().fold(whole, |c, &k| subset_field(&mut v.doc.g, c, bores[k])));
            // A moving connector holds its own termination only. Leave
            // the same lead exposed to every other moving body.
            let a = match (plug, seat) {
                (Some(Value::Str(name)), Some((id, zone))) if name == *id => {
                    report.seats.push((cable.clone(), hazard.clone()));
                    subset_field(&mut v.doc.g, a, *zone)
                }
                _ => a,
            };
            let dist = shape::distance_below(v, a, b, margin);
            let open = springs.as_ref().is_some_and(|s| !s.fixed(cable) || !s.fixed(hazard));
            let (lower, upper) = match dist {
                Some(d) => d,
                None if open => (0., None),
                None => continue,
            };
            let violation = upper.is_some_and(|u| u.0 < margin);
            report.findings.push(CableFinding {
                cable: cable.clone(),
                hazard: hazard.clone(),
                required_mm: margin,
                status: if violation { "failed" } else { "unknown" },
                lower_mm: lower,
                clearance_mm: upper.map(|u| u.0),
                cable_point_mm: upper.map(|u| u.1),
                hazard_point_mm: upper.map(|u| u.2),
                guidance: if violation {
                    "Add a fixed cable guide around the exposed span or reroute outside the moving part's clearance envelope."
                } else if open {
                    crate::SPRING_WARNING
                } else {
                    "Clearance unproved. Check the pair with ink distance and inspect the search bounds."
                },
            });
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Doc, Registry};
    use std::path::Path;

    static CORE: Registry = Registry::new(&[]);

    fn report(src: &str) -> Result<CableReport, InkError> {
        let doc = Doc::load_str_in(&CORE, src, "guide.ink", Path::new("."), &[]).unwrap();
        let ctx = doc.ctx(&[], 0.).unwrap();
        let mut v = ModelView::new(doc, ctx);
        let items = v.doc.default_items().unwrap();
        cable_clearance(&mut v, &items, 4.)
    }

    #[test]
    fn parameterized_markers_cannot_hide_a_close_pair_among_clear_pairs() {
        let model = r#"(import "std")
          (param enabled 1)
          (body wire (shape (box 1 1 30)) (attr flexible-cable enabled))
          (body blade (shape (box 2 2 2)) (attr moving-hazard enabled))
          (body fan (shape (box 2 2 2)) (attr moving-hazard true))
          (body spare (shape (box 1 1 30)) (attr flexible-cable true))
          (assembly root (instance lead wire) (instance cutter blade (at (move 2 0 0)))
            (instance far fan (at (move 20 0 0))) (instance other spare (at (move -20 0 0))))"#;
        let result = report(model).unwrap();
        assert_eq!(result.findings.len(), 1);
        let finding = &result.findings[0];
        assert_eq!((&*finding.cable, &*finding.hazard, finding.status), ("root/lead", "root/cutter", "failed"));
        for key in ["moving-hazard", "flexible-cable"] {
            let legacy = model.replace(&format!("{key} enabled"), &format!(r#"{key} " Yes ""#));
            assert_eq!(report(&legacy).unwrap().findings[0].status, "failed");
            let bad = model.replace(&format!("{key} enabled"), &format!(r#"{key} "maybe""#));
            assert!(report(&bad).unwrap_err().message.contains(key));
        }
    }

    #[test]
    fn cable_guide_requires_real_walls_and_seats_are_pair_local() {
        let model = r#"(import "std")
          (body wire (shape (box 1 1 30)) (attr flexible-cable true) (attr cable-plug "tool"))
          (body socket (shape (move (box 1 2 2) 2 0 0)) (attr cable-seat (vec "tool" (box 2 2 12))))
          (body fan (shape (move (box 2 2 2) -3 0 0)))
          (assembly rotor (instance plug socket) (instance blades fan))
          (assembly root (instance lead wire) (instance head rotor (at) (turn z 0)))"#;
        let result = report(model).unwrap();
        assert_eq!(result.findings.len(), 1);
        assert_eq!(result.findings[0].hazard, "root/head/blades");
        let open = model.replace("(body fan", "(body fan (attr cable-guide (vec 4 4 4))").replace("(turn z 0)", "");
        assert!(report(&open).unwrap_err().message.contains("enclosed"));
    }

    #[test]
    fn cable_guide_protects_only_its_enclosed_span() {
        let check = |length, offset| {
            let src = format!(
                r#"(import "std")
              (body wire (shape (cylinder-z 1 50)) (attr flexible-cable true))
              (body rail (shape (box 2 8 4)))
              (body sleeve (shape (subtract (box 5 5 {length}) (box 3 3 60)))
                (attr cable-guide (vec 4 4 (- {length} 1))))
              (assembly root (instance loom wire)
                (instance belt rail (at (move 4 0 {offset})) (slide z 0))
                (instance guide sleeve))"#
            );
            report(&src).unwrap()
        };
        assert!(check(20, 0).findings.is_empty());
        let exposed = check(20, 16);
        let f = &exposed.findings[0];
        assert_eq!(f.status, "failed");
        assert!((f.clearance_mm.unwrap() - 2.).abs() < 0.001);
        assert!((f.hazard_point_mm.unwrap()[0] - 3.).abs() < 0.001);
        assert_eq!(check(5, 0).findings.len(), 1);
    }

    /// A 30 x 30 x 40 sleeve with a 20 x 20 bore, declared as a 24 x 24 x 38 tunnel. A slider's L-shaped finger
    /// goes in at the bore's open end 4.5 mm off the wire and turns in to `reach` mm from it, 7 mm inside the
    /// tunnel: the wire there is measured against it, and the finger 0.5 mm away is a finding.
    #[test]
    fn a_guide_does_not_hide_the_wire_from_a_part_that_reaches_into_it() {
        let finger = |reach: f64| {
            report(&format!(
                r#"(import "std")
              (param reach {reach})
              (body wire (shape (cylinder-z 0.5 120)) (attr flexible-cable true))
              (body sleeve (shape (subtract (box 30 30 40) (box 20 20 60))) (attr cable-guide (vec 24 24 38)))
              (body finger (shape (min (move (box 1 1 14) 5.5 0 19)
                                       (move (box (- 6 (+ 0.5 reach)) 1 1) (* 0.5 (+ 6 (+ 0.5 reach))) 0 12.5)
                                       (move (box 4 10 2) 7 0 26))))
              (assembly root (instance loom wire) (instance guide sleeve) (instance slider finger (at) (slide z 0)))"#
            ))
            .unwrap()
        };
        let near = finger(0.5);
        let [f] = &near.findings[..] else { panic!("{:?}", near.findings) };
        assert_eq!((f.hazard.as_str(), f.status), ("root/slider", "failed"));
        // The witness's distance, an upper bound: the tip is 1 mm off the axis of a 0.5 mm wire.
        let clearance = f.clearance_mm.unwrap();
        assert!((clearance - 0.5).abs() < 1e-3 && f.lower_mm <= clearance, "{f:?}");
        // 4.5 mm off the wire inside the tunnel is measured too, and clear of 4.
        assert!(finger(4.5).findings.is_empty(), "{:?}", finger(4.5).findings);
    }
}
