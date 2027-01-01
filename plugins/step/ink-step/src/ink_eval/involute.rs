//! The angular boundary of std's external tooth field. Below the base
//! circle the flank is radial at level zero and curved at positive levels.
use super::*;
use cad_values::{Loop2, Seg2, Vec2};

fn refuse(why: &str) -> EvalError {
    EvalError::Refused(Refusal::new("involute-external-2d", "freeform-profile", why, "Check the tooth spacing and root radius, or export a faceted model with `ink mesh`."))
}

// Cubic Hermite spans preserve the tangent at each join. Split until samples
// agree within 0.5 µm. Keep every supplied span end as a real vertex.
fn fit(f: &impl Fn(f64) -> (Vec2, Vec2), a: f64, b: f64, out: &mut Vec<[Vec2; 4]>, depth: usize) -> Result<(), EvalError> {
    let ((p0, d0), (p3, d3)) = (f(a), f(b));
    let p1 = p0 + d0 * ((b - a) / 3.);
    let p2 = p3 - d3 * ((b - a) / 3.);
    if (1..8).all(|i| {
        let u = i as f64 / 8.;
        let v = 1. - u;
        let d = p0 * v.powi(3) + p1 * (3. * v * v * u) + p2 * (3. * v * u * u) + p3 * u.powi(3) - f(a + (b - a) * u).0;
        d.x.hypot(d.y) <= 0.0005
    }) {
        out.push([p0, p1, p2, p3]);
        return Ok(());
    }
    if depth == 0 {
        return Err(refuse("Unresolved freeform profile span"));
    }
    let mid = (a + b) * 0.5;
    fit(f, a, mid, out, depth - 1)?;
    fit(f, mid, b, out, depth - 1)
}

// std.ink's half-angle series for t - atan(t). Use the same finite
// expansion even on small pinions where the truncation is measurable.
// Return the angle and r times its radial derivative. For r above the
// base circle, r dw/dr = (1 - w⁴)/(4w). Both results vanish at w = 0.
fn involute(t: f64) -> (f64, f64) {
    let w = t / (1. + t.hypot(1.));
    let u = w * w;
    let (sum, slope) = (0..12).rev().fold((0., 0.), |(acc, slope), j| {
        let power = (2 * j + 3) as f64;
        let c = 1. + (if j % 2 == 0 { 1. } else { -1. }) / power;
        (acc * u + c, slope * u + power * c)
    });
    (2. * w * u * sum, 0.5 * w * (1. - u * u) * slope)
}

