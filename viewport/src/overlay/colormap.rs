//! Colormaps and colorbar ticks: what a scalar value looks like, on the GPU and beside it.

use super::Colormap;

/// Normalize scalar value `v` to `[0, 1]`, handling degenerate ranges and `Coolwarm` center.
pub fn normalize_scalar(v: f32, min: f32, max: f32, colormap: Colormap, center: f32) -> f32 {
    if !v.is_finite() || !min.is_finite() || !max.is_finite() || max <= min {
        return 0.5;
    }
    if colormap == Colormap::Coolwarm && center.is_finite() && center > min && center < max {
        if v <= center {
            return (0.5 * (v - min) / (center - min)).clamp(0.0, 0.5);
        }
        return (0.5 + 0.5 * (v - center) / (max - center)).clamp(0.5, 1.0);
    }
    ((v - min) / (max - min)).clamp(0.0, 1.0)
}

/// Sample a colormap at `t` in `[0, 1]` returning sRGB `[r, g, b]` in `[0, 1]`.
/// Matches `sim_overlay.wgsl` and `web/src/sim_overlay.wgsl` identically.
pub fn colormap_srgb(colormap: Colormap, t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    match colormap {
        Colormap::Viridis => sample_ramp(
            &[
                [0.2670, 0.0049, 0.3294],
                [0.2826, 0.1409, 0.4575],
                [0.2539, 0.2653, 0.5299],
                [0.2068, 0.3718, 0.5531],
                [0.1636, 0.4711, 0.5581],
                [0.1276, 0.5669, 0.5506],
                [0.1347, 0.6586, 0.5176],
                [0.2669, 0.7488, 0.4406],
                [0.4775, 0.8214, 0.3182],
                [0.7414, 0.8734, 0.1496],
                [0.9932, 0.9062, 0.1439],
            ],
            t,
        ),
        Colormap::Inferno => sample_ramp(
            &[
                [0.0015, 0.0005, 0.0139],
                [0.0874, 0.0446, 0.2248],
                [0.2582, 0.0386, 0.4064],
                [0.4163, 0.0902, 0.4329],
                [0.5783, 0.1480, 0.4044],
                [0.7357, 0.2159, 0.3302],
                [0.8650, 0.3168, 0.2261],
                [0.9545, 0.4687, 0.1190],
                [0.9876, 0.6453, 0.0399],
                [0.9644, 0.8439, 0.2734],
                [0.9884, 0.9984, 0.6449],
            ],
            t,
        ),
        Colormap::Coolwarm => sample_ramp(
            &[
                [0.2298, 0.2987, 0.7537],
                [0.3827, 0.5060, 0.9163],
                [0.5529, 0.6902, 0.9961],
                [0.7222, 0.8141, 0.9765],
                [0.8654, 0.8654, 0.8654],
                [0.9592, 0.7686, 0.6784],
                [0.9570, 0.5961, 0.4784],
                [0.8706, 0.3765, 0.3020],
                [0.7057, 0.0156, 0.1502],
            ],
            t,
        ),
        Colormap::Turbo => {
            // Anton Mikhailov's Google AI Turbo polynomial fit (sRGB).
            let t2 = t * t;
            let t3 = t2 * t;
            let t4 = t2 * t2;
            let t5 = t4 * t;
            let r = 0.13572138 + 4.6153926 * t - 42.660324 * t2 + 132.13109 * t3 - 152.9424 * t4 + 59.28638 * t5;
            let g = 0.09140261 + 2.1941884 * t + 4.8429666 * t2 - 14.185034 * t3 + 4.2772985 * t4 + 2.829566 * t5;
            let b = 0.1066733 + 12.641946 * t - 60.582047 * t2 + 110.36277 * t3 - 89.90311 * t4 + 27.34825 * t5;
            [r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)]
        }
    }
}

fn sample_ramp(stops: &[[f32; 3]], t: f32) -> [f32; 3] {
    let n = stops.len() - 1;
    let s = t.clamp(0.0, 1.0) * n as f32;
    let i = (s.floor() as usize).min(n - 1);
    let f = s - i as f32;
    let a = stops[i];
    let b = stops[i + 1];
    [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f]
}

/// Format a numeric tick label with `decimals` decimal places and a true Unicode minus sign (`−`).
pub fn format_tick(value: f64, decimals: usize) -> String {
    let v = if value.abs() < 0.5 * 10f64.powi(-(decimals as i32)) { 0.0 } else { value };
    let s = format!("{v:.decimals$}");
    if let Some(rest) = s.strip_prefix('-') { format!("\u{2212}{rest}") } else { s }
}

