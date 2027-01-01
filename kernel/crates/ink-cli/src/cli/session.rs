use crate::*;
use ink::lang::command::{claim_scope, nominal, param_args};

pub type Session = ModelView;

pub(crate) fn session(reg: &'static Registry, a: &Args) -> Result<Session, InkError> {
    let file = a.file.clone().ok_or_else(|| {
        let took = a.opts.iter().find_map(|(k, v)| {
            v.iter().find(|x| x.ends_with(".ink")).map(|x| format!(": --{k} took {x} as its value; give the file first (ink {} {x} --{k}) or write --{k}=VALUE", a.cmd))
        });
        InkError::msg(format!("'{}' needs a file: ink {} <file.ink>{}", a.cmd, a.cmd, took.unwrap_or_default()))
    })?;
    let params = param_args(a)?;
    let nominal = nominal(a)?;
    let over_ranges = matches!(a.cmd.as_str(), "require" | "interfere");
    if !over_ranges {
        if let Some((k, _)) = params.ranges.first() {
            return Err(InkError::msg(format!("--param {k}=lo:hi: '{}' works at one value of each param. Ranges are for require and interfere", a.cmd)));
        }
        if nominal {
            return Err(InkError::msg(format!("--nominal: '{}' already uses the params' values. It is for require and interfere", a.cmd)));
        }
    }
    reg.check_command(a)?;
    let record_construction = a.cmd == "describe" || a.cmd == "inspect" && a.flag("construction")?;
    let t = parse_moment(a)?;
    let picture = a.cmd == "render" && a.flag("load-pose")?;
    if picture && t != 0. {
        return Err(InkError::msg("--load-pose renders at t = 0 only. Omit it to render another moment."));
    }
    let mut s = if a.cmd == "require" {
        ModelView::load_for_claims(reg, Path::new(&file), &params.values, t)?
    } else if record_construction {
        ModelView::load_with_construction(reg, Path::new(&file), &params.values, t)?
    } else if picture || (t == 0. && a.cmd == "check" && a.flag("load")? && a.get("stage").is_none() && a.get("name").is_none()) {
        // Even at t = 0 other queries may need a time derivative or sample playback.
        ModelView::load_pose(reg, Path::new(&file), &params.values)?
    } else {
        ModelView::load_in(reg, Path::new(&file), &params.values, t)?
    };
    // An assembly that the design places nowhere has no wires laid until it is asked for.
    if !a.extra.is_empty() || ["target", "targets", "a", "b"].iter().any(|k| a.get(k).is_some()) {
        let given = ["target", "targets", "a", "b"].iter().flat_map(|k| a.opts.get(*k).into_iter().flatten()).chain(&a.extra);
        s = s.laid_for(given.flat_map(|g| g.split(|c: char| c == ',' || c.is_whitespace() || "[]\"".contains(c))).filter(|n| !n.is_empty()))?;
    }
    if (over_ranges || a.cmd == "describe")
        && let Some((k, (lo, hi))) = params.values.iter().find_map(|(k, _)| s.doc.ranged_named(k).map(|r| (k, r.1)))
    {
        return Err(InkError {
            hint: Some(format!("look at one value with ink eval, ink check (its conditions), ink render --param {k}=V")),
            ..InkError::msg(format!("--param {k}: '{k}' is (ranged {lo} {hi}), a range of the question. '{}' answers each claim over all of it", a.cmd))
        });
    }
    if over_ranges {
        return scoped(s, a);
    }
    Ok(s)
}

pub(crate) fn scoped(mut s: Session, a: &Args) -> Result<Session, InkError> {
    let normalized = normalize_t_span_args(a);
    let scope = claim_scope(&s, normalized.as_ref().unwrap_or(a))?;
    s.set_claim_scope(&scope)?;
    Ok(s)
}

/// Accepts `--t-span A,B` as well as `A:B`, which `claim_scope` reads.
fn normalize_t_span_args(a: &Args) -> Option<Args> {
    let raw = a.get("t-span")?;
    if raw.contains(':') || !raw.contains(',') {
        return None;
    }
    let parts: Vec<&str> = raw.split(',').collect();
    if parts.len() != 2 {
        return None;
    }
    let mut opts = a.opts.clone();
    opts.insert("t-span".into(), vec![format!("{}:{}", parts[0].trim(), parts[1].trim())]);
    Some(Args { cmd: a.cmd.clone(), file: a.file.clone(), opts, extra: a.extra.clone() })
}

