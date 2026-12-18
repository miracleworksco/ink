use super::*;

impl Doc {
    pub(super) fn bolt_pattern(&mut self, c: &Sexp, parts: &[Sexp]) -> R<()> {
        let usage = "usage: (bolt-pattern NAME FRAMES-OR-STACK (bolt BOLT [CFRAME]) [(nut NUT [GRIP [PITCH]] [CFRAME])] [(nylock [MARGIN])] [(contact [TARGET] ZONE)])";
        if parts.len() < 4 {
            return Err(self.err_hint(c, "bad bolt-pattern", Some(usage.into())));
        }
        let prefix = self.name_of(&parts[1])?;
        if prefix.contains('/') {
            return Err(self.err(&parts[1], format!("bolt-pattern prefix '{prefix}' cannot contain '/'")));
        }

        // Evaluate FRAMES-OR-STACK, capturing any frame-of reads for dependency tracking.
        self.building.as_mut().unwrap().read.clear();
        let spec_val = self.eval(&parts[2], &mut self.arg_env())?;
        let reads = std::mem::take(&mut self.building.as_mut().unwrap().read);
        let Value::Vec(items) = spec_val else {
            return Err(self.err_hint(&parts[2], format!("bolt-pattern expects a list of frames or a fastener-stack, got a {}", spec_val.kind()), Some(usage.into())));
        };
        let is_stack = items.len() == 5 && matches!(&items[0], Value::Vec(_)) && matches!(&items[1], Value::Field(..)) && matches!(&items[3], Value::Field(..));
        let (frame_vals, mut default_grip, mut default_pitch) = if is_stack {
            let Value::Vec(fs) = &items[0] else { unreachable!() };
            let mut g = items[1].clone();
            self.fits(&mut g, &parts[2], Quantity::Length, "fastener-stack grip")?;
            let g_node = self.as_field(g, &parts[2])?;
            let mut p = items[3].clone();
            self.fits(&mut p, &parts[2], Quantity::Length, "fastener-stack pitch")?;
            let p_node = self.as_field(p, &parts[2])?;
            (fs.as_ref(), Some(g_node), Some(p_node))
        } else {
            (items.as_ref(), None, None)
        };
        let mut frames: Vec<(Xf, Arc<[(usize, String)]>)> = Vec::with_capacity(frame_vals.len());
        for v in frame_vals {
            match v {
                Value::Frame(f, on) => {
                    self.check_xf_no_spatial(f, &parts[2], "bolt-pattern frames cannot depend on x, y or z")?;
                    frames.push((*f, on.clone()));
                }
                other => {
                    return Err(self.err_hint(&parts[2], format!("bolt-pattern frames must be frames, not a {}", other.kind()), Some(usage.into())));
                }
            }
        }

        let resolve_cframe = |me: &mut Self, child: &str, explicit: Option<&Sexp>| -> R<(Xf, Option<String>)> {
            let fs = me.frames_of(child);
            let chosen = match explicit {
                Some(e) => {
                    let n = me.name_of(e)?;
                    let Some((_, f)) = fs.iter().find(|(m, _)| *m == n) else {
                        return Err(me.err(e, Self::no_frame(child, &n, &fs)));
                    };
                    Some((n, *f))
                }
                None => fs.iter().find(|(m, _)| m == "seat").map(|(n, f)| (n.clone(), *f)),
            };
            let Some((n, f)) = chosen else { return Ok((me.identity(), None)) };
            let inv = me.inverse(&f);
            let flip = me.flip_x180();
            Ok((me.compose(&inv, &flip), Some(n)))
        };
        let is_cframe_sym = |me: &Self, e: &Sexp, child: &str| -> bool {
            let Some(sym) = e.sym() else { return false };
            me.frames_of(child).iter().any(|(m, _)| m == sym) && me.arg_env().iter().all(|(k, _)| k != sym) && me.def(sym).is_none() && me.param_index(sym).is_none()
        };
        let eval_len = |me: &mut Self, e: &Sexp, what: &str| -> R<NodeId> {
            let mut v = me.eval(e, &mut me.arg_env())?;
            me.fits(&mut v, e, Quantity::Length, what)?;
            let f = me.as_field(v, e)?;
            if me.g.depends_on_spatial(f) {
                return Err(me.err(e, format!("{what} cannot depend on x, y or z")));
            }
            Ok(f)
        };

        enum ContactSpec {
            NutBolt(NodeId),
            BoltTarget(String, NodeId),
        }
        let mut bolt_spec: Option<(String, Xf, Option<String>)> = None;
        // The nut, its frames, grip, and pitch: written in its clause (true) or the stack's.
        let mut nut_spec: Option<(String, Xf, Option<String>, NodeId, Option<NodeId>, bool)> = None;
        let mut nylock_margin: Option<(NodeId, Sexp)> = None;
        let mut contact_spec: Option<ContactSpec> = None;

        let subclauses = self.expand_for(&parts[3..])?;
        for sc in &subclauses {
            let sp = sc.list().ok_or_else(|| self.err_hint(sc, "bad bolt-pattern clause", Some(usage.into())))?;
            match sp.first().and_then(|h| h.sym()) {
                Some("bolt") if bolt_spec.is_none() => {
                    let (child_e, cf_e) = match &sp[1..] {
                        [ch] => (ch, None),
                        [ch, cf] => (ch, Some(cf)),
                        _ => return Err(self.err_hint(sc, "usage: (bolt CHILD [CFRAME])", Some(usage.into()))),
                    };
                    let child = self.resolve_child(child_e, &format!("{prefix}-bolt-0"), Vec::new())?;
                    let (below, met) = resolve_cframe(self, &child, cf_e)?;
                    bolt_spec = Some((child, below, met));
                }
                Some("nut") if nut_spec.is_none() => {
                    let Some((child_e, rest)) = sp[1..].split_first() else {
                        return Err(self.err_hint(sc, "usage: (nut CHILD [GRIP [PITCH]] [CFRAME])", Some(usage.into())));
                    };
                    let child = self.resolve_child(child_e, &format!("{prefix}-nut-0"), Vec::new())?;
                    let (grip, pitch, cf_e, written) = match rest {
                        [] => {
                            let Some(g) = default_grip.take() else {
                                return Err(self.err_hint(sc, "(nut ...) needs GRIP unless bolt-pattern is given a (fastener-stack ...)", Some(usage.into())));
                            };
                            (g, default_pitch.take(), None, false)
                        }
                        [a] if default_grip.is_some() && is_cframe_sym(self, a, &child) => (default_grip.take().unwrap(), default_pitch.take(), Some(a), false),
                        [a] => (eval_len(self, a, "nut grip")?, default_pitch.take(), None, false),
                        [a, b] if is_cframe_sym(self, b, &child) => (eval_len(self, a, "nut grip")?, default_pitch.take(), Some(b), false),
                        [a, b] => (eval_len(self, a, "nut grip")?, Some(eval_len(self, b, "thread pitch")?), None, true),
                        [a, b, cf] => (eval_len(self, a, "nut grip")?, Some(eval_len(self, b, "thread pitch")?), Some(cf), true),
                        _ => return Err(self.err_hint(sc, "usage: (nut CHILD [GRIP [PITCH]] [CFRAME])", Some(usage.into()))),
                    };
                    let (below, met) = resolve_cframe(self, &child, cf_e)?;
                    nut_spec = Some((child, below, met, grip, pitch, written));
                }
                Some("nylock") if nylock_margin.is_none() && !matches!(contact_spec, Some(ContactSpec::NutBolt(_))) => {
                    let m = match &sp[1..] {
                        [] => self.g.constant(0.1),
                        [m] => eval_len(self, m, "nylock margin")?,
                        _ => return Err(self.err_hint(sc, "usage: (nylock [MARGIN])", Some(usage.into()))),
                    };
                    nylock_margin = Some((m, sc.clone()));
                }
                Some("contact") if contact_spec.is_none() => match &sp[1..] {
                    [zone] if nylock_margin.is_none() => {
                        let z = self.field(zone, &mut self.arg_env())?;
                        contact_spec = Some(ContactSpec::NutBolt(z));
                    }
                    [target, zone] => {
                        let target_path = self.name_of(target)?;
                        let asm = &self.building.as_ref().unwrap().asm;
                        self.check_contact_path(asm, &target_path).map_err(|m| self.err_hint(target, m, Some(usage.into())))?;
                        let z = self.field(zone, &mut self.arg_env())?;
                        contact_spec = Some(ContactSpec::BoltTarget(target_path, z));
                    }
                    _ => return Err(self.err_hint(sc, "usage: (contact ZONE) or (contact TARGET ZONE)", Some(usage.into()))),
                },
                _ => return Err(self.err_hint(sc, "bad or duplicate bolt-pattern clause", Some(usage.into()))),
            }
        }

        let Some((bolt_child, bolt_below, bolt_met)) = bolt_spec else {
            return Err(self.err_hint(c, "bolt-pattern requires a (bolt CHILD [CFRAME]) clause", Some(usage.into())));
        };
        if nylock_margin.is_some() && nut_spec.is_none() {
            return Err(self.err_hint(c, "(nylock ...) in bolt-pattern requires a (nut ...) clause", Some(usage.into())));
        }
        if matches!(contact_spec, Some(ContactSpec::NutBolt(_))) && nut_spec.is_none() {
            return Err(self.err_hint(c, "(contact ZONE) without TARGET requires a (nut ...) clause", Some(usage.into())));
        }

        // A pitch not written in (nut ...) is the catalog's: a nut and bolt on one thread, in phase.
        if let Some((nut_child, .., pitch, false)) = &mut nut_spec {
            let (np, bp) = (self.catalog_pitch(nut_child), self.catalog_pitch(&bolt_child));
            let say = |p: f64| format!("{} mm", (p * 1e6).round() / 1e6);
            if let (Some(n), Some(b)) = (np, bp)
                && (n - b).abs() > 1e-6
            {
                return Err(self.err_hint(
                    c,
                    format!("'{bolt_child}' has a {} thread pitch and '{nut_child}' {}: they do not mate", say(b), say(n)),
                    Some("use a nut of the bolt's thread".into()),
                ));
            }
            match (np.or(bp), *pitch) {
                (Some(p), Some(s)) if self.g.as_const(s).is_some_and(|s| (s - p).abs() > 1e-6) => {
                    let s = self.g.as_const(s).unwrap();
                    return Err(self.err_hint(
                        &parts[2],
                        format!("the fastener-stack's thread pitch is {} (#10-32 unless given) but its fasteners' is {}", say(s), say(p)),
                        Some("give fastener-stack the fasteners' pitch: (fastener-stack frames grip hole-r PITCH)".into()),
                    ));
                }
                (Some(p), None) => *pitch = Some(self.g.constant(p)),
                _ => {}
            }
        }

        // Resolve nylock contact zone (explicit (nylock ...) or automatic when nut body tags `nylon-insert`).
        let mut auto_nut_zone: Option<NodeId> = None;
        if let Some((nut_child, ..)) = &nut_spec {
            if let Some((margin, at_sexp)) = nylock_margin {
                let Some(insert) = self.find_nylon_insert(nut_child) else {
                    return Err(self.err_hint(&at_sexp, format!("'{nut_child}' has no `nylon-insert` tag; use (contact ZONE) for a custom contact zone"), Some(usage.into())));
                };
                auto_nut_zone = Some(self.g.sub(insert, margin));
            } else if !matches!(contact_spec, Some(ContactSpec::NutBolt(_)))
                && let Some(insert) = self.find_nylon_insert(nut_child)
            {
                let margin = self.g.constant(0.1);
                auto_nut_zone = Some(self.g.sub(insert, margin));
            }
        }

        let flip = self.flip_x180();
        // Precompute the local along-thread transform once (shared across all holes in this pattern).
        let nut_along = if let Some((_, _, _, grip, pitch, _)) = &nut_spec {
            let mut shift = self.identity();
            shift.t[2] = *grip;
            let along = match pitch {
                Some(p) if self.g.as_const(*p) != Some(0.0) => {
                    let c360 = self.g.constant(360.0);
                    let turns = self.g.frame_bin(BinOp::Div, *grip, *p);
                    let deg = self.g.frame_bin(BinOp::Mul, c360, turns);
                    let (z, o) = (self.g.constant(0.0), self.g.constant(1.0));
                    let spin = self.rotation([z, z, o], deg, c)?;
                    self.compose(&spin, &shift)
                }
                _ => shift,
            };
            Some(self.compose(&along, &flip))
        } else {
            None
        };

        for (i, (xf, on)) in frames.into_iter().enumerate() {
            let bname = format!("{prefix}-bolt-{i}");
            if self.building.as_ref().unwrap().asm.instances.iter().any(|inst| inst.name == bname) {
                return Err(self.err(&parts[1], format!("instance name '{bname}' is duplicated")));
            }
            let rests = self.instance_rests(&bname, &on);
            let bolt_at = self.compose(&bolt_below, &xf);
            {
                let b = self.building.as_mut().unwrap();
                b.later.retain(|l| *l != bname);
                b.asm.instances.push(Instance {
                    name: bname.clone(),
                    child: bolt_child.clone(),
                    at: bolt_at,
                    joint: None,
                    on: rests,
                    reads: reads.clone(),
                    met: bolt_met.clone(),
                    facts: Vec::new(),
                });
            }

            if let (Some((nut_child, nut_below, nut_met, ..)), Some(along_flip)) = (&nut_spec, &nut_along) {
                let nname = format!("{prefix}-nut-{i}");
                if self.building.as_ref().unwrap().asm.instances.iter().any(|inst| inst.name == nname) {
                    return Err(self.err(&parts[1], format!("instance name '{nname}' is duplicated")));
                }
                // nut_anchor = compose(along_flip, xf) == (at (along-thread grip pitch) (rot-x 180) xf)
                let nut_anchor = self.compose(along_flip, &xf);
                let nut_at = self.compose(nut_below, &nut_anchor);
                let rests = self.instance_rests(&nname, &on);
                let b = self.building.as_mut().unwrap();
                b.later.retain(|l| *l != nname);
                b.asm.instances.push(Instance {
                    name: nname.clone(),
                    child: nut_child.clone(),
                    at: nut_at,
                    joint: None,
                    on: rests,
                    reads: reads.clone(),
                    met: nut_met.clone(),
                    facts: Vec::new(),
                });

                if let Some(zone_node) = match &contact_spec {
                    Some(ContactSpec::NutBolt(z)) => Some(*z),
                    _ => auto_nut_zone,
                } {
                    b.asm.relations.push(Relation { a: nname, b: bname.clone(), zone: Some(Zone { a: zone_node, b: None }), kind: None });
                }
            }

            if let Some(ContactSpec::BoltTarget(target, z)) = &contact_spec {
                self.building.as_mut().unwrap().asm.relations.push(Relation { a: bname, b: target.clone(), zone: Some(Zone { a: *z, b: None }), kind: None });
            }
        }
        Ok(())
    }

    /// The body a fastener clause places: CHILD, or the one body its assembly holds unmoved (a catalog part's root).
    fn lone_body(&mut self, child: &str) -> Option<&Body> {
        let id = self.identity();
        let name = match self.assembly(child) {
            Some(a) if a.instances.len() == 1 && a.instances[0].at == id => a.instances[0].child.clone(),
            _ => child.to_string(),
        };
        self.body(&name)
    }

    /// A catalog fastener's thread pitch, mm: its record's dimensions "pitch" (ASME) or "p" (ISO).
    fn catalog_pitch(&mut self, child: &str) -> Option<f64> {
        let scope = self.lone_body(child)?.scope;
        let dims = self.record_of(scope)?.get("dimensions")?;
        ["pitch", "p"].iter().find_map(|k| dims.get(*k)?.as_f64()).filter(|p| p.is_finite() && *p > 0.0)
    }

    fn find_nylon_insert(&mut self, child: &str) -> Option<NodeId> {
        let shape = self.lone_body(child)?.shape;
        let pieces = self.named_in(shape, "nylon-insert");
        if pieces.is_empty() { None } else { Some(self.reduce(BinOp::Min, &pieces)) }
    }
}
