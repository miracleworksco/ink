//! The GPU's clock: each pass's start and end, read back a submission later.

use super::Gpu;
use crate::lit::{LEFT_BYTES, Passes};
use crate::readback;
use std::cell::{Cell, RefCell};
use std::time::Instant;

const PASSES: u32 = 512;
/// The floor's map's passes (lit/ground.rs): a submission before the picture's own.
pub(super) const GROUND: &str = "floor";

/// Readings are fetched in a later submission: in the same one, Metal (M4, wgpu 30) gives zeros for all passes but the first.
pub struct Clock {
    set: Option<wgpu::QuerySet>,
    resolve: wgpu::Buffer,
    staging: wgpu::Buffer,
    passes: Cell<u32>,
    names: RefCell<Vec<&'static str>>,
    pub each: Vec<(&'static str, f64)>,
    /// The floor's map's of the last read, ms: 0 where none was made.
    pub floor_ms: f64,
    pub broken: Option<String>,
    pub(crate) warning: Option<String>,
}

impl Clock {
    pub fn new(gpu: &Gpu) -> Clock {
        let set = gpu.timer.then(|| gpu.device.create_query_set(&wgpu::QuerySetDescriptor { label: None, ty: wgpu::QueryType::Timestamp, count: 2 * PASSES }));
        let resolve = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 16 * PASSES as u64,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging = readback::landing(&gpu.device, 16 * PASSES as u64 + LEFT_BYTES);
        Clock { set, resolve, staging, passes: Cell::new(0), names: Default::default(), each: Vec::new(), floor_ms: 0.0, broken: None, warning: None }
    }

    pub fn set(&self) -> Option<&wgpu::QuerySet> {
        self.set.as_ref().filter(|_| self.broken.is_none())
    }

    pub fn pass(&self, name: &'static str) -> Option<(u32, u32)> {
        let n = self.passes.get();
        self.set().filter(|_| n < PASSES)?;
        self.passes.set(n + 1);
        self.names.borrow_mut().push(name);
        Some((2 * n, 2 * n + 1))
    }

