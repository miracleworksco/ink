use ink_viewport::ink_open::BodyCache;
use ink_viewport::{Event, Gpu, ModelInfo, Opening, Viewport};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

const W: u32 = 1600;
const H: u32 = 1000;

fn cpu() -> f64 {
    let Ok(stat) = std::fs::read_to_string("/proc/self/stat") else { return 0.0 };
    let rest = stat.rsplit_once(')').map_or("", |r| r.1);
    rest.split_whitespace().skip(11).take(2).filter_map(|v| v.parse::<f64>().ok()).sum::<f64>() / 100.0
}

fn info(what: &str, i: &ModelInfo, wall: f64, cpu0: f64) {
    println!(
        "{{\"what\":{what:?},\"pending\":{},\"wall_s\":{wall:.3},\"cpu_s\":{:.2},\"open_s\":{:.3},\"load_s\":{:.3},\"fit_s\":{:.3},\"boxes_s\":{:.3},\"gpu_s\":{:.3},\"bodies\":{},\"fitted\":{},\"fitted_boxes\":{},\"refused\":{},\"fit_mm\":{:.4},\"formula_boxes\":{},\"box_mm\":{:.4},\"reused\":{},\"made\":{},\"shaders_made\":{},\"interpreted\":{},\"unfit\":{:?}}}",
        i.fit_pending,
        cpu() - cpu0,
        i.open_s,
        i.load_s,
        i.fit_s,
        i.boxes_s,
        i.gpu_s,
        i.bodies,
        i.fitted_bodies,
        i.fitted_boxes,
        i.refused_boxes,
        i.fit_mm,
        i.boxes - i.fitted_boxes,
        i.box_mm,
        i.reused_bodies,
        i.made_bodies,
        i.shaders_made,
        i.interpreted,
        i.unfit
    );
}

/// Seconds since the process was started (Linux, to a hundredth).
fn since_start() -> f64 {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let started = read("/proc/self/stat").rsplit_once(')').and_then(|(_, r)| r.split_whitespace().nth(19)?.parse::<f64>().ok());
    let up = read("/proc/uptime").split_whitespace().next().and_then(|v| v.parse::<f64>().ok());
    up.zip(started).map_or(f64::NAN, |(up, s)| up - s / 100.0)
}

fn save(vp: &mut Viewport, to: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let (img, _) = vp.snapshot(16)?;
    let mut png = png::Encoder::new(std::fs::File::create(to)?, img.width, img.height);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    Ok(png.write_header()?.write_image_data(&img.rgba)?)
}

/// The first whole picture of what was opened.
fn first_picture(vp: &mut Viewport, target: &wgpu::TextureView, what: &str, since: Instant) {
    let t = Instant::now();
    let (mut pictures, mut drawn) = (0, None);
    for _ in 0..2000 {
        vp.tick(0.0);
        if let Some(f) = vp.render_to(target).expect("a picture") {
            pictures += 1;
            if f.complete {
                drawn = Some(f);
                break;
            }
        }
    }
    let f = drawn.expect("a whole picture");
    println!(
        "{{\"what\":\"{what}: first picture\",\"draw_s\":{:.3},\"since_open_s\":{:.3},\"since_process_s\":{:.2},\"pictures\":{pictures},\"gpu_ms\":{:.1},\"submissions\":{},\"longest_ms\":{:.1}}}",
        t.elapsed().as_secs_f64(),
        since.elapsed().as_secs_f64(),
        since_start(),
        f.ms,
        f.submissions,
        f.longest_ms
    );
}

fn rest(vp: &mut Viewport, target: &wgpu::TextureView, what: &str) {
    let t = Instant::now();
    let mut upgraded = None;
    let mut ms = Vec::new();
    for _ in 0..2000 {
        vp.tick(0.0);
        if upgraded.is_none() && !vp.upgrading() {
            upgraded = Some(t.elapsed().as_secs_f64());
        }
        if !vp.wants_frame() {
            if vp.upgrading() {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            }
            break;
        }
        if let Some(f) = vp.render_to(target).expect("a picture")
            && !f.moving
            && f.sample > 1
        {
            ms.push(f.ms);
        }
    }
    ms.sort_by(f64::total_cmp);
    let med = ms.get(ms.len() / 2).copied().unwrap_or(f64::NAN);
    println!(
        "{{\"what\":{what:?},\"rest_pictures\":{},\"rest_ms_median\":{med:.2},\"rest_ms_least\":{:.2},\"upgraded_after_s\":{:.3}}}",
        ms.len(),
        ms.first().copied().unwrap_or(f64::NAN),
        upgraded.unwrap_or(f64::NAN)
    );
}

