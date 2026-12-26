use ink_viewport::ink_open;
use sha2::{Digest, Sha256};
use std::time::Instant;

fn digest(d: &ink_viewport::scene::Dump) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(bytemuck::cast_slice(&d.cells));
    h.update(bytemuck::cast_slice(&d.programs));
    h.update(bytemuck::cast_slice(&d.quads));
    h.update(bytemuck::cast_slice(&d.atoms));
    h.update(bytemuck::cast_slice(&d.atom_idx));
    h.update(&d.ops);
    let mut compiled: Vec<(u32, u32, u32)> = d.compiled.iter().map(|(&p, &(k, m))| (p, k, m)).collect();
    compiled.sort_unstable_by_key(|&(p, _, _)| p);
    for (p, k, m) in compiled {
        h.update(p.to_le_bytes());
        h.update(k.to_le_bytes());
        h.update(m.to_le_bytes());
    }
    h.finalize().into()
}

fn cpu() -> f64 {
    let s = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let f: Vec<&str> = s.rsplit_once(')').map_or("", |x| x.1).split_whitespace().collect();
    f.get(11).zip(f.get(12)).map_or(0.0, |(u, s)| (u.parse::<f64>().unwrap_or(0.0) + s.parse::<f64>().unwrap_or(0.0)) / 100.0)
}

fn peak_kib() -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    s.lines().find_map(|l| l.strip_prefix("VmHWM:")).and_then(|v| v.split_whitespace().next()).and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn main() -> Result<(), String> {
    let a: Vec<String> = std::env::args().collect();
    let path = std::path::PathBuf::from(a.get(1).ok_or("fit_times MODEL.ink [GRID] [ROUNDS]")?);
    let grid: f64 = a.get(2).map_or(Ok(800.0), |g| g.parse()).map_err(|e| format!("{e}"))?;
    let rounds: usize = a.get(3).map_or(Ok(3), |g| g.parse()).map_err(|e| format!("{e}"))?;
    let o = ink_open::Options { fit_grid: grid, fit_seconds: 0.0, ..Default::default() };
    for round in 0..rounds {
        let (t, c) = (Instant::now(), cpu());
        let m = ink_open::open(&path, &o)?;
        let (wall_s, wall_cpu) = (t.elapsed().as_secs_f64(), cpu() - c);
        let mut all = Sha256::new();
        let (mut bytes, mut marched) = (0, 0.0f64);
        for d in (0..m.dump.bodies.len()).filter_map(|k| m.store(k)) {
            all.update(digest(d));
            // (What a picture marches of: each refused box's middle side by its longest, mm2.)
            marched += d
                .cells
                .iter()
                .filter(|c| d.programs[c.program as usize].closed != 3)
                .map(|c| {
                    let mut e: [f32; 3] = std::array::from_fn(|a| c.hi[a] - c.lo[a]);
                    e.sort_by(f32::total_cmp);
                    (e[1] * e[2]) as f64
                })
                .sum::<f64>();
            bytes += size_of_val(&d.cells[..]) + size_of_val(&d.programs[..]) + size_of_val(&d.quads[..]) + size_of_val(&d.atoms[..]) + size_of_val(&d.atom_idx[..]) + d.ops.len();
        }
        let all: [u8; 32] = all.finalize().into();
        let hex: String = all[..8].iter().map(|b| format!("{b:02x}")).collect();
        let f = &m.fit;
        let solved = if f.boxes == 0 { "null".to_string() } else { format!("{:.4}", 1.0 - f.refused as f64 / f.boxes as f64) };
        let peak_kib = peak_kib();
        println!(
            "{{\"round\":{round},\"model\":{:?},\"mm\":{},\"bodies\":{},\"unfit\":{},\"boxes\":{},\"refused\":{},\"marched_mm2\":{marched:.0},\"solved\":{solved},\"fit_s\":{:.3},\"wall_s\":{wall_s:.3},\"cpu\":{wall_cpu:.2},\"stored_gb\":{:.2},\"peak_gb\":{:.2},\"digest\":\"{hex}\",\"stored_bytes\":{bytes},\"peak_rss_kib\":{peak_kib}}}",
            path.file_name().unwrap(),
            f.mm,
            f.bodies,
            f.unfit.len(),
            f.boxes,
            f.refused,
            f.seconds,
            bytes as f64 / 1e9,
            peak_kib as f64 / 1e6,
        );
    }
    Ok(())
}