    /// `pass`, as a pass is told where to write.
    pub(super) fn writes(&self, name: &'static str) -> Option<wgpu::ComputePassTimestampWrites<'_>> {
        let (a, b) = self.pass(name)?;
        Some(wgpu::ComputePassTimestampWrites { query_set: self.set()?, beginning_of_pass_write_index: Some(a), end_of_pass_write_index: Some(b) })
    }

    pub(crate) fn start_read(&self, gpu: &Gpu, p: Option<&Passes>) -> Result<Option<readback::Pending>, String> {
        let n = self.passes.get();
        if n == 0 && p.is_none() {
            return Ok(None);
        }
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        if let Some(p) = p {
            enc.copy_buffer_to_buffer(&p.left, 0, &self.staging, 0, LEFT_BYTES);
        }
        let offset = if p.is_some() { LEFT_BYTES } else { 0 };
        let resolve_now = n > 0 && !(p.is_some() && gpu.deferred_timestamp_resolve());
        let bytes = if resolve_now { 16 * n as u64 } else { 0 };
        if resolve_now {
            enc.resolve_query_set(self.set.as_ref().unwrap(), 0..2 * n, &self.resolve, 0);
            enc.copy_buffer_to_buffer(&self.resolve, 0, &self.staging, offset, bytes);
        }
        readback::submit(&gpu.device, &gpu.queue, enc, &self.staging, offset + bytes).map(Some)
    }

    pub(crate) fn read_round(&mut self, gpu: &Gpu, start: Instant, submitted: wgpu::SubmissionIndex) -> Result<(Option<f64>, f64), String> {
        let Some(read) = self.start_read(gpu, None)? else {
            gpu.wait_for(Some(submitted))?;
            self.finish_read(gpu, &[], 0.0);
            return Ok((None, start.elapsed().as_secs_f64() * 1e3));
        };
        let (b, at) = read.wait(&gpu.device)?;
        let wall_ms = (at - start).as_secs_f64() * 1e3;
        Ok((self.finish_read(gpu, &b, wall_ms), wall_ms))
    }

    pub fn read(&mut self, gpu: &Gpu, wall_ms: f64) -> Result<Option<f64>, String> {
        let bytes = self.start_read(gpu, None).and_then(|read| read.map(|read| read.wait(&gpu.device)).transpose());
        let stamps = bytes.as_ref().ok().and_then(|read| read.as_ref()).map_or(&[][..], |(bytes, _)| bytes.as_slice());
        let ms = self.finish_read(gpu, stamps, wall_ms);
        bytes.map(|_| ms)
    }

    pub(crate) fn finish_read(&mut self, gpu: &Gpu, bytes: &[u8], wall_ms: f64) -> Option<f64> {
        self.passes.set(0);
        let names = std::mem::take(self.names.get_mut());
        self.each.clear();
        self.floor_ms = 0.0;
        let ts = decode_timestamps(bytes);
        if ts.is_empty() {
            return None;
        }
        let period = gpu.queue.get_timestamp_period() as f64;
        let pairs = ts.as_chunks::<2>().0;
        let picture: Vec<u64> = names.iter().zip(pairs).filter(|(n, _)| **n != GROUND).flat_map(|(_, p)| *p).collect();
        match believable(&picture, period, wall_ms) {
            Ok(ms) => {
                self.each = names.iter().zip(pairs).map(|(&n, p)| (n, if p[0] == 0 { 0.0 } else { (p[1] - p[0]) as f64 * period * 1e-6 })).collect();
                self.floor_ms = self.each.iter().filter(|(n, _)| *n == GROUND).map(|(_, ms)| ms).sum();
                Some(ms)
            }
            Err(why) => {
                self.warning = Some(format!("{}: the GPU's clock is not usable ({why}); timing by the wall clock from here on", gpu.name()));
                self.broken = Some(why);
                None
            }
        }
    }

    pub(crate) fn finish_single(&mut self, gpu: &Gpu, bytes: &[u8], wall_ms: f64) -> Option<f64> {
        let stamps = &bytes[LEFT_BYTES as usize..];
        if stamps.is_empty() && gpu.deferred_timestamp_resolve() && self.passes.get() > 0 {
            return self.read(gpu, wall_ms).ok().flatten();
        }
        self.finish_read(gpu, stamps, wall_ms)
    }
}

/// Readbacks slice after `LEFT_BYTES`, so the bytes need not be 8-byte aligned.
fn decode_timestamps(bytes: &[u8]) -> Vec<u64> {
    assert_eq!(bytes.len() % 8, 0);
    bytes.as_chunks::<8>().0.iter().map(|c| u64::from_ne_bytes(*c)).collect()
}

pub fn believable(readings: &[u64], period_ns: f64, wall_ms: f64) -> Result<f64, String> {
    let pairs = readings.as_chunks::<2>().0;
    if pairs.is_empty() || pairs.iter().any(|p| (p[0] == 0) != (p[1] == 0)) {
        return Err(format!("a reading was never written: {readings:?}"));
    }
    let (mut lo, mut hi) = (u64::MAX, 0u64);
    for p in pairs {
        if p[0] == 0 {
            // A 0-workgroup indirect pass on Metal leaves `[0, 0]`.
            continue;
        }
        if p[1] < p[0] {
            return Err(format!("a pass ends before it begins: {readings:?}"));
        }
        lo = lo.min(p[0]);
        hi = hi.max(p[1]);
    }
    if lo == u64::MAX {
        return Err(format!("a reading was never written: {readings:?}"));
    }
    let ms = (hi - lo) as f64 * period_ns * 1e-6;
    // Metal's GPU clock runs 1-4% ahead of wall time.
    if ms > wall_ms * 1.15 + 2.0 {
        return Err(format!("{ms:.3} ms on the GPU's clock for what the wall clock saw done in {wall_ms:.3} ms"));
    }
    Ok(ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancelled_readback_returns_an_error_and_releases_the_staging_buffer() {
        let _gpu = crate::gpu_test_lock();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let Ok(gpu) = Gpu::new(&instance, None) else { return };
        let clock = Clock::new(&gpu);
        let read = || {
            let mut enc = gpu.device.create_command_encoder(&Default::default());
            enc.clear_buffer(&clock.staging, 0, Some(LEFT_BYTES));
            readback::submit(&gpu.device, &gpu.queue, enc, &clock.staging, LEFT_BYTES).unwrap()
        };
        let pending = read();
        clock.staging.unmap();
        assert!(pending.wait(&gpu.device).unwrap_err().contains("GPU readback"));
        drop(pending);
        assert_eq!(read().wait(&gpu.device).unwrap().0, vec![0; LEFT_BYTES as usize]);
    }

    #[test]
    fn timestamps_decode_from_unaligned_readback_slices() {
        let mut raw = vec![0u8; 4];
        for v in [1_000_000u64, 6_000_000u64] {
            raw.extend_from_slice(&v.to_ne_bytes());
        }
        let ts = decode_timestamps(&raw[4..]);
        assert_eq!(ts, [1_000_000, 6_000_000]);
        assert_eq!(believable(&ts, 1.0, 7.0), Ok(5.0));
        let mut odd = vec![0u8; 1];
        odd.extend_from_slice(&raw[4..]);
        assert_eq!(decode_timestamps(&odd[1..]), [1_000_000, 6_000_000]);
    }

    #[test]
    fn a_gpu_clock_is_believed_only_when_it_makes_sense() {
        assert_eq!(believable(&[1_000_000, 6_000_000], 1.0, 7.0), Ok(5.0));
        assert_eq!(believable(&[10, 20, 20, 50, 55, 60], 100_000.0, 7.0), Ok(5.0));
        assert!(believable(&[741_609_000_000_000, 0], 1.0, 7.0).is_err());
        assert!(believable(&[0, 0], 1.0, 7.0).is_err());
        // Empty 0-workgroup indirect passes on Apple M4 Metal leave `[0, 0]` alongside real passes.
        assert_eq!(believable(&[1_000_000, 6_000_000, 0, 0], 1.0, 7.0), Ok(5.0));
        assert!(believable(&[6_000_000, 1_000_000], 1.0, 7.0).is_err());
        assert!(believable(&[1_000_000, 900_000_000], 1.0, 7.0).is_err());
        assert!(believable(&[1_000_000, 22_000_000], 1.0, 1.2).is_err());
        // Apple M4 Metal GPU-vs-wall skew (~1.05-1.09 ms / 2-4%) stays believable.
        assert_eq!(believable(&[1_000_000, 54_942_000], 1.0, 52.851), Ok(53.942));
        assert_eq!(believable(&[1_000_000, 27_269_000], 1.0, 25.216), Ok(26.269));
        assert_eq!(believable(&[1_000_000, 3_100_000], 1.0, 1.04), Ok(2.1));
        assert_eq!(believable(&[8_977_416, 23_490_125, 23_490_708, 24_515_833, 10_879_708, 24_939_625], 1.0, 16.9).map(|ms| (ms * 1e3).round()), Ok(15962.0));
    }
}