fn parse_moment(a: &Args) -> Result<f64, InkError> {
    if matches!(a.cmd.as_str(), "check" | "inspect")
        && let Some(raw) = a.get("pose")
    {
        if a.get("t").is_some() {
            return Err(InkError::msg("give only one of --pose and --t"));
        }
        let t = ink::lang::command::option_number(raw, ink::lang::Quantity::Time, "--pose", raw)?;
        if !t.is_finite() {
            return Err(InkError::msg("--pose expects a finite time"));
        }
        return Ok(t);
    }
    if a.get("t").is_some() && a.get("at-time").is_some() {
        return Err(InkError::msg("--at-time and --t both set the moment; pass only one"));
    }
    if let Some(raw) = a.get("at-time") {
        if raw.is_empty() || raw == "true" {
            return Err(InkError::msg("--at-time expects a moment, a finite number of seconds"));
        }
        let t = match raw.parse::<f64>() {
            Ok(v) => v,
            Err(_) => ink::lang::command::option_number(raw, ink::lang::Quantity::Time, "--at-time", raw)?,
        };
        if !t.is_finite() {
            return Err(InkError::msg(format!("--at-time expects a moment, a finite number of seconds, got '{raw}'")));
        }
        return Ok(t);
    }
    a.moment()
}

pub(crate) fn scope_fields(out: &mut J, s: &Session) {
    let spans = |derived: bool| -> serde_json::Map<String, J> {
        s.ctx
            .p_spans
            .iter()
            .filter(|p| p.derived == derived && !ink::lang::unnamed_range(&s.doc.params[p.k as usize].name))
            .map(|p| (s.doc.params[p.k as usize].name.clone(), bounds(p.span.0, p.span.1)))
            .collect()
    };
    let (spans, solved) = (spans(false), spans(true));
    if !s.doc.texts.is_empty() {
        out["texts"] = J::Object(s.doc.texts.iter().map(|p| (p.name.clone(), json!(p.value))).collect());
    }
    if !solved.is_empty() {
        out["solved_over_ranges"] = J::Object(solved);
    }
    let dropped = s.doc.params.iter().enumerate().any(|(k, p)| p.tol.is_some() && s.ctx.p_spans.get(k as u32).is_none());
    if !spans.is_empty() || dropped {
        out["param_spans"] = J::Object(spans);
        if dropped {
            out["tolerances_dropped"] = json!(true);
        }
    }
}

pub trait CliView {
    /// The targets `a` asks of that can be read at this pose. The answer says why each other one is not available.
    fn items(&mut self, a: &Args) -> Result<Vec<Item>, InkError>;
    /// Those of `items` that can be read. An error where none can: there is nothing to answer.
    fn readable(&mut self, a: &Args, items: Vec<Item>) -> Result<Vec<Item>, InkError>;
    fn file(&self) -> String;
    fn stem(&self) -> String;
    fn value_at(&self, v: &Value, p: V3) -> J;
    fn describe(&self, v: &Value) -> J;
    fn frame_json(&self, xf: &Xf) -> J;
    fn kind_json(&self, k: &ink::lang::Kind) -> J;
    fn colors(&self, item: &Item, verts: &[V3], k: usize) -> Vec<[f32; 3]>;
}

/// The names of what `f` reads that has no value here, where it is worked out only when asked for.
fn unmeasured(s: &Session, f: ink::graph::NodeId) -> Option<J> {
    let doc = &s.doc;
    let ks: Vec<usize> = doc.unmeasured(&[f]).into_iter().filter(|&k| s.ctx.params[k].is_nan()).collect();
    (!ks.is_empty()).then(|| json!({"derived": ks.iter().map(|&k| &doc.params[k].name).collect::<Vec<_>>()}))
}

pub(crate) fn none_yet(s: &Session, f: ink::graph::NodeId) -> bool {
    unmeasured(s, f).is_some()
}

impl CliView for Session {
    fn items(&mut self, a: &Args) -> Result<Vec<Item>, InkError> {
        let items = ink::lang::command::items(self, a)?;
        self.readable(a, items)
    }

