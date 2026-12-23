//! A param swept as the timeline (`Options::sweep`): each moment `u` draws what an open with the
//! param given `Sweep::value(u)` draws.
use super::*;
use std::path::PathBuf;

struct Model(PathBuf);

impl Model {
    fn new(test: &str, text: &str) -> Model {
        let dir = std::env::temp_dir().join(format!("ink-sweep-{test}-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("model.ink"), text).unwrap();
        Model(dir.join("model.ink"))
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

const MOMENTS: [f64; 3] = [0.0, 0.37, 1.0];

fn plain(path: &Path, params: &[(&str, f64)]) -> Opened {
    let params = params.iter().map(|(k, v)| (k.to_string(), Given::from(*v))).collect();
    open(path, &Options { fit: false, grid: 50.0, params, ..Options::default() }).unwrap_or_else(|e| panic!("{e}"))
}

fn swept(path: &Path, sweep: Sweep) -> Result<Opened, String> {
    open(path, &Options { fit: false, grid: 50.0, sweep: Some(sweep), ..Options::default() })
}

fn part<'a>(o: &'a Opened, name: &str) -> &'a crate::shapes::Part {
    o.shapes.parts.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no part {name}: {:?}", o.shapes.parts.iter().map(|p| &p.name).collect::<Vec<_>>()))
}

/// The part's distance at points through `within`'s box (its body's, padded), bit for bit.
fn distances(p: &crate::shapes::Part, t: f64, within: &crate::shapes::Part) -> Vec<u64> {
    let (lo, hi) = (within.lo.map(|v| v as f64 - 1.0), within.hi.map(|v| v as f64 + 1.0));
    (0..343).map(|i| p.formula.at(t, std::array::from_fn(|j| lo[j] + (hi[j] - lo[j]) * (i / 7usize.pow(j as u32) % 7) as f64 / 6.0)).to_bits()).collect()
}

#[test]
fn a_swept_param_draws_each_moment_as_an_open_given_its_value() {
    let m = Model::new(
        "moments",
        "(import \"std\")\n(t-span 0 2s)\n(param wall 4 (limits 2 8))\n(param lift 0 (limits 0 20))\n\
         (body plate (shape (box 20 20 wall)))\n\
         (body peg (shape (sphere (+ 1 (* .25 wall)))))\n\
         (body slider (shape (move (box 4 1 1) (* 3 (/ t 1s)) 0 0)))\n\
         (assembly root (instance p plate) (instance q peg (at (move 0 0 (+ 12 lift)))) (instance r slider (at (move 0 10 0))))\n",
    );
    let s = Sweep { name: "wall".into(), lo: 2.0, hi: 8.0, t: 0.5 };
    let o = swept(&m.0, s.clone()).unwrap();
    assert_eq!((o.shapes.t0, o.shapes.t1), (0.0, 1.0), "the timeline is the sweep");
    for u in MOMENTS {
        let at = plain(&m.0, &[("wall", s.value(u))]);
        for name in ["plate", "peg", "slider"] {
            let (sw, pl) = (part(&o, name), part(&at, name));
            assert!(distances(sw, u, pl) == distances(pl, s.t, pl), "{name} at u = {u}: the swept formula is the given one's");
            // The open bounds the slider over all its motion; the sweep, where t is held.
            let (b, a) = (&o.dump.bodies[sw.body as usize], &at.dump.bodies[pl.body as usize]);
            let (lo, hi) = if name == "slider" { ([-0.5, -0.5, -0.5], [3.5, 0.5, 0.5]) } else { (a.lo, a.hi) };
            assert!((0..3).all(|j| b.lo[j] <= lo[j] && hi[j] <= b.hi[j]), "{name} at u = {u}: the sweep's bounds hold the open's: {b:?} {a:?}");
        }
    }
    let slider = &o.dump.bodies[part(&o, "slider").body as usize];
    assert!(slider.hi[0] < 4.0, "real time is held at t = 0.5, not swept: {slider:?}");
    assert_eq!((s.value(0.0), s.value(1.0)), (2.0, 8.0), "the ends are the sweep's, exactly");

    // A placement that reads the param moves with the playhead, within the table's tolerance.
    let s = Sweep { name: "lift".into(), lo: 0.0, hi: 20.0, t: 0.0 };
    let o = swept(&m.0, s.clone()).unwrap();
    let table = o.motion.as_ref().expect("the lifted peg moves over the sweep");
    assert_eq!(table.moving(), [1], "the peg alone moves");
    for u in MOMENTS {
        let at = plain(&m.0, &[("lift", s.value(u))]);
        let (_, xf) = table.at(u);
        let want = at.dump.instances[1].xf;
        assert!(xf[1].iter().zip(&want).all(|(a, b)| (a - b).abs() <= Options::default().within as f32), "u = {u}: {:?} {want:?}", xf[1]);
        assert_eq!(xf[0], at.dump.instances[0].xf, "the plate stays put");
    }
}

#[test]
fn a_sweep_must_change_the_selected_target() {
    let m = Model::new(
        "targets",
        "(import \"std\")\n(param a-radius 2)\n(param b-radius 3)\n\
         (body ball (shape (sphere a-radius)))\n(body bead (shape (sphere b-radius)))\n\
         (assembly a (instance p ball))\n(assembly b (instance q bead))\n",
    );
    let sweep = |target: &str, name: &str| {
        let sweep = Some(Sweep { name: name.into(), lo: 1.0, hi: 4.0, t: 0.0 });
        open(&m.0, &Options { target: Some(target.into()), fit: false, grid: 50.0, sweep, ..Options::default() })
    };
    for target in ["a", "ball"] {
        let e = sweep(target, "b-radius").err().expect("only b reads b-radius");
        assert_eq!(e, "sweep: 'b-radius' changes no shape, paint or placement drawn (it is claims)");
        let o = sweep(target, "a-radius").unwrap();
        let ball = part(&o, "ball");
        assert_eq!(ball.formula.at(0.0, [0.0; 3]), -1.0);
        assert_eq!(ball.formula.at(1.0, [0.0; 3]), -4.0);
    }
    sweep("b", "b-radius").unwrap();
    let e = sweep("a/p", "b-radius").err().expect("the instance path shows only the ball");
    assert_eq!(e, "sweep: 'b-radius' changes no shape, paint or placement drawn");
    sweep("a/p", "a-radius").unwrap();
}

#[test]
fn a_swept_rotation_needs_a_direction_throughout_the_requested_interval() {
    let m = Model::new(
        "axis",
        "(import \"std\")\n(param a 1 (limits -1 2))\n(body bar (shape (box 2 3 4)))\n\
         (assembly root (instance b bar (at (rot a 0 0 45))))\n",
    );
    for a in [-1.0, 1.0] {
        plain(&m.0, &[("a", a)]);
    }
    let sweep = |lo, hi| swept(&m.0, Sweep { name: "a".into(), lo, hi, t: 0.0 });
    sweep(0.5, 2.0).unwrap();
    let e = sweep(-1.0, 1.0).err().expect("the axis vanishes between two valid endpoints");
    assert!(e.starts_with("sweep:") && e.contains("the axis") && e.contains("a in [-1, 1]"), "{e}");
}

#[test]
fn the_sweep_proof_holds_file_time_and_other_params_fixed() {
    let m = Model::new(
        "held-axis",
        "(import \"std\")\n(t-span 0 1s)\n(param a 1)\n(param rate 0)\n(body bar (shape (box 2 3 4)))\n\
         (assembly root (instance b bar (at (rot (- a (* rate (/ t 1s))) 0 0 45))))\n",
    );
    let sweep = |t| {
        let sweep = Some(Sweep { name: "a".into(), lo: 0.5, hi: 2.0, t });
        open(&m.0, &Options { fit: false, grid: 50.0, params: vec![("rate".into(), 1.5.into())], sweep, ..Options::default() })
    };
    sweep(0.0).unwrap();
    let e = sweep(0.5).err().expect("the axis vanishes at a = 0.75, away from the midpoint");
    assert!(e.starts_with("sweep:") && e.contains("the axis"), "{e}");
}

#[test]
fn a_sweep_respects_material_limits_even_when_only_the_placement_moves() {
    let m = Model::new(
        "density",
        "(import \"std\")\n(param a 1)\n(body bar (shape (box 2 3 4)) (attr density (* 0.001g/mm3 (- (* a a) 0.25))))\n\
         (assembly root (instance b bar (at (move a 0 0))))\n",
    );
    let e = swept(&m.0, Sweep { name: "a".into(), lo: -1.0, hi: 1.0, t: 0.0 }).err().expect("negative density inside the sweep");
    assert!(e.starts_with("sweep:") && e.contains("density"), "{e}");
}

#[test]
fn kestrels_strokes_sweep_exactly() {
    let harness = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../research/avionics-harness/harness.ink");
    if !harness.exists() {
        return; // The standalone export omits this model.
    }
    for stroke in ["extend", "sway", "lift", "pitch", "yaw", "roll"] {
        let s = Sweep { name: stroke.into(), lo: 0.0, hi: 1.0, t: 0.0 };
        let o = swept(&harness, s.clone()).unwrap_or_else(|e| panic!("{stroke}: {e}"));
        assert!(o.shapes.parts.iter().any(|p| !p.formula.frontier.is_empty()), "{stroke}: some shape moves with the stroke");
        if stroke != "extend" {
            continue;
        }
        let o = swept(&harness, s.clone()).unwrap();
        let labels = o.labels.clone();
        let (scene, tables, motion) = o.scene().unwrap();
        assert!(scene.moving.as_ref().is_some_and(|m| m.moment_words() > 0), "the stroke's moments ship to the player");
        crate::bundle::encode("kestrel", &labels, &scene, &tables, motion.as_ref(), crate::bundle::Frame::Plain).unwrap();
        let o = swept(&harness, s.clone()).unwrap();
        for u in MOMENTS {
            let at = plain(&harness, &[(stroke, s.value(u))]);
            assert_eq!(o.shapes.parts.len(), at.shapes.parts.len());
            for (sw, pl) in o.shapes.parts.iter().zip(&at.shapes.parts) {
                assert!(distances(sw, u, pl) == distances(pl, s.t, pl), "{stroke} {} at u = {u}", pl.name);
            }
        }
    }
}

/// A pod that slides in, out to the side and up while it turns and rolls, on two bought wires, by a param at 0.3.
const POD: &str = "(import \"std\")\n(param reach 0.3 (limits 0 1))\n(param long 110)\n(param n 1)\n\
    (def pod (at (rot-x (* 60 reach)) (rot-y (* 20 reach)) (rot-z (* 30 reach)) (move (- 80 (* 30 reach)) (* 15 (sin (* pi reach))) (* 10 reach))))\n\
    (def here (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)))\n\
    (def there (cable-port (get pod \"origin\") (neg (get pod \"x\")) 4 (get pod \"y\")))\n\
    (def loom (wire-bundle here there inf 1.25 .43 .2 10 (vec 1 2) (length long)))\n\
    (body wires (shape (cable-shape loom)))\n(body block (shape (box 4 4 4)))\n\
    (assembly root (instance wires wires) (instance pod block pod))\n";

/// The most the surface of the cable an open draws stands off the one drawn at a moment of its sweep: over points
/// near it, brought onto it.
fn far_apart(a: &crate::shapes::Part, ta: f64, b: &crate::shapes::Part, tb: f64) -> f64 {
    const N: usize = 16;
    let (lo, hi) = (b.lo.map(|v| v as f64), b.hi.map(|v| v as f64));
    let at = |p: [f64; 3]| b.formula.at(tb, p);
    let (mut most, mut found) = (0f64, 0);
    for i in 0..N * N * N {
        let mut p: [f64; 3] = std::array::from_fn(|k| lo[k] + (hi[k] - lo[k]) * ((i / N.pow(k as u32) % N) as f64 + 0.5) / N as f64);
        if at(p).abs() > 4.0 {
            continue;
        }
        for _ in 0..6 {
            let g: [f64; 3] = std::array::from_fn(|k| {
                let step = |by: f64| std::array::from_fn(|m| p[m] + if m == k { by } else { 0.0 });
                (at(step(1e-3)) - at(step(-1e-3))) / 2e-3
            });
            let (y, gg) = (at(p), g.iter().map(|x| x * x).sum::<f64>().max(1e-3));
            p = std::array::from_fn(|k| p[k] - y * g[k] / gg);
        }
        if at(p).abs() < 1e-3 {
            found += 1;
            most = most.max(a.formula.at(ta, p).abs());
        }
    }
    assert!(found > 20, "{found} points on it");
    most
}

#[test]
fn a_routed_cable_follows_the_param_that_moves_its_port() {
    let m = Model::new("cables", POD);
    let s = Sweep { name: "reach".into(), lo: 0.0, hi: 1.0, t: 0.0 };
    let o = swept(&m.0, s.clone()).unwrap_or_else(|e| panic!("{e}"));
    // At any value the bundle is the one an open there lays out, but for how each is made of arcs.
    for u in [0.0, 0.3, 1.0] {
        let at = plain(&m.0, &[("reach", s.value(u))]);
        let off = far_apart(part(&o, "wires"), u, part(&at, "wires"), s.t);
        assert!(off < 0.4, "the wires at {u} are {off} mm from those an open there lays out");
    }
    assert!(o.shapes.parts.iter().filter(|p| !p.formula.frontier.is_empty()).count() == 1, "the cable moves with the slider");
    let table = o.motion.as_ref().expect("the pod moves over the sweep");
    assert_eq!(table.moving(), [1], "the cable bends in place: the pod alone is carried");
    // Two wires in one body are more pieces than a mask names: still a shader's, not the interpreter's.
    let labels = o.labels.clone();
    let (scene, tables, motion) = o.scene().unwrap();
    let moving = scene.moving.as_ref().expect("the cable reads the timeline");
    assert!(moving.moment_words() > 0 && moving.interpreted().is_empty(), "interpreted: {:?}", moving.interpreted());
    crate::bundle::encode("cables", &labels, &scene, &tables, motion.as_ref(), crate::bundle::Frame::Plain).unwrap();
}

#[test]
fn a_sweep_a_cable_cannot_follow_is_refused_saying_where() {
    let m = Model::new("cable-short", &POD.replace("(- 80 (* 30 reach))", "(+ 80 (* 40 reach))"));
    let e = swept(&m.0, Sweep { name: "reach".into(), lo: 0.0, hi: 1.0, t: 0.0 }).err().expect("110 mm does not reach 120");
    assert!(e.starts_with("sweep:") && e.contains("110.0 mm is too short for its motion, from reach = 0.") && e.contains("(at reach = 1)"), "{e}");
    // Beside a cable that follows it, a count read at load still wants a reload.
    let m = Model::new("cable-count", &format!("{POD}(def also (range (+ n (floor reach))))\n"));
    let e = swept(&m.0, Sweep { name: "reach".into(), lo: 0.0, hi: 0.9, t: 0.0 }).err().expect("a count reads it");
    assert!(e.starts_with("sweep: 'reach' is read at load"), "{e}");
}

#[test]
fn a_param_read_at_load_or_by_a_solve_on_t_is_refused_a_sweep() {
    let m = Model::new(
        "refused",
        "(import \"std\")\n(param n 2)\n(param wall 4 (limits 2 8))\n(param spin 0)\n(param gap 1)\n\
         (body peg (shape (box 2 2 wall)))\n\
         (assembly root (for i (range n) (instance peg-$i peg (at (move (* 5 i) 0 0)))) (instance s peg (at (move 0 9 0)) (turn z spin)))\n\
         (require apart (value gap > 0))\n",
    );
    let refused = |name: &str, lo: f64, hi: f64| swept(&m.0, Sweep { name: name.into(), lo, hi, t: 0.0 }).err().unwrap_or_else(|| panic!("{name} swept"));
    let e = refused("n", 1.0, 4.0);
    assert!(e.starts_with("sweep: 'n' is read at load (") && e.contains("model.ink:7"), "{e}");
    assert_eq!(refused("spin", 0.0, 90.0), "sweep: 'spin' changes no shape, paint or placement drawn (it is pose)");
    assert_eq!(refused("gap", 0.0, 2.0), "sweep: 'gap' changes no shape, paint or placement drawn (it is claims)");
    assert_eq!(refused("wall", 1.0, 8.0), "sweep: 'wall' is (limits 2 8): it sweeps within them, not 1 to 8");
    assert_eq!(refused("wall", 4.0, 4.0), "sweep: 'wall' sweeps from 4 to 4 at t = 0: finite, lo < hi");
    assert_eq!(refused("width", 1.0, 2.0), "sweep: 'width' is no number param of this file");
    assert!(swept(&m.0, Sweep { name: "wall".into(), lo: 2.0, hi: 8.0, t: 0.0 }).is_ok());

    // A load-time count reads the value given: three pegs, then the spinner.
    let o = open(&m.0, &Options { fit: false, grid: 50.0, params: vec![("n".into(), 3.0.into())], ..Options::default() }).unwrap();
    assert_eq!(o.dump.instances.len(), 4);
    let e = open(&m.0, &Options { fit: false, grid: 50.0, params: vec![("wall".into(), 9.0.into())], ..Options::default() }).err().unwrap();
    assert!(e.contains("'wall' is (limits 2 8): a value of it lies in [2, 8], not 9"), "{e}");

    static REGISTRY: std::sync::OnceLock<ink::lang::Registry> = std::sync::OnceLock::new();
    let registry = REGISTRY.get_or_init(|| ink::registry_with(&[&super::tests::Cliff]));
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink");
    let src = "(import \"std\")\n(t-span 0 1s)\n(param r 2)\n(def c (cliff))\n(body ball (shape (sphere (+ r c))))\n(assembly root (instance ball ball))";
    let doc = ink::lang::Doc::load_str_in(registry, src, "cliff-sweep", &dir, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let o = Options { fit: false, grid: 100.0, sweep: Some(Sweep { name: "r".into(), lo: 1.0, hi: 3.0, t: 0.0 }), ..Options::default() };
    let e = open_doc(doc, &dir.join("cliff-sweep.ink"), &o).err().unwrap();
    assert_eq!(e, "sweep: a solve on t reads what is drawn, so t cannot be 'r': a reload with its value draws it");
}

/// A model already loaded is swept as its file is: loaded again knowing the range, whatever range it knew before.
#[test]
fn a_loaded_model_opened_swept_has_its_cables_follow() {
    let m = Model::new("cable-doc", POD);
    let options = |s: &Sweep| Options { fit: false, grid: 50.0, sweep: Some(s.clone()), ..Options::default() };
    let load = |sweep: Option<&ink::lang::Sweeping>| ink::lang::Doc::load_drawing_swept(ink::registry(), &m.0, &[], false, &[], sweep, None).map_err(|(e, _)| e).unwrap();
    let s = Sweep { name: "reach".into(), lo: 0.0, hi: 1.0, t: 0.0 };
    let whole = swept(&m.0, s.clone()).unwrap_or_else(|e| panic!("{e}"));
    let less = ink::lang::Sweeping { name: "reach".into(), lo: 0.2, hi: 0.4, t: 0.0 };
    for known in [None, Some(&less)] {
        let o = open_doc(load(known), &m.0, &options(&s)).unwrap_or_else(|e| panic!("{e}"));
        for u in MOMENTS {
            let (a, b) = (part(&o, "wires"), part(&whole, "wires"));
            assert!(distances(a, u, b) == distances(b, u, b), "loaded knowing {known:?} the cable at {u} is not the file's own");
        }
    }
    let past = Sweep { hi: 5.0, ..s };
    assert!(open_doc(load(None), &m.0, &options(&past)).err().is_some_and(|e| e.starts_with("sweep: 'reach' is (limits 0 1)")));
}

/// A loaded model is opened with the values asked, as its file is, whatever values and sweep it was loaded with: the
/// cable is laid out for those.
#[test]
fn a_loaded_model_opened_swept_lays_its_cables_out_for_the_values_asked() {
    let long = Model::new("cable-doc-long", POD);
    let beside = Model::new(
        "cable-doc-aside",
        "(import \"std\")\n(param reach 0)\n(param aside 10)\n(param size 4)\n\
         (def loom (wire-bundle (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)) (cable-port (vec (+ 60 (* 10 reach)) 0 0) (vec -1 0 0) 4 (vec 0 1 0))\n\
           (move (sphere 1) 2 aside 0) 0 .6 .3 8 (vec 1) (length 90)))\n\
         (body wires (shape (cable-shape loom)))\n(body ball (shape (move (sphere 1) 2 aside 0)))\n(body block (shape (move (box 1 1 size) 0 30 0)))\n",
    );
    let given = |v: &[(&str, f64)]| v.iter().map(|(k, v)| (k.to_string(), Given::from(*v))).collect::<Vec<_>>();
    let load = |m: &Model, v: &[(&str, f64)], s: Option<&ink::lang::Sweeping>| {
        ink::lang::Doc::load_drawing_swept(ink::registry(), &m.0, &[], false, &given(v), s, None).map_err(|(e, _)| e).unwrap()
    };
    let options = |name: &str, hi: f64, v: &[(&str, f64)]| Options {
        fit: false,
        grid: 50.0,
        params: given(v),
        sweep: Some(Sweep { name: name.into(), lo: 0.0, hi, t: 0.0 }),
        ..Options::default()
    };
    // Swept by the param that moves the cable, and by one that does not.
    for (m, name, hi, asked, why) in [
        (&long, "reach", 1.0, ("long", 75.0), "75.0 mm is too short"),
        (&beside, "reach", 1.0, ("aside", 0.0), "lead meets an obstacle"),
        (&beside, "size", 4.0, ("aside", 0.0), "lead meets an obstacle"),
    ] {
        let o = options(name, hi, &[asked]);
        let direct = open(&m.0, &o).err().expect("no such cable");
        assert!(direct.contains(why), "{direct}");
        let e = open_doc(load(m, &[], None), &m.0, &o).err().unwrap_or_else(|| panic!("{name} with {asked:?}: drawn as it was loaded"));
        assert_eq!(e, direct);
        // Loaded with the values, or with others, it is the file opened with none.
        if name == "reach" {
            let none = options(name, hi, &[]);
            let whole = open(&m.0, &none).unwrap();
            let other = if m.0 == long.0 { ("long", 120.0) } else { ("aside", 20.0) };
            let o = open_doc(load(m, &[other], None), &m.0, &none).unwrap_or_else(|e| panic!("{e}"));
            for u in MOMENTS {
                assert!(distances(part(&o, "wires"), u, part(&whole, "wires")) == distances(part(&whole, "wires"), u, part(&whole, "wires")), "{name} at {u}");
            }
        }
    }
    // Loaded knowing a sweep that is not the one asked, it is loaded again.
    let was = ink::lang::Sweeping { name: "reach".into(), lo: 0.0, hi: 0.5, t: 0.0 };
    let o = options("size", 4.0, &[("reach", 1.0)]);
    let (a, whole) = (open_doc(load(&beside, &[("reach", 1.0)], Some(&was)), &beside.0, &o).unwrap(), open(&beside.0, &o).unwrap());
    assert!(distances(part(&a, "wires"), 0.0, part(&whole, "wires")) == distances(part(&whole, "wires"), 0.0, part(&whole, "wires")), "it stops where the old sweep did");
}
