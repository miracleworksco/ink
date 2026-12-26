//! Vulkan does not make a finished submission's writes visible to the CPU without a barrier to host
//! read, and wgpu 30 never records one; Nvidia's GB10 driver returned stale bytes without it. So a
//! reading here submits the copy, then that barrier in a command buffer of its own (wgpu cannot write
//! raw Vulkan into an encoder it has used). Metal and DX12 need no barrier.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(30);

fn raw_poll(device: &wgpu::Device, how: wgpu::PollType) -> Result<Result<wgpu::PollStatus, wgpu::PollError>, String> {
    // wgpu 30 panics on a device error from poll.
    catch_unwind(AssertUnwindSafe(|| device.poll(how)))
        .map_err(|err| err.downcast_ref::<String>().cloned().or_else(|| err.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "GPU poll failed".into()))
}

fn poll_device(device: &wgpu::Device, how: wgpu::PollType) -> Result<(), String> {
    raw_poll(device, how)?.map(|_| ()).map_err(|err| err.to_string())
}

pub(crate) fn rejects_empty_submission(device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
    gpu_errors(device, || {
        let submission_index = Some(queue.submit([]));
        let status = raw_poll(device, wgpu::PollType::Wait { submission_index, timeout: Some(Duration::ZERO) })?;
        Ok(matches!(status, Err(wgpu::PollError::WrongSubmissionIndex(..))))
    })
    .unwrap_or(false)
}

pub(crate) fn wait(device: &wgpu::Device, submission_index: Option<wgpu::SubmissionIndex>) -> Result<(), String> {
    poll_device(device, wgpu::PollType::Wait { submission_index, timeout: Some(TIMEOUT) })
}

pub(crate) fn upload(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, bytes: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
    const WORD: u64 = wgpu::COPY_BUFFER_ALIGNMENT;
    assert_eq!(bytes.len() as u64 % WORD, 0, "{label}: not whole words");
    let size = (bytes.len() as u64).max(WORD);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    queue.write_buffer(&buffer, 0, bytes);
    buffer
}

pub(crate) fn gpu_errors<T>(device: &wgpu::Device, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let scopes = [wgpu::ErrorFilter::Validation, wgpu::ErrorFilter::Internal, wgpu::ErrorFilter::OutOfMemory].map(|filter| device.push_error_scope(filter));
    let mut result = work();
    for scope in scopes.into_iter().rev() {
        if let Some(err) = pollster::block_on(scope.pop()) {
            result = Err(format!("GPU operation failed: {err}"));
        }
    }
    result
}

fn for_the_cpu(device: &wgpu::Device, buffer: &wgpu::Buffer) -> Option<wgpu::CommandBuffer> {
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "android"))]
    {
        use wgpu::hal::CommandEncoder as _;
        use wgpu::hal::api::Vulkan;
        // Safety: the buffer's own handle, used for one barrier while it is
        // alive; the encoder is used for nothing else.
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("the CPU reads next") });
        let said = {
            let raw = unsafe { buffer.as_hal::<Vulkan>() }?;
            unsafe {
                enc.as_hal_mut::<Vulkan, _, _>(|e| {
                    e.map(|e| {
                        e.transition_buffers(std::iter::once(wgpu::hal::BufferBarrier {
                            buffer: &*raw,
                            usage: wgpu::hal::StateTransition { from: wgpu::wgt::BufferUses::COPY_DST, to: wgpu::wgt::BufferUses::MAP_READ },
                        }))
                    })
                })
            }
        };
        said.map(|()| enc.finish())
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "android")))]
    {
        let _ = (device, buffer);
        None
    }
}

pub fn fetch(device: &wgpu::Device, queue: &wgpu::Queue, enc: wgpu::CommandEncoder, dst: &wgpu::Buffer) -> Vec<u8> {
    try_fetch(device, queue, enc, dst).unwrap_or_else(|why| panic!("GPU readback failed: {why}"))
}

pub fn try_fetch(device: &wgpu::Device, queue: &wgpu::Queue, enc: wgpu::CommandEncoder, dst: &wgpu::Buffer) -> Result<Vec<u8>, String> {
    submit(device, queue, enc, dst, dst.size())?.wait(device).map(|(bytes, _)| bytes)
}

