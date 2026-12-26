use super::*;
use ink_core::exact::{Exact, Ratio};

/// What a body or assembly draws reads (`Doc::drawing_reads`): the params its shapes, paints and
/// placements read, and those its joint drives read.
pub type Drawing = (HashSet<usize>, HashSet<usize>);

impl Doc {
    pub fn exact_value(&self, f: NodeId, params: &[f64]) -> Option<Ratio> {
        self.exact_value_at(f, params, &[], None)
    }

    /// `exact_value` at a point of a range: each of the params `floats` is the float it holds there, a point of
    /// its range in its own right, where the others are the decimals they were written as, and so is the moment `t`.
    pub(crate) fn exact_value_at(&self, f: NodeId, params: &[f64], floats: &[u32], t: Option<f64>) -> Option<Ratio> {
        self.exact_nodes(&self.g.reachable(&[f]), params, floats, t.and_then(|t| self.written_t(t)), |n| self.g.stands_for(n), |_| false).get(&f).copied()
    }

    /// The moment `t` as it was written: an end of the file's motion is what its formula comes to, 1/3 s, and any other the
    /// decimal its float shows.
    pub(crate) fn written_t(&self, t: f64) -> Option<Ratio> {
        self.t_ends.iter().find(|e| e.0 == t.to_bits()).map_or_else(|| Ratio::shown(t), |e| e.1)
    }

    /// The number param `k` was given where it holds `x`: the decimal written, wherever it was, in the file, a
    /// `--param`, a unit's or a tolerance's; else the one `x` shows, which is what an app's box or slider said.
    pub(crate) fn written(&self, k: usize, x: f64) -> Option<Ratio> {
        let noted = self.param_exact.get(&k).and_then(|w| w.iter().find(|(b, _)| *b == x.to_bits())).map(|w| w.1);
        // The file's own value no fraction carries, (* 1e16 (sqrt 2)), is no decimal anyone wrote.
        noted.or_else(|| Ratio::shown(x).filter(|_| self.params[k].default.to_bits() != x.to_bits() && !self.param_rough.contains(&k)))
    }

    /// The constant `n` as written, params and all.
    pub(crate) fn as_real(&self, n: NodeId, params: &[f64]) -> Option<Exact> {
        self.g.stands_for(n).or_else(|| self.exact_value(n, params).map(Exact::of)).filter(|e| e.band.lo.is_finite() && e.band.hi.is_finite())
    }

    /// The ends of the range `span` of param `k` as written: its tolerance's about the value `at`, else each end's.
    pub(crate) fn written_ends(&self, k: usize, at: f64, span: (f64, f64)) -> Option<(Ratio, Ratio)> {
        if self.params[k].band(at) == Some(span)
            && let Some(&(lo, hi)) = self.tol_exact.get(&k)
        {
            let at = self.written(k, at)?;
            return Some((at.plus(lo)?, at.plus(hi)?));
        }
        Some((self.written(k, span.0)?, self.written(k, span.1)?))
    }

    /// Fold fixed arithmetic before either ranged proof reads it. Keep each
    /// fraction intact until it meets a varying or non-rational operation. (A constant beside t is its float here:
    /// bounded about its decimal it no longer cancels, and a proof far from its limit is lost.)
    pub(crate) fn ranged_value(&mut self, f: NodeId, ctx: &Ctx) -> NodeId {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let nodes = self.g.reachable(&[f]);
        let fixed = self.exact_nodes(&nodes, &ctx.params, &[], None, |n| self.g.real_value(n), |k| ctx.p_spans.get(k).is_some());
        let mut replacements = HashMap::new();
        for n in nodes {
            let Some(&r) = fixed.get(&n) else { continue };
            let band = r.band();
            if band.lo == band.hi && self.g.as_const(n) == Some(band.lo) {
                continue;
            }
            let mut id = DefaultHasher::new();
            ("value fraction", r.n, r.d).hash(&mut id);
            replacements.insert(n, self.g.within(band.lo, band.hi, r.n as f64 / r.d as f64, id.finish()));
        }
        if replacements.is_empty() { f } else { self.g.replace_equal(f, &replacements) }
    }

