//! Sheets as one PDF, a page each at true size: what a shop is sent. The same strokes the SVG draws, lettering and
//! all, so it needs no font and reads the same everywhere.

use crate::geom::*;
use crate::sheet::{Item, Layer, Sheet};
use crate::text;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::fmt::Write;

fn n(v: f64) -> String {
    text::number(v, 3)
}

fn run(s: &mut String, pts: &[P], closed: bool) {
    for (i, p) in pts.iter().enumerate() {
        write!(s, "{} {} {} ", n(p[0]), n(p[1]), if i == 0 { 'm' } else { 'l' }).unwrap();
    }
    if closed {
        s.push_str("h ");
    }
}

/// An arc as cubic curves, each a quarter turn at most: within 0.03% of its radius.
fn arc(s: &mut String, c: P, r: f64, a0: f64, a1: f64) {
    let steps = ((a1 - a0) / FRAC_PI_2).ceil().max(1.0) as usize;
    let da = (a1 - a0) / steps as f64;
    let k = 4.0 / 3.0 * (da / 4.0).tan();
    let start = polar(c, r, a0);
    write!(s, "{} {} m ", n(start[0]), n(start[1])).unwrap();
    for i in 0..steps {
        let (a, b) = (a0 + i as f64 * da, a0 + (i + 1) as f64 * da);
        let (p, q) = (polar(c, r, a), polar(c, r, b));
        let p1 = [p[0] - k * r * a.sin(), p[1] + k * r * a.cos()];
        let q1 = [q[0] + k * r * b.sin(), q[1] - k * r * b.cos()];
        write!(s, "{} {} {} {} {} {} c ", n(p1[0]), n(p1[1]), n(q1[0]), n(q1[1]), n(q[0]), n(q[1])).unwrap();
    }
}

fn stroke(s: &mut String, prim: &Prim) {
    match prim {
        Prim::Line { a, b } => run(s, &[*a, *b], false),
        Prim::Poly { pts, closed } => run(s, pts, *closed),
        Prim::Arc { c, r, a0, a1 } => arc(s, *c, *r, *a0, *a1),
        Prim::Circle { c, r } => arc(s, *c, *r, 0.0, TAU),
    }
    s.push_str("S\n");
}

/// What a page draws, in the sheet's millimetres with y down.
fn content(sheet: &Sheet) -> String {
    const POINTS: f64 = 72.0 / 25.4;
    let mut s = String::new();
    writeln!(s, "{POINTS:.6} 0 0 -{POINTS:.6} 0 {:.4} cm 1 J 1 j", sheet.h * POINTS).unwrap();
    for layer in Layer::ALL {
        let grey = if layer.stroke_color() == "black" { 0.0 } else { 0.4 };
        let dash = layer.dashes().iter().map(|d| n(*d)).collect::<Vec<_>>().join(" ");
        writeln!(s, "q {grey} G 0 g {} w [{dash}] 0 d", n(layer.width())).unwrap();
        for item in &sheet.items {
            match item {
                Item::Stroke { prim, layer: l } if *l == layer => stroke(&mut s, prim),
                Item::Dashed { pieces, layer: l, .. } if *l == layer => pieces.iter().for_each(|p| stroke(&mut s, p)),
                Item::Text { at, h, text: t, anchor, angle, layer: l } if *l == layer => {
                    write!(s, "q {} w [] 0 d ", n(0.1 * h)).unwrap();
                    for pts in text::strokes(t, Sheet::text_start(*at, *h, t, *anchor, *angle), *h, *angle) {
                        run(&mut s, &pts, false);
                    }
                    s.push_str("S Q\n");
                }
                Item::Fill { pts, layer: l } if *l == layer => {
                    run(&mut s, pts, true);
                    s.push_str("f\n");
                }
                _ => {}
            }
        }
        s.push_str("Q\n");
    }
    s
}

/// `pages` in order, under `title`.
pub fn pdf(title: &str, pages: &[&Sheet]) -> Vec<u8> {
    const POINTS: f64 = 72.0 / 25.4;
    // UTF-16 in hex, which every reader takes for any title.
    let title: String = title.encode_utf16().map(|u| format!("{u:04X}")).collect();
    let kids = (0..pages.len()).map(|i| format!("{} 0 R", 4 + 2 * i)).collect::<Vec<_>>().join(" ");
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R /ViewerPreferences << /PrintScaling /None /DisplayDocTitle true >> >>".to_string(),
        format!("<< /Type /Pages /Count {} /Kids [{kids}] >>", pages.len()),
        format!("<< /Title <FEFF{title}> /Producer (Ink) >>"),
    ];
    for (i, sheet) in pages.iter().enumerate() {
        let drawn = content(sheet);
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.4} {:.4}] /Resources << >> /Contents {} 0 R >>", sheet.w * POINTS, sheet.h * POINTS, 5 + 2 * i));
        objects.push(format!("<< /Length {} >>\nstream\n{drawn}\nendstream", drawn.len()));
    }
    let mut out = "%PDF-1.4\n".to_string();
    let mut at = Vec::with_capacity(objects.len());
    for (i, object) in objects.iter().enumerate() {
        at.push(out.len());
        write!(out, "{} 0 obj\n{object}\nendobj\n", i + 1).unwrap();
    }
    let xref = out.len();
    write!(out, "xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).unwrap();
    for offset in at {
        writeln!(out, "{offset:010} 00000 n ").unwrap();
    }
    write!(out, "trailer\n<< /Size {} /Root 1 0 R /Info 3 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).unwrap();
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::Anchor;

    #[test]
    fn a_pdf_has_a_page_a_sheet_at_true_size_and_an_index_that_finds_each_object() {
        let mut a4 = Sheet::named("a4").unwrap();
        a4.stroke(Prim::Circle { c: [100.0, 80.0], r: 30.0 }, Layer::Visible);
        a4.text([20.0, 20.0], 5.0, "\u{d8}28 H7", Anchor::Start, Layer::Text);
        let a3 = Sheet::named("a3").unwrap();
        let text = String::from_utf8(pdf("Pivot \u{d8}", &[&a4, &a3])).unwrap();
        assert!(text.contains("/Count 2") && text.contains("/MediaBox [0 0 841.8898 595.2756]") && text.contains("/MediaBox [0 0 1190.5512 841.8898]"), "{text}");
        assert!(text.contains("<FEFF005000690076006F0074002000D8>"));
        // The circle starts on its right and is four curves.
        assert!(text.contains("130 80 m ") && text.lines().any(|l| l.starts_with("130 80 m ") && l.matches(" c ").count() == 4), "{text}");
        let xref: usize = text.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        let entries: Vec<usize> = text[xref..].lines().skip(3).map_while(|l| l.strip_suffix(" 00000 n ")?.parse().ok()).collect();
        assert_eq!(entries.len(), 7);
        for (i, at) in entries.iter().enumerate() {
            assert!(text[*at..].starts_with(&format!("{} 0 obj\n", i + 1)), "object {}", i + 1);
        }
    }

    #[test]
    fn a_quarter_arc_stays_on_its_circle() {
        let mut s = String::new();
        arc(&mut s, [0.0, 0.0], 100.0, 0.0, FRAC_PI_2);
        let v: Vec<f64> = s.split_whitespace().filter_map(|w| w.parse().ok()).collect();
        let mid = |i: usize| (v[i] + 3.0 * v[i + 2] + 3.0 * v[i + 4] + v[i + 6]) / 8.0;
        assert!((mid(0).hypot(mid(1)) - 100.0).abs() < 0.03, "{s}");
    }
}
