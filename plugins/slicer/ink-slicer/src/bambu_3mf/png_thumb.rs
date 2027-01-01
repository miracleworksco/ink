//! PNG thumbnail renderer for `.gcode.3mf` (`Metadata/plate_1.png`).
//! Draws a crisp 256x256 top-down view of the build plate and sliced part toolpaths.

use super::BambuFilamentEntry;
use crate::multimaterial::MmPlan;
use crate::plan::{PathRole, PathSegment, PrintPlan};
use ink_io::export::png;

type MultiPlate<'a> = Option<(&'a MmPlan, &'a [BambuFilamentEntry])>;
const SIZE: usize = 256;

/// Render 256x256 and 128x128 RGB PNGs showing the build plate grid and sliced toolpaths.
pub(crate) fn render_plate_thumbnails_png(
    plan: &PrintPlan,
    multi: MultiPlate<'_>,
) -> (Vec<u8>, Vec<u8>) {
    let rgb = render_plate_rgb(plan, multi);
    let small_rgb = downsample_2x(&rgb, SIZE);
    (png(SIZE, SIZE, &rgb), png(SIZE / 2, SIZE / 2, &small_rgb))
}

fn render_plate_rgb(plan: &PrintPlan, multi: MultiPlate<'_>) -> Vec<u8> {
    let mut rgb = vec![0u8; SIZE * SIZE * 3];
    // Dark slate build plate background.
    for px in rgb.as_chunks_mut::<3>().0 {
        px[0] = 28;
        px[1] = 33;
        px[2] = 40;
    }

    let bed_x = plan.machine.bed_size_mm[0].max(1.0);
    let bed_y = plan.machine.bed_size_mm[1].max(1.0);
    let margin = 12.0;
    let scale = ((SIZE as f64) - 2.0 * margin) / bed_x.max(bed_y);
    let ox = 0.5 * ((SIZE as f64) - bed_x * scale);
    let oy = 0.5 * ((SIZE as f64) - bed_y * scale);

    let to_px = |x: f64, y: f64| -> (i32, i32) {
        let px = (ox + x * scale).round() as i32;
        let py = ((SIZE as f64 - 1.0) - (oy + y * scale)).round() as i32;
        (px, py)
    };

    // Draw subtle 32 mm plate grid and outer plate border.
    let grid_col = [42u8, 49, 58];
    let border_col = [85u8, 96, 110];
    let mut g = 0.0;
    while g <= bed_x + 1e-6 {
        let (x0, y0) = to_px(g, 0.0);
        let (x1, y1) = to_px(g, bed_y);
        draw_line(&mut rgb, x0, y0, x1, y1, grid_col);
        g += 32.0;
    }
    let mut g = 0.0;
    while g <= bed_y + 1e-6 {
        let (x0, y0) = to_px(0.0, g);
        let (x1, y1) = to_px(bed_x, g);
        draw_line(&mut rgb, x0, y0, x1, y1, grid_col);
        g += 32.0;
    }
    let (bx0, by0) = to_px(0.0, 0.0);
    let (bx1, by1) = to_px(bed_x, bed_y);
    draw_line(&mut rgb, bx0, by0, bx1, by0, border_col);
    draw_line(&mut rgb, bx1, by0, bx1, by1, border_col);
    draw_line(&mut rgb, bx1, by1, bx0, by1, border_col);
    draw_line(&mut rgb, bx0, by1, bx0, by0, border_col);

    // Draw all material regions in layer order, using the same swatches as the plate.
    let mut draw_layer = |layer: &crate::plan::LayerPlan, t: f64, swatch: Option<[u8; 3]>| {
        for path in &layer.paths {
            let base = match path.role {
                PathRole::OuterWall => [245.0, 125.0, 45.0],
                PathRole::HoleOuterWall => [230.0, 75.0, 125.0],
                PathRole::InnerWall | PathRole::HoleInnerWall => [240.0, 175.0, 65.0],
                PathRole::TopSkin | PathRole::InternalSolid | PathRole::BottomSkin => {
                    [75.0, 170.0, 245.0]
                }
                PathRole::Bridge => [60.0, 120.0, 230.0],
                PathRole::Infill => [160.0, 130.0, 245.0],
                PathRole::ThinWall => [40.0, 200.0, 145.0],
                PathRole::Support | PathRole::SupportInterface => [90.0, 200.0, 110.0],
                PathRole::Travel => continue,
            };
            let k = 0.55 + 0.45 * t;
            let col = swatch.unwrap_or([
                (base[0] * k).clamp(0.0, 255.0) as u8,
                (base[1] * k).clamp(0.0, 255.0) as u8,
                (base[2] * k).clamp(0.0, 255.0) as u8,
            ]);
            for seg in &path.segments {
                match *seg {
                    PathSegment::Line { start, end, .. } => {
                        let (x0, y0) = to_px(start[0], start[1]);
                        let (x1, y1) = to_px(end[0], end[1]);
                        draw_line(&mut rgb, x0, y0, x1, y1, col);
                    }
                    PathSegment::Arc {
                        start,
                        end,
                        center,
                        radius_mm,
                        ccw,
                        ..
                    } => {
                        let a0 = (start[1] - center[1]).atan2(start[0] - center[0]);
                        let a1 = (end[1] - center[1]).atan2(end[0] - center[0]);
                        let sweep = crate::arc_fit::arc_sweep_angle(a0, a1, ccw);
                        let steps = ((radius_mm * sweep / 1.0).ceil() as usize).clamp(4, 32);
                        let mut prev = to_px(start[0], start[1]);
                        for s in 1..=steps {
                            let frac = s as f64 / steps as f64;
                            let th = if ccw {
                                a0 + frac * sweep
                            } else {
                                a0 - frac * sweep
                            };
                            let cur = to_px(
                                center[0] + radius_mm * th.cos(),
                                center[1] + radius_mm * th.sin(),
                            );
                            draw_line(&mut rgb, prev.0, prev.1, cur.0, cur.1, col);
                            prev = cur;
                        }
                    }
                    PathSegment::Travel { .. } => {}
                }
            }
        }
    };
    if let Some((mm, filaments)) = multi {
        let swatches: Vec<_> = filaments
            .iter()
            .map(|f| {
                let hex = f.color_hex.strip_prefix('#')?;
                let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
                Some([r, g, b])
            })
            .collect();
        // Several woven rows can land on one pixel. Composite in deposition
        // order using spool colors, without predicting the optical blend.
        let mut by_slot = vec![Vec::new(); filaments.len()];
        for zone in &mm.zones {
            by_slot[zone.slot].push(&zone.stage1.plan.layers);
        }
        for l in &mm.layers {
            for &slot in &l.order {
                for layers in &by_slot[slot] {
                    if let Some(layer) = layers.get(l.index) {
                        draw_layer(layer, 1., swatches[slot]);
                    }
                }
            }
        }
        if mm.layers.iter().any(|l| l.tower) {
            let [x, y] = mm.tower.lo;
            let [u, v] = mm.tower.hi;
            let (x, y) = to_px(x, y);
            let (u, v) = to_px(u, v);
            for (x0, y0, x1, y1) in [(x, y, x, v), (x, v, u, v), (u, v, u, y), (u, y, x, y)] {
                draw_line(&mut rgb, x0, y0, x1, y1, border_col);
            }
        }
    } else {
        for (li, layer) in plan.layers.iter().enumerate() {
            draw_layer(layer, li as f64 / plan.layers.len() as f64, None);
        }
    }
    rgb
}

fn downsample_2x(src: &[u8], size: usize) -> Vec<u8> {
    let half = size / 2;
    let mut out = vec![0u8; half * half * 3];
    for y in 0..half {
        for x in 0..half {
            let mut acc = [0u32; 3];
            for dy in 0..2 {
                for dx in 0..2 {
                    let i = ((2 * y + dy) * size + (2 * x + dx)) * 3;
                    for c in 0..3 {
                        acc[c] += src[i + c] as u32;
                    }
                }
            }
            let o = (y * half + x) * 3;
            for c in 0..3 {
                out[o + c] = (acc[c] / 4) as u8;
            }
        }
    }
    out
}

fn draw_line(rgb: &mut [u8], mut x0: i32, mut y0: i32, x1: i32, y1: i32, col: [u8; 3]) {
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    loop {
        if (0..SIZE as i32).contains(&x0) && (0..SIZE as i32).contains(&y0) {
            let idx = ((y0 as usize) * SIZE + (x0 as usize)) * 3;
            rgb[idx] = col[0];
            rgb[idx + 1] = col[1];
            rgb[idx + 2] = col[2];
        }
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
}
