//! `info`: parts, shape deduplication, bounds, and catalog/material metadata.

use crate::args::Args;
use crate::output::{Out, to_value, v3s};

pub fn cmd_info(args: &Args, out: &Out) -> Result<ink_verify_cli::CheckVerdict, String> {
    let [file] = args.positionals(&["file.ink"])? else { unreachable!() };
    let scene = args.load_scene(file)?;
    let info = scene.info();
    out.emit("info", true, to_value(&info), || {
        let mut s = format!(
            "{}\n  {} parts · {} unique shapes ({:.2}× dedup) · {} moving · {} deforming\n  t-span: {} · bounds {} → {} · loaded in {:.1} ms\n",
            info.source,
            info.n_parts,
            info.n_unique_shapes,
            info.dedup_ratio,
            info.n_moving_parts,
            info.n_deforming_parts,
            info.t_span.map_or_else(|| "none".into(), |(a, b)| format!("{a} – {b} s")),
            v3s(Some(info.scene_aabb.lo)),
            v3s(Some(info.scene_aabb.hi)),
            info.load_ms
        );
        const SHOWN: usize = 25;
        for p in info.parts.iter().take(SHOWN) {
            let e = p.world_aabb.extents();
            let moving = if p.is_moving { "  moving" } else { "" };
            let catalog = p.catalog_name.as_deref().map_or_else(String::new, |c| format!("  catalog {c}"));
            let material = p.material.as_deref().map_or_else(String::new, |m| format!("  material {m}"));
            s += &format!("  {:<40} shape {:<4} {:>6} ops  {:.1}×{:.1}×{:.1} mm{moving}{catalog}{material}\n", p.name, p.shape_id, p.tape_ops, e[0], e[1], e[2]);
        }
        if info.parts.len() > SHOWN {
            s += &format!("  … {} more (use --json for all)\n", info.parts.len() - SHOWN);
        }
        s
    })
}
