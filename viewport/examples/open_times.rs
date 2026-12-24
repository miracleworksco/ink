use ink_viewport::{Gpu, ModelInfo, Viewport};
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
    let mut within = None;
    if let Some(k) = a.iter().position(|x| x == "--in") {
        within = Some(PathBuf::from(a.get(k + 1).ok_or("--in expects a file path")?));
        a.drain(k..k + 2);
    }
    let model = PathBuf::from(a.get(1).ok_or("open_times MODEL.ink [FIND REPLACE]")?);
    let gpu = Arc::new(Gpu::new(&wgpu::Instance::new(ink_viewport::instance_descriptor()), None)?);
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
    let mut vp = Viewport::new_in_memory(gpu, format, (W, H), 1.0);

    let (t, c) = (Instant::now(), cpu());
    let i = vp.load_ink_with(&model, options.clone())?;
    info("cold open", &i, t.elapsed().as_secs_f64(), c);
    fitted_later(&mut vp, "cold open", t, c);
    rest(&mut vp, &view, "cold open");

    let (Some(find), Some(replace)) = (a.get(2), a.get(3)) else { return Ok(()) };
    let source = match &within {
        Some(p) => {
            if !p.is_file() {
                return Err(format!("--in file does not exist: {}", p.display()).into());
            }
            p.clone()
        }
        None => model.clone(),
    };
    let text = std::fs::read_to_string(&source)?;
    if !text.contains(find.as_str()) {
        return Err(format!("{find:?} is not in {}", source.display()).into());
    }
    let scratch = ScratchCopy::new(&model, &source)?;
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
