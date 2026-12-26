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

/// Turned from its first picture until every body is shown fitted, as a window would be: how evenly its
/// pictures come meanwhile.
fn while_refining(vp: &mut Viewport, gpu: &Gpu, view: &wgpu::TextureView, file: &std::path::Path, opts: OpenOptions, size: (u32, u32)) {
    let opened = Instant::now();
    vp.load_ink_with(file, opts).unwrap();
    println!("first open: {:.2} s", opened.elapsed().as_secs_f64());
    let (cx, cy) = (size.0 as f64 / 2.0, size.1 as f64 / 2.0);
    vp.input(Input::Cursor { x: cx, y: cy });
    vp.input(Input::Press(Drag::Orbit));
    let period = Duration::from_secs_f64(1.0 / vp.target_fps());
    let (t, mut k, mut last) = (Instant::now(), 0u32, None::<Instant>);
    let (mut intervals, mut shares, mut turns) = (Vec::new(), Vec::new(), Vec::new());
    while vp.refining() {
        if let Some(wait) = (t + period * k).checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        let turn = Instant::now();
        if let Some(ink_viewport::Event::Refined(i)) = vp.poll_watch() {
            println!("  {:.2} s: {} fitted, {} left; handed over in {:.1} ms", opened.elapsed().as_secs_f64(), i.fitted_bodies, i.fit_pending, turn.elapsed().as_secs_f64() * 1e3);
        }
        vp.input(Input::Cursor { x: cx + 6.0 * k as f64, y: cy + 2.0 * (k as f64 * 0.1).sin() });
        vp.tick(period.as_secs_f64());
        if let Some(f) = vp.poll_frame().unwrap() {
            shares.push(f.share);
        }
        if vp.submit_frame(view).unwrap() == FrameSubmission::Submitted
            && let Some(at) = last.replace(Instant::now())
        {
            intervals.push(at.elapsed().as_secs_f64() * 1e3);
        }
        turns.push(turn.elapsed().as_secs_f64() * 1e3);
        k += 1;
    }
    gpu.wait();
    println!("while it was fitted: {} pictures in {:.1} s, share {:.2}", intervals.len() + 1, t.elapsed().as_secs_f64(), shares.iter().sum::<f64>() / shares.len().max(1) as f64);
    println!("longest between two: {:.1} ms; over 25 ms: {}", intervals.iter().copied().fold(0.0, f64::max), intervals.iter().filter(|ms| **ms > 25.0).count());
    percentiles("frame interval", intervals);
    percentiles("a turn of the host's loop", turns);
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
    let mut refining = false;
    // A part alone solid, the rest ghosts, as a host inspects it; looked at close; and where to leave the picture at rest.
    let (mut inspect, mut close, mut png) = (None, false, None);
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
            "--close" => {
                close = true;
                continue;
            }
            "--refining" => {
                refining = true;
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
            "--inspect" => inspect = Some(v),
            "--png" => png = Some(v),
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
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    if refining {
        while_refining(&mut vp, &gpu, &view, &file, opts, size);
        return;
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
    if let Some(normal) = slice_axis {
        let origin = vp.camera().map(|c| c.target).unwrap_or([0.0; 3]);
        vp.set_slice_plane(Some(SlicePlane { origin, normal }));
        println!("slice: origin {origin:?}, normal {normal:?}");
    }
    let (cx, cy) = (size.0 as f64 / 2.0, size.1 as f64 / 2.0);
    vp.input(Input::Cursor { x: cx, y: cy });
    if let Some(part) = &inspect {
        if close {
            assert!(vp.focus_part(part), "no part {part}");
            (0..8).for_each(|_| vp.tick(0.1));
        }
        vp.set_focus_prefix(Some(part));
        let ghosts = vp.instance_modes().iter().filter(|m| **m == ink_viewport::InstanceMode::Ghost).count();
        println!("inspecting {part}{}: {ghosts} ghosts", if close { ", close" } else { "" });
        let t = Instant::now();
        let (img, f) = vp.snapshot(16).unwrap();
        println!("  settled after {:.2} s, 16 pictures; the last {:.1} ms", t.elapsed().as_secs_f64(), f.map_or(0.0, |f| f.ms));
        if let Some(png) = &png {
            let mut e = png::Encoder::new(std::fs::File::create(png).unwrap(), img.width, img.height);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            e.write_header().unwrap().write_image_data(&img.rgba).unwrap();
        }
    }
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
        // (As a window does: a picture on its way is looked for each millisecond till the next is due.)
        while let Some(wait) = (t + period * k).checked_duration_since(Instant::now()) {
            if !vp.frame_pending() {
                std::thread::sleep(wait);
                break;
            }
            std::thread::sleep(wait.min(Duration::from_millis(1)));
            if let Some(f) = vp.poll_frame().unwrap()
                && pending_at.take().is_some_and(|k| k >= 60)
            {
                moving.push(f);
            }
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
    percentiles("from its submission until it was there", moving.iter().map(|f| f.wall_ms).collect());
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
    // (Of the solid parts: ghosts among them are traced coarser.)
    let solid = moving.iter().map(|f| f64::from(f.width) / f64::from(size.0)).sum::<f64>() / moving.len().max(1) as f64;
    println!(
        "moving: {} frames, {} incomplete, mean share {share:.2}, drawn at {solid:.2}, look {:?}",
        moving.len(),
        moving.iter().filter(|f| !f.complete).count(),
        moving.last().map(|f| f.look)
    );
    let (r0, r50, r90) = ms(&rest);
    println!("at rest: {} frames, least {r0:.2} ms, median {r50:.2} ms, 90th {r90:.2} ms, look {:?}", rest.len(), rest.last().map(|f| f.look));
}
