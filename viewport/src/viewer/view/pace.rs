//! How big a picture to draw, and when: the share of the window's pixels a picture can afford
//! in its time, moving or at rest.

use super::Look;

pub const MOVING_MS: f64 = 1000.0 / 60.0;
pub const STILL_MS: f64 = 250.0;
pub const BESIDE_MS: f64 = 2.0;
pub const REST_S: f64 = 0.1;
pub const STEPS: f64 = 8.0;
pub const SPARE: f64 = 0.8;
pub const MOST_MS: f64 = 1000.0;
pub const LEAST: f64 = 1.0 / 16.0;
pub const SAMPLES: u32 = 16;
pub const LOOK_EVERY: u32 = 4;
pub const EASY: f64 = 0.5;

pub(super) fn no_look(was: Option<(f64, f64, f64)>, budget: f64, since: u32, every: u32) -> bool {
    was.is_some_and(|(share, ms, _)| ms <= budget && (every > 1 && share >= 1.0 && ms <= EASY * budget || since + 1 < every))
}

pub fn share_within(full_ms: f64, budget_ms: f64) -> f64 {
    if full_ms > budget_ms { (budget_ms / full_ms).sqrt().max(LEAST) } else { 1.0 }
}

pub(super) fn resting_share(estimate: Option<(f64, Option<f64>)>, prev_share: Option<f64>, still_ms: f64) -> f64 {
    let Some((trial_ms, measured_ms)) = estimate else {
        return if prev_share.is_some_and(|s| s < 0.35) { 0.45 } else { 1.0 };
    };
    let preview = share_within(trial_ms, MOST_MS);
    measured_ms.map_or(preview, |ms| preview.min(share_within(ms, still_ms)))
}

pub(super) fn resting_samples(share: f64, look: Look, ms: f64, most: u32) -> u32 {
    if share < 1.0 {
        0
    } else if look == Look::Plain || ms > MOST_MS {
        1
    } else {
        most.max(1)
    }
}

/// A moving picture with ghosts in it, for the share it is given (each way, as they all are): that of its solid parts, and how
/// much coarser its ghosts are traced, the logarithm of a block's side (lit/veil_fill.wgsl). They are nearly all it costs, so
/// for what a picture alike throughout takes at an eighth, its solid parts are at a quarter or a half.
/// (Never all the solid parts' pixels: what is traced is put by in the veil's room past the picture's own.)
pub fn with_ghosts(share: f64) -> (f64, u32) {
    match share {
        // (The least there is, where the budget is spent: as it is.)
        s if s < 0.125 => (s, 0),
        s if s < 0.25 => (0.25, 1),
        s if s < 0.375 => (0.5, 2),
        s if s < 0.5 => (0.5, 1),
        s if s < 0.75 => (0.75, 1),
        s if s < 1.0 => (0.875, 1),
        _ => (1.0, 0),
    }
}

/// What the last step of `with_ghosts` asks of them: from this share, all their pixels are so many times what they were traced for.
pub const ALL_GHOSTS: (f64, f64) = (0.875, 5.3);

/// Which pixel of a block of `1 << log` a side the `n`th picture traces: each once in turn, and far from the one before.
pub fn traced(log: u32, n: u32) -> (u32, u32) {
    let bit = |k: u32| n >> k & 1;
    (0..log).fold((0, 0), |(x, y), k| (x << 1 | (bit(2 * k) ^ bit(2 * k + 1)), y << 1 | bit(2 * k)))
}