    /// The value as written of each of `nodes` that a fraction carries, those that read what is `ranged` left out.
    pub(crate) fn exact_nodes(
        &self,
        nodes: &[NodeId],
        params: &[f64],
        floats: &[u32],
        t: Option<Ratio>,
        constant: impl Fn(NodeId) -> Option<Exact>,
        ranged: impl Fn(u32) -> bool,
    ) -> HashMap<NodeId, Ratio> {
        use crate::graph::Node;
        let mut at: HashMap<NodeId, Ratio> = HashMap::new();
        for &n in nodes {
            let get = |m: NodeId| at.get(&m).copied();
            let r = match self.g.nodes[n as usize] {
                Node::Const(_) => constant(n).and_then(|e| e.ratio),
                Node::Var(Var::Param(k)) if ranged(k) => None,
                Node::Var(Var::Param(k)) if floats.contains(&k) => params.get(k as usize).copied().and_then(Ratio::of_f64),
                Node::Var(Var::Param(k)) if !self.solved_params.contains(&(k as usize)) => params.get(k as usize).and_then(|&x| self.written(k as usize, x)),
                Node::Var(Var::T) => t,
                Node::Tag(_, a) | Node::Real(a) | Node::Deriv(a, ..) => get(a),
                Node::Un(op, a) => get(a).and_then(|a| a.un(op)),
                Node::Bin(op, a, b) => get(a).zip(get(b)).and_then(|(a, b)| a.bin(op, b)),
                Node::Select(c, a, b) => get(c).and_then(|c| if c.n < 0 { get(a) } else { get(b) }),
                _ => None,
            };
            if let Some(r) = r {
                at.insert(n, r);
            }
        }
        at
    }

    pub fn params_read(&self, nodes: &[NodeId]) -> Vec<usize> {
        let known = self.params_of.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(nodes).cloned();
        if let Some(ks) = known {
            return ks;
        }
        let ks: Vec<usize> = self
            .g
            .reachable(nodes)
            .into_iter()
            .filter_map(|n| match self.g.nodes[n as usize] {
                crate::graph::Node::Var(Var::Param(k)) => Some(k as usize),
                _ => None,
            })
            .collect();
        self.params_of.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(nodes.to_vec(), ks.clone());
        ks
    }

    pub fn written_params(&self) -> impl Iterator<Item = (usize, &Param)> {
        self.params.iter().enumerate().filter(|(k, _)| !self.allowances.iter().any(|a| a.0 == *k))
    }

    pub(crate) fn allowed(&mut self, f: NodeId, width: f64, what: &str) -> NodeId {
        let from = self.allowance_next.get(what).copied().unwrap_or(0);
        let (i, name) = (from..).map(|i| (i, format!("{what} {i}"))).find(|(_, n)| !self.params.iter().any(|p| p.name == *n)).expect("a free name");
        self.allowance_next.insert(what.to_string(), i + 1);
        let k = self.add_param(Param { name, default: 0.0, tol: None });
        self.allowances.push((k, width));
        let u = self.g.var(Var::Param(k as u32));
        self.g.add(f, u)
    }

    pub fn add_param(&mut self, p: Param) -> usize {
        let k = self.params.len();
        self.g.name_param(k as u32, &p.name);
        self.params.push(p);
        k
    }

    pub fn covers_t(&self, t: f64, motion: Option<(f64, f64)>) -> Result<(), InkError> {
        let (lo, hi) = motion.unwrap_or((t, t));
        let Some(((a, b), site)) = self.load_t.iter().find(|((a, b), _)| !(*a <= lo && hi <= *b)) else { return Ok(()) };
        let asked = if lo == hi { format!("t = {t}") } else { format!("the motion {lo} to {hi}") };
        Err(InkError {
            hint: Some("state the motion, (t-span A B), before what is bounded at load, covering every moment asked".into()),
            ..InkError::msg(format!("{asked} is beyond t in [{a}, {b}], the moments a box found at load at {site} holds over"))
        })
    }

    pub fn covered(&self, k: usize) -> Option<((f64, f64), &str)> {
        self.covered.iter().find(|c| c.0 == k).map(|c| (c.1, c.2.as_str()))
    }

    pub fn materialized(&self, k: usize) -> Option<String> {
        self.materialized.borrow().get(&k).cloned()
    }

    /// How a viewer shows each number param changed, by index (`Live`), with the site that
    /// decided a `Rebuild` or a `Solved`, whichever body or assembly it shows.
    pub fn live(&self) -> Vec<(Live, Option<String>)> {
        self.live_drawn(&self.drawing_reads())
    }

