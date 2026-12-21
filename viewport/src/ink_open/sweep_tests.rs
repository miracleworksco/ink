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
