//! One view of a model: its camera, the box of the picture it fills, its curves, and (for a
//! view along an axis) what its circles are.

use crate::edges::{Scan, Tol};
use crate::features::{
    BrokenRim, HalfBore, InterruptedBore, Notch, PocketItem, Post, Round, SlotItem, broken_rims, detect_pockets, detect_slots, ellipse_axes, half_bores, interrupted_bores,
    notches, posts, round_groove_items, rounds,
};
use crate::fit::{Curve, FitTol, vectorize, vectorize_tangents};
use crate::geom::{P, add, dot, mul, perp, sub};
use crate::model::Model;
use crate::trace::{Camera, Tracer};

pub struct View {
    pub cam: Camera,
    /// The picture's box of what is drawn (the model's box seen by the camera, or a window of it).
    pub lo: P,
    pub hi: P,
    /// The depth rays start at, for a section.
    pub cut: Option<f64>,
    /// The pitch of its rays, model mm.
    pub h: f64,
    pub curves: Vec<Curve>,
    /// Visible smooth-curvature-transition curves (fillet / bend tangent edges).
    pub tangents: Vec<Curve>,
    pub rounds: Vec<Round>,
    /// Rims more than half round that no round is: holes broken into another or out of an edge.
    pub broken: Vec<BrokenRim>,
    /// Circular bores whose walls open below the rim.
    pub interrupted: Vec<InterruptedBore>,
    /// Certified obround/stadium slots seen in this view.
    pub slots: Vec<SlotItem>,
    /// Certified interior prismatic pockets and closed grooves seen in this view.
    pub pockets: Vec<PocketItem>,
    /// Openings cut in from an edge that this view looks square into, and bosses it sees end on, of a
    /// part that is made and not bought.
    pub notches: Vec<Notch>,
    pub posts: Vec<Post>,
    /// The half bores this view looks along: a split housing's, open onto the face it was split at.
    pub half_bores: Vec<HalfBore>,
    /// Candidate off-axis cylindrical bore axes discovered from closed non-circular curves in this view.
    pub off_axes: Vec<[f64; 3]>,
    pub scan: Scan,
}

/// Endpoints of a drawn line may have been moved to meet a corner.
/// Measure its offset on the original edge samples, inside the band in
/// which lines were joined. Require a majority on one straight face.
pub(crate) fn face_offset(chains: &[crate::edges::Chain], centre: P, normal: P, half: f64, visible: bool, ext: f64) -> Option<f64> {
    let band = FitTol::line_band(ext);
    let mut offsets: Vec<_> = chains
        .iter()
        .filter(|c| c.visible == visible)
        .flat_map(|c| &c.pts)
        .filter_map(|&p| {
            let d = sub(p, centre);
            let offset = dot(d, normal);
            (offset.abs() <= band && dot(d, perp(normal)).abs() <= half).then_some(offset)
        })
        .collect();
    let n = offsets.len();
    if n < crate::fit::MIN_LINE {
        return None;
    }
    offsets.sort_unstable_by(f64::total_cmp);
    let median = offsets[n / 2];
    let spread = 2.0 * Tol::for_extent(ext).stop;
    // A second supported line inside the joining band makes this
    // association ambiguous, even if one edge is longer than the other.
    let rival = offsets.windows(crate::fit::MIN_LINE).any(|w| {
        let (a, b) = (w[0], w[w.len() - 1]);
        b - a <= spread && (b < median - spread || a > median + spread)
    });
    (!rival && offsets.iter().filter(|x| (**x - median).abs() <= spread).count() > n / 2).then_some(median)
}

impl View {
    /// Read fitted lengths between the opposite walls before grouping.
    pub(crate) fn measure_pockets(&mut self, precision: &crate::drawing::Precision, ext: f64) {
        for i in 0..self.pockets.len() {
            let p = self.pockets[i];
            if p.ring.is_some() || p.profile.is_some() {
                continue;
            }
            let across = |size: f64, normal: P, span: f64| {
                if !precision.near(false, size) {
                    return size;
                }
                let offset = |side: f64| face_offset(&self.scan.chains, add(p.centre, mul(normal, side * size)), normal, span * 0.5, p.visible, ext);
                match (offset(-0.5), offset(0.5)) {
                    (Some(a), Some(b)) => size + (b - a),
                    _ => {
                        precision.uncertain_face(size);
                        size
                    }
                }
            };
            self.pockets[i] = PocketItem { length: across(p.length, p.u, p.width), width: across(p.width, perp(p.u), p.length), ..p };
        }
    }

    /// The view of a model through a camera, rays `h` apart, over `window` (the whole model
    /// where none). `hidden` keeps the edges behind what is seen; `features` reads its circles.
    pub fn new(model: &Model, cam: Camera, cut: Option<f64>, hidden: bool, h: f64, window: Option<(P, P)>, features: bool) -> View {
        View::build(model, cam, cut, hidden, h, window, features, true)
    }

