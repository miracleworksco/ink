//! Transfer independently built prototypes between workers without sharing Rc values.
use super::*;

/// A body a worker built, sent to the export's thread.
pub(super) struct Built {
    name: String,
    bodies: Vec<Body>,
    color: Option<[f32; 3]>,
    frames: HashMap<String, Mat4>,
    pmi: ProductPmi,
    provenance: Vec<String>,
    threads: Vec<ThreadRecord>,
    pub(super) source_replay: bool,
    pub(super) openings: Vec<OpeningCall>,
    keep: Option<Keep>,
}

impl Built {
    /// `eb`, each solid taken out of its `Rc` (or copied where something here still holds it).
    pub(super) fn of(eb: EvaluatedBody, source_replay: bool, openings: Vec<OpeningCall>) -> Option<Self> {
        let solid = eb.solid;
        let bodies = solid.bodies.into_iter().map(|b| Rc::try_unwrap(b).or_else(|rc| rc.copy()).ok()).collect::<Option<_>>()?;
        Some(Self {
            name: eb.name,
            bodies,
            color: eb.color,
            frames: eb.frames,
            pmi: eb.pmi,
            provenance: solid.provenance,
            threads: solid.threads,
            source_replay,
            openings,
            keep: eb.keep,
        })
    }

    pub(super) fn received(self) -> EvaluatedBody {
        EvaluatedBody {
            name: self.name,
            solid: SolidVal::of(self.bodies.into_iter().map(Rc::new).collect(), self.provenance, self.threads),
            color: self.color,
            frames: self.frames,
            pmi: self.pmi,
            keep: self.keep,
        }
    }
}

impl InkEvaluator {
    pub(super) fn probe_evaluator(&self, params: &[String]) -> Self {
        let mut ev = Self::new(&self.thread_mode, params).expect("validated parameters");
        ev.read = self.read.clone();
        ev.imports = self.imports.clone();
        ev.frame_index = self.frame_index.clone();
        ev.routed_cache = self.routed_cache.clone();
        ev.ranges = self.ranges.clone();
        ev.probing = true;
        ev.freeform = self.freeform;
        ev.certified = self.certified;
        ev
    }
    pub(super) fn counting(&self) -> bool {
        self.probing
    }

    pub(super) fn placed_body(&mut self, bd: &Rc<BodyDef>, args: &[Val]) -> Result<EvaluatedBody, EvalError> {
        let kept_as = self.source_key(bd, args);
        let made = match kept_as.filter(|_| self.reuse).and_then(|k| Some((k, kept::body(k.key, [false; 2])?))) {
            Some((k, body)) => {
                // Said of the export by whoever reads a range, built here or not.
                if k.ranged {
                    self.check_ranges()?;
                }
                Ok(EvaluatedBody::kept(bd.name.clone(), k.key, body))
            }
            None => self.eval_body_def(bd, args),
        };
        made.map(|mut eb| {
            eb.keep_under(kept_as.map(|k| k.key));
            eb
        })
    }