fn fitted_later(vp: &mut Viewport, what: &str, since: Instant, cpu0: f64) {
    if !vp.refining() {
        return;
    }
    loop {
        match vp.poll_watch() {
            Some(ink_viewport::Event::Refined(i)) => {
                let done = i.whole();
                info(
                    &format!("{what}: shown {}{}", if done { "fitted" } else { "partly fitted" }, if i.guessed > 0 { ", its wires a guess" } else { "" }),
                    &i,
                    since.elapsed().as_secs_f64(),
                    cpu0,
                );
                if done {
                    return;
                }
            }
            Some(e) => panic!("{e:?}"),
            None if !vp.refining() => return,
            None => std::thread::sleep(std::time::Duration::from_millis(5)),
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut a: Vec<String> = std::env::args().collect();
    let mut options = ink_viewport::OpenOptions::default();
    if let Some(k) = a.iter().position(|x| x == "--no-fit") {
        options.fit = false;
        a.remove(k);
    }
    if let Some(k) = a.iter().position(|x| x == "--fit-now") {
        options.fit_in_background = false;
        a.remove(k);
    }
    if let Some(k) = a.iter().position(|x| x == "--fit-grid") {
        options.fit_grid = a.get(k + 1).ok_or("--fit-grid expects a number")?.parse()?;
        a.drain(k..k + 2);
    }
    if let Some(k) = a.iter().position(|x| x == "--save-fit") {
        options.save_fit_seconds = a.get(k + 1).ok_or("--save-fit expects a number")?.parse()?;
        a.drain(k..k + 2);
    }
    // The fits, shaders and picture kept on disk, as the viewer keeps them.
    let kept = a.iter().position(|x| x == "--kept").map(|k| a.remove(k)).is_some();
    let once = a.iter().position(|x| x == "--first").map(|k| a.remove(k)).is_some();
    // Where to leave the first picture and the fitted one, to be looked at side by side.
    let mut pictures = None;
    if let Some(k) = a.iter().position(|x| x == "--pictures") {
        pictures = Some(PathBuf::from(a.get(k + 1).ok_or("--pictures expects a folder")?));
        a.drain(k..k + 2);
    }
    let mut within = None;
    if let Some(k) = a.iter().position(|x| x == "--in") {
        within = Some(PathBuf::from(a.get(k + 1).ok_or("--in expects a file path")?));
        a.drain(k..k + 2);
    }
    let model_file = PathBuf::from(a.get(1).ok_or("open_times MODEL.ink [FIND REPLACE]")?);
    let (main_s, t) = (since_start(), Instant::now());
    let c = cpu();
    // As the viewer does: read from the first, whatever a device takes to come.
    let model = Opening::begin_with(&model_file, options.clone(), if kept { BodyCache::persistent() } else { BodyCache::new() });
    let instance = wgpu::Instance::new(ink_viewport::instance_descriptor());
    let instance_s = t.elapsed().as_secs_f64();
    let gpu = Arc::new(Gpu::new(&instance, None)?);
    let gpu_s = t.elapsed().as_secs_f64() - instance_s;
    eprintln!("open_times: {}", gpu.name());
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("target"),
        size: wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    let made = Instant::now();
    let mut vp = Viewport::opening(gpu, format, (W, H), 1.0, model);
    println!("{{\"what\":\"start\",\"main_s\":{main_s:.2},\"instance_s\":{instance_s:.3},\"device_s\":{gpu_s:.3},\"viewport_s\":{:.3}}}", made.elapsed().as_secs_f64());
    let i = loop {
        match vp.poll_watch() {
            Some(Event::Loaded(i)) => break i,
            Some(e) => return Err(format!("{e:?}").into()),
            None => std::thread::sleep(std::time::Duration::from_millis(1)),
        }
    };
    info("cold open", &i, t.elapsed().as_secs_f64(), c);
    first_picture(&mut vp, &view, "cold open", t);
    if let Some(out) = &pictures {
        save(&mut vp, &out.join("first.png"))?;
    }
    if once {
        let t = Instant::now();
        drop(vp);
        println!("{{\"what\":\"closed at once\",\"close_s\":{:.3}}}", t.elapsed().as_secs_f64());
        return Ok(());
    }
    fitted_later(&mut vp, "cold open", t, c);
    if let Some(out) = &pictures {
        save(&mut vp, &out.join("fitted.png"))?;
    }
    rest(&mut vp, &view, "cold open");

    let (Some(find), Some(replace)) = (a.get(2), a.get(3)) else { return Ok(()) };
    let source = match &within {
        Some(p) => {
            if !p.is_file() {
                return Err(format!("--in file does not exist: {}", p.display()).into());
            }
            p.clone()
        }
        None => model_file.clone(),
    };
    let text = std::fs::read_to_string(&source)?;
    if !text.contains(find.as_str()) {
        return Err(format!("{find:?} is not in {}", source.display()).into());
    }
    let scratch = ScratchCopy::new(&model_file, &source)?;
    let mut prev_cached = vp.cached_bodies();
    for _ in 0..6 {
        let (t, c) = (Instant::now(), cpu());
        let i = vp.load_ink_with(&scratch.model, options.clone())?;
        info("opened again (the cache warm from the open before)", &i, t.elapsed().as_secs_f64(), c);
        fitted_later(&mut vp, "opened again", t, c);
        let now_cached = vp.cached_bodies();
        if i.whole() || now_cached <= prev_cached {
            break;
        }
        prev_cached = now_cached;
    }
    rest(&mut vp, &view, "opened again");
    std::fs::write(&scratch.edited, text.replacen(find.as_str(), replace, 1))?;
    let (t, c) = (Instant::now(), cpu());
    let i = vp.reload()?;
    info("edited and read again", &i, t.elapsed().as_secs_f64(), c);
    first_picture(&mut vp, &view, "edited and read again", t);
    fitted_later(&mut vp, "edited and read again", t, c);
    rest(&mut vp, &view, "edited and read again");
    vp.clear_cache();
    let (t, c) = (Instant::now(), cpu());
    let i = vp.reload()?;
    info("the same read again, the cache emptied first", &i, t.elapsed().as_secs_f64(), c);
    fitted_later(&mut vp, "the cache emptied first", t, c);
    Ok(())
}

struct ScratchCopy {
    root: PathBuf,
    model: PathBuf,
    edited: PathBuf,
}

impl ScratchCopy {
    fn new(model: &Path, edited: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let model = std::fs::canonicalize(model)?;
        let edited = std::fs::canonicalize(edited)?;
        let mut base = common_ancestor(model.parent().unwrap(), edited.parent().unwrap());
        for _ in 0..2 {
            if let Some(p) = base.parent().filter(|p| p.parent().is_some()) {
                base = p.to_path_buf();
            }
        }
        let rel_model = model.strip_prefix(&base)?;
        let rel_edited = edited.strip_prefix(&base)?;
        let root = std::env::temp_dir().join(format!("ink-open-times-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root)?;
        mirror_with_copy(&base, &root, &[rel_model, rel_edited], rel_edited)?;
        Ok(Self { model: root.join(rel_model), edited: root.join(rel_edited), root })
    }
}

impl Drop for ScratchCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn common_ancestor(a: &Path, b: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for (x, y) in a.components().zip(b.components()) {
        if x == y {
            out.push(x);
        } else {
            break;
        }
    }
    out
}

fn mirror_with_copy(src: &Path, dst: &Path, expand: &[&Path], copy_rel: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let src_child = entry.path();
        let dst_child = dst.join(&name);
        if copy_rel.components().count() == 1 && copy_rel.as_os_str() == name {
            std::fs::copy(&src_child, &dst_child)?;
            continue;
        }
        let next: Vec<&Path> = expand.iter().filter_map(|p| p.strip_prefix(&name).ok()).filter(|p| !p.as_os_str().is_empty()).collect();
        if !next.is_empty() && src_child.is_dir() {
            std::fs::create_dir_all(&dst_child)?;
            let next_copy = copy_rel.strip_prefix(&name).unwrap_or_else(|_| Path::new(""));
            mirror_with_copy(&src_child, &dst_child, &next, next_copy)?;
        } else {
            #[cfg(unix)]
            std::os::unix::fs::symlink(&src_child, &dst_child)?;
            #[cfg(not(unix))]
            if src_child.is_file() {
                std::fs::copy(&src_child, &dst_child)?;
            }
        }
    }
    Ok(())
}
