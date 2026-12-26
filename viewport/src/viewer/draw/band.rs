//! A picture drawn in bands of rows, then rounds over the pixels left, each within the
//! driver's watchdog; and the `Model`'s side of it.

use super::{Clock, Gpu, Model};
use crate::lit::looks::NO_TREE;
use crate::lit::shots;
use crate::lit::{Counts, Ladder, PASS_NAMES, ROUND_DEFER_SHADE, ROUND_GBUF_READY, RoundsUsed, Set, Stage};
use crate::readback;
use crate::viewer::view::Look;
use std::cell::Cell;
use std::time::Instant;

#[derive(Clone, Debug, Default)]
pub struct Drew {
    pub gpu_ms: Option<f64>,
    pub wall_ms: f64,
    pub passes: Vec<(&'static str, f64)>,
    pub submissions: u32,
    /// The longest of them, ms: what the driver's watchdog is held against.
    pub longest_ms: f64,
    pub rounds: u32,
    pub left: u32,
    pub beyond: u32,
    pub unsure: [u32; 2],
    pub deferred: u32,
    pub proving: u32,
}

#[derive(Default)]
struct UnsureTally(bool);

impl UnsureTally {
    fn observe(&mut self, round: [u32; 2]) {
        self.0 |= round != [0, 0];
    }

