//! Marks over a shaded view: ambient occlusion, feature outlines, and bitmap text.

use super::{CREASE, EDGE_ON, EMPTY};
use ink_core::V3;
use ink_core::v3::{dot, norm, scale as times};

pub(super) fn ssao(img: &mut [u8], zbuf: &[f64], nbuf: &[V3], ibuf: &[u32], hi: usize, ssaa: usize, scale: f64, right: V3, upv: V3, eye: V3) {
    // Radius in output pixels, scaled by ssaa so pockets don't jump when panel_ssaa switches.
    let out_panel = hi / ssaa;
    let r2 = ((out_panel / 16).clamp(2, 10) * ssaa) as isize;
    let r1 = (r2 / 2).max(ssaa as isize);
    let d2 = (r2 * 7 + 5) / 10;
    let taps = [(r1, 0), (-r1, 0), (0, r1), (0, -r1), (d2, d2), (-d2, d2), (d2, -d2), (-d2, -d2)];
    let range = 3.0 * r2 as f64;
    let range2 = range * range;
    let p_isize = hi as isize;
    for y in 0..hi {
        for x in 0..hi {
            let k = y * hi + x;
            if ibuf[k] == EMPTY {
                continue;
            }
            let z0 = zbuf[k];
            let n = nbuf[k];
            let (nx, ny, nz) = (dot(n, right), -dot(n, upv), dot(n, eye));
            let mut occ = 0.0;
            for &(dx, dy) in &taps {
                let (sx, sy) = (x as isize + dx, y as isize + dy);
                if sx < 0 || sx >= p_isize || sy < 0 || sy >= p_isize {
                    continue;
                }
                let j = sy as usize * hi + sx as usize;
                if ibuf[j] == EMPTY {
                    continue;
                }
                let (vx, vy, vz) = (dx as f64, dy as f64, (zbuf[j] - z0) * scale);
                let dist2 = vx * vx + vy * vy + vz * vz;
                if dist2 > 0.0 && dist2 < range2 {
                    let dist = dist2.sqrt();
                    let sin_h = (vx * nx + vy * ny + vz * nz) / dist;
                    if sin_h > 0.08 {
                        occ += (sin_h - 0.08) * (1.0 - dist2 / range2);
                    }
                }
            }
            if occ > 0.0 {
                mark(&mut img[k * 3..k * 3 + 3], (occ * (1.35 / 8.0)).min(0.55) as f32);
            }
        }
    }
}

/// G-buffer feature lines (Saito & Takahashi): silhouettes, object boundaries, creases, and depth steps that
/// neither pixel's plane explains within 1.5 px; drawn on the nearer pixel, `ssaa` subpixels wide.
pub(super) fn outline(img: &mut [u8], zbuf: &[f64], nbuf: &[V3], fbuf: &[V3], ibuf: &[u32], panel: usize, ssaa: usize, eye: V3, step: [V3; 2]) {
    let gap = 1.5 * norm(step[0]);
    let rise = |k: usize, m: V3| -dot(fbuf[k], m) / dot(fbuf[k], eye).max(EDGE_ON);
    let mut line = vec![false; panel * panel];
    for y in 0..panel {
        for x in 0..panel {
            let k = y * panel + x;
            for (j, m, (dx, dy)) in
                [(x + 1 < panel).then(|| (k + 1, step[0], (1isize, 0isize))), (y + 1 < panel).then(|| (k + panel, step[1], (0isize, 1isize)))].into_iter().flatten()
            {
                if ibuf[k] == EMPTY && ibuf[j] == EMPTY {
                    continue;
                }
                let depth_step = (zbuf[j] - zbuf[k] - rise(k, m)).abs() > gap && (zbuf[k] - zbuf[j] - rise(j, times(m, -1.0))).abs() > gap;
                let same_obj = ibuf[k] == ibuf[j];
                let edge = !same_obj || dot(nbuf[k], nbuf[j]) < CREASE || depth_step;
                if edge {
                    let luma = |p: usize| img[p * 3] as u16 + img[p * 3 + 1] as u16 + img[p * 3 + 2] as u16;
                    let pick_k = if same_obj && !depth_step || (zbuf[k] - zbuf[j]).abs() <= 1e-6 * gap { luma(k) <= luma(j) } else { zbuf[k] > zbuf[j] };
                    let (mut prev, mut cx, mut cy, sdx, sdy, mv) =
                        if pick_k { (k, x as isize, y as isize, -dx, -dy, times(m, -1.0)) } else { (j, x as isize + dx, y as isize + dy, dx, dy, m) };
                    line[prev] = true;
                    for _ in 1..ssaa {
                        cx += sdx;
                        cy += sdy;
                        if cx < 0 || cx >= panel as isize || cy < 0 || cy >= panel as isize {
                            break;
                        }
                        let next = cy as usize * panel + cx as usize;
                        if ibuf[next] == ibuf[prev] && dot(nbuf[next], nbuf[prev]) >= CREASE && (zbuf[next] - zbuf[prev] - rise(prev, mv)).abs() <= gap {
                            line[next] = true;
                            prev = next;
                        } else {
                            break;
                        }
                    }
                }
            }
        }
    }
    for (k, _) in line.iter().enumerate().filter(|l| *l.1) {
        mark(&mut img[k * 3..k * 3 + 3], 0.7);
    }
}

pub(super) fn mark(px: &mut [u8], by: f32) {
    px.iter_mut().for_each(|c| *c = (*c as f32 * (1.0 - by)) as u8);
}

