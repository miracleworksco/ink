use super::*;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static LIVE: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

struct Made;

impl Made {
    fn new() -> Made {
        MOST.fetch_max(LIVE.fetch_add(1, Relaxed) + 1, Relaxed);
        Made
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Relaxed);
    }
}

#[derive(Clone)]
struct Held(Arc<Mutex<Option<Made>>>);

struct Fill;

impl Question for Fill {
    type State = Held;
    type Witness = ();
    fn test(&self, n: &Node<Held>) -> Test<Held, ()> {
        *n.state.0.lock().unwrap() = Some(Made::new());
        Test::Settled
    }
    fn seek(&self, _: &Node<Held>) -> Option<()> {
        None
    }
}

#[test]
fn small_rounds_split_on_the_caller_and_large_rounds_keep_the_order() {
    struct Tracked(Arc<Mutex<Vec<std::thread::ThreadId>>>);
    impl Clone for Tracked {
        fn clone(&self) -> Self {
            self.0.lock().unwrap().push(std::thread::current().id());
            Self(self.0.clone())
        }
    }
    impl Drop for Tracked {
        fn drop(&mut self) {
            self.0.lock().unwrap().push(std::thread::current().id());
        }
    }
    let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
    pool.install(|| {
        let caller = std::thread::current().id();
        for count in [1, 8, 9, BATCH] {
            let threads = Arc::new(Mutex::new(Vec::new()));
            let roots = || {
                (0..count)
                    .map(|i| {
                        let n = Node {
                            b: [I { lo: i as f64 * 4.0, hi: i as f64 * 4.0 + 2.0 }, I::point(0.0), I::point(0.0)],
                            ctx: Arc::new(Ctx::new(0.0, vec![])),
                            state: Tracked(threads.clone()),
                        };
                        (n, Test::<_, ()>::Open { bound: 0.0, smear: Smear { space: [1.0, 0.0, 0.0], ..Default::default() }, state: Tracked(threads.clone()) })
                    })
                    .collect()
            };
            let mut expected = Search::start(roots(), Precision::holds(0.01));
            let batch = expected.begin(10000, count, None, || false).unwrap_or_else(|_| panic!("open roots"));
            let want: Vec<_> = batch.iter().flat_map(|o| halve(o).into_iter().map(|n| n.b)).collect();
            let mut s = Search::start(roots(), Precision::holds(0.01));
            threads.lock().unwrap().clear();
            let mut got = Vec::new();
            let outcome = s.round_by(10000, count, |nodes| {
                got.extend(nodes.iter().map(|n| n.b));
                nodes.iter().map(|_| Test::Settled).collect()
            });
            let outcome = outcome.or_else(|| s.round_by(10000, count, |_| panic!("all halves settled")));
            assert!(matches!(outcome, Some(Outcome::Proven)));
            assert_eq!(got, want, "{count} parents: identical ordered boxes");
            if count <= 8 {
                let ids = threads.lock().unwrap();
                assert!(!ids.is_empty() && ids.iter().all(|id| *id == caller), "small rounds stay on the caller: {ids:?}");
            }
        }
    });
}

fn unit_segment() -> Node<()> {
    Node { b: [I::new(0.0, 1.0), I::point(0.0), I::point(0.0)], ctx: Arc::new(Ctx::new(0.0, vec![])), state: () }
}

#[test]
fn a_stuck_box_ended_by_a_witness_is_never_halved() {
    struct Near {
        finds: f64,
    }
    impl Question for Near {
        type State = ();
        type Witness = ();
        fn test(&self, n: &Node<()>) -> Test<(), ()> {
            Test::Open { bound: n.b[0].lo, smear: Smear { space: [1.0, 0.0, 0.0], ..Default::default() }, state: () }
        }
        fn seek(&self, n: &Node<()>) -> Option<()> {
            (n.b[0].hi - n.b[0].lo <= self.finds).then_some(())
        }
    }
    for finds in [0.25, 0.5] {
        let search = || {
            let mut s = Search::new(&Near { finds }, vec![unit_segment()], Precision::holds(0.25));
            assert!(s.round(&Near { finds }, 1000).is_none(), "halves at 0.5");
            assert!(matches!(s.round(&Near { finds }, 1000), Some(Outcome::Found(()))), "quarters stuck, a witness");
            s
        };
        let mut s = search();
        s.settle_from(0.5);
        match s.round(&Near { finds: 0.0 }, 1000) {
            Some(Outcome::Unknown(u)) => {
                assert_eq!((u.ended, u.bound, u.cells), (Ended::Finest, 0.0, 2));
                assert_eq!(u.cell.map(|c| (c[0][0], c[1][0])), Some((0.0, 0.25)));
            }
            _ => panic!("unknown at the stuck box ({finds})"),
        }
        let mut s = search();
        s.settle_from(0.0);
        assert!(matches!(s.round(&Near { finds: 0.0 }, 1000), Some(Outcome::Proven)), "{finds}");
    }
}