    /// As `new`, without scanning smooth tangent edges (for auxiliary hole-detection views).
    pub fn without_tangents(model: &Model, cam: Camera, cut: Option<f64>, hidden: bool, h: f64, window: Option<(P, P)>, features: bool) -> View {
        View::build(model, cam, cut, hidden, h, window, features, false)
    }

    fn build(model: &Model, cam: Camera, cut: Option<f64>, hidden: bool, h: f64, window: Option<(P, P)>, features: bool, with_tangents: bool) -> View {
        let (lo, hi, _) = cam.window(model.lo, model.hi);
        let (lo, hi) = window.unwrap_or((lo, hi));
        let ext = model.extent();
        let pad = 3.0 * h;
        let clock = std::time::Instant::now();
        let timing = std::env::var_os("INK_DRAW_TIMING").is_some();
        // Without hidden edges or features to read, rays stop at what is seen.
        let tracer = Tracer::of(model, cam, ([lo[0] - pad, lo[1] - pad], [hi[0] + pad, hi[1] + pad]), 8.0 * h, cut, !hidden && !features, None);
        let tiles = clock.elapsed();
        let tol = Tol::for_extent(ext);
        let scan = if with_tangents { Scan::with_tangents(&tracer, (lo, hi), h, &tol, hidden) } else { Scan::new(&tracer, (lo, hi), h, &tol, hidden) };
        let scanned = clock.elapsed();
        let curves = vectorize(&scan.chains, &FitTol { exact: FitTol::line_tolerance(ext), h });
        let tangents = vectorize_tangents(&scan.tangent_chains, &curves, &FitTol { exact: 2e-6 * ext, h });
        let mut view = View {
            cam,
            lo,
            hi,
            cut,
            h,
            curves,
            tangents,
            rounds: Vec::new(),
            broken: Vec::new(),
            interrupted: Vec::new(),
            slots: Vec::new(),
            pockets: Vec::new(),
            notches: Vec::new(),
            posts: Vec::new(),
            half_bores: Vec::new(),
            off_axes: Vec::new(),
            scan,
        };
        let fitted = clock.elapsed();
        let name = model.target.as_deref().unwrap_or(&model.name);
        if features {
            view.rounds = rounds(&view, &tracer, ext);
            view.broken = broken_rims(&view, &tracer, ext, &view.rounds);
            let tr = clock.elapsed();
            if with_tangents {
                view.interrupted = interrupted_bores(&tracer, &view.rounds, ext);
                view.slots = detect_slots(&view, &tracer, ext);
                let ts = clock.elapsed();
                view.pockets = detect_pockets(&view, &tracer, &view.slots, ext);
                view.pockets.extend(round_groove_items(&view.rounds, ext));
                let tp = clock.elapsed();
                view.half_bores = half_bores(model, &view, &tracer, ext);
                view.off_axes = ellipse_axes(&view, &tracer, ext);
                let ta = clock.elapsed();
                if model.parts.iter().any(|p| p.kind == crate::model::PartKind::Fabricated) {
                    view.notches = notches(&view, &tracer, ext);
                    view.posts = posts(&view, &tracer, ext);
                }
                if timing {
                    let te = clock.elapsed() - ta;
                    eprintln!("  {name} {:?} rounds {:.3?}, slots {:.3?}, pockets {:.3?}, axes {:.3?}, notches and posts {te:.3?}", cam.d, tr - fitted, ts - tr, tp - ts, ta - tp);
                }
            }
        }
        if timing {
            eprintln!(
                "view {name} {:?} cut={cut:?} hidden={hidden} {}x{}: tiles {tiles:.2?}, scan {:.2?}, fit {:.2?}, rounds {:.2?}; {} chains, {} tangent chains",
                cam.d,
                view.scan.nx,
                view.scan.ny,
                scanned - tiles,
                fitted - scanned,
                clock.elapsed() - fitted,
                view.scan.chains.len(),
                view.scan.tangent_chains.len()
            );
        }
        view
    }
}

#[test]
fn a_dimension_uses_the_traced_face_away_from_the_corner() {
    let line = |x: f64, n: usize| crate::edges::Chain { pts: (0..n).map(|i| [x, i as f64]).collect(), part: 0, visible: true, closed: false };
    let mut face = line(20.0, 10);
    face.pts[0][0] += 0.00002;
    let measure = |edges: &[_]| face_offset(edges, [20.00001, 5.0], [1., 0.], 5., true, 80.);
    assert_eq!(20.00001 + measure(std::slice::from_ref(&face)).unwrap(), 20.0);
    assert!(measure(&[face, line(20.00006, 5)]).is_none());
}
