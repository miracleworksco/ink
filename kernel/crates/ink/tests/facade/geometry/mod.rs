use crate::{Lcg, ROOT, default_view, doc, field};
use ink::eval::{Ctx, eval_point, eval_points};
use ink::lang::{Doc, Value};
use ink::tape::Tape;
use std::f64::consts::PI;
use std::path::Path;

fn view(src: &str) -> ink::view::ModelView {
    default_view(ink::load_str(src, "test", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}")))
}

static CTX: std::sync::LazyLock<Ctx> = std::sync::LazyLock::new(|| Ctx::new(0.0, vec![0.0; 256]));

fn clearance_of(
    a: &std::sync::Arc<Tape>,
    b: &std::sync::Arc<Tape>,
    ctx: &Ctx,
    d: f64,
    lo: [f64; 3],
    hi: [f64; 3],
    finest: f64,
) -> (ink::query::Verdict, Option<([f64; 3], [f64; 3])>) {
    let way = ink::query::Way { grown: a.clone(), covered: b.clone(), lo, hi, swapped: false };
    let (v, pair, _) = ink::query::clearance(&[way], ctx, d, finest, ink::query::BOXES);
    (v, pair)
}

fn empty_at(tape: &std::sync::Arc<Tape>, ctx: &Ctx, lo: [f64; 3], hi: [f64; 3], h: Option<f64>) -> (ink::query::Verdict, f64) {
    let s = ink::query::prove_empty(tape, ctx, lo, hi, h, h.unwrap_or(f64::INFINITY), 0.0);
    (s.verdict, s.res)
}

fn seg_dist(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let [ab, ap] = [b, p].map(|q| [0, 1, 2].map(|i| q[i] - a[i]));
    let t = ((0..3).map(|i| ap[i] * ab[i]).sum::<f64>() / (0..3).map(|i| ab[i] * ab[i]).sum::<f64>()).clamp(0.0, 1.0);
    (0..3).map(|i| (ap[i] - t * ab[i]).powi(2)).sum::<f64>().sqrt()
}

fn volume(src: &str, res: f64) -> f64 {
    use std::sync::Arc;
    let mut d = doc(src);
    let it = d.items("b").unwrap().remove(0);
    let f = d.placed_field(&it);
    let (c, r) = d.clip_reach(f, &CTX);
    let t = Arc::new(Tape::new(&d.g, c));
    let (blo, bhi, _) = ink::query::bounds(&t, &CTX, r.lo, r.hi).unwrap();
    ink::query::integrate(&t, &[None], false, &CTX, blo, bhi, ink::query::Until::Res(res)).sums[0]
}

fn assert_statuses(src: &str, res: Option<f64>) -> Vec<(String, ink::claims::Check)> {
    use ink::claims::{ClaimOptions, run_asserts};
    let mut v = view(src);
    run_asserts(&mut v, None, false, ClaimOptions { res, ..ClaimOptions::default() }).unwrap().asserts.into_iter().map(|a| (a.name, a.check)).collect()
}

fn ranged_view(src: &str, bands: &[(&str, f64, f64)]) -> ink::view::ModelView {
    let d = doc(src);
    let mut ctx = d.ctx(&[], 0.0).unwrap();
    ctx.p_spans = ink::eval::ParamSpans::new(bands.iter().map(|(n, lo, hi)| (d.param_index(n).unwrap() as u32, (*lo, *hi))));
    ink::view::ModelView::new(d, ctx.into_scope())
}

fn toleranced(src: &str) -> Result<ink::view::ModelView, ink::InkError> {
    let mut v = default_view(doc(src));
    let spans = v.declared_spans()?;
    v.set_param_spans(&spans)?;
    Ok(v)
}

fn run_claims(src: &str) -> Vec<(String, ink::claims::Check)> {
    assert_statuses(&format!("(import \"std\")\n{src}"), None)
}

mod claims;
mod clearance;
mod frames;
mod metrics;
mod probes;
mod profiles;
mod ranged;
mod rays;
mod sweeps;