pub(super) fn text(img: &mut [u8], w: usize, at: [usize; 2], end: usize, s: &str, k: usize, color: [u8; 3]) {
    let h = img.len() / 3 / w;
    for (n, ch) in s.chars().enumerate() {
        for (r, row) in glyph(ch.to_ascii_uppercase()).iter().enumerate() {
            for (c, _) in row.bytes().enumerate().filter(|b| b.1 == b'#') {
                let (x0, y0) = (at[0] + (n * 6 + c) * k, at[1] + r * k);
                for y in y0..(y0 + k).min(h) {
                    for x in x0..(x0 + k).min(end.min(w)) {
                        img[(y * w + x) * 3..][..3].copy_from_slice(&color);
                    }
                }
            }
        }
    }
}

/// 5x7 bitmap (upper case; unknown characters blank).
pub fn glyph(c: char) -> [&'static str; 7] {
    match c {
        'A' => [".###.", "#...#", "#...#", "#####", "#...#", "#...#", "#...#"],
        'B' => ["####.", "#...#", "#...#", "####.", "#...#", "#...#", "####."],
        'C' => [".###.", "#...#", "#....", "#....", "#....", "#...#", ".###."],
        'D' => ["####.", "#...#", "#...#", "#...#", "#...#", "#...#", "####."],
        'E' => ["#####", "#....", "#....", "####.", "#....", "#....", "#####"],
        'F' => ["#####", "#....", "#....", "####.", "#....", "#....", "#...."],
        'G' => [".###.", "#...#", "#....", "#.###", "#...#", "#...#", ".####"],
        'H' => ["#...#", "#...#", "#...#", "#####", "#...#", "#...#", "#...#"],
        'I' => [".###.", "..#..", "..#..", "..#..", "..#..", "..#..", ".###."],
        'J' => ["..###", "...#.", "...#.", "...#.", "...#.", "#..#.", ".##.."],
        'K' => ["#...#", "#..#.", "#.#..", "##...", "#.#..", "#..#.", "#...#"],
        'L' => ["#....", "#....", "#....", "#....", "#....", "#....", "#####"],
        'M' => ["#...#", "##.##", "#.#.#", "#.#.#", "#...#", "#...#", "#...#"],
        'N' => ["#...#", "#...#", "##..#", "#.#.#", "#..##", "#...#", "#...#"],
        'O' => [".###.", "#...#", "#...#", "#...#", "#...#", "#...#", ".###."],
        'P' => ["####.", "#...#", "#...#", "####.", "#....", "#....", "#...."],
        'Q' => [".###.", "#...#", "#...#", "#...#", "#.#.#", "#..#.", ".##.#"],
        'R' => ["####.", "#...#", "#...#", "####.", "#.#..", "#..#.", "#...#"],
        'S' => [".####", "#....", "#....", ".###.", "....#", "....#", "####."],
        'T' => ["#####", "..#..", "..#..", "..#..", "..#..", "..#..", "..#.."],
        'U' => ["#...#", "#...#", "#...#", "#...#", "#...#", "#...#", ".###."],
        'V' => ["#...#", "#...#", "#...#", "#...#", "#...#", ".#.#.", "..#.."],
        'W' => ["#...#", "#...#", "#...#", "#.#.#", "#.#.#", "#.#.#", ".#.#."],
        'X' => ["#...#", "#...#", ".#.#.", "..#..", ".#.#.", "#...#", "#...#"],
        'Y' => ["#...#", "#...#", ".#.#.", "..#..", "..#..", "..#..", "..#.."],
        'Z' => ["#####", "....#", "...#.", "..#..", ".#...", "#....", "#####"],
        '0' => [".###.", "#...#", "#..##", "#.#.#", "##..#", "#...#", ".###."],
        '1' => ["..#..", ".##..", "..#..", "..#..", "..#..", "..#..", ".###."],
        '2' => [".###.", "#...#", "....#", "...#.", "..#..", ".#...", "#####"],
        '3' => ["#####", "...#.", "..#..", "...#.", "....#", "#...#", ".###."],
        '4' => ["...#.", "..##.", ".#.#.", "#..#.", "#####", "...#.", "...#."],
        '5' => ["#####", "#....", "####.", "....#", "....#", "#...#", ".###."],
        '6' => ["..##.", ".#...", "#....", "####.", "#...#", "#...#", ".###."],
        '7' => ["#####", "....#", "...#.", "..#..", ".#...", ".#...", ".#..."],
        '8' => [".###.", "#...#", "#...#", ".###.", "#...#", "#...#", ".###."],
        '9' => [".###.", "#...#", "#...#", ".####", "....#", "...#.", ".##.."],
        '.' => [".....", ".....", ".....", ".....", ".....", ".##..", ".##.."],
        ':' => [".....", ".##..", ".##..", ".....", ".##..", ".##..", "....."],
        '(' => ["...#.", "..#..", ".#...", ".#...", ".#...", "..#..", "...#."],
        ')' => [".#...", "..#..", "...#.", "...#.", "...#.", "..#..", ".#..."],
        '-' => [".....", ".....", ".....", "#####", ".....", ".....", "....."],
        '+' => [".....", "..#..", "..#..", "#####", "..#..", "..#..", "....."],
        '/' => [".....", "....#", "...#.", "..#..", ".#...", "#....", "....."],
        '·' => [".....", ".....", ".....", "..#..", ".....", ".....", "....."],
        '°' => [".##..", "#..#.", ".##..", ".....", ".....", ".....", "....."],
        ',' => [".....", ".....", ".....", ".....", ".##..", "..#..", ".#..."],
        '²' => [".##..", "...#.", "..#..", ".###.", ".....", ".....", "....."],
        _ => [".....", ".....", ".....", ".....", ".....", ".....", "....."],
    }
}