pub(super) fn external(args: &[Val], level: f64) -> Result<Val, EvalError> {
    let [n, module, pa, backlash, shift] = args else { return Err(refuse("Expected five involute parameters")) };
    let (n, m, pa, backlash, shift) = (as_num(n)?, as_num(module)?, as_num(pa)?.to_radians(), as_num(backlash)?, as_num(shift)?);
    let pitch = 0.5 * m * n;
    let base = pitch * pa.cos();
    // r (th - psi) <= level gives th <= psi + level/r. For positive
    // levels this decreases outwards, so checking the root catches any
    // overlap and there is at most one apex. Insets can reverse that slope.
    if level < 0. {
        return Err(refuse("Negative involute levels can split the teeth from the root disc"));
    }
    let tip = pitch + m * (1. + shift) + level;
    let root = pitch - m * (1.25 - shift) + level;
    if !(n.fract() == 0. && (2.0..=1024.).contains(&n) && root > 0. && base > 0. && tip > root.max(base) && tip.is_finite() && (0.0..PI / 2.).contains(&pa)) {
        return Err(refuse("Invalid or unsupported involute dimensions or tooth count"));
    }
    let step = 2. * PI / n;
    let half = step / 4. + involute(pa.tan()).0 + 2. * shift * pa.tan() / n - 0.5 * backlash / pitch;
    // t is the roll angle. The usual involute has zero velocity at t=0.
    // Use t² = u(u+1), so dr/du is nonzero even at the base.
    let roll = |r: f64| (((r / base).powi(2) - 1.).max(0.) + 0.25).sqrt() - 0.5;
    // Continue below the base with the same dr/du. Keep exact radial
    // lines there when unshifted, otherwise fit up to the base separately.
    let radial = root < base && level == 0.;
    let lo = if root < base && !radial { 2. * (root / base - 1.) } else { roll(root) };
    let mut hi = roll(tip);
    let section = |u: f64| {
        let t = if u < 0. { 0. } else { (u * (u + 1.)).sqrt() };
        let r = if u < 0. { base * (1. + 0.5 * u) } else { base * t.hypot(1.) };
        let (inv, slope) = involute(t);
        (r, half - inv + level / r, slope + level / r)
    };
    let width = |u| section(u).1;
    let (foot, top) = (width(lo), width(hi));
    if !(foot < step / 2. && foot > 0.) {
        return Err(refuse("Involute flanks overlap or disappear at the root circle"));
    }
    let polar = |r, a: f64| Vec2::new(a.cos(), a.sin()) * r;
    let arc = |radius, start, sweep| Seg2::Arc { center: Vec2::ZERO, radius, start, sweep };
    // A pointed tooth ends at the first meeting of the flanks. A
    // subsequent planar intersection may trim it below that point.
    if top <= 0. {
        let mut left = lo;
        for _ in 0..60 {
            let mid = (left + hi) / 2.;
            if width(mid) > 0. {
                left = mid;
            } else {
                hi = mid;
            }
        }
    }
    let flank = |u: f64| {
        let (r, angle, slope) = section(u);
        let dr = if u < 0. { 0.5 * base } else { base * (u + 0.5) * (base / r) };
        let e = polar(1., angle);
        (e * r, (e + Vec2::new(e.y, -e.x) * slope) * dr)
    };
    let mut spans = Vec::new();
    if lo < 0. && hi > 0. {
        fit(&flank, lo, 0., &mut spans, 8)?;
        fit(&flank, 0., hi, &mut spans, 8)?;
    } else {
        fit(&flank, lo, hi, &mut spans, 8)?;
    }
    let mut segs = Vec::new();
    for i in 0..n as usize {
        let a = i as f64 * step;
        let (sin, cos) = a.sin_cos();
        let turn = |p: Vec2| Vec2::new(cos * p.x - sin * p.y, sin * p.x + cos * p.y);
        if radial {
            segs.push(Seg2::Line { a: polar(root, a - foot), b: polar(base, a - foot) });
        }
        for span in &spans {
            let [p0, p1, p2, p3] = span.map(|p| turn(Vec2::new(p.x, -p.y)));
            segs.push(Seg2::Cubic { p0, p1, p2, p3 });
        }
        if top > 0. {
            segs.push(arc(tip, a - top, 2. * top));
        }
        for span in spans.iter().rev() {
            let [p3, p2, p1, p0] = span.map(turn);
            segs.push(Seg2::Cubic { p0, p1, p2, p3 });
        }
        if radial {
            segs.push(Seg2::Line { a: polar(base, a + foot), b: polar(root, a + foot) });
        }
        segs.push(arc(root, a + foot, step - 2. * foot));
    }
    Ok(Val::Profile(Profile2D {
        regions: vec![Region2 { outer: Loop2 { segs }, holes: vec![] }],
        provenance: vec!["freeform".into(), "involute-external-2d".into()],
        ..Default::default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearance_curves_the_flank_even_below_the_base() {
        let args = [20., 1., 20., 0.1, 0.].map(|x| Val::Num(x, false));
        let Val::Profile(profile) = external(&args, 0.3).unwrap() else { panic!() };
        let segs = &profile.regions[0].outer.segs;
        let [Seg2::Cubic { p0, p3, .. }, Seg2::Cubic { p0: next, .. }, ..] = segs.as_slice() else { panic!() };
        let base = 10. * 20_f64.to_radians().cos();
        assert_eq!(p3, next);
        assert!((p0.x.hypot(p0.y) - 9.05).abs() < 1e-12);
        assert!((p3.x.hypot(p3.y) - base).abs() < 1e-12);
        assert!((p3.y.atan2(p3.x) - p0.y.atan2(p0.x) - 0.3 * (1. / 9.05 - 1. / base)).abs() < 1e-12);
        assert!(matches!(external(&args, -0.1), Err(EvalError::Refused(_))));
        assert!(matches!(external(&args, 1.), Err(EvalError::Refused(_))));
    }

    #[test]
    fn pinion_flanks_leave_the_base_radially_and_meet_at_the_apex() {
        // A shifted ten-tooth pinion whose flanks meet below the tip circle.
        let args = [10., 1.27, 14.5, -0.0351, 1.].map(|x| Val::Num(x, false));
        let Val::Profile(profile) = external(&args, 0.).unwrap() else { panic!() };
        let segs = &profile.regions[0].outer.segs;
        let mut apexes = 0;
        for pair in segs.windows(2) {
            match pair {
                [Seg2::Line { a, b }, Seg2::Cubic { p0, p1, .. }] => {
                    let (u, v) = (*b - *a, *p1 - *p0);
                    assert!(u.x * v.x + u.y * v.y > 0.);
                    assert!((u.x * v.y - u.y * v.x).abs() < 1e-12);
                }
                [Seg2::Cubic { p2, p3, .. }, Seg2::Cubic { p0, p1, .. }] => {
                    let d = *p3 - *p0;
                    assert!(d.x.hypot(d.y) < 1e-12);
                    let (u, v) = (*p3 - *p2, *p1 - *p0);
                    if (p3.x * u.x + p3.y * u.y) > 0. && (p0.x * v.x + p0.y * v.y) < 0. {
                        apexes += 1;
                    } else {
                        assert!((u.x * v.y - u.y * v.x).abs() < 1e-12);
                    }
                }
                _ => {}
            }
        }
        assert_eq!(apexes, 10);
    }
}
