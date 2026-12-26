//! Ask std's rail-guide of catalog parts sharing a guide datum. The pose
//! identifies a pair only. The claim keeps both symbolic placements.
use super::*;
use crate::view::{ModelView, RIGID};
use ink_core::v3;
use ink_kernel::rigid::Rigid;

struct Guide {
    path: String,
    profile: String,
    clearance: f64,
    span: Result<Span, String>,
    shape: NodeId,
    at: Xf,
    pose: Rigid,
}

impl Guide {
    fn matches(&self, rail: &Guide) -> bool {
        let x = rail.pose.r.map(|row| row[0]);
        let z = rail.pose.r.map(|row| row[2]);
        // Allow the block to face either way along x, with its base down.
        self.profile == rail.profile
            && v3::norm(v3::cross(x, self.pose.r.map(|row| row[0]))) <= RIGID
            && v3::norm(v3::sub(z, self.pose.r.map(|row| row[2]))) <= RIGID
            // Profiled guides cut this much clearance around the rail section.
            && v3::norm(v3::cross(x, v3::sub(self.pose.t, rail.pose.t))) <= self.clearance
    }
}

// HIWIN and THK name the matching rail by its entry in the geometry table.
// Ganter gives both parts the same track size. A set shares one record.
fn guide(body: &Body, record: &serde_json::Value) -> Option<(bool, String)> {
    let table = record["geometry-table"].as_str().unwrap_or_default();
    let g = &record["geometry"];
    // drylin rails and blocks use different tables for the same section.
    if table.starts_with("igus-drylin") {
        let (_, key) = table.split_once('#')?;
        let block = !key.starts_with("rails/");
        let profile = if let Some(spacing) = g["track-spacing"].as_f64() {
            let diameter = g[if block { "shaft-diameter" } else { "track-diameter" }].as_f64()?;
            format!("W {diameter} × {spacing}")
        } else if let Some(width) = g[if block { "guide-foot-width" } else { "foot-width" }].as_f64() {
            format!("T {width}")
        } else {
            let width = if block { key.strip_prefix("n-carriages/")?.parse().ok()? } else { g["width"].as_f64()? };
            format!("N {width}")
        };
        return Some((block, profile));
    }
    if g["hole-pitch"].is_number()
        && let Some((_, profile)) = table.rsplit_once("rails/")
    {
        return Some((false, profile.into()));
    }
    if let Some(profile) = record["rail-profile"].as_str().or_else(|| record["configuration"]["rail-profile"].as_str()) {
        return Some((true, profile.into()));
    }
    if record["family"] == "linear-rail" {
        let block = match record["kind"].as_str()? {
            "rail" | "cam roller track" => false,
            "carriage" => true,
            _ => return None,
        };
        return Some((block, format!("track {}", g["size"].as_f64()?)));
    }
    let frame = |name| body.frames.iter().any(|(n, _)| n == name);
    if frame("mount") && matches!(record["family"].as_str(), Some("compact-profile-guide-carriage" | "compact-profile-guide-rail")) {
        return Some((frame("tap-0"), "compact profile".into()));
    }
    if record["carriage"]["block-length"].is_number() && g["hole-pitch"].is_number() {
        return Some((frame("base"), record["mpn"].as_str()?.into()));
    }
    if g["rail"]["span"].is_array() && g["carriage"]["span"].is_array() && frame("mount") {
        return Some((frame("tap-0"), table.into()));
    }
    None
}

// A block running past the end is a failure. Between the block and
// the outer seal the maker's permitted overhang is unknown. Fittings
// and the plate carried by the blocks have no bearing on engagement.
#[derive(Clone, Copy)]
struct Span {
    center: f64,
    length: f64,
    sealed: f64,
}

fn running_span(record: &serde_json::Value) -> Option<Span> {
    let g = &record["geometry"];
    let (length, sealed) = if let Some(spacing) = g["block-screw-spacing"].as_f64() {
        // drylin W has two rows of blocks, centred on their fixing screws.
        let run = g["tap-x-spacing"].as_f64()? - spacing + g["block-length"].as_f64()?;
        (run, run)
    } else if let Some(l) = g["block-length"].as_f64() {
        (l, l + 2. * g["seal-lip"].as_f64().unwrap_or(0.))
    } else if let Some(l) = record["carriage"]["block-length"].as_f64() {
        (l, l)
    } else if g["carriage"]["span"].is_array() {
        // Miniature guides retain the maker's original (off-centre) pose.
        // A telescoping channel instead permits intentional overhang.
        if record["family"] != "miniature-profile-guide" {
            return None;
        }
        let ends = &g["carriage"]["span"];
        let (a, b) = (ends[0].as_f64()?, ends[1].as_f64()?);
        return Some(Span { center: a.midpoint(b), length: b - a, sealed: b - a });
    } else {
        let l = g["length"].as_f64()?;
        (g["length-metal"].as_f64().unwrap_or(l), g["overall-length"].as_f64().unwrap_or(l))
    };
    (sealed >= length && length > 0.).then_some(Span { center: 0., length, sealed })
}