    fn readable(&mut self, a: &Args, items: Vec<Item>) -> Result<Vec<Item>, InkError> {
        let none = items.is_empty();
        let open = self.available(items, |it| attrs_asked(a, &it.attrs));
        match self.refused.first() {
            Some((who, e)) if open.is_empty() && !none => Err(ink::lang::not_available(who, e)),
            _ => Ok(open),
        }
    }

    fn file(&self) -> String {
        self.path.as_ref().map_or(String::new(), |p| p.to_string_lossy().into_owned())
    }

    fn stem(&self) -> String {
        Path::new(&self.file()).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or("model".into())
    }

    fn value_at(&self, v: &Value, p: V3) -> J {
        match v {
            Value::Field(f, _) => match self.doc.g.as_const(*f) {
                Some(c) => n(c),
                None if let Some(j) = unmeasured(self, *f) => j,
                None => n(ink::eval::eval_point(&Tape::new(&self.doc.g, *f), &self.ctx, p)),
            },
            Value::Str(s) => json!(s),
            Value::Vec(items) => J::Array(items.iter().map(|i| self.value_at(i, p)).collect()),
            Value::Data(d) => d.value().clone(),
            Value::Fn(_) => json!("function"),
            Value::Frame(xf, _) => self.frame_json(xf),
            Value::Point(at) => json!({"point": at.map(|e| n(self.doc.scalar(e, &self.ctx)))}),
            Value::Print(..) => json!({"region": "bounded for empty"}),
            Value::Relation(r) => json!({"relation": r.kind}),
        }
    }

    fn frame_json(&self, xf: &Xf) -> J {
        let v = |e: ink::graph::NodeId| n(self.doc.scalar(e, &self.ctx));
        let axis = |j: usize| json!([v(xf.r[0][j]), v(xf.r[1][j]), v(xf.r[2][j])]);
        json!({"origin": xf.t.map(v), "x": axis(0), "y": axis(1), "z": axis(2)})
    }

    fn describe(&self, v: &Value) -> J {
        match v {
            Value::Field(f, _) => match self.doc.g.as_const(*f) {
                Some(c) => n(c),
                None if let Some(j) = unmeasured(self, *f) => j,
                None if self.refusal(&[*f]).is_some() => J::Null,
                None if !self.doc.g.depends_on(*f, |x| matches!(x, ink::graph::Var::X | ink::graph::Var::Y | ink::graph::Var::Z)) => n(self.doc.scalar(*f, &self.ctx)),
                None => json!({"field": {"nodes": self.doc.g.reachable(&[*f]).len()}}),
            },
            Value::Str(s) => json!(s),
            Value::Vec(items) => J::Array(items.iter().map(|i| self.describe(i)).collect()),
            Value::Data(d) => json!({"data": d.value()}),
            Value::Fn(_) => json!("function"),
            Value::Frame(xf, _) => json!({"frame": self.frame_json(xf)}),
            Value::Point(at) => json!({"point": at.map(|e| n(self.doc.scalar(e, &self.ctx)))}),
            Value::Print(..) => json!({"region": "bounded for empty"}),
            Value::Relation(r) => json!({"relation": r.kind}),
        }
    }

    fn kind_json(&self, k: &ink::lang::Kind) -> J {
        let data: serde_json::Map<String, J> = k.data.iter().map(|(n, v)| (n.clone(), self.describe(v))).collect();
        let mut j = json!({"kind": k.name, "data": data, "claims": k.claims});
        if let Some(what) = &k.skipped {
            j["skipped"] = json!(what);
        }
        if !k.clauses.is_empty() {
            j["clauses"] = k.clauses.iter().map(|c| json!({"head": c.head, "package": c.package})).collect();
        }
        j
    }

    fn colors(&self, item: &Item, verts: &[V3], k: usize) -> Vec<[f32; 3]> {
        use ink::lang::look::{Look, PALETTE};
        let rgb = Look::of(&item.attrs).color.map_or([None; 3], |c| c.map(Some));
        paint(self, rgb, PALETTE[k % PALETTE.len()], verts)
    }
}