pub fn stepped(was: f64, full_ms: f64, budget_ms: f64) -> f64 {
    let step = |budget: f64| ((share_within(full_ms, budget) * STEPS).floor() / STEPS).max(LEAST);
    let (fits, roomy) = (step(budget_ms), step(budget_ms * SPARE));
    if fits < was { fits } else { was.max(roomy) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Remembered {
    pub top: f64,
    pub then: Option<f64>,
    pub wait: u32,
    pub since: u32,
    pub fitted: u32,
}
pub type Ceiling = Option<Remembered>;
pub const AGAIN: f64 = 0.85;
pub const WAIT_FIRST: u32 = 8;
pub const WAIT_MOST: u32 = 128;

pub fn measured_step(was: f64, ms: f64, budget_ms: f64, ceiling: &mut Ceiling) -> f64 {
    let step = 1.0 / STEPS;
    if let Some(Remembered { then: then @ None, .. }) = ceiling {
        *then = Some(ms);
    }
    let down = |to: f64, ceiling: &mut Ceiling| {
        *ceiling = Some(match *ceiling {
            None => Remembered { top: was, then: None, wait: WAIT_FIRST, since: 0, fitted: 0 },
            Some(c) if was >= c.top => Remembered { top: c.top, then: None, wait: (2 * c.wait).min(WAIT_MOST), since: 0, fitted: 0 },
            Some(c) => Remembered { top: was, then: None, since: 0, fitted: 0, ..c },
        });
        to
    };
    if ms > 2.0 * budget_ms {
        return down(stepped(was, ms / (was * was), budget_ms), ceiling);
    }
    if ms > budget_ms {
        return down((was - step).max(LEAST), ceiling);
    }
    if let Some(c) = ceiling
        && was >= c.top
    {
        c.fitted += 1;
        if c.fitted >= c.wait {
            *ceiling = None;
        }
    }
    if !(ms < SPARE * budget_ms && was < 1.0) {
        return was;
    }
    // LEAST is half a step. Climb to the first full step from there:
    // adding a whole step would ask for nine times as many pixels.
    let up = if was == LEAST { step } else { (was + step).min(1.0) };
    match ceiling {
        Some(c) if up >= c.top => {
            c.since += 1;
            if c.then.is_some_and(|then| ms < AGAIN * then) || c.since >= c.wait {
                c.since = 0;
                up
            } else {
                was
            }
        }
        _ => up,
    }
}

pub const LOOK_SPREAD: f64 = 2.5;
pub fn at_this_place(ms: f64, look: f64, now: f64) -> f64 {
    let r = now / look.max(1e-3);
    if (1.0 / LOOK_SPREAD..=LOOK_SPREAD).contains(&r) { ms } else { ms * r }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_trial_only_limits_the_first_resting_picture() {
        let estimate = Some((640.0 * 256.0, Some(640.0 * 256.0)));
        let preview = resting_share(estimate, None, STILL_MS);
        assert_eq!(preview, LEAST);
        assert_eq!(resting_samples(preview, Look::Real, 640.0, SAMPLES), 0);
        let mid = resting_share(None, Some(preview), STILL_MS);
        assert_eq!(mid, 0.45);
        assert_eq!(resting_samples(mid, Look::Real, 640.0, SAMPLES), 0);
        assert_eq!(resting_share(None, Some(mid), STILL_MS), 1.0);
        assert_eq!(resting_share(None, None, STILL_MS), 1.0);
        assert_eq!(resting_samples(1.0, Look::Real, 18_500.0, SAMPLES), 1);
        assert_eq!(resting_share(Some((0.4 * 256.0, Some(100.0))), None, STILL_MS), 1.0);
        assert_eq!(resting_samples(1.0, Look::Real, MOST_MS, SAMPLES), SAMPLES);
    }

    #[test]
    fn a_quick_whole_picture_needs_no_look() {
        let b = MOVING_MS;
        assert!((0..1000).all(|since| no_look(Some((1.0, 3.0, 0.1)), b, since, LOOK_EVERY)));
        for was in [(0.5, 3.0, 0.1), (1.0, 0.6 * b, 0.1)] {
            assert!(no_look(Some(was), b, LOOK_EVERY - 2, LOOK_EVERY) && !no_look(Some(was), b, LOOK_EVERY - 1, LOOK_EVERY), "{was:?}");
        }
        assert!(!no_look(Some((1.0, b + 1.0, 0.1)), b, 0, LOOK_EVERY));
        assert!(!no_look(None, b, 0, LOOK_EVERY));
        assert!(!no_look(Some((1.0, 3.0, 0.1)), b, 0, 1), "a look before every one");
    }

    #[test]
    fn a_moving_picture_keeps_its_size_while_its_cost_wobbles() {
        assert_eq!(stepped(1.0, 20.0, 30.0), 1.0);
        assert_eq!(stepped(1.0, 60.0, 30.0), 0.625);
        assert_eq!(stepped(0.625, 52.0, 30.0), 0.625);
        let mut s = stepped(1.0, 40.0, 30.0);
        let first = s;
        for k in 0..200 {
            s = stepped(s, 40.0 * (1.0 + 0.1 * (k as f64 * 1.7).sin()), 30.0);
        }
        assert!(first == 0.75 && s == 0.75, "{first} {s}");
        assert_eq!(stepped(0.625, 20.0, 30.0), 1.0);
        assert_eq!(stepped(0.25, 45.0, 30.0), 0.625);
        assert_eq!(stepped(1.0, 1e9, 30.0), LEAST);
    }

    #[test]
    fn ghosts_are_traced_coarser_than_the_solid_parts_and_never_much_coarser_than_they_would_be() {
        let shares: Vec<f64> = [LEAST].into_iter().chain((1..=8).map(|k| k as f64 / STEPS)).collect();
        for w in shares.windows(2) {
            let film = |s: f64| with_ghosts(s).0 / f64::from(1 << with_ghosts(s).1);
            assert!(with_ghosts(w[0]).0 <= with_ghosts(w[1]).0 && film(w[0]) <= film(w[1]), "{w:?}");
            assert!(with_ghosts(w[0]).0 >= w[0] && film(w[0]) >= 0.5 * w[0], "{w:?}");
        }
        for log in 1..=2 {
            let mut at: Vec<_> = (0..1 << (2 * log)).map(|n| traced(log, n)).collect();
            at.sort_unstable();
            at.dedup();
            assert_eq!(at.len(), 1 << (2 * log), "each pixel of a block once");
            assert!(at.iter().all(|p| p.0 < 1 << log && p.1 < 1 << log));
        }
    }

    #[test]
    fn a_moving_picture_steps_by_what_it_costs() {
        assert_eq!(measured_step(LEAST, 2.0, 15.0, &mut None), 1.0 / STEPS);
        let cost = |s: f64| 14.0 + 9.0 * s * s;
        let (mut s, mut c) = (0.375, None);
        for _ in 0..20 {
            s = measured_step(s, cost(s), 27.0, &mut c);
        }
        assert_eq!(s, 1.0);
        let mut p = 0.375;
        for _ in 0..20 {
            p = stepped(p, cost(p) / (p * p), 27.0);
        }
        assert_eq!(p, 0.375);
        assert_eq!(measured_step(1.0, 30.0, 27.0, &mut None), 0.875);
        assert_eq!(measured_step(1.0, 120.0, 27.0, &mut None), stepped(1.0, 120.0, 27.0));
        assert_eq!(measured_step(0.75, 25.0, 27.0, &mut None), 0.75);
    }

    #[test]
    fn a_moving_picture_settles_on_a_steady_view() {
        let (mut s, mut c) = (1.0, None);
        let mut over = 0;
        for _ in 0..400 {
            let ms = 31.0 * s * s;
            over += (ms > 30.0) as u32;
            s = measured_step(s, ms, 30.0, &mut c);
        }
        assert!(over <= 7, "{over} pictures over the budget");
        for _ in 0..4 {
            s = measured_step(s, 20.0 * s * s, 30.0, &mut c);
        }
        assert_eq!(s, 1.0);
        let mut over = 0;
        for _ in 0..400 {
            let ms = 31.0 * s * s;
            over += (ms > 30.0) as u32;
            s = measured_step(s, ms, 30.0, &mut c);
        }
        assert!(over <= 7, "{over} pictures over the budget");
        let mut over = 0;
        for k in 0..400 {
            let ms = 31.0 * s * s * (1.0 + 0.05 * (k as f64 * 1.3).sin());
            over += (ms > 30.0) as u32;
            s = measured_step(s, ms, 30.0, &mut c);
        }
        assert!(over <= 7, "{over} pictures over the budget");
    }

    #[test]
    fn a_noisy_look_does_not_step_the_size() {
        let looks = [1.59, 1.3, 3.2, 1.47, 1.72, 2.32, 1.42, 1.85, 1.37, 3.12, 1.6, 1.5];
        let (mut s, mut c, mut was_look) = (0.5, None, 1.59);
        let mut steps = Vec::new();
        for k in 0..300 {
            let look = looks[k % looks.len()];
            let budget = 33.0 - look - BESIDE_MS;
            s = measured_step(s, at_this_place(47.0 * s * s, was_look, look), budget, &mut c);
            was_look = look;
            steps.push(s);
        }
        let changes = steps.windows(2).filter(|w| w[0] != w[1]).count();
        assert!(changes <= 3, "{changes} size changes: {steps:?}");
        assert_eq!(*steps.last().unwrap(), 0.75);
        assert_eq!(at_this_place(20.0, 1.5, 4.5), 60.0);
    }

    #[test]
    fn one_slow_picture_does_not_keep_the_size_down() {
        let mut c = None;
        let mut s = measured_step(1.0, 31.0, 30.0, &mut c);
        assert_eq!(s, 0.875);
        let mut back = None;
        for k in 0..40 {
            s = measured_step(s, 20.0, 30.0, &mut c);
            if s == 1.0 && back.is_none() {
                back = Some(k);
            }
        }
        assert!(back.is_some_and(|k| k <= WAIT_FIRST as usize), "back to every pixel after {back:?} pictures");
        assert_eq!(s, 1.0);
        assert_eq!(c, None, "the step that fits is forgotten as too dear");
    }
}