impl ModelView {
    pub fn rail_travel(&mut self, target: &str) -> R<Vec<String>> {
        let top = target.split('/').next().unwrap();
        let mut guides = HashMap::new();
        for body in &self.doc.bodies {
            let record = self.doc.body_record(body).or_else(|| {
                body.attrs.iter().find_map(|(k, v)| match v {
                    Value::Data(d) if k == "spec" => Some(d.value()),
                    _ => None,
                })
            });
            if let Some(record) = record
                && let Some((block, profile)) = guide(body, record)
            {
                let clearance = record["geometry"]["running-clearance"].as_f64().unwrap_or(RIGID);
                let span = running_span(record).ok_or_else(|| {
                    let g = &record["geometry"];
                    if let Some(travel) = g["source-travel"].as_f64() {
                        format!("telescoping channel allows {travel} mm of travel, no running block length on record")
                    } else if let Some([a, b]) = g["body"]["span"].as_array().map(Vec::as_slice) {
                        format!("only the central body is dimensioned, from {a} to {b} mm")
                    } else {
                        "no running block length on record".into()
                    }
                });
                guides.insert(body.name.clone(), (block, profile, clearance, span, body.shape));
            }
        }
        if !guides.values().any(|p| p.0) || !guides.values().any(|p| !p.0) {
            return Ok(vec![]);
        }
        let mut rails = Vec::new();
        let mut blocks = Vec::new();
        for item in self.doc.items(top)? {
            let Some((name, at)) = item.instance else { continue };
            let Some((block, profile, clearance, span, shape)) = guides.get(&name) else { continue };
            let pose = self.placements_at(&at, std::slice::from_ref(&self.ctx)).next().unwrap();
            let part = Guide { path: item.label, profile: profile.clone(), clearance: *clearance, span: span.clone(), shape: *shape, at, pose };
            if *block {
                blocks.push(part);
            } else {
                rails.push(part);
            }
        }
        if blocks.is_empty() || rails.is_empty() {
            return Ok(vec![]);
        }
        let stated = self.doc.relations_under(top);
        let under = |path: &str, end: &str| path == end || path.strip_prefix(end).is_some_and(|s| s.starts_with('/'));
        let mut open = Vec::new();
        for block in blocks {
            let inside = under(&block.path, target);
            let mut candidates = Vec::new();
            let mut split = false;
            for rail in rails.iter().filter(|r| block.matches(r)) {
                if inside != under(&rail.path, target) {
                    split = true;
                    open.push(format!("{} on {}: only one part is within target {target}", block.path, rail.path));
                } else if inside {
                    candidates.push(rail);
                }
            }
            if !inside || split {
                continue;
            }
            if stated.iter().any(|r| r.kind.as_ref().is_some_and(|k| k.name == "rail-guide") && under(&block.path, &r.a) && rails.iter().any(|rail| under(&rail.path, &r.b))) {
                continue;
            }
            let paths = candidates.iter().map(|r| r.path.as_str()).collect::<Vec<_>>().join(", ");
            let reason = match (candidates.as_slice(), &block.span) {
                ([], _) => "no matching rail on its guide axis",
                ([_], Err(why)) => why.as_str(),
                ([rail], Ok(span)) => {
                    let start = self.doc.asserts.len();
                    let why = match self.doc.ask_rail(top, &block, rail, *span) {
                        Ok(r) => {
                            // A detached block (for example in an exploded view)
                            // doesn't identify a mating rail just by being in line.
                            let room = r.claims.iter().find(|x| x.0 == "on-rail").map(|x| self.doc.scalar(x.1, &self.ctx));
                            if room.is_some_and(|d| d > -span.length) {
                                continue;
                            }
                            "the carriage is off the rail at the initial pose"
                        }
                        Err(_) => "could not bound the rail and carriage",
                    };
                    self.doc.asserts.truncate(start);
                    why
                }
                _ => "several matching rails share its axis",
            };
            let on = if paths.is_empty() { String::new() } else { format!(" on {paths}") };
            open.push(format!("{} ({}){on}: {reason}", block.path, block.profile));
        }
        Ok(open)
    }
}

impl Doc {
    fn ask_rail(&mut self, top: &str, block: &Guide, rail: &Guide, span: Span) -> R<Arc<RelationValue>> {
        let at = Sexp::new(SK::Sym("rail-guide".into()), 1, 1);
        let Some(BoundName::Function(f)) = self.files[0].bindings.get("rail-guide").map(|b| &b.value) else {
            return Err(self.err(&at, "rail-guide needs std"));
        };
        let Span { center, length, sealed } = span;
        let mut id = std::hash::DefaultHasher::new();
        use std::hash::{Hash, Hasher};
        ("running block", length.to_bits(), sealed.to_bits()).hash(&mut id);
        let half = self.g.within(length / 2., sealed / 2., length / 2., id.finish());
        let center = self.g.constant(center);
        let ends = vec![Value::Field(self.g.sub(center, half), None), Value::Field(self.g.add(center, half), None)];
        let Value::Fn(kind) = self.call(&Callable::User("rail-guide".into(), f.clone()), ends, &at)? else { unreachable!() };
        let path = |p: &Guide| p.path.strip_prefix(top).unwrap_or(&p.path).trim_start_matches('/').to_owned();
        let frame = |p: &Guide| Value::Frame(p.at, Arc::from([]));
        let args = vec![frame(block), frame(rail), Value::Field(block.shape, None), Value::Field(rail.shape, None)];
        let site = (self.file.clone(), 1, self.scope);
        let start = self.asserts.len();
        let (r, _) = self.relation_claims(&at, &at, "rail-guide", (top, &path(block), &path(rail)), site, kind, args)?;
        for a in &mut self.asserts[start..] {
            if a.name.ends_with("/on-rail") {
                a.terms.push(("block-length".into(), self.g.constant(length)));
                a.terms.push(("sealed-length".into(), self.g.constant(sealed)));
            }
        }
        Ok(r)
    }
}