pub fn paint<const N: usize>(s: &Session, fields: [Option<ink::graph::NodeId>; N], default: [f32; N], verts: &[V3]) -> Vec<[f32; N]> {
    let mut out = vec![default; verts.len()];
    // The channels read at once (Tape::many): they share most of what they read.
    let mut read: Vec<(usize, Tape)> = Vec::new();
    for (j, f) in fields.into_iter().enumerate() {
        let Some(f) = f else { continue };
        match s.doc.g.as_const(f) {
            Some(c) => out.iter_mut().for_each(|o| o[j] = c.clamp(0.0, 1.0) as f32),
            None if !s.doc.g.depends_on_spatial(f) => {
                let c = s.doc.scalar(f, &s.ctx).clamp(0.0, 1.0) as f32;
                out.iter_mut().for_each(|o| o[j] = c);
            }
            None => read.push((j, Tape::new(&s.doc.g, f))),
        }
    }
    if !read.is_empty() && !verts.is_empty() {
        let many = std::sync::Arc::new(Tape::many(&read.iter().map(|r| &r.1).collect::<Vec<_>>()));
        let vals = if many.len() >= 128 && verts.len() >= 256 {
            let (mut lo, mut hi) = (verts[0], verts[0]);
            for p in verts {
                for a in 0..3 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
            let ext = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(hi[2] - lo[2]);
            let block = (ext / 16.0).max(1e-3);
            ink::octree::Local::new(&many, &s.ctx, lo, block).eval_many(verts)
        } else {
            eval_points_many_par(&many, &s.ctx, verts)
        };
        for (o, v) in out.iter_mut().zip(vals.chunks(read.len())) {
            read.iter().zip(v).for_each(|((j, _), v)| o[*j] = v.clamp(0.0, 1.0) as f32);
        }
    }
    out
}

pub fn union_bounds(bs: &[(V3, V3, f64)]) -> Option<(V3, V3)> {
    bs.iter().map(|&(lo, hi, _)| (lo, hi)).reduce(ink::v3::box_union)
}

#[test]
fn only_a_load_listing_or_load_pose_render_can_defer_a_wires_motion() {
    let file = std::env::temp_dir().join(format!("ink-wire-{}.ink", std::process::id()));
    std::fs::write(
        &file,
        r#"(import "std")
        (t-span 0 1s)
        (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly root
          (instance a socket (at (rot-y 90)))
          (instance b socket (at (rot-y -90) (move (+ 100 (* 8 (/ t 1s))) 0 0)))
          (wiring loom (clearance 0.1) (wire lead a/p b/p (fep-wire 24) (length 130))))"#,
    )
    .unwrap();
    let args = |cmd: &str, more: &[&str]| Args::parse(&[cmd, &file.to_string_lossy()].iter().chain(more).map(|s| s.to_string()).collect::<Vec<_>>());
    let deferred = |a: Args| {
        let mut s = session(registry(), &a).unwrap();
        let wire = s.doc.items("root/loom/lead").unwrap()[0].shape;
        s.refused_over_motion(&[wire]).is_some()
    };
    let listing = args("check", &["--load"]);
    let answer = dispatch(registry(), &listing).unwrap();
    assert_eq!(answer["wire_motion"]["wires"], json!(["root/loom/lead"]));
    assert!(deferred(listing));
    let picture = args("render", &["--load-pose"]);
    let mut s = session(registry(), &picture).unwrap();
    let items = s.items(&picture).unwrap();
    assert!(plan_meshes(&mut s, &picture, &items, &SEEN).unwrap().playback.times.is_empty());
    assert!(deferred(picture));
    for time in ["--t", "--at-time"] {
        let err = session(registry(), &args("render", &["--load-pose", time, "1"])).err().unwrap();
        assert!(err.message.contains("--load-pose"), "{err}");
    }
    for &(cmd, ..) in COMMANDS {
        if !no_file(registry(), cmd) {
            assert!(!deferred(args(cmd, &[])), "{cmd}");
        }
    }
    assert!(!deferred(args("check", &["--load", "--t", "1"])));
    // It loads with a wire that is too short to lie, and says so.
    assert!(answer["wires_not_laid"].is_null());
    std::fs::write(&file, std::fs::read_to_string(&file).unwrap().replace("(length 130)", "(length 90)")).unwrap();
    let short = dispatch(registry(), &args("check", &["--load"])).unwrap();
    assert_eq!(
        short["wires_not_laid"],
        json!({"note": "Ink could not lay all of 1 wire: root/loom/lead. These results cover no more than the pieces it laid. Run `ink require FILE --name 'wiring:*/laid/*'` to see why.", "wires": ["root/loom/lead"]})
    );
    std::fs::remove_file(file).unwrap();
}