    /// `live`, given the file's `drawing_reads`.
    pub fn live_drawn(&self, drawings: &HashMap<String, Drawing>) -> Vec<(Live, Option<String>)> {
        self.live_over(&self.all_drawings(drawings), &[])
    }

    /// For a viewer replacing the bodies of [Doc::live_wires] with the
    /// numerical arcs at each pose. Only those bodies' load guards stop
    /// being reasons to rebuild. Other uses of each param still count.
    pub fn live_with_wires(&self, target: Option<&str>) -> Vec<(Live, Option<String>)> {
        let drawing = target.and_then(|name| self.drawing_of(name, &mut HashMap::new())).unwrap_or_else(|| self.all_drawings(&self.drawing_reads()));
        let guards: Vec<_> = self.placed_wires.iter().map(|group| group.guard).collect();
        self.live_over(&drawing, &self.solves_read(&guards))
    }

    fn all_drawings(&self, drawings: &HashMap<String, Drawing>) -> Drawing {
        let mut all = Drawing::default();
        for (drawn, drives) in drawings.values() {
            all.0.extend(drawn);
            all.1.extend(drives);
        }
        if self.bodies.is_empty() && self.assemblies.is_empty() {
            all.0.extend(self.cabled.borrow().iter());
            all.0.extend(self.param_reads(&self.defs.iter().filter_map(|(_, v)| if let Value::Field(f, _) = v { Some(*f) } else { None }).collect::<Vec<_>>()));
        }
        all
    }

    /// `live` for a viewer showing the body or assembly `target` alone: a param that moves only
    /// another's shapes, paints or placements changes nothing it shows. `None` when `target` is neither.
    pub fn live_in(&self, target: &str) -> Option<Vec<(Live, Option<String>)>> {
        self.drawing_of(target, &mut HashMap::new()).map(|d| self.live_over(&d, &[]))
    }

    /// Each body's and assembly's drawing, by name: the params its shapes, paints and placements
    /// read, then those its joint drives read, what it places included. One walk of each.
    pub fn drawing_reads(&self) -> HashMap<String, Drawing> {
        let mut drawings = HashMap::new();
        for name in self.bodies.iter().map(|b| &b.name).chain(self.assemblies.iter().map(|a| &a.name)) {
            self.drawing_of(name, &mut drawings);
        }
        drawings
    }

    fn drawing_of(&self, name: &str, done: &mut HashMap<String, Drawing>) -> Option<Drawing> {
        if let Some(d) = done.get(name) {
            return Some(d.clone());
        }
        let xf = |x: &Xf| x.r.iter().flatten().chain(&x.t).copied().collect::<Vec<_>>();
        let (mut drawn, mut drives, mut placed) = (Vec::new(), Vec::new(), Drawing::default());
        if let Some(b) = self.body(name) {
            drawn.push(b.shape);
            drawn.extend(look::Look::of(&b.attrs).channels().into_iter().flatten());
        } else {
            let a = self.assembly(name)?;
            done.insert(name.to_string(), Drawing::default());
            for i in &a.instances {
                match &i.joint {
                    // What a joint adds to its placement is its drive's alone: the rest is placed as written.
                    Some(jt) => {
                        drives.push(jt.drive);
                        drawn.extend(xf(&jt.below).into_iter().chain(xf(&jt.anchor)));
                    }
                    None => drawn.extend(xf(&i.at)),
                }
                if let Some((d, v)) = self.drawing_of(&i.child, done) {
                    placed.0.extend(d);
                    placed.1.extend(v);
                }
            }
        }
        placed.0.extend(self.param_reads(&drawn));
        // A cable laid out as the model loads holds numbers, not the params that move it.
        if !self.cabled.borrow().is_empty() && self.draws_cable(&drawn) {
            placed.0.extend(self.cabled.borrow().iter());
        }
        placed.1.extend(self.param_reads(&drives));
        done.insert(name.to_string(), placed.clone());
        Some(placed)
    }

    fn draws_cable(&self, roots: &[NodeId]) -> bool {
        !roots.is_empty()
            && self.g.reachable(roots).into_iter().any(|n| matches!(self.g.nodes[n as usize], crate::graph::Node::Tag(t, _) if self.g.tag_names[t as usize] == "routed-cable"))
    }

