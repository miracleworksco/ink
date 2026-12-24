use crate::worked;
use ink_lang::loose::{GAP, at_start, loose};
use ink_lang::view::ModelView;
use ink_lang::{Doc, Registry};
use std::path::Path;

static CORE: Registry = Registry::new(&[]);

/// Cubes 10 mm on a side in a row 0.5 mm apart, then `more`.
fn row(n: usize, more: &str) -> String {
    let mut src = String::from("(import \"std\")\n(t-span 0 1s)\n(def side (estimate-when 10 (> (+ 0.5 (/ t 1s)) 0) \"needs positive\"))\n");
    src += "(require positive (value side > 0))\n(body cube (shape (box 10 10 10)))\n(assembly root\n";
    for i in 0..n {
        src += &format!("  (instance c{i} cube (at (move {} {} 0)))\n", 10.5 * (i % 50) as f64, 10.5 * (i / 50) as f64);
    }
    src + more + ")\n"
}

fn view(src: &str) -> ModelView {
    let doc = Doc::load_str_in(&CORE, src, "row", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let (ctx, _) = doc.ctx_at(&[], 0.5).unwrap();
    let mut v = ModelView::new(doc, ctx);
    v.set_motion(v.doc.t_span).unwrap();
    v
}

/// In a process of its own (`ran_alone`): the deadline is the process's.
#[test]
fn a_loose_check_cut_short_by_the_deadline_is_no_answer_and_leaves_the_view_as_it_was() {
    if crate::ran_alone("loose_stopped::a_loose_check_cut_short_by_the_deadline_is_no_answer_and_leaves_the_view_as_it_was") {
        return;
    }
    // SAFETY: alone in its process (`ran_alone`); no ink work has started.
    // On one thread, so that it can do no more work than there is time before a deadline.
    unsafe {
        std::env::set_var("INK_NO_CACHE", "1");
        std::env::set_var("RAYON_NUM_THREADS", "1");
    }
    ink_kernel::stop::at(4e9);

    // `side` is an estimate whose condition reads t, so moving the moment solves it again; `f` turns its z about x twice,
    // whose length the motion proves over the span in pieces. Neither may run again under a passed deadline to put the
    // view back, where the proof stops unfinished and the solve may not run.
    let turning = "(axes (origin 0 0 0) (x 1 0 0) (z 0 (cos (* 720deg/s t)) (sin (* 720deg/s t))))";
    let mut v = view(&row(9, &format!("  (instance f cube (at {turning} (move 0 30 (* 5 (/ t 1s)))))\n")));
    let items = v.doc.default_items().unwrap();
    let state = |v: &ModelView| (v.motion, v.ctx.t, v.ctx.t_span, v.ctx.params.iter().map(|x| x.to_bits()).collect::<Vec<_>>(), v.unsolved.len());
    let before = state(&v);
    let (cut, own) = ink_kernel::stop::within(0.0, || at_start(&mut v, &items, &[], GAP));
    assert!(matches!(cut, Ok(None)) && own && !ink_kernel::stop::reached(), "{:?}", cut.map_err(|e| e.message));
    assert_eq!(state(&v), before, "the view's motion, moment and solved params are put back as they were");
    assert_eq!(at_start(&mut v, &items, &[], GAP).unwrap(), Some(vec![vec!["root/f".to_string()]]));
    assert_eq!(state(&v), before);
    assert_eq!(at_start(&mut v, &items, &[("root/f".into(), "root/c0".into())], GAP).unwrap(), Some(vec![]));

    // What each takes when nothing stops it, in work done (`worked`): stopped, it is to do little of that.
    let work = |f: &mut dyn FnMut()| {
        let start = worked();
        f();
        worked() - start
    };
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();

    // A deadline already passed stops it at once: not after pairing every one of 6,000 parts it has no box for, 18 million
    // pairs, as the parts its deadline left unbounded once were.
    let src = row(6000, "");
    let items = view(&src).doc.default_items().unwrap();
    let (mut v, mut free) = (view(&src), view(&src));
    let whole = work(&mut || assert!(loose(&mut free, &items, &[], GAP).unwrap().is_some()));
    let done = work(&mut || assert!(ink_kernel::stop::within(0.0, || loose(&mut v, &items, &[], GAP).unwrap()).0.is_none()));
    assert!(done < 0.1 * whole, "{done} s of {whole} s of work");

    // Balls 10 mm across on a checkerboard 10.5 mm square: each box comes within 1 mm of its diagonal neighbours' while
    // the balls stay 4.8 mm apart, so every pair the sweep finds is left to the claim. A deadline passing mid-way stops it
    // there.
    let mut src = String::from("(import \"std\")\n(body ball (shape (sphere 5)))\n(assembly root\n");
    for i in 0..40 {
        for j in (i % 2..40).step_by(2) {
            src += &format!("  (instance b{i}-{j} ball (at (move {} {} 0)))\n", 10.5 * i as f64, 10.5 * j as f64);
        }
    }
    src += ")\n";
    let items = view(&src).doc.default_items().unwrap();
    let (mut v, mut free) = (view(&src), view(&src));
    let whole = work(&mut || assert!(loose(&mut free, &items, &[], GAP).unwrap().is_some()));
    let done = work(&mut || {
        let (cut, own) = ink_kernel::stop::within(0.1 * whole / (4e9 - now()), || loose(&mut v, &items, &[], GAP).unwrap());
        assert!(cut.is_none() && own, "{:?}", cut.map(|c| c.len()));
    });
    assert!(done < 0.5 * whole, "{done} s of {whole} s of work");

    // 8,192 cubes 2^-16 mm on a side, 2^-15 mm apart in a row: their boxes are apart, but grown by half the gap every one
    // meets every other, 33,550,336 pairs. A deadline passed as the sweep starts, or passing during it, stops the sweep
    // there, before it makes and sorts them all.
    let (side, step) = (2f64.powi(-16), 2f64.powi(-15));
    let grown: Vec<Option<([f64; 3], [f64; 3], f64)>> =
        (0..8192).map(|i| Some(([i as f64 * step - GAP / 2.0, -GAP / 2.0, -GAP / 2.0], [i as f64 * step + side + GAP / 2.0, side + GAP / 2.0, side + GAP / 2.0], 0.0))).collect();
    let all = vec![true; grown.len()];
    let sweep = || ink_lang::pairs::candidate_pairs(&grown, &all, &[], &[]).map(|p| p.0.len());
    let whole = work(&mut || assert_eq!(sweep(), Some(33_550_336)));
    let done = work(&mut || assert_eq!(ink_kernel::stop::within(0.0, sweep).0, None));
    assert!(done < 0.1 * whole, "{done} s of {whole} s of work");
    let done = work(&mut || assert_eq!(ink_kernel::stop::within(0.1 * whole / (4e9 - now()), sweep), (None, true)));
    assert!(done < 0.5 * whole, "{done} s of {whole} s of work");
}
