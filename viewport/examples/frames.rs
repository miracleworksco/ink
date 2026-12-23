use ink_viewport::{Drag, FrameSubmission, Gpu, Input, LookMode, OpenOptions, PASSES, SlicePlane, Viewport};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn percentiles(label: &str, mut samples: Vec<f64>) {
    if samples.is_empty() {
        println!("{label}: no samples");
        return;
    }
    samples.sort_by(f64::total_cmp);
    let at = |p: usize| samples[(samples.len() * p).div_ceil(100) - 1];
    println!("{label} ({}): p50 {:.3} ms, p95 {:.3} ms, p99 {:.3} ms", samples.len(), at(50), at(95), at(99));
}

fn main() {
    let mut args = std::env::args().skip(1);
    let file = std::path::PathBuf::from(args.next().expect("FILE.ink"));
    let (mut size, mut look, mut fps) = ((1600u32, 1000u32), LookMode::Real, None);
    let mut ao = true;
    let mut pipelined = false;
    let mut slice_axis: Option<[f64; 3]> = None;
    let mut no_fit = false;
    let mut once = false;
    let mut no_upgrade = false;
    let mut rest_only = false;
    let mut play = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--no-fit" => {
                no_fit = true;
                continue;
            }
            "--once" => {
                once = true;
                continue;
            }
            "--no-upgrade" => {
                no_upgrade = true;
                continue;
            }
            "--play" => {
                play = true;
                continue;
            }
            "--rest-only" => {
                rest_only = true;
                continue;
            }
            _ => {}
        }
        let v = args.next().expect("a value");
        match a.as_str() {
            "--size" => size = v.split_once('x').map(|(w, h)| (w.parse().unwrap(), h.parse().unwrap())).expect("WxH"),
            "--look" => {
                look = match v.as_str() {
                    "real" => LookMode::Real,
                    "draft" => LookMode::Draft,
                    "draft-moving" => LookMode::DraftWhileMoving,
                    "plain" => LookMode::Plain,
                    l => panic!("no look {l}"),
                }
            }
            "--fps" => fps = Some(v.parse().expect("a number")),
            "--submission" => {
                pipelined = match v.as_str() {
                    "sync" => false,
                    "pipelined" => true,
                    _ => panic!("--submission takes sync or pipelined"),
                }
            }
            "--ao" => {
                ao = match v.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => panic!("--ao takes on or off"),
                }
            }
            "--slice" => {
                slice_axis = Some(match v.as_str() {
                    "x" | "+x" => [1.0, 0.0, 0.0],
                    "-x" => [-1.0, 0.0, 0.0],
                    "y" | "+y" => [0.0, 1.0, 0.0],
                    "-y" => [0.0, -1.0, 0.0],
                    "z" | "+z" => [0.0, 0.0, 1.0],
                    "-z" => [0.0, 0.0, -1.0],
                    _ => panic!("--slice takes x, y, z, -x, -y, or -z"),
                });
            }
            o => panic!("unknown option {o}"),
        }
    }
    let gpu = Arc::new(Gpu::new(&wgpu::Instance::new(ink_viewport::instance_descriptor()), None).unwrap());
    println!("{} · {}×{} · AO {}", gpu.name(), size.0, size.1, if ao { "on" } else { "off" });
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut vp = Viewport::new(gpu.clone(), format, size, 1.0);
    if let Some(f) = fps {
        vp.set_target_fps(f);
    }
    vp.input(Input::Look(look));
    vp.set_ao(ao);
    let mut opts = OpenOptions::default();
    if no_fit {
        opts.fit = false;
    }
    let rounds: &[&str] = if once { &["first open"] } else { &["first open", "open again"] };
    for &round in rounds {
        let t = Instant::now();
        let info = vp.load_ink_with(&file, opts.clone()).unwrap();
        println!(
            "{round}: {:.2} s ({} bodies, {} fitted, {} taken as they were; {} shaders made; on the GPU {:.2} s)",
            t.elapsed().as_secs_f64(),
            info.bodies,
            info.fitted_bodies,
            info.reused_bodies,
            info.shaders_made,
            info.gpu_s
        );
        while vp.refining() || (!no_upgrade && vp.upgrading()) {
            if let Some(e) = vp.poll_watch()
                && let ink_viewport::Event::Refined(i) = e
            {
                println!(
                    "  fitted: {:.2} s after the open began ({} fitted, {} left, {} shaders made; on the GPU {:.2} s)",
                    t.elapsed().as_secs_f64(),
                    i.fitted_bodies,
                    i.fit_pending,
                    i.shaders_made,
                    i.gpu_s
                );
            }
            vp.tick(0.0);
            for warning in vp.take_warnings() {
                eprintln!("ink-viewport: {warning}");
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        println!("  settled: {:.2} s", t.elapsed().as_secs_f64());
    }
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    if let Some(normal) = slice_axis {
        let origin = vp.camera().map(|c| c.target).unwrap_or([0.0; 3]);
        vp.set_slice_plane(Some(SlicePlane { origin, normal }));
        println!("slice: origin {origin:?}, normal {normal:?}");
    }
    let (cx, cy) = (size.0 as f64 / 2.0, size.1 as f64 / 2.0);
    vp.input(Input::Cursor { x: cx, y: cy });
    if rest_only {
        let mut rest = Vec::new();
        let t0 = Instant::now();
        for _ in 0..64 {
            vp.tick(0.0);
            if !vp.wants_frame() {
                break;
            }
            let st = Instant::now();
            if let Some(f) = vp.render_to(&view).unwrap() {
                for warning in vp.take_warnings() {
                    eprintln!("  [log] {warning}");
                }
                println!(
                    "  rest sample={} complete={} ms={:.2} gpu_ms={:?} wall_ms={:.2} share={:.2} look={:?} submissions={} longest_ms={:.1}",
                    f.sample,
                    f.complete,
                    f.ms,
                    f.gpu_ms,
                    st.elapsed().as_secs_f64() * 1e3,
                    f.share,
                    f.look,
                    f.submissions,
                    f.longest_ms
                );
                rest.push(f);
                if rest.len() >= 3 {
                    break;
                }
            }
        }
        println!("total rest wall: {:.2} s ({} frames)", t0.elapsed().as_secs_f64(), rest.len());
        return;
    }
    vp.render_to(&view).unwrap();
    vp.input(if play { Input::Play(Some(true)) } else { Input::Press(Drag::Orbit) });
    let mut moving = Vec::new();
    let mut calls = Vec::new();
    let mut polls = Vec::new();
    let mut intervals = Vec::new();
    let (mut queued, mut skipped, mut pending_at) = (0, 0, None);
    let mut previous: Option<Instant> = None;
    let fps = vp.target_fps();
    let period = Duration::from_secs_f64(1.0 / fps);
    println!("{} at {fps:.0} Hz (60 warmup frames, 360 measured)", if play { "playing" } else { "orbit" });
    let t = Instant::now();
    let mut ticked = t;
    for k in 0..420 {
        if let Some(wait) = (t + period * k).checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        if play {
            // (As a window does: the time since the picture before, however late it was.)
            let now = Instant::now();
            vp.tick((now - ticked).as_secs_f64());
            ticked = now;
        } else {
            vp.input(Input::Cursor { x: cx + 6.0 * k as f64, y: cy + 2.0 * (k as f64 * 0.1).sin() });
            vp.tick(period.as_secs_f64());
        }
        if pipelined {
            let start = Instant::now();
            if let Some(f) = vp.poll_frame().unwrap()
                && pending_at.take().is_some_and(|k| k >= 60)
            {
                moving.push(f);
            }
            if k >= 60 {
                polls.push(start.elapsed().as_secs_f64() * 1e3);
            }
        }
        let start = Instant::now();
        let submission = if pipelined { vp.submit_frame(&view).unwrap() } else { FrameSubmission::Ready(vp.render_to(&view).unwrap()) };
        let end = Instant::now();
        if submission == FrameSubmission::Submitted {
            pending_at = Some(k);
        }
        if k >= 60 {
            calls.push((end - start).as_secs_f64() * 1e3);
            match submission {
                FrameSubmission::Pending => {
                    skipped += 1;
                    continue;
                }
                FrameSubmission::Submitted => queued += 1,
                FrameSubmission::Ready(Some(f)) => moving.push(f),
                FrameSubmission::Ready(None) => continue,
            }
            if let Some(at) = previous {
                intervals.push((end - at).as_secs_f64() * 1e3);
            }
            previous = Some(end);
        }
    }
    if vp.frame_pending() {
        gpu.wait();
        moving.extend(vp.poll_frame().unwrap());
    }
    percentiles(if pipelined { "submit_frame CPU wall time" } else { "render_to CPU wall time" }, calls);
    if pipelined {
        percentiles("poll_frame CPU wall time", polls);
        println!("{queued} queued without waiting, {skipped} skipped ticks");
    }
    percentiles("GPU frame time", moving.iter().filter_map(|f| f.gpu_ms).collect());
    percentiles("frame interval (target ready to present)", intervals);
    let mean = |k: usize| moving.iter().map(|f| f.passes[k]).sum::<f64>() / moving.len().max(1) as f64;
    println!("passes, mean ms: {}", PASSES.iter().enumerate().map(|(k, p)| format!("{p} {:.2}", mean(k))).collect::<Vec<_>>().join(", "));
    println!("longest submission: {:.1} ms", moving.iter().map(|f| f.longest_ms).fold(0.0, f64::max));
    vp.input(if play { Input::Play(Some(false)) } else { Input::Release });
    let mut rest = Vec::new();
    for _ in 0..64 {
        vp.tick(0.0);
        if !vp.wants_frame() {
            break;
        }
        if let Some(f) = vp.render_to(&view).unwrap() {
            rest.push(f);
        }
    }
    let ms = |v: &[ink_viewport::FrameInfo]| {
        let mut m: Vec<f64> = v.iter().map(|f| f.ms).collect();
        m.sort_by(f64::total_cmp);
        if m.is_empty() { (0.0, 0.0, 0.0) } else { (m[0], m[m.len() / 2], m[m.len() * 9 / 10]) }
    };
    let share = moving.iter().map(|f| f.share).sum::<f64>() / moving.len().max(1) as f64;
    println!("moving: {} frames, {} incomplete, mean share {share:.2}, look {:?}", moving.len(), moving.iter().filter(|f| !f.complete).count(), moving.last().map(|f| f.look));
    let (r0, r50, r90) = ms(&rest);
    println!("at rest: {} frames, least {r0:.2} ms, median {r50:.2} ms, 90th {r90:.2} ms, look {:?}", rest.len(), rest.last().map(|f| f.look));
}