    /// Whether a viewer that sweeps this param needs a load that knows it (`Doc::load_drawing_swept`): it moves a
    /// routed cable, laid out here for the one value.
    pub fn moves_cable(&self, k: usize) -> bool {
        self.cabled.borrow().contains(&k)
    }

    fn param_reads(&self, roots: &[NodeId]) -> HashSet<usize> {
        use crate::graph::{Node, Var};
        if roots.is_empty() {
            return HashSet::new();
        }
        (self.g.reachable(roots).into_iter())
            .filter_map(|n| match self.g.nodes[n as usize] {
                Node::Var(Var::Param(k)) => Some(k as usize),
                _ => None,
            })
            .collect()
    }

    fn live_over(&self, (drawn, drives): &Drawing, replaced: &[usize]) -> Vec<(Live, Option<String>)> {
        let (providers, cabled) = (self.providers(), self.cabled.borrow());
        (0..self.params.len())
            .map(|k| {
                // What ink works out is no one's to set, whatever else reads it: a value given it is refused.
                let solved = (providers.owner(k).map(|p| format!("solved by '{}'", p.name()))).or_else(|| self.solved_params.contains(&k).then(|| "a solve sets it".to_string()));
                if let Some(why) = solved {
                    return (Live::Solved, Some(why));
                }
                let solve = || {
                    let (_, s) = self.solves.iter().enumerate().find(|(i, s)| s.reads.contains(&k) && !replaced.contains(i))?;
                    Some(self.ext.get(s.ext).map_or_else(|| "a solve reads it".to_string(), |e| format!("{}:{} ({} '{}')", e.file, e.line, e.head, e.name)))
                };
                let why = (self.materialized(k).filter(|_| !cabled.contains(&k)))
                    .or_else(|| self.covered(k).map(|(_, site)| site.to_string()))
                    .or_else(solve)
                    .or_else(|| self.set_at.get(&k).map(|(_, at)| format!("given by the import at {at}")))
                    .or_else(|| self.allowances.iter().any(|a| a.0 == k).then(|| "an allowance".to_string()));
                match why {
                    Some(why) => (Live::Rebuild, Some(why)),
                    None if drawn.contains(&k) => (Live::Sweep, None),
                    None if drives.contains(&k) => (Live::Pose, None),
                    None => (Live::Claims, None),
                }
            })
            .collect()
    }