pub(crate) struct Pending {
    device: wgpu::Device,
    buffer: wgpu::Buffer,
    bytes: u64,
    submission: wgpu::SubmissionIndex,
    ready: mpsc::Receiver<Result<Instant, wgpu::BufferAsyncError>>,
    submitted: Instant,
    unmapped: Cell<bool>,
}

pub(crate) fn submit(device: &wgpu::Device, queue: &wgpu::Queue, enc: wgpu::CommandEncoder, dst: &wgpu::Buffer, bytes: u64) -> Result<Pending, String> {
    gpu_errors(device, || {
        let (send, ready) = mpsc::sync_channel(1);
        let commands = enc.finish();
        let barrier = for_the_cpu(device, dst);
        barrier.as_ref().unwrap_or(&commands).map_buffer_on_submit(dst, wgpu::MapMode::Read, ..bytes, move |result| {
            let _ = send.try_send(result.map(|()| Instant::now()));
        });
        let submission = queue.submit(std::iter::once(commands).chain(barrier));
        Ok(Pending { device: device.clone(), buffer: dst.clone(), bytes, submission, ready, submitted: Instant::now(), unmapped: Cell::new(false) })
    })
}

/// (One whose answer was dropped unsaid is there all the same, and its range refused where it is not: wgpu takes the answers
/// of what is done as a surface is set up, and drops them where it then refuses to, `Gpu::configure`.)
impl Pending {
    fn read(&self, ready: Result<Instant, wgpu::BufferAsyncError>) -> Result<(Vec<u8>, Instant), String> {
        let at = ready.map_err(|err| format!("GPU readback mapping failed: {err}"))?;
        let data = self.buffer.slice(..self.bytes).get_mapped_range().map(|view| view.to_vec()).map_err(|err| format!("GPU readback range is unavailable: {err}"));
        self.unmap();
        data.map(|data| (data, at))
    }

    fn unmap(&self) {
        if !self.unmapped.replace(true) {
            let _cleanup = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
            self.buffer.unmap();
        }
    }

    pub(crate) fn poll(&self, device: &wgpu::Device) -> Option<Result<(Vec<u8>, Instant), String>> {
        if let Err(err) = poll_device(device, wgpu::PollType::Poll) {
            return Some(Err(format!("GPU readback poll failed: {err}")));
        }
        match self.ready.try_recv() {
            Ok(ready) => Some(self.read(ready)),
            Err(mpsc::TryRecvError::Empty) if self.submitted.elapsed() < TIMEOUT => None,
            Err(mpsc::TryRecvError::Empty) => Some(Err("GPU readback timed out".into())),
            Err(mpsc::TryRecvError::Disconnected) => Some(self.read(Ok(Instant::now()))),
        }
    }

    pub(crate) fn wait(&self, device: &wgpu::Device) -> Result<(Vec<u8>, Instant), String> {
        let began = Instant::now();
        wait(device, Some(self.submission.clone())).map_err(|err| format!("GPU readback wait failed: {err}"))?;
        match self.ready.recv_timeout(TIMEOUT.saturating_sub(began.elapsed())) {
            Ok(ready) => self.read(ready),
            Err(mpsc::RecvTimeoutError::Disconnected) => self.read(Ok(Instant::now())),
            Err(err) => Err(format!("GPU readback did not complete: {err}")),
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.unmap();
    }
}

#[cfg(test)]
impl Pending {
    /// Its answer dropped unsaid.
    pub(crate) fn unanswered(mut self) -> Pending {
        self.ready = mpsc::channel().1;
        self
    }
}

pub fn landing(device: &wgpu::Device, bytes: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("read back"),
        size: bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    })
}

pub fn read(device: &wgpu::Device, queue: &wgpu::Queue, src: &wgpu::Buffer, offset: u64, bytes: u64) -> Vec<u8> {
    try_read(device, queue, src, offset, bytes).unwrap_or_else(|why| panic!("GPU readback failed: {why}"))
}

pub fn try_read(device: &wgpu::Device, queue: &wgpu::Queue, src: &wgpu::Buffer, offset: u64, bytes: u64) -> Result<Vec<u8>, String> {
    gpu_errors(device, || {
        let dst = landing(device, bytes);
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(src, offset, &dst, 0, bytes);
        try_fetch(device, queue, enc, &dst)
    })
}