    /// The `opening-2d` calls the evaluation recorded, each once, in a fixed order: the order of
    /// their file, form, exact outline and tolerance. A lazy def read by several bodies records
    /// its calls in each evaluator that reads it, and which bodies a prebuild worker builds
    /// varies run to run, so neither how often nor in what order a call was recorded is kept;
    /// the export reads them only as a set (the exact rounds to certify against, by form, and
    /// the widest tolerance).
    pub(super) fn opening_calls(&self) -> Vec<OpeningCall> {
        let cmp = |a: &OpeningCall, b: &OpeningCall| {
            a.file
                .cmp(&b.file)
                .then_with(|| a.form.structural_cmp(&b.form))
                .then_with(|| a.exact_ink.cmp(&b.exact_ink))
                .then_with(|| a.ink_tol_mm.to_bits().cmp(&b.ink_tol_mm.to_bits()))
        };
        let mut calls = self.openings.clone();
        calls.sort_by(cmp);
        calls.dedup_by(|a, b| cmp(a, b).is_eq());
        calls
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ink-step-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The STEP text of `ink`'s export (whole), built with `workers` prebuild threads, and the
    /// `opening-2d` calls its scene holds, in its order.
    fn export_text(ink: &Path, workers: usize) -> (String, Vec<String>) {
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        let scene = ev.replay(&crate::ink_cli::InkCtx::default(), ink, None, &[], workers, true).unwrap_or_else(|e| panic!("{e}"));
        let openings: Vec<String> = scene.openings.iter().map(|o| format!("{} {:?} {} {}", o.file.display(), o.form, o.exact_ink, o.ink_tol_mm)).collect();
        (crate::export::scene_step_text(&scene, "AP214IS", "m.step").unwrap(), openings)
    }

    /// `ink`'s export of `target` (whole when `None`), with `workers` prebuild threads.
    fn scene_of(ink: &Path, target: Option<&str>, workers: usize) -> Result<ExportScene, EvalError> {
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        ev.replay(&crate::ink_cli::InkCtx::default(), ink, target, &[], workers, true)
    }

    // A cap at each tip checks the frames actually lent to other instances, independently
    // of the solids built for the rods. The cap also ensures at least two prebuild jobs.
    fn check_rods(name: &str, functions: &str, imports: &str, params: &[String], lengths: [f64; 2]) {
        let dir = temp_dir(name);
        fs::write(
            dir.join("rod.ink"),
            format!(
                r#"(import "std")
(param len 40)
{functions}
(body part (shape (cylinder-z 5 (height))) (frame tip (at (move 0 0 (* .5 (height))))))"#
            ),
        )
        .unwrap();
        let ink = dir.join("m.ink");
        fs::write(
            &ink,
            format!(
                r#"(import "std")
{imports}
(body cap (shape (box 2 2 2)))
(assembly root
  (instance a a.part)
  (instance b b.part (at (move 30 0 0)))
  (instance ca cap (frame-of a tip))
  (instance cb cap (frame-of b tip)))"#
            ),
        )
        .unwrap();
        for workers in [1, 4] {
            let mut ev = InkEvaluator::new("refuse", params).unwrap();
            let scene = ev.replay(&crate::ink_cli::InkCtx::default(), &ink, None, params, workers, true).unwrap_or_else(|e| panic!("{e}"));
            let instance = |path: &str| scene.instance_targets.iter().find(|i| i.0 == path).unwrap();
            for (rod, cap, len) in [("root/a", "root/ca", lengths[0]), ("root/b", "root/cb", lengths[1])] {
                let (lo, hi) = scene.products[instance(rod).1].bodies[0].1.bounds().unwrap();
                let tip = instance(cap).2[3][2];
                assert!((hi[2] - lo[2] - len).abs() < 1e-9 && tip == len / 2.0, "{workers} workers, {rod}: expected length {len}, got {lo:?}..{hi:?}, tip {tip}");
            }
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_saved_between_two_readings_and_put_back_is_found() {
        let dir = temp_dir("put-back");
        let (ink, lib) = (dir.join("m.ink"), dir.join("size.ink"));
        fs::write(&ink, "(import \"size.ink\" as s)\n(body a (shape (box s.w 2 2)))").unwrap();
        let first = "(def w 4)";
        for (second, last, found) in [(first, first, false), ("(def w 5)", first, true), (first, "(def w 5)", true)] {
            fs::write(&lib, first).unwrap();
            let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
            ev.scope(&ink).unwrap_or_else(|e| panic!("{e}"));
            fs::write(&lib, second).unwrap();
            ev.probe_evaluator(&[]).scope(&ink).unwrap_or_else(|e| panic!("{e}"));
            fs::write(&lib, last).unwrap();
            assert_eq!(ev.read.changed(), found.then(|| lib.canonicalize().unwrap()), "{second} {last}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn refusal_precedes_lowering_and_checks_each_body_call_once() {
        let dir = temp_dir("early-refusal");
        let ink = dir.join("m.ink");
        let copies = (0..100).map(|i| format!("(instance p{i} (pin 1) (at (move {} 0 0)))", i * 12)).collect::<String>();
        fs::write(
            &ink,
            format!(
                r#"(import "std")
(body plate (shape (subtract (box 1000 20 3) (repeat-linear (cylinder-z 2 6) 40 12 0 0))) (attr material "steel"))
(body (pin (r 1)) (shape (if (> r 0) (sphere r) (gyroid 4))))
(assembly root (instance plate plate) {copies} (instance last (pin 0)))"#
            ),
        )
        .unwrap();
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        let (calls, paths) = ev.preflight(&ink, None, &[]);
        assert_eq!(calls.len(), 3);
        assert_eq!(paths, HashSet::from(["root/last".into()]));
        let ctx = crate::ink_cli::InkCtx::default();
        let Err(EvalError::Refused(r)) = ev.replay(&ctx, &ink, None, &[], 1, true) else { panic!("expected a refusal") };
        assert_eq!(r.instance.as_deref(), Some("root/last"));
        assert_eq!(r.op, "gyroid");
        // The document-order construction loop records the plate material first.
        assert!(ev.materials.is_empty() && ev.body_cache.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn preflight_follows_evaluated_arguments_and_thread_mode() {
        let dir = temp_dir("preflight-arguments");
        let ink = dir.join("m.ink");
        fs::write(
            &ink,
            r#"(import "std")
(param n 5)
(body holes (shape (repeat-linear (sphere 1) (/ n 2) 4 0 0)))
(body nut (shape (subtract (box 10 10 4) (thread-iso 4 .7))))
(body cap (shape (box 4 4 2)) (frame tap (at)) (attr threads (if (> n 4) "bad" "tap=M4x0.7")))
(body invalid (shape (box (select (- n 5) 2 (/ 1 (- n 5))) 2 2)))
(body transition (shape (loft-z (rect-2d 3 4) (rect-2d 4 3) 0 5)))
(body bore (shape (max (warp (min (circle-2d 1) (rect-2d 2 2)) x z 0) (slab-y 0 4))))
(assembly root (instance row holes) (instance nut nut) (instance cap cap) (instance last invalid) (instance loft transition) (instance bore bore))"#,
        )
        .unwrap();
        for (mode, n, expected) in [("refuse", "n=5", &["row", "nut", "cap", "last", "loft"][..]), ("nominal", "n=4", &["loft"]), ("tap-drill", "n=4", &["loft"])] {
            let params = [n.to_string()];
            let ev = InkEvaluator::new(mode, &params).unwrap();
            let (_, paths) = ev.preflight(&ink, None, &params);
            assert_eq!(paths, expected.iter().map(|p| format!("root/{p}")).collect(), "{mode}");
        }
        // Fitting the non-analytic loft belongs to the parallel build only.
        let params = ["n=4".to_string()];
        let mut ev = InkEvaluator::new("nominal", &params).unwrap();
        ev.freeform = true;
        let (calls, paths) = ev.preflight(&ink, None, &params);
        assert!(calls.iter().any(|p| p == "root/loft") && paths.is_empty(), "{calls:?} {paths:?}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn imported_rods_use_namespaced_overrides() {
        check_rods("import-cli", "(fn height () len)", r#"(import "rod.ink" as a) (import "rod.ink" as b)"#, &["b.len=30".into()], [40.0, 30.0]);
        check_rods("import-both", "(fn height () len)", r#"(import "rod.ink" as a (len 60)) (import "rod.ink" as b (len 60))"#, &["b.len=30".into()], [60.0, 30.0]);
    }

    #[test]
    fn imported_angles_keep_degrees_for_bare_values() {
        check_rods(
            "import-angle",
            "(param tilt 15deg) (fn height () (+ 10 (sin tilt)))",
            r#"(import "rod.ink" as a (tilt 30)) (import "rod.ink" as b)"#,
            &["b.tilt=90".into()],
            [10.5, 11.0],
        );
    }

    #[test]
    fn imported_text_can_repeat_its_default() {
        let dir = temp_dir("import-text");
        fs::write(dir.join("rod.ink"), r#"(import "std") (param finish "plain") (body part (shape (box 2 2 5)))"#).unwrap();
        let ink = dir.join("m.ink");
        let load = |finish: &str| {
            fs::write(&ink, format!(r#"(import "rod.ink") (import "rod.ink" (finish "{finish}")) (assembly root (instance r part))"#)).unwrap();
            scene_of(&ink, None, 1)
        };
        load("plain").unwrap_or_else(|e| panic!("{e}"));
        assert!(load("polished").is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn imported_rods_resolve_later_functions_in_their_own_module() {
        check_rods("import-late", "(fn height () (later)) (fn later () len)", r#"(import "rod.ink" as a (len 60)) (import "rod.ink" as b (len 25))"#, &[], [60.0, 25.0]);
    }

    #[test]
    fn repeated_imports_share_the_first_load_in_their_namespace() {
        let dir = temp_dir("import-repeat");
        fs::write(dir.join("rod.ink"), "(param len 40) (body part (shape (box 2 2 len)))").unwrap();
        fs::write(dir.join("via.ink"), r#"(import "rod.ink" (len 60))"#).unwrap();
        let ink = dir.join("m.ink");
        let write = |imports: &str| fs::write(&ink, format!("(import \"std\") {imports} (assembly root (instance r part))")).unwrap();
        write(r#"(import "via.ink") (import "rod.ink" (len 60)) (import "rod.ink")"#);
        for (params, length) in [(vec![], 60.0), (vec!["len=30".into()], 30.0)] {
            let mut ev = InkEvaluator::new("refuse", &params).unwrap();
            let scene = ev.evaluate_file(&ink, None).unwrap_or_else(|e| panic!("{e}"));
            let (lo, hi) = scene.products[scene.instance_targets[0].1].bodies[0].1.bounds().unwrap();
            assert!((hi[2] - lo[2] - length).abs() < 1e-9, "{lo:?}..{hi:?}");
        }
        for (first, reason) in [(r#"(import "via.ink")"#, "already 60"), (r#"(import "rod.ink")"#, "first import")] {
            write(&format!(r#"{first} (import "rod.ink" (len 25))"#));
            let err = scene_of(&ink, None, 1).err().expect("conflicting import must fail").to_string();
            assert!(err.contains("rod.ink") && err.contains("len") && err.contains(reason), "{err}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn bodies_sharing_one_lazy_opening_record_it_once_however_built() {
        // Two bodies read one lazy `opening-2d` def: built in turn it is recorded once; built by
        // two workers each records it. The scene holds it once, in the same order, either way.
        let dir = temp_dir("shared-opening");
        fs::write(
            dir.join("lib.ink"),
            "(import \"std\")\n(def hole (opening-2d (polygon (vec (vec 0 0) (vec 20 0) (vec 20 8) (vec 0 8))) 2))\n\
             (def slot (opening-2d (polygon (vec (vec 0 0) (vec 12 0) (vec 12 5) (vec 0 5))) 1))\n\
             (body low (shape (extrude-z hole 0 3)))\n(body high (shape (extrude-z hole 0 6)))\n\
             (body pad (shape (extrude-z slot 0 2)))\n",
        )
        .unwrap();
        let ink = dir.join("m.ink");
        fs::write(
            &ink,
            "(import \"std\")\n(import \"lib.ink\" as l)\n(assembly root\n  (instance a l.low)\n  (instance b l.high (at (move 30 0 0)))\n  (instance c l.pad (at (move 0 30 0))))\n",
        )
        .unwrap();
        let serial = export_text(&ink, 1);
        assert_eq!(serial.1.len(), 2, "{:?}", serial.1);
        for _ in 0..4 {
            let parallel = export_text(&ink, 4);
            assert_eq!(parallel.1, serial.1, "opening records");
            assert!(parallel.0 == serial.0, "prebuilt bodies changed the STEP");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn counting_leaves_no_refusal_in_the_imports_it_reads() {
        // A def read by both a frame and the shape builds through `shape-of`. The walk counting
        // bodies builds none, so that read refuses there; the export's own evaluator must still
        // build it.
        let dir = temp_dir("count-shape-of");
        fs::write(
            dir.join("lib.ink"),
            "(import \"std\")\n(body stock (shape (box 4 4 4)))\n(def info (vec (shape-of stock) 3))\n\
             (body part (shape (nth info 0)) (frame top (at (move 0 0 (nth info 1)))))\n",
        )
        .unwrap();
        let ink = dir.join("m.ink");
        fs::write(&ink, "(import \"std\")\n(import \"lib.ink\" as l)\n(assembly root\n  (instance p l.part))\n").unwrap();
        for target in [None, Some("root/p")] {
            let scene = scene_of(&ink, target, 4).unwrap_or_else(|e| panic!("{target:?}: {e}"));
            let (lo, hi) = scene.products.iter().find(|p| !p.bodies.is_empty()).unwrap().bodies[0].1.bounds().unwrap();
            assert!((hi[0] - lo[0] - 4.0).abs() < 1e-9, "{lo:?} {hi:?}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn paint_builds_none_of_the_components_it_reads() {
        // `(paint cs i)` is a field of colours no B-rep holds: nil, its components never built
        // (a NEMA stator's colour attrs read its whole motor). Built, this one's `opening-2d`
        // would be recorded.
        let dir = temp_dir("paint-unbuilt");
        let ink = dir.join("m.ink");
        fs::write(
            &ink,
            "(import \"std\")\n(def parts (vec (component (extrude-z (opening-2d (rect-2d 6 4) 1) 0 1) (vec 1 0 0) 0 0.5)))\n\
             (body part (shape (box 2 2 2)) (attr color (paint parts 1)))\n(assembly root\n  (instance p part))\n",
        )
        .unwrap();
        for workers in [1, 4] {
            let scene = scene_of(&ink, None, workers).unwrap_or_else(|e| panic!("{e}"));
            assert!(scene.openings.is_empty(), "paint built its components");
            assert_eq!(scene.products.iter().map(|p| p.bodies.len()).sum::<usize>(), 1);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_def_standing_for_a_module_or_body_reads_through() {
        // `(def m lib)` then `m.part`: the alias is read before its member is.
        let dir = temp_dir("def-alias");
        fs::write(dir.join("lib.ink"), "(import \"std\")\n(body part (shape (box 1 2 3)))\n").unwrap();
        let ink = dir.join("m.ink");
        fs::write(&ink, "(import \"std\")\n(import \"lib.ink\" as lib)\n(def m lib)\n(assembly root\n  (instance p m.part (at (move 5 0 0))))\n").unwrap();
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        let env = ev.scope(&ink).unwrap().0;
        assert!(matches!(ev.lookup(&env, "m.part"), Some(Val::BodyDef(_))));
        // Ink requires the import itself to name the module.
        fs::write(&ink, fs::read_to_string(&ink).unwrap().replace("as lib)\n(def m lib)", "as m)")).unwrap();
        let scene = scene_of(&ink, None, 1).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(scene.instance_targets.len(), 1);
        assert_eq!(scene.instance_targets[0].2[3][0], 5.0);
        // `(def chosen bad)`: a refusal of the body it stands for is located at that body.
        let bad = dir.join("bad.ink");
        fs::write(
            &bad,
            "(import \"std\")\n(body ok (shape (box 1 1 1)))\n(body bad\n  (shape (max (box 20 20 20) (gyroid 8 1))))\n(def chosen bad)\n\
             (assembly root\n  (instance o ok)\n  (instance x chosen (at (move 9 0 0))))\n",
        )
        .unwrap();
        let env = ev.scope(&bad).unwrap().0;
        assert!(matches!(ev.lookup(&env,"chosen"),Some(Val::BodyDef(b)) if b.name=="bad"));
        fs::write(&bad, fs::read_to_string(&bad).unwrap().replace("(gyroid 8 1)", "(gyroid 8)").replace("(def chosen bad)", "").replace("instance x chosen", "instance x bad"))
            .unwrap();
        match scene_of(&bad, None, 1) {
            Err(EvalError::Refused(mut r)) => {
                r.locate();
                let part = r.part.as_ref().expect("located part");
                assert_eq!((part.kind.as_str(), part.name.as_str(), part.line), ("body", "bad", Some(3)), "{r:?}");
                assert_eq!(r.instance.as_deref(), Some("root/x"));
            }
            Err(e) => panic!("{e}"),
            Ok(_) => panic!("gyroid must refuse"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prebuilt_bodies_export_byte_identical_to_built_in_turn() {
        // Five distinct bodies (one through `opening-2d`, one placed twice, one family template
        // drawn as two members with their own records) built side by side must write the very
        // STEP an export building them one after another writes, with the same openings.
        let dir = temp_dir("prebuild-parity");
        fs::create_dir_all(dir.join("fam")).unwrap();
        fs::write(dir.join("fam/families.json"), r#"{"plate": {"members": {"P3": {"L": 3}, "P5": {"L": 5}}}}"#).unwrap();
        fs::write(dir.join("fam/plate.ink"), "(import \"std\")\n(members rec)\n(def len (get rec \"L\"))\n(body part (shape (box len 2 2)))\n").unwrap();
        let ink = dir.join("m.ink");
        fs::write(
            &ink,
            "(import \"std\")\n(import \"fam/P3.ink\" as a)\n(import \"fam/P5.ink\" as b)\n\
             (body post (shape (subtract (cylinder-z 3 10) (cylinder-z 1 10))))\n\
             (body plate (shape (extrude-z (opening-2d (polygon (vec (vec 0 0) (vec 30 0) (vec 30 10) (vec 0 10))) 2) 0 4)))\n\
             (body block (shape (subtract (box 8 8 8) (sphere 3))))\n\
             (assembly root\n  (instance p0 post)\n  (instance p1 post (at (move 20 0 0)))\n  (instance plate plate (at (move 0 20 0)))\n\
               (instance block block (at (move 40 0 0)))\n  (instance a a.part (at (move 0 -20 0)))\n  (instance b b.part (at (move 20 -20 0))))\n",
        )
        .unwrap();
        let serial = export_text(&ink, 1);
        let parallel = export_text(&ink, 4);
        assert_eq!(serial.1, parallel.1, "openings recorded");
        assert_eq!(serial.1.len(), 1, "{:?}", serial.1);
        assert!(serial.0 == parallel.0, "prebuilt bodies changed the STEP");
        // Each member drawn with its own record: a 3 mm and a 5 mm plate.
        assert!(serial.0.contains("P3.part") && serial.0.contains("P5.part"), "members named apart");
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        let scene = ev.replay(&crate::ink_cli::InkCtx::default(), &ink, None, &[], 4, true).unwrap();
        let width = |name: &str| {
            let p = scene.products.iter().find(|p| p.name == name).unwrap();
            let (lo, hi) = p.bodies[0].1.bounds().unwrap();
            hi[0] - lo[0]
        };
        assert!((width("P3.part") - 3.0).abs() < 1e-9 && (width("P5.part") - 5.0).abs() < 1e-9);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_target_builds_only_its_own_body_and_the_defs_it_reads() {
        // A sibling whose shape cannot be replayed still lends the frame the target is placed by,
        // and a def nothing reads is never evaluated (its `opening-2d` is never recorded).
        let dir = temp_dir("target-frames");
        let ink = dir.join("m.ink");
        fs::write(
            &ink,
            "(import \"std\")\n(def unused (extrude-z (opening-2d (rect-2d 4 4) 1) 0 1))\n\
             (body stand\n  (shape (max (- (+ (* x x) (* y y)) 36) (- z 4) (- z)))\n  (frame deck (at (move 0 0 4))))\n\
             (body gauge (shape (extrude-z (circle-2d 2) 0 4)))\n\
             (assembly root\n  (instance stand stand)\n  (instance gauge gauge (at (move 0 0 0.25) (frame-of stand deck))))\n",
        )
        .unwrap();
        for workers in [1, 4] {
            let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
            let scene = ev.replay(&crate::ink_cli::InkCtx::default(), &ink, Some("root/gauge"), &[], workers, true).unwrap_or_else(|e| panic!("{e}"));
            assert!(scene.openings.is_empty(), "an unread def was evaluated");
            let (lo, hi) = scene.products[0].bodies[0].1.bounds().unwrap();
            assert!((lo[2] - 4.25).abs() < 1e-9 && (hi[2] - 8.25).abs() < 1e-9, "{lo:?} {hi:?}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_defined_paint_in_file_scope_is_not_intercepted() {
        let dir = temp_dir("user-paint-fn");
        let ink = dir.join("m.ink");
        fs::write(
            &ink,
            "(import \"std\")\n(fn usepaint (r) (paint r))\n\
             (fn paint (r) (extrude-z (opening-2d (rect-2d 12 8) r) 0 3))\n\
             (body b (shape (usepaint 1)))\n",
        )
        .unwrap();
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        let scene = ev.evaluate_file(&ink, None).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(scene.products.len(), 1);
        assert_eq!(scene.openings.len(), 1, "opening inside user-defined paint must be recorded");
        let (lo, hi) = scene.products[0].bodies[0].1.bounds().unwrap();
        assert!((hi[0] - lo[0] - 12.0).abs() < 1e-6 && (hi[2] - lo[2] - 3.0).abs() < 1e-6, "{lo:?} {hi:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