#[test]
fn a_stuck_box_ends_the_proof_and_the_hunt_finds_a_witness_elsewhere() {
    struct Fails(Option<f64>);
    impl Question for Fails {
        type State = ();
        type Witness = f64;
        fn test(&self, n: &Node<()>) -> Test<(), f64> {
            let x = n.b[0];
            match self.0 {
                Some(a) if x.hi - x.lo <= 1.0 / 1024.0 && x.lo <= a && a <= x.hi => Test::Found(a),
                _ => Test::Open { bound: 0.0, smear: Smear { space: [1.0, 0.0, 0.0], ..Default::default() }, state: () },
            }
        }
        fn seek(&self, _: &Node<()>) -> Option<f64> {
            None
        }
    }
    let run = |q: &Fails| {
        let mut s = Search::new(q, vec![unit_segment()], Precision::holds(1.0 / 65536.0));
        let Outcome::Unknown(u) = s.finish(q, 100_000) else { panic!("the proof ends at a stuck box") };
        assert_eq!((u.ended, u.hunt, u.cell.map(|c| c[0][0] < 0.5)), (Ended::Finest, None, Some(true)));
        let proof = s.tested();
        s.hunt();
        (s.finish(q, 100_000), proof, s)
    };
    let (found, proof, s) = run(&Fails(Some(0.9)));
    assert!(matches!(found, Outcome::Found(0.9)), "the hunt finds it");
    assert!(proof < 4096 && s.sought() < 10_000, "{proof} boxes, then {} hunting", s.sought());
    let (none, proof, s) = run(&Fails(None));
    let Outcome::Unknown(u) = none else { panic!("none to find") };
    let hunt = u.hunt.expect("a hunt");
    assert_eq!((u.ended, hunt.stopped, hunt.cells), (Ended::Finest, HuntEnd::Cap, s.sought()));
    assert!(proof <= hunt.cells && hunt.cells < proof + 2 * BATCH, "{proof} boxes, then {} hunting", hunt.cells);
    assert!(u.cell.is_some_and(|c| c[1][0] - c[0][0] <= 1.0 / 65536.0), "the box that ended the proof: {:?}", u.cell);
}

#[test]
fn a_side_at_the_finest_keeps_no_input_from_being_halved() {
    // As a cell over a field's step: it spreads further along its side, already at the
    // finest, than along its input, and is settled over a quarter of the input's span.
    struct Stepped;
    impl Question for Stepped {
        type State = ();
        type Witness = ();
        fn test(&self, n: &Node<()>) -> Test<(), ()> {
            let (lo, hi) = n.ctx.p_spans.get(0).expect("a span");
            match hi - lo > 0.25 {
                true => Test::Open { bound: 0.0, smear: Smear { space: [10.0, 0.0, 0.0], params: vec![(0, 1.0)], ..Default::default() }, state: () },
                false => Test::Settled,
            }
        }
        fn seek(&self, _: &Node<()>) -> Option<()> {
            None
        }
    }
    let ctx = Ctx { p_spans: ink_core::eval::ParamSpans::new([(0, (0.0, 1.0))]), ..Ctx::new(0.0, vec![0.5]) };
    let root = Node { b: [I::new(0.0, 0.5), I::point(0.0), I::point(0.0)], ctx: Arc::new(ctx.into_scope()), state: () };
    let mut s = Search::new(&Stepped, vec![root], Precision::holds(1.0));
    assert!(matches!(s.finish(&Stepped, 1000), Outcome::Proven), "not stuck at the finest");
    assert_eq!(s.tested(), 7, "the input halved twice");
}

#[test]
fn a_share_that_is_not_a_number_is_as_large_as_any() {
    let s = Smear { space: [f64::NAN, 1.0, 0.0], params: vec![(3, f64::NAN), (4, 2.0)], t: f64::NAN, still: [false; 3] }.weighed();
    assert_eq!((s.space, s.params, s.t), ([f64::INFINITY, 1.0, 0.0], vec![(3, f64::INFINITY), (4, 2.0)], f64::INFINITY));
}

#[test]
fn a_proof_that_is_not_closing_ends_at_an_eighth_of_its_boxes() {
    struct Halves;
    impl Question for Halves {
        type State = ();
        type Witness = ();
        fn test(&self, n: &Node<()>) -> Test<(), ()> {
            match n.b[0].hi - n.b[0].lo > 1.0 / 65536.0 {
                true => Test::Open { bound: 0.0, smear: Smear { space: [1.0, 0.0, 0.0], ..Default::default() }, state: () },
                false => Test::Settled,
            }
        }
        fn seek(&self, _: &Node<()>) -> Option<()> {
            None
        }
    }
    let run = |limit: usize| {
        let mut s = Search::new(&Halves, vec![unit_segment()], Precision::holds(1e-9));
        let o = s.finish(&Halves, limit);
        (o, s.tested())
    };
    let (o, tested) = run(50_000);
    assert!(matches!(o, Outcome::Unknown(Undecided { ended: Ended::Limit, .. })) && tested < 50_000 / 4, "{tested} boxes");
    let (o, tested) = run(100_000);
    assert!(matches!(o, Outcome::Unknown(Undecided { ended: Ended::Limit, .. })) && tested >= 100_000, "{tested} boxes");
    assert!(matches!(run(200_000).0, Outcome::Proven));
}

#[test]
fn a_root_goes_with_its_test() {
    let roots = (0..4096).map(|_| Node { b: [I { lo: f64::NEG_INFINITY, hi: f64::INFINITY }; 3], ctx: Arc::new(Ctx::new(0.0, vec![])), state: Held(Arc::default()) }).collect();
    let s = Search::new(&Fill, roots, Precision::holds(1.0));
    assert!(s.tested() == 4096 && MOST.load(Relaxed) <= rayon::current_num_threads(), "{} made at once", MOST.load(Relaxed));
}