    pub(super) fn load_value(&self, f: NodeId) -> Option<f64> {
        if motion::needs_speed(self, f) {
            return None;
        }
        let v = match self.g.as_const(f) {
            Some(v) => v,
            None if self.g.depends_on_spatial_or_t(f) => return None,
            None => {
                self.bake(&[f]);
                self.load_eval(f)
            }
        };
        self.g.note(v, crate::graph::wild(v));
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::Var;
    use ink_core::eval::eval_point;

    static CORE: Registry = Registry::new(&[]);

    struct Dir(PathBuf);

    impl Dir {
        fn new(tag: &str) -> Dir {
            let dir = std::env::temp_dir().join(format!("ink-live-{tag}-{}", std::process::id()));
            _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn load_in(dir: &Path, src: &str, overrides: &[(String, Given)]) -> R<Doc> {
        Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", dir, overrides)
    }

    fn given(k: &str, v: f64) -> Vec<(String, Given)> {
        vec![(k.to_string(), v.into())]
    }

    #[test]
    fn limits_bound_a_params_values() {
        let dir = Dir::new("limits");
        let load = |src: &str| load_in(&dir.0, src, &[]);
        let said = |e: InkError| format!("{} | {}", e.message, e.hint.unwrap_or_default());
        let d = load("(param wall 2mm (limits 1.2mm 4mm) (tol 0 0.1))").unwrap();
        let k = d.param_index("wall").unwrap();
        assert_eq!(d.param_limits.get(&k), Some(&(1.2, 4.0)));
        // Limits in another unit of the default's quantity are kept in its canonical unit.
        let d = load("(param reach 50mm (limits 1cm 0.1m))").unwrap();
        assert_eq!(d.param_limits.get(&d.param_index("reach").unwrap()), Some(&(10.0, 100.0)));
        assert!(load("(param wall 2mm)").unwrap().param_limits.is_empty());
        for (src, want) in [
            ("(param wall 2mm (limits 4mm 1.2mm))", "limits need lo < hi, got 4 >= 1.2"),
            ("(param wall 2mm (limits 2mm 2mm))", "limits need lo < hi"),
            ("(param wall 5mm (limits 1.2mm 4mm))", "default 5mm is beyond its (limits 1.2 4)"),
            ("(param wall 2mm (limits 1deg 4deg))", "limit"),
            ("(param spin 2 (limits 1deg 4deg))", "a limit of spin is an angle, but its default 2 is a bare number"),
            ("(param wall 2in (limits 1 3))", "give limit 1 a unit"),
            ("(param wall 2mm (limits 1mm))", "expected (limits lo hi)"),
            ("(param wall 2mm (limits 1mm 3mm) (limits 1mm 3mm))", "a number param takes (tol lo hi), (limits lo hi) and (cases v ...)"),
            ("(param wall 2mm (limits 1mm 3mm) (cases 2.5mm 5mm))", "a case of wall is 5, beyond its (limits 1 3)"),
        ] {
            let e = load(src).err().unwrap_or_else(|| panic!("{src} loads"));
            assert!(said(e.clone()).contains(want), "{src}: {}", said(e));
        }
        assert!(load("(param wall 2in (limits 1in 3in))").is_ok());
    }

    #[test]
    fn an_override_beyond_its_limits_is_refused_at_load_and_after() {
        let dir = Dir::new("override");
        let src = "(param wall 2mm (limits 1.2mm 4mm))\n(body b (shape (box 10 10 wall)))";
        let d = load_in(&dir.0, src, &[]).unwrap();
        assert!(d.ctx(&given("wall", 4.0), 0.0).is_ok());
        let e = d.ctx(&given("wall", 4.5), 0.0).unwrap_err();
        assert_eq!(e, "'wall' is (limits 1.2 4): a value of it lies in [1.2, 4], not 4.5");
        let e = load_in(&dir.0, src, &given("wall", 0.5)).err().unwrap();
        assert!(e.message.contains("'wall' is (limits 1.2 4)") && e.message.contains("not 0.5"), "{e:?}");
        assert!(load_in(&dir.0, src, &given("wall", 1.2)).is_ok());
        // An import gives its value: one beyond the limits is the importer's mistake, said at its import.
        std::fs::write(dir.0.join("part.ink"), src).unwrap();
        let e = load_in(&dir.0, "(import \"part.ink\" (wall 6mm))", &[]).err().unwrap();
        assert!(e.message.contains("'wall' is (limits 1.2 4)") && e.message.contains("not 6"), "{e:?}");
        assert!(load_in(&dir.0, "(import \"part.ink\" (wall 3mm))", &[]).is_ok());
    }

    #[test]
    fn a_given_range_has_both_ends_within_the_limits_at_load_and_when_ranged() {
        use crate::command::{Args, claim_scope, param_args};
        let dir = Dir::new("given-range");
        let src = "(param wall 2mm (limits 1.2mm 4mm))\n(body b (shape (box 10 10 wall)))";
        let args = |given: &str| Args { cmd: "require".into(), file: None, opts: HashMap::from([("param".to_string(), vec![given.to_string()])]), extra: Vec::new() };
        // As the CLI gives them: its words kept beside the number, a range valued at its middle.
        let load = |given: &str| load_in(&dir.0, src, &param_args(&args(given)).unwrap().values).map(|_| ()).map_err(|e| e.message);
        assert_eq!(load("wall=5").unwrap_err(), "'wall' is (limits 1.2 4): a value of it lies in [1.2, 4], not 5");
        assert_eq!(load("wall=0.5:4.5").unwrap_err(), "'wall' is (limits 1.2 4): a range of it lies in [1.2, 4], but 0.5:4.5 reaches 0.5 and 4.5");
        let inches = load("wall=0.1in:0.2in").unwrap_err();
        assert!(inches.starts_with("'wall' is (limits 1.2 4): a range of it lies in [1.2, 4], but 2.54") && inches.ends_with("reaches 5.08"), "{inches}");
        for within in ["wall=1.2:4", "wall=4:4", "wall=0.2cm:0.3cm", "wall=0.1in:0.15in"] {
            assert!(load(within).is_ok(), "{within}: {:?}", load(within).err());
        }
        // Proved over, a range is held to the limits of the param its name resolves to, however the view was loaded.
        let path = dir.0.join("m.ink");
        std::fs::write(&path, format!("(import \"std\")\n{src}")).unwrap();
        let v = crate::view::ModelView::load_in(&CORE, &path, &[], 0.0).unwrap();
        let e = claim_scope(&v, &args("wall=1:3")).err().unwrap();
        assert_eq!(e.message, "'wall' is (limits 1.2 4): a range of it lies in [1.2, 4], but 1:3 reaches 1");
        assert_eq!(claim_scope(&v, &args("wall=1.2:4")).unwrap().spans, [(v.doc.param_index("wall").unwrap(), (1.2, 4.0))]);
    }

    #[test]
    fn a_params_source_is_where_its_default_is_written() {
        let dir = Dir::new("source");
        let path = dir.0.join("m.ink");
        std::fs::write(&path, "(import \"std\")\n  (param wall 2mm (limits 1mm 4mm))\n(body b (shape (box 10 10 wall)))\n").unwrap();
        let d = Doc::load_file_in(&CORE, &path, &[]).unwrap();
        let at = &d.param_source[&d.param_index("wall").unwrap()];
        assert_eq!((at.file.canonicalize().unwrap(), at.line, at.col), (path.canonicalize().unwrap(), 2, 15));
    }

    /// A sweep puts `lo + (hi - lo) t` in a param's place and the moment in t's: done one after the other,
    /// the t just put in would be the moment's too.
    #[test]
    fn subst_replaces_every_variable_at_once() {
        let mut d = Doc::load_str_in(&CORE, "(param p 0)", "t", Path::new("."), &[]).unwrap();
        let (p, t) = (d.g.var(Var::Param(0)), d.g.var(Var::T));
        let sum = d.g.add(p, t);
        let three = d.g.constant(3.0);
        let swept = d.g.subst(sum, &[(Var::Param(0), t), (Var::T, three)]);
        let at = |d: &Doc, u: f64| eval_point(&ink_core::tape::Tape::new(&d.g, swept), &Ctx::new(u, vec![100.0]), [0.0; 3]);
        assert_eq!((at(&d, 0.25), at(&d, 2.0)), (3.25, 5.0));
    }

    #[test]
    fn a_drawing_loaded_with_a_value_reads_it_at_load() {
        let dir = Dir::new("drawing-given");
        let path = dir.0.join("row.ink");
        std::fs::write(&path, "(import \"std\")\n(param n 2)\n(body peg (shape (box 4 4 4)))\n(assembly root (for i (range n) (instance peg-$i peg (at (move (* 10 i) 0 0)))))\n")
            .unwrap();
        let pegs = |overrides: &[(String, Given)]| {
            let d = Doc::load_drawing_reads_given(&CORE, &path, &[], true, overrides).map_err(|(e, _)| e).unwrap();
            d.assembly("root").unwrap().instances.len()
        };
        assert_eq!((pegs(&[]), pegs(&given("n", 3.0))), (2, 3));
        let d = Doc::load_drawing_reads(&CORE, &path, &[], true).map_err(|(e, _)| e).unwrap();
        let (class, why) = &d.live()[d.param_index("n").unwrap()];
        assert_eq!(*class, Live::Rebuild);
        assert!(why.as_deref().is_some_and(|w| w.contains("row.ink:4")), "{why:?}");
    }

    #[test]
    fn each_param_is_shown_live_as_what_reads_it() {
        #[derive(Clone)]
        struct Doubles;
        impl Form for Doubles {
            fn name(&self) -> &str {
                "doubles"
            }
            fn provider(&self, _: &Doc) -> Option<std::sync::Arc<dyn ParamProvider>> {
                Some(std::sync::Arc::new(self.clone()))
            }
        }
        impl ParamProvider for Doubles {
            fn name(&self) -> &str {
                "doubles"
            }
            fn owns(&self) -> &[usize] {
                &[5]
            }
            fn uses_t(&self) -> bool {
                false
            }
            fn provide(&self, params: &mut [f64], _: f64) -> Result<Option<String>, Refused> {
                params[5] = 2.0 * params[4];
                Ok(None)
            }
        }
        let dir = Dir::new("classes");
        let src = "(param wall 2mm (limits 1mm 4mm))\n(param spin 30)\n(param n 2)\n(param gap 1)\n(param read 1)\n(param twice 0)\n(param lift 5)\n(param unused 1)\n\
                   (body plate (shape (box 20 20 wall)))\n(body peg (shape (box 2 2 2)))\n\
                   (assembly root (instance p plate (at (move 0 0 lift))) (instance s peg (at (move 0 0 3)) (turn z (* 2 spin)))\n\
                     (for i (range n) (instance q-$i peg (at (move (* 5 i) 9 0)))))\n\
                   (require apart (value gap > 0))";
        let mut d = load_in(&dir.0, src, &[]).unwrap();
        let read = d.g.var(Var::Param(4));
        let form = crate::sexp::parse("(probe doubles)").unwrap().remove(0);
        d.keep_form("probe", "probe", &form, std::sync::Arc::new(Doubles), Reads { fields: vec![read], ..Reads::default() }).unwrap();
        let live = d.live();
        let class = |k: &str| live[d.param_index(k).unwrap()].0;
        let classes: Vec<_> = ["wall", "spin", "n", "gap", "read", "twice", "lift", "unused"].iter().map(|k| (*k, class(k))).collect();
        assert_eq!(
            classes,
            [
                ("wall", Live::Sweep),
                ("spin", Live::Pose),
                ("n", Live::Rebuild),
                ("gap", Live::Claims),
                ("read", Live::Rebuild),
                ("twice", Live::Solved),
                ("lift", Live::Sweep),
                ("unused", Live::Claims)
            ]
        );
        let why = |k: &str| live[d.param_index(k).unwrap()].1.clone().unwrap_or_default();
        assert!(why("n").starts_with("t:12 (assembly"), "{}", why("n"));
        assert!(why("read").contains("probe 'doubles'") && why("twice") == "solved by 'doubles'", "{} | {}", why("read"), why("twice"));
    }

    /// A viewer shows one target: what moves only another's shape, paint or placement moves nothing it shows.
    #[test]
    fn a_param_is_live_in_the_targets_whose_drawing_reads_it() {
        let dir = Dir::new("targets");
        let src = "(param a-wall 2)\n(param b-wall 2)\n(param b-lift 0)\n(param b-tint 0.5)\n(param b-spin 0)\n(param both 1)\n\
                   (body plate (shape (box 20 20 a-wall)))\n(body block (shape (box 10 10 b-wall)) (attr color (vec b-tint 0.2 0.2)))\n(body peg (shape (box 2 2 both)))\n\
                   (assembly a (instance p plate) (instance s peg))\n\
                   (assembly b (instance k block (at (move 0 0 b-lift))) (instance s peg (at (move 0 0 3)) (turn z b-spin)))\n\
                   (assembly root (instance a a) (instance b b (at (move 50 0 0))))";
        let d = load_in(&dir.0, src, &[]).unwrap();
        let classes = |live: Vec<(Live, Option<String>)>| -> Vec<(&str, Live)> {
            ["a-wall", "b-wall", "b-lift", "b-tint", "b-spin", "both"].into_iter().map(|k| (k, live[d.param_index(k).unwrap()].0)).collect()
        };
        use Live::{Claims, Pose, Sweep};
        let all = [("a-wall", Sweep), ("b-wall", Sweep), ("b-lift", Sweep), ("b-tint", Sweep), ("b-spin", Pose), ("both", Sweep)];
        assert_eq!(classes(d.live()), all);
        assert_eq!(classes(d.live_in("root").unwrap()), all);
        assert_eq!(classes(d.live_in("a").unwrap()), [("a-wall", Sweep), ("b-wall", Claims), ("b-lift", Claims), ("b-tint", Claims), ("b-spin", Claims), ("both", Sweep)]);
        assert_eq!(classes(d.live_in("b").unwrap()), [("a-wall", Claims), ("b-wall", Sweep), ("b-lift", Sweep), ("b-tint", Sweep), ("b-spin", Pose), ("both", Sweep)]);
        // A bare body is drawn in its own place: what places it elsewhere moves nothing of it.
        assert_eq!(classes(d.live_in("block").unwrap()), [("a-wall", Claims), ("b-wall", Sweep), ("b-lift", Claims), ("b-tint", Sweep), ("b-spin", Claims), ("both", Claims)]);
        assert!(d.live_in("nothing").is_none());
    }
}