/// Choose clean, rounded scientific colorbar ticks inside `[min, max]` with consistent precision.
/// Returns `(normalized_position_0_to_1, formatted_label)` ordered from min to max.
pub fn nice_ticks(min: f32, max: f32, colormap: Colormap, center: f32, target_count: usize) -> Vec<(f32, String)> {
    let (lo, hi) = (f64::from(min), f64::from(max));
    if !lo.is_finite() || !hi.is_finite() {
        return vec![(0.5, "—".into())];
    }
    let span = hi - lo;
    if span.partial_cmp(&1e-12) != Some(std::cmp::Ordering::Greater) {
        let dec = decimal_places_for_step(lo.abs().max(1.0) * 0.1);
        return vec![(0.5, format_tick(lo, dec))];
    }
    let count = target_count.clamp(2, 7);
    let raw_step = span / (count - 1) as f64;
    let step = nice_step(raw_step);
    let mut decimals = decimal_places_for_step(step);
    if decimals == 0 && span < 10.0 {
        decimals = 1;
    }

    let first = (lo / step).ceil() as i64;
    let last = (hi / step).floor() as i64;
    let edge_tol = 0.16 * span;
    let mut vals: Vec<f64> = vec![lo];
    if last >= first && (last - first) <= 12 {
        for k in first..=last {
            let v = k as f64 * step;
            if v > lo + edge_tol && v < hi - edge_tol {
                vals.push(v);
            }
        }
    }
    vals.push(hi);
    // Ensure diverging Coolwarm shows its center tick (usually 0) when strictly interior.
    if colormap == Colormap::Coolwarm && center.is_finite() && f64::from(center) > lo + edge_tol && f64::from(center) < hi - edge_tol {
        let c = f64::from(center);
        if vals.iter().all(|&v| (v - c).abs() > 0.12 * span) {
            vals.push(c);
            vals.sort_by(|a, b| a.total_cmp(b));
        }
    }
    let mut out: Vec<(f32, String)> = Vec::with_capacity(vals.len());
    for v in vals {
        let t = normalize_scalar(v as f32, min, max, colormap, center);
        let is_endpoint = (v - lo).abs() <= 1e-12 * span.max(1.0) || (v - hi).abs() <= 1e-12 * span.max(1.0);
        let mut tick_dec = decimals;
        if is_endpoint && tick_dec < 4 {
            let scale = 10f64.powi(tick_dec as i32);
            if (v - (v * scale).round() / scale).abs() > 1e-3 * span {
                tick_dec += 1;
            }
        }
        let label = format_tick(v, tick_dec);
        if out.last().is_some_and(|(pt, pl)| pl == &label || (t - *pt).abs() < 0.13) {
            continue;
        }
        out.push((t, label));
    }
    out
}

fn nice_step(raw: f64) -> f64 {
    let exp = raw.abs().log10().floor();
    let mag = 10f64.powf(exp);
    let frac = raw / mag;
    let nice = if frac <= 1.5 {
        1.0
    } else if frac <= 3.0 {
        2.0
    } else if frac <= 7.0 {
        5.0
    } else {
        10.0
    };
    nice * mag
}

fn decimal_places_for_step(step: f64) -> usize {
    if !step.is_finite() || step <= 0.0 || step >= 1.0 { 0 } else { ((-step.log10()).ceil() as usize).min(4) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nice_ticks_uses_rounded_labels_and_true_minus() {
        let ticks = nice_ticks(-12.3, 24.7, Colormap::Coolwarm, 0.0, 5);
        assert!(ticks.iter().any(|(t, label)| (*t - 0.5).abs() < 1e-4 && label == "0"));
        assert!(ticks.first().unwrap().1.starts_with('\u{2212}'));
        // Degenerate range never panics or produces NaN.
        let flat = nice_ticks(42.0, 42.0, Colormap::Viridis, 42.0, 4);
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].0, 0.5);
        // Endpoints with extra significant digits (e.g. 0.32 with step 0.1) are not truncated to 0.3.
        let vel = nice_ticks(0.0, 0.32, Colormap::Viridis, 0.16, 5);
        assert_eq!(vel.last().unwrap().1, "0.32");
    }
}