    fn finish(self, read_final: impl FnOnce() -> Result<[u32; 2], String>) -> Result<[u32; 2], String> {
        if self.0 { read_final() } else { Ok([0, 0]) }
    }
}

/// Well under driver watchdogs (2 s on Windows, macOS and RADV).
const BAND_TARGET_MS: f64 = 500.0;
const BAND_MIN_MS: f64 = 100.0;
const BAND_FIXED_MS: f64 = 10.0;
const BAND_MIN_PIXELS: f64 = 12_288.0;
const BAND_MAX_PER_MPX: f64 = 1e6 / BAND_MIN_PIXELS;

fn band_density(pixels: u32, ms: f64) -> Option<f64> {
    if pixels < 1000 || !ms.is_finite() || ms <= BAND_MIN_MS {
        return None;
    }
    let eff_mpx = f64::from(pixels).max(BAND_MIN_PIXELS) / 1e6;
    Some(((ms - BAND_FIXED_MS) / eff_mpx / BAND_TARGET_MS).clamp(0.0, BAND_MAX_PER_MPX))
}

fn raise_bands(bands: &Cell<f64>, pixels: u32, ms: f64) {
    if let Some(need) = band_density(pixels, ms)
        && need > bands.get()
    {
        bands.set(need);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Tracing rays (eye, sheets, lamp, ao). On a single-band round 0 with colour,
    /// shade shares the submission with `ROUND_DEFER_SHADE` and skips if `left[0] != 0`.
    Trace,
    /// Shading after every band and trace retry has finished `gbuf`, so `edge_at` sees final neighbours.
    Shade,
}

pub(crate) struct PictureDraw {
    ladder: Ladder,
    per: u32,
    work: u64,
    ao: u64,
    w: u32,
    h: u32,
    rows: u32,
    colour: bool,
    phase: Phase,
    phase_rounds: u32,
    listed: bool,
    trace_left: u32,
    from: u32,
    end: u32,
    each: u32,
    was: u32,
    round_ms: f64,
    round_max_ms: f64,
    drew: Drew,
    unsure: UnsureTally,
}

impl PictureDraw {
    pub fn one_band(&self) -> bool {
        self.rows == self.h
    }

    pub fn done(&self) -> bool {
        self.end == 0
    }

    fn stage(&self) -> Stage {
        match self.phase {
            Phase::Shade => Stage::Shade,
            Phase::Trace if self.colour && self.one_band() && self.drew.rounds == 0 => Stage::All,
            Phase::Trace => Stage::Trace,
        }
    }

    fn round_flags(&self) -> u32 {
        match self.stage() {
            Stage::All => ROUND_DEFER_SHADE,
            Stage::Trace => 0,
            Stage::Shade => ROUND_GBUF_READY,
        }
    }

    fn pool(&self, pixels: u32) -> Ladder {
        with_pool_ao(&self.ladder, self.work, self.ao, pixels)
    }

    fn pixels(&self, set: Set) -> u32 {
        match set {
            Set::Rows { from, rows } => rows.min(self.h - from) * self.w,
            Set::Listed { n, .. } => n,
        }
    }

    fn next_set(&mut self) -> Option<Set> {
        if self.from >= self.end {
            return None;
        }
        let from = self.from;
        let n = self.each.min(self.end - from);
        self.from += n;
        Some(if self.listed { Set::Listed { from, n } } else { Set::Rows { from, rows: n } })
    }

    fn enter_shade_all(&mut self, trace_left: u32) {
        self.trace_left = trace_left;
        self.phase = Phase::Shade;
        self.phase_rounds = 0;
        self.listed = false;
        self.from = 0;
        self.end = self.h;
        self.each = self.rows;
        self.was = u32::MAX;
    }

    fn end_round(&mut self, bands: &Cell<f64>, c: Counts) -> Result<(), String> {
        let max_pixels = self.w.saturating_mul(self.h);
        counts_fit(c, self.w, self.h).inspect_err(|_| self.end = 0)?;
        let combined_round0 = self.stage() == Stage::All;
        self.drew.rounds += 1;
        self.phase_rounds += 1;
        self.drew.beyond = self.drew.beyond.saturating_add(c.beyond);
        self.unsure.observe(c.unsure);
        self.drew.deferred = self.drew.deferred.saturating_add(c.deferred);
        self.drew.proving = self.drew.proving.saturating_add(c.proving);

        if self.phase == Phase::Trace && self.phase_rounds == 1 {
            if self.ladder != Ladder::NONE {
                let mpx = (self.w as f64 * self.h as f64) / 1e6;
                let n = self.h.div_ceil(self.rows) as f64;
                let half = self.pool(self.rows * self.w).pool as u64 / 2;
                let measured = band_density(max_pixels, self.round_ms).unwrap_or(0.0);
                if c.left > c.deferred {
                    bands.set(((2.0 * n).min(64.0) / mpx).max(measured));
                } else if measured > bands.get() {
                    bands.set(measured);
                } else if c.charged < half && n > 1.0 && self.round_max_ms < BAND_TARGET_MS * 0.5 {
                    if measured * mpx <= 1.0 && n <= 2.0 {
                        bands.set(0.0);
                    } else {
                        bands.set(measured.max((n * 0.5) / mpx));
                    }
                }
            }
            self.each = self.per;
        } else if self.phase == Phase::Shade && self.phase_rounds == 1 {
            self.each = self.per;
        }
        self.round_ms = 0.0;
        self.round_max_ms = 0.0;

        // Round 0 combined trace+shade on a single band:
        // - left == 0: shade already finished cleanly in the same submission.
        // - left > 0 and !shade_deferred: trace finished cleanly, shade ran on all pixels,
        //   and only `c.left` painted pixels need shade retried (never re-shade finished pixels).
        // - left > 0 and shade_deferred: trace left pixels, so shade skipped without touching
        //   image/sum; retry trace below, then shade the finished gbuf.
        if combined_round0 {
            if c.left == 0 {
                self.end = 0;
                self.drew.left = self.drew.beyond;
                return Ok(());
            }
            if !c.shade_deferred {
                self.phase = Phase::Shade;
                self.phase_rounds = 1;
                self.listed = true;
                self.each = self.per.min(c.left);
                self.was = c.left;
                (self.from, self.end) = (0, c.left);
                return Ok(());
            }
        }

        let making_progress = c.left < self.was || c.deferred > 0;
        if c.left > 0 && (making_progress || self.each > 1) && (self.phase_rounds < ROUNDS || c.left < self.was - self.was / 10) {
            if self.was != u32::MAX && c.left > self.was / 2 && c.left > c.deferred {
                self.each = (self.each / 4).max(1);
            }
            self.each = self.each.min(c.left);
            self.was = c.left;
            self.listed = true;
            (self.from, self.end) = (0, c.left);
        } else if self.phase == Phase::Trace && self.colour {
            self.enter_shade_all(c.left);
        } else {
            self.end = 0;
            self.drew.left = self.trace_left.saturating_add(c.left).saturating_add(self.drew.beyond);
        }
        Ok(())
    }

    fn note_time(&mut self, clock: &Clock, ms: Option<f64>, wall: f64) {
        let used = ms.unwrap_or(wall);
        self.round_ms += used;
        self.round_max_ms = self.round_max_ms.max(used);
        self.drew.submissions += 1;
        self.drew.longest_ms = self.drew.longest_ms.max(used).max(clock.floor_ms);
        self.drew.wall_ms += wall;
        self.drew.gpu_ms = self.drew.gpu_ms.zip(ms).map(|(a, b)| a + b);
        for &(name, ms) in &clock.each {
            match self.drew.passes.iter_mut().find(|e| e.0 == name) {
                Some(e) => e.1 += ms,
                None => self.drew.passes.push((name, ms)),
            }
        }
    }

    pub fn finish(mut self, model: &Model, gpu: &Gpu) -> Result<Drew, String> {
        debug_assert!(self.done());
        self.drew.unsure = self.unsure.finish(|| model.passes.final_unsure(&gpu.device, &gpu.queue, self.w, self.h))?;
        Ok(self.drew)
    }
}

pub(crate) fn counts_fit(c: Counts, w: u32, h: u32) -> Result<(), String> {
    let max_pixels = w.saturating_mul(h);
    if c.left > max_pixels || c.beyond > max_pixels || c.sheets_left > max_pixels {
        return Err(format!("GPU returned invalid pixel counts (left {}, beyond {}, clear {}) for a {w}x{h} frame (possible device loss)", c.left, c.beyond, c.sheets_left));
    }
    Ok(())
}

pub(crate) struct PendingBand {
    pub read: readback::Pending,
    start: Instant,
    pixels: u32,
}

pub const ROUNDS: u32 = 16;

pub const WORK: u64 = 1 << 30;
pub const FIRST: u32 = 1 << 10;
pub const TOP: u32 = 1 << 17;

pub fn ladder(work: u64, first: u32) -> (Ladder, u32) {
    let mut l = Ladder { first, more: [0; 4], pool: 0, shares: 1 };
    let mut below = first as u64;
    let top = TOP as u64;
    for m in l.more.iter_mut() {
        let up = (below * 8).min(top);
        if up <= below {
            break;
        }
        *m = up as u32;
        below = up;
    }
    let pixels = ((work / 4) / Ladder::TAIL).clamp(1, 65535 * 64) as u32;
    (l, pixels)
}

pub fn with_pool(l: &Ladder, work: u64, pixels: u32) -> Ladder {
    let pool = work.saturating_sub(Ladder { pool: 0, ..*l }.most(pixels as u64)).min(u32::MAX as u64) as u32;
    let shares = (pool as u64 / (64 * 64 * l.first as u64).max(1)).clamp(1, 16) as u32;
    Ladder { pool, shares, ..*l }
}

fn with_pool_ao(l: &Ladder, work: u64, ao: u64, pixels: u32) -> Ladder {
    if *l == Ladder::NONE { *l } else { with_pool(l, work - ao * pixels as u64, pixels) }
}

impl Model {
    fn ao_work(&self, look: Look) -> u64 {
        if look == Look::Real && self.light.flags & shots::AO != 0 && self.light.solid != NO_TREE { self.passes.ao_work() } else { 0 }
    }

    fn draw_limits(&self, w: u32, work: u64, ao: u64) -> (Ladder, u32, u64) {
        // Keep the same band boundaries: edge shading reads neighbours only
        // up to the last row drawn. Charge a possible second ray to the pool
        // in with_pool_ao. Even with it, fixed work uses at most 3/8 of work.
        let tail = Ladder::TAIL + ao.min(Ladder::AO_RAY);
        let work = work.max(4 * tail * w as u64 + 64 * FIRST as u64);
        let (ladder, per) = ladder(work, FIRST);
        let per = u64::from(per).min(work / 4 / tail) as u32;
        let per = self.passes.most_pixels().map_or(per, |m| per.min(m as u32));
        (ladder, per, work)
    }

    fn rows_per_band(&self, w: u32, h: u32, per: u32) -> u32 {
        let mpx = f64::from(w) * f64::from(h) / 1e6;
        let bands = h.div_ceil((per / w).clamp(1, h)).max((self.bands.get() * mpx).ceil() as u32).clamp(1, h);
        h.div_ceil(bands)
    }

    pub(crate) fn single_round(&self, w: u32, h: u32, look: Look, work: u64) -> Option<Ladder> {
        let ao = self.ao_work(look);
        let (ladder, per, work) = self.draw_limits(w, work, ao);
        (self.rows_per_band(w, h, per) == h).then(|| with_pool_ao(&ladder, work, ao, w * h))
    }

    pub(crate) fn encode_single(&self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, clock: &Clock, (w, h): (u32, u32), look: Look, ladder: Ladder) {
        let p = &self.passes;
        let set = Set::Rows { from: 0, rows: h };
        p.picture_round(0);
        p.set_round_flags(0);
        p.round(&gpu.queue, set, &ladder);
        p.first_round(true);
        p.carry(enc, 0);
        self.ran.set(Some(self.rounds.get()).filter(|_| p.counts_rounds()));
        p.set_rounds(self.ran.get());
        self.encode(enc, (w, h), look, clock, set, Stage::All);
        p.set_rounds(None);
    }

    /// The next picture is of another view, or is to be right whatever came before: it runs every formula round.
    pub(crate) fn run_all_rounds(&self) {
        self.rounds.set(RoundsUsed::ALL);
    }

    /// The picture `encode_single` drew ran fewer formula rounds than its rays took. (The lamp's say so in no other count.)
    pub(crate) fn cut_short(&self, c: Counts) -> bool {
        self.ran.get().is_some_and(|ran| ran.short(c.rounds))
    }

    pub(crate) fn note_single_round(&self, w: u32, h: u32, c: Counts) {
        self.rounds.set(self.ran.take().map_or(RoundsUsed::ALL, |ran| ran.after(c.rounds)));
        if c.left > c.deferred {
            self.bands.set(2.0 / (f64::from(w) * f64::from(h) / 1e6));
        }
    }

    pub(crate) fn note_band_time(&self, pixels: u32, ms: f64) {
        raise_bands(&self.bands, pixels, ms);
    }

    pub(crate) fn begin_draw(&self, w: u32, h: u32, look: Look, work: u64) -> PictureDraw {
        let ao = self.ao_work(look);
        let (ladder, per, work) = self.draw_limits(w, work, ao);
        let rows = self.rows_per_band(w, h, per);
        PictureDraw {
            w,
            h,
            ladder,
            per,
            work,
            ao,
            rows,
            colour: look != Look::Plain,
            phase: Phase::Trace,
            phase_rounds: 0,
            listed: false,
            trace_left: 0,
            from: 0,
            end: h,
            each: rows,
            was: u32::MAX,
            round_ms: 0.0,
            round_max_ms: 0.0,
            drew: Drew { gpu_ms: Some(0.0), ..Default::default() },
            unsure: UnsureTally::default(),
        }
    }

    fn submit_band(&self, gpu: &Gpu, clock: &Clock, look: Look, draw: &PictureDraw, set: Set) -> u32 {
        let pixels = draw.pixels(set);
        let ladder = draw.pool(pixels);
        debug_assert!(ladder == Ladder::NONE || ladder.most(pixels as u64) + draw.ao * pixels as u64 <= draw.work);
        let p = &self.passes;
        p.picture_round(draw.drew.rounds);
        p.set_round_flags(draw.round_flags());
        p.round(&gpu.queue, set, &ladder);
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        p.first_round(draw.phase == Phase::Trace && draw.phase_rounds == 0);
        match set {
            Set::Rows { from: 0, .. } => p.carry(&mut enc, 0),
            Set::Listed { from: 0, .. } => p.carry(&mut enc, draw.end),
            _ => p.next_submission(&mut enc),
        }
        self.encode(&mut enc, (draw.w, draw.h), look, clock, set, draw.stage());
        gpu.queue.submit([enc.finish()]);
        pixels
    }

    pub(crate) fn start_band(&self, gpu: &Gpu, clock: &Clock, look: Look, draw: &mut PictureDraw) -> Result<PendingBand, String> {
        let set = draw.next_set().expect("a band to draw");
        let start = Instant::now();
        let pixels = self.submit_band(gpu, clock, look, draw, set);
        let read = clock.start_read(gpu, Some(&self.passes))?.ok_or("GPU frame counters were not requested")?;
        Ok(PendingBand { read, start, pixels })
    }

    pub(crate) fn finish_band(&self, gpu: &Gpu, clock: &mut Clock, draw: &mut PictureDraw, band: PendingBand, bytes: &[u8], at: Instant) -> Result<(), String> {
        let wall = (at - band.start).as_secs_f64() * 1e3;
        let ms = clock.finish_single(gpu, bytes, wall);
        let counts = Counts::of(bytes);
        if draw.ladder != Ladder::NONE && draw.drew.rounds == 0 {
            let used = ms.unwrap_or(wall);
            raise_bands(&self.bands, band.pixels, used);
            let min_rows = (BAND_MIN_PIXELS / f64::from(draw.w.max(1))).ceil().max(1.0) as u32;
            if used > 2.0 * BAND_TARGET_MS && draw.each > min_rows {
                draw.each = (draw.each / 2).max(min_rows);
            }
        }
        draw.note_time(clock, ms, wall);
        if draw.from == draw.end {
            draw.end_round(&self.bands, counts)?;
        }
        Ok(())
    }

    pub fn draw(&self, gpu: &Gpu, w: u32, h: u32, look: Look, clock: &mut Clock, work: u64) -> Result<Drew, String> {
        let mut draw = self.begin_draw(w, h, look, work);
        while !draw.done() {
            let band = self.start_band(gpu, clock, look, &mut draw)?;
            let (bytes, at) = band.read.wait(&gpu.device)?;
            gpu.check_alive()?;
            self.finish_band(gpu, clock, &mut draw, band, &bytes, at)?;
        }
        draw.finish(self, gpu)
    }

    fn encode(&self, enc: &mut wgpu::CommandEncoder, (w, h): (u32, u32), look: Look, clock: &Clock, pixels: Set, stage: Stage) {
        let set = clock.set();
        let empty = |p: usize| p == 1 && !self.veiled();
        self.passes.encode_stage(enc, w, h, &self.light, look != Look::Plain, pixels, stage, &mut |p, _, _| {
            if empty(p) {
                return None;
            }
            let (a, b) = clock.pass(PASS_NAMES[p])?;
            Some(wgpu::ComputePassTimestampWrites { query_set: set?, beginning_of_pass_write_index: Some(a), end_of_pass_write_index: Some(b) })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(per: u32, (w, h): (u32, u32), rows: u32, from: u32) -> PictureDraw {
        PictureDraw {
            ladder: Ladder::NONE,
            per,
            work: 0,
            ao: 0,
            w,
            h,
            rows,
            colour: false,
            phase: Phase::Trace,
            phase_rounds: 0,
            listed: false,
            trace_left: 0,
            from,
            end: h,
            each: rows,
            was: u32::MAX,
            round_ms: 0.0,
            round_max_ms: 0.0,
            drew: Drew::default(),
            unsure: UnsureTally::default(),
        }
    }

    #[test]
    fn retries_keep_their_pixel_list_across_bands_and_count_each_round_once() {
        let mut draw = at(3, (4, 5), 2, 0);
        let bands = Cell::new(0.0);
        assert_eq!(draw.next_set(), Some(Set::Rows { from: 0, rows: 2 }));
        assert_eq!(draw.next_set(), Some(Set::Rows { from: 2, rows: 2 }));
        assert_eq!(draw.next_set(), Some(Set::Rows { from: 4, rows: 1 }));
        assert_eq!(draw.next_set(), None);

        draw.end_round(&bands, Counts { left: 7, beyond: 1, deferred: 2, ..Default::default() }).unwrap();
        assert_eq!(draw.next_set(), Some(Set::Listed { from: 0, n: 3 }));
        assert_eq!(draw.next_set(), Some(Set::Listed { from: 3, n: 3 }));
        assert_eq!(draw.next_set(), Some(Set::Listed { from: 6, n: 1 }));
        assert_eq!(draw.next_set(), None);

        draw.end_round(&bands, Counts { left: 4, deferred: 1, ..Default::default() }).unwrap();
        assert_eq!((draw.end, draw.each), (4, 1));
        for from in 0..4 {
            assert_eq!(draw.next_set(), Some(Set::Listed { from, n: 1 }));
        }
        draw.end_round(&bands, Counts::default()).unwrap();
        assert!(draw.done());
        assert_eq!((draw.drew.rounds, draw.drew.left, draw.drew.deferred), (3, 1, 3));
    }

    #[test]
    fn slow_bands_split_before_a_full_resolution_submission_and_relax_when_fast() {
        let bands = Cell::new(0.0);
        raise_bands(&bands, 1_000, 4.0);
        assert_eq!(bands.get(), 0.0);

        raise_bands(&bands, 17_368, 470.0);
        assert!(bands.get() > 20.0 && bands.get() <= BAND_MAX_PER_MPX, "got {}", bands.get());

        let (ladder, _) = ladder(WORK, FIRST);
        let mut draw = PictureDraw { ladder, work: WORK, round_ms: 20.0, round_max_ms: 10.0, ..at(500_000, (1600, 1000), 500, 1000) };
        draw.end_round(&bands, Counts::default()).unwrap();
        assert_eq!(bands.get(), 0.0);
    }

    #[test]
    fn invalid_retry_pixel_count_returns_an_error() {
        let bands = Cell::new(0.0);
        let mut draw = at(64, (64, 64), 64, 64);
        let err = draw.end_round(&bands, Counts { left: 64 * 64 + 1, ..Default::default() }).unwrap_err();
        assert!(err.contains("invalid pixel counts"), "{err}");
        assert!(draw.done());
        let err = draw.end_round(&bands, Counts { beyond: 64 * 64 + 1, ..Default::default() }).unwrap_err();
        assert!(err.contains("invalid pixel counts"), "{err}");
    }

    #[test]
    fn a_single_stuck_retry_pixel_stops_after_one_solo_retry() {
        let bands = Cell::new(0.0);
        let mut draw = at(524_288, (1600, 1000), 1000, 1000);
        draw.end_round(&bands, Counts { left: 1, ..Default::default() }).unwrap();
        assert_eq!((draw.end, draw.each), (1, 1));
        assert_eq!(draw.next_set(), Some(Set::Listed { from: 0, n: 1 }));
        draw.end_round(&bands, Counts { left: 1, deferred: 1, ..Default::default() }).unwrap();
        assert!(!draw.done());
        assert_eq!(draw.next_set(), Some(Set::Listed { from: 0, n: 1 }));
        draw.end_round(&bands, Counts { left: 1, ..Default::default() }).unwrap();
        assert!(draw.done());
        assert_eq!((draw.drew.rounds, draw.drew.left), (3, 1));
    }

    #[test]
    fn retried_picture_reports_final_unsure_pixels() {
        let mut tally = UnsureTally::default();
        tally.observe([3, 2]);
        tally.observe([1, 2]);
        assert_eq!(tally.finish(|| Ok([2, 2])), Ok([2, 2]));

        let mut tally = UnsureTally::default();
        tally.observe([1, 0]);
        tally.observe([0, 0]);
        assert_eq!(tally.finish(|| Ok([1, 0])), Ok([1, 0]));
        assert_eq!(UnsureTally::default().finish(|| panic!("no readback needed")), Ok([0, 0]));
    }

    #[test]
    fn coloured_single_band_finishes_in_one_submission_when_clean_and_defers_shade_on_trace_retries() {
        let bands = Cell::new(0.0);
        // Clean round 0: combined trace+shade completes in one submission.
        let mut clean = PictureDraw { colour: true, ..at(100, (10, 10), 10, 0) };
        assert_eq!((clean.stage(), clean.round_flags()), (Stage::All, ROUND_DEFER_SHADE));
        assert_eq!(clean.next_set(), Some(Set::Rows { from: 0, rows: 10 }));
        clean.end_round(&bands, Counts::default()).unwrap();
        assert!(clean.done());
        assert_eq!(clean.drew.rounds, 1);

        // Trace left pixels: shade deferred itself, so trace retries run before full-frame shade.
        let mut retried = PictureDraw { colour: true, ..at(100, (10, 10), 10, 0) };
        assert_eq!((retried.stage(), retried.round_flags()), (Stage::All, ROUND_DEFER_SHADE));
        assert_eq!(retried.next_set(), Some(Set::Rows { from: 0, rows: 10 }));
        retried.end_round(&bands, Counts { left: 7, deferred: 7, shade_deferred: true, ..Default::default() }).unwrap();
        assert!(!retried.done());
        assert_eq!((retried.stage(), retried.round_flags()), (Stage::Trace, 0));
        assert_eq!(retried.next_set(), Some(Set::Listed { from: 0, n: 7 }));
        retried.end_round(&bands, Counts::default()).unwrap();
        assert!(!retried.done());
        assert_eq!((retried.stage(), retried.round_flags()), (Stage::Shade, ROUND_GBUF_READY));
        assert_eq!(retried.next_set(), Some(Set::Rows { from: 0, rows: 10 }));
        retried.end_round(&bands, Counts::default()).unwrap();
        assert!(retried.done());
        assert_eq!((retried.drew.rounds, retried.drew.left), (3, 0));

        // Paint-only overflow in round 0: trace was complete and shade already ran on finished pixels,
        // so only the left pixels retry in Phase::Shade (no double accumulation).
        let mut paint_retry = PictureDraw { colour: true, ..at(100, (10, 10), 10, 0) };
        assert_eq!(paint_retry.next_set(), Some(Set::Rows { from: 0, rows: 10 }));
        paint_retry.end_round(&bands, Counts { left: 4, shade_deferred: false, ..Default::default() }).unwrap();
        assert_eq!((paint_retry.stage(), paint_retry.round_flags()), (Stage::Shade, ROUND_GBUF_READY));
        assert_eq!(paint_retry.next_set(), Some(Set::Listed { from: 0, n: 4 }));
        paint_retry.end_round(&bands, Counts::default()).unwrap();
        assert!(paint_retry.done());
        assert_eq!((paint_retry.drew.rounds, paint_retry.drew.left), (2, 0));
    }

    #[test]
    fn multi_band_coloured_frame_traces_every_band_before_shading_with_ready_gbuf() {
        let bands = Cell::new(0.0);
        let mut draw = PictureDraw { colour: true, ..at(10, (4, 5), 2, 0) };
        assert_eq!((draw.stage(), draw.round_flags()), (Stage::Trace, 0));
        assert_eq!(draw.next_set(), Some(Set::Rows { from: 0, rows: 2 }));
        assert_eq!(draw.next_set(), Some(Set::Rows { from: 2, rows: 2 }));
        assert_eq!(draw.next_set(), Some(Set::Rows { from: 4, rows: 1 }));
        assert_eq!(draw.next_set(), None);

        draw.end_round(&bands, Counts { left: 3, deferred: 3, ..Default::default() }).unwrap();
        assert_eq!((draw.stage(), draw.round_flags()), (Stage::Trace, 0));
        assert_eq!(draw.next_set(), Some(Set::Listed { from: 0, n: 3 }));
        draw.end_round(&bands, Counts::default()).unwrap();

        // Now every pixel in gbuf is finished: shade runs across all bands with ROUND_GBUF_READY.
        assert_eq!((draw.stage(), draw.round_flags()), (Stage::Shade, ROUND_GBUF_READY));
        assert_eq!(draw.next_set(), Some(Set::Rows { from: 0, rows: 2 }));
        assert_eq!(draw.next_set(), Some(Set::Rows { from: 2, rows: 2 }));
        assert_eq!(draw.next_set(), Some(Set::Rows { from: 4, rows: 1 }));
        draw.end_round(&bands, Counts::default()).unwrap();
        assert!(draw.done());
        assert_eq!((draw.drew.rounds, draw.drew.left), (3, 0));
    }
}
