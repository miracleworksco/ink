//! A drawing sheet: what is drawn, in paper millimetres (x right, y down), by layer; and its two
//! outputs, SVG for reading and DXF (R12) for CAD.

use crate::geom::*;
use crate::text;
use std::f64::consts::TAU;
use std::fmt::Write;

/// The layers of a drawing, each one line style.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Layer {
    Hatch,
    Tangent,
    Bend,
    Hidden,
    Center,
    Visible,
    Section,
    Dimension,
    Border,
    Frame,
    Text,
}

impl Layer {
    pub const ALL: [Layer; 11] =
        [Layer::Hatch, Layer::Tangent, Layer::Bend, Layer::Hidden, Layer::Center, Layer::Visible, Layer::Section, Layer::Dimension, Layer::Border, Layer::Frame, Layer::Text];

    pub fn name(self) -> &'static str {
        match self {
            Layer::Hatch => "HATCH",
            Layer::Tangent => "TANGENT",
            Layer::Bend => "BEND",
            Layer::Hidden => "HIDDEN",
            Layer::Center => "CENTER",
            Layer::Visible => "VISIBLE",
            Layer::Section => "SECTION",
            Layer::Dimension => "DIMENSION",
            Layer::Border => "BORDER",
            Layer::Frame => "FRAME",
            Layer::Text => "TEXT",
        }
    }

    /// The line's width on paper, mm: a wide line 0.5 and a narrow one half that (ISO 128-2), the
    /// drawing's frame 0.7 and its grid's lines 0.35 (ISO 5457).
    pub fn width(self) -> f64 {
        match self {
            Layer::Visible | Layer::Section => 0.5,
            Layer::Frame => 0.7,
            Layer::Border => 0.35,
            Layer::Hidden | Layer::Bend | Layer::Center | Layer::Dimension | Layer::Text | Layer::Hatch | Layer::Tangent => 0.25,
        }
    }

    /// The line's stroke colour in SVG (tangent edges are drawn lighter so object outlines dominate).
    pub fn stroke_color(self) -> &'static str {
        match self {
            Layer::Tangent => "#666666",
            _ => "black",
        }
    }

    /// Dashes and gaps on paper, mm; none for a continuous line. In line widths, a dash is 12, a long
    /// dash 24, a gap 3 and a dot 1 at most (ISO 128-2): hidden edges are its type 02, a cutting plane
    /// its type 10. Bend lines are longer dashes of Ink's own, never read as either.
    pub fn dashes(self) -> &'static [f64] {
        match self {
            Layer::Hidden => &[3.0, 0.75],
            Layer::Bend => &[6.0, 1.5],
            Layer::Section => &[6.0, 1.5, 0.25, 1.5],
            _ => &[],
        }
    }

    fn linetype(self) -> &'static str {
        match self {
            Layer::Hidden => "HIDDEN",
            Layer::Center => "CENTER",
            Layer::Section => "DASHDOT",
            Layer::Bend => "DASHED",
            _ => "CONTINUOUS",
        }
    }

    /// AutoCAD colour index.
    fn color(self) -> u8 {
        match self {
            Layer::Visible => 7,
            Layer::Hidden => 8,
            Layer::Bend => 4,
            Layer::Center => 1,
            Layer::Dimension => 3,
            Layer::Section => 6,
            Layer::Hatch | Layer::Tangent => 9,
            Layer::Text => 2,
            Layer::Border | Layer::Frame => 5,
        }
    }
}

/// A centre line's long dash, and its dot and the gap either side of that, mm (24, 1 and 3 of its widths).
const LONG: f64 = 6.0;
const DOT_GAP: (f64, f64) = (0.25, 0.75);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    Start,
    Middle,
    End,
}

#[derive(Clone, Debug)]
pub enum Item {
    Stroke {
        prim: Prim,
        layer: Layer,
    },
    /// A line or circle drawn as the given solid pieces of it (a centre line's long and short
    /// dashes, laid out to balance about its middle); CAD gets the one `whole` with its layer's
    /// line type.
    Dashed {
        whole: Prim,
        pieces: Vec<Prim>,
        layer: Layer,
    },
    /// A line of lettering: capitals `h` tall, its baseline through `at`, turned `angle` degrees
    /// counter-clockwise as seen.
    Text {
        at: P,
        h: f64,
        text: String,
        anchor: Anchor,
        angle: f64,
        layer: Layer,
    },
    /// A filled polygon: an arrowhead, a datum triangle, a leader's dot.
    Fill {
        pts: Vec<P>,
        layer: Layer,
    },
}

#[derive(Clone, Debug)]
pub struct Sheet {
    pub size: &'static str,
    pub w: f64,
    pub h: f64,
    pub items: Vec<Item>,
}

impl Sheet {
    pub fn new(size: &'static str, w: f64, h: f64) -> Sheet {
        Sheet { size, w, h, items: Vec::new() }
    }

    /// A sheet by name: ISO A4 to A1, ANSI B to D, landscape.
    pub fn named(name: &str) -> Option<Sheet> {
        let (size, w, h) = match name.to_ascii_lowercase().as_str() {
            "a4" => ("A4", 297.0, 210.0),
            "a3" => ("A3", 420.0, 297.0),
            "a2" => ("A2", 594.0, 420.0),
            "a1" => ("A1", 841.0, 594.0),
            "ansi-b" | "b" => ("ANSI B", 431.8, 279.4),
            "ansi-c" | "c" => ("ANSI C", 558.8, 431.8),
            "ansi-d" | "d" => ("ANSI D", 863.6, 558.8),
            _ => return None,
        };
        Some(Sheet::new(size, w, h))
    }

    /// Whether it is one of ISO 5457's sizes, whose borders and grid that standard sets.
    pub fn iso(&self) -> bool {
        self.size.starts_with('A') && self.size.len() == 2
    }

    /// The drawing's frame: 10 mm in from the sheet's edges, and 20 on an ISO sheet's left, where it is filed.
    pub fn frame(&self) -> (P, P) {
        ([if self.iso() { 20.0 } else { 10.0 }, 10.0], [self.w - 10.0, self.h - 10.0])
    }

    pub fn stroke(&mut self, prim: Prim, layer: Layer) {
        self.items.push(Item::Stroke { prim, layer });
    }

    pub fn line(&mut self, a: P, b: P, layer: Layer) {
        self.stroke(Prim::Line { a, b }, layer);
    }

    /// A centre line from `a` to `b`: long dashes at its ends, dots between (ISO 128-2 type 04),
    /// balanced about its middle. One too short for a dot is solid.
    pub fn centre_line(&mut self, a: P, b: P) {
        let (length, along) = (dist(a, b), unit(sub(b, a)));
        let (short, gap) = DOT_GAP;
        let step = short + 2.0 * gap;
        let n = ((length + step) / (LONG + step)).round().max(1.0);
        let long = (length - (n - 1.0) * step) / n;
        let mut pieces = Vec::new();
        let piece = |t0: f64, t1: f64| Prim::Line { a: add(a, mul(along, t0)), b: add(a, mul(along, t1)) };
        if length < 2.0 * step || long < 2.0 {
            pieces.push(Prim::Line { a, b });
        } else {
            let mut t = 0.0;
            for i in 0..n as usize {
                pieces.push(piece(t, t + long));
                t += long;
                if i + 1 < n as usize {
                    pieces.push(piece(t + gap, t + gap + short));
                    t += step;
                }
            }
        }
        self.items.push(Item::Dashed { whole: Prim::Line { a, b }, pieces, layer: Layer::Center });
    }

    /// A centre-line circle (a bolt circle's pitch circle): long dashes round it with dots
    /// between, as many of each, a long dash's middle at angle 0. One too small for a long
    /// dash is solid.
    pub fn centre_circle(&mut self, c: P, r: f64) {
        let (short, gap) = DOT_GAP;
        let step = short + 2.0 * gap;
        let length = TAU * r;
        let n = (length / (LONG + step)).round().max(1.0);
        let long = length / n - step;
        let whole = Prim::Circle { c, r };
        let pieces = if long < 2.0 || n < 2.0 {
            vec![whole.clone()]
        } else {
            let arc = |s0: f64, s1: f64| Prim::Arc { c, r, a0: s0 / r, a1: s1 / r };
            (0..n as usize)
                .flat_map(|i| {
                    let s = i as f64 * (long + step) - 0.5 * long;
                    [arc(s, s + long), arc(s + long + gap, s + long + gap + short)]
                })
                .collect()
        };
        self.items.push(Item::Dashed { whole, pieces, layer: Layer::Center });
    }

    /// A centre mark: a small cross at `c` and, past a gap, a stroke out each way to `reach`.
    pub fn centre_mark(&mut self, c: P, reach: f64) {
        for d in [[1.0, 0.0], [0.0, 1.0]] {
            let (a, b) = (sub(c, mul(d, reach)), add(c, mul(d, reach)));
            let line = |a: P, b: P| Prim::Line { a, b };
            let pieces =
                if reach < 4.5 { vec![line(a, b)] } else { vec![line(sub(c, mul(d, 1.5)), add(c, mul(d, 1.5))), line(a, sub(c, mul(d, 2.5))), line(add(c, mul(d, 2.5)), b)] };
            self.items.push(Item::Dashed { whole: line(a, b), pieces, layer: Layer::Center });
        }
    }

    pub fn rect(&mut self, lo: P, hi: P, layer: Layer) {
        self.stroke(Prim::Poly { pts: vec![lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]], closed: true }, layer);
    }

    pub fn text(&mut self, at: P, h: f64, text: impl Into<String>, anchor: Anchor, layer: Layer) {
        self.items.push(Item::Text { at, h, text: text.into(), anchor, angle: 0.0, layer });
    }

    pub fn text_turned(&mut self, at: P, h: f64, text: impl Into<String>, anchor: Anchor, angle: f64, layer: Layer) {
        self.items.push(Item::Text { at, h, text: text.into(), anchor, angle, layer });
    }

    /// Every line of text on the sheet.
    pub fn texts(&self) -> impl Iterator<Item = &str> + Clone {
        self.items.iter().filter_map(|i| if let Item::Text { text, .. } = i { Some(text.as_str()) } else { None })
    }

    /// A filled arrowhead with its tip at `tip`, pointing along `dir`: 3 mm long, 30 degrees at its tip.
    pub fn arrow(&mut self, tip: P, dir: P, layer: Layer) {
        let d = unit(dir);
        let back = sub(tip, mul(d, 3.0));
        let half = mul(perp(d), 3.0 * 15f64.to_radians().tan());
        self.items.push(Item::Fill { pts: vec![tip, add(back, half), sub(back, half)], layer });
    }

    /// A filled dot.
    pub fn dot(&mut self, c: P, r: f64, layer: Layer) {
        self.items.push(Item::Fill { pts: (0..16).map(|i| polar(c, r, TAU * i as f64 / 16.0)).collect(), layer });
    }

    /// The box a line of text fills, upright text only.
    pub fn text_box(at: P, h: f64, text: &str, anchor: Anchor) -> (P, P) {
        let w = text::width(text, h);
        let x = match anchor {
            Anchor::Start => at[0],
            Anchor::Middle => at[0] - 0.5 * w,
            Anchor::End => at[0] - w,
        };
        ([x, at[1] - h], [x + w, at[1]])
    }

    /// Where a text item's baseline starts on the sheet.
    pub(crate) fn text_start(at: P, h: f64, s: &str, anchor: Anchor, angle: f64) -> P {
        let back = match anchor {
            Anchor::Start => 0.0,
            Anchor::Middle => 0.5 * text::width(s, h),
            Anchor::End => text::width(s, h),
        };
        let (sin, cos) = angle.to_radians().sin_cos();
        [at[0] - back * cos, at[1] + back * sin]
    }

    pub fn to_svg(&self, title: &str) -> String {
        let mut s = String::new();
        let n = |v: f64| text::number(v, 3);
        let points = |pts: &[P]| pts.iter().map(|p| format!("{},{}", n(p[0]), n(p[1]))).collect::<Vec<_>>().join(" ");
        let run = |s: &mut String, pts: &[P]| {
            for (i, p) in pts.iter().enumerate() {
                write!(s, "{}{} {}", if i == 0 { 'M' } else { 'L' }, n(p[0]), n(p[1])).unwrap();
            }
        };
        let path = |s: &mut String, pieces: &[Prim]| {
            s.push_str(r#"<path d=""#);
            for piece in pieces {
                match piece {
                    Prim::Arc { c, r, a0, a1 } => {
                        let (p, q) = (polar(*c, *r, *a0), polar(*c, *r, *a1));
                        let large = u8::from(a1 - a0 > TAU / 2.0);
                        let r = n(*r);
                        write!(s, "M{} {}A{r} {r} 0 {large} 1 {} {}", n(p[0]), n(p[1]), n(q[0]), n(q[1])).unwrap();
                    }
                    // A whole circle needs two half arcs.
                    Prim::Circle { c, r } => {
                        let (x, y, rr) = (n(c[0] + r), n(c[1]), n(*r));
                        write!(s, "M{x} {y}A{rr} {rr} 0 0 1 {} {y}A{rr} {rr} 0 0 1 {x} {y}", n(c[0] - r)).unwrap();
                    }
                    Prim::Line { a, b } => run(s, &[*a, *b]),
                    Prim::Poly { pts, closed } => {
                        run(s, pts);
                        if *closed {
                            s.push('Z');
                        }
                    }
                }
            }
            writeln!(s, r#""/>"#).unwrap();
        };
        writeln!(s, r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}mm" height="{}mm" viewBox="0 0 {} {}">"#, n(self.w), n(self.h), n(self.w), n(self.h)).unwrap();
        writeln!(s, "<title>{}</title>", escape(title)).unwrap();
        writeln!(s, r#"<rect width="{}" height="{}" fill="white"/>"#, n(self.w), n(self.h)).unwrap();
        for layer in Layer::ALL {
            let dash = layer.dashes();
            let dash = if dash.is_empty() { String::new() } else { format!(r#" stroke-dasharray="{}""#, dash.iter().map(|d| n(*d)).collect::<Vec<_>>().join(" ")) };
            writeln!(
                s,
                r#"<g id="{}" fill="none" stroke="{}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"{dash}>"#,
                layer.name(),
                layer.stroke_color(),
                n(layer.width())
            )
            .unwrap();
            for item in &self.items {
                match item {
                    Item::Stroke { prim, layer: l } if *l == layer => match prim {
                        Prim::Line { a, b } => writeln!(s, r#"<line x1="{}" y1="{}" x2="{}" y2="{}"/>"#, n(a[0]), n(a[1]), n(b[0]), n(b[1])).unwrap(),
                        Prim::Circle { c, r } => writeln!(s, r#"<circle cx="{}" cy="{}" r="{}"/>"#, n(c[0]), n(c[1]), n(*r)).unwrap(),
                        Prim::Arc { .. } => path(&mut s, std::slice::from_ref(prim)),
                        Prim::Poly { pts, closed } => writeln!(s, r#"<{} points="{}"/>"#, if *closed { "polygon" } else { "polyline" }, points(pts)).unwrap(),
                    },
                    Item::Dashed { pieces, layer: l, .. } if *l == layer => path(&mut s, pieces),
                    Item::Text { at, h, text: t, anchor, angle, layer: l } if *l == layer => {
                        let runs = text::strokes(t, Self::text_start(*at, *h, t, *anchor, *angle), *h, *angle);
                        write!(s, r#"<path stroke-width="{}" stroke-dasharray="none" d=""#, n(0.1 * h)).unwrap();
                        for pts in runs {
                            run(&mut s, &pts);
                        }
                        writeln!(s, r#""><desc>{}</desc></path>"#, escape(t)).unwrap()
                    }
                    Item::Fill { pts, layer: l } if *l == layer => writeln!(s, r#"<polygon fill="black" stroke="none" points="{}"/>"#, points(pts)).unwrap(),
                    _ => {}
                }
            }
            s.push_str("</g>\n");
        }
        s.push_str("</svg>\n");
        s
    }

    /// ASCII DXF, R12 (AC1009), y up. Lengths are divided by `scale` (the drawing's scale), so
    /// the views measure true millimetres in CAD; line patterns and
    /// lettering are scaled with them (`$LTSCALE`).
    pub fn to_dxf(&self, scale: f64) -> Result<String, String> {
        self.dxf_from(scale, [0.0; 2])
    }

    pub(crate) fn dxf_from(&self, scale: f64, lo: P) -> Result<String, String> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err(format!("DXF requires a finite positive scale, got {scale}"));
        }
        let k = 1.0 / scale;
        let mut s = String::new();
        let mut put = |code: u32, value: &str| writeln!(s, "{code:>3}\n{value}").unwrap();
        // Check after transforming to CAD units. Even finite paper coordinates can overflow.
        let f = |v: f64| -> Result<String, String> {
            if !v.is_finite() {
                return Err(format!("non-finite DXF coordinate or dimension: {v}"));
            }
            let mut t = text::number(v, 6);
            if !t.contains('.') {
                t.push_str(".0");
            }
            Ok(t)
        };
        let xy = |p: P| -> Result<_, String> { Ok((f(p[0] * k)?, f((self.h - p[1]) * k)?)) };
        put(0, "SECTION");
        put(2, "HEADER");
        put(9, "$ACADVER");
        put(1, "AC1009");
        put(9, "$INSBASE");
        put(10, "0.0");
        put(20, "0.0");
        put(30, "0.0");
        put(9, "$EXTMIN");
        put(10, &f(lo[0] * k)?);
        put(20, &f(lo[1] * k)?);
        put(30, "0.0");
        put(9, "$EXTMAX");
        put(10, &f(self.w * k)?);
        put(20, &f(self.h * k)?);
        put(30, "0.0");
        put(9, "$LTSCALE");
        put(40, &f(k)?);
        put(0, "ENDSEC");
        put(0, "SECTION");
        put(2, "TABLES");
        put(0, "TABLE");
        put(2, "LTYPE");
        put(70, "5");
        for (name, what, pattern) in [
            ("CONTINUOUS", "Solid line", &[][..]),
            ("DASHED", "Bend ____ ____", &[6.0, -1.5][..]),
            ("HIDDEN", "Hidden __ __ __", &[3.0, -0.75][..]),
            ("CENTER", "Center ____ . ____", &[6.0, -0.75, 0.0, -0.75][..]),
            ("DASHDOT", "Cutting plane ___ . ___", &[6.0, -1.5, 0.0, -1.5][..]),
        ] {
            put(0, "LTYPE");
            put(2, name);
            put(70, "0");
            put(3, what);
            put(72, "65");
            put(73, &pattern.len().to_string());
            put(40, &f(pattern.iter().map(|d: &f64| d.abs()).sum())?);
            for d in pattern {
                put(49, &f(*d)?);
            }
        }
        put(0, "ENDTAB");
        put(0, "TABLE");
        put(2, "LAYER");
        put(70, &Layer::ALL.len().to_string());
        for layer in Layer::ALL {
            put(0, "LAYER");
            put(2, layer.name());
            put(70, "0");
            put(62, &layer.color().to_string());
            put(6, layer.linetype());
        }
        put(0, "ENDTAB");
        put(0, "TABLE");
        put(2, "STYLE");
        put(70, "1");
        put(0, "STYLE");
        put(2, "STANDARD");
        put(70, "0");
        put(40, "0.0");
        put(41, "1.0");
        put(50, "0.0");
        put(71, "0");
        put(42, "2.5");
        put(3, "txt");
        put(4, "");
        put(0, "ENDTAB");
        put(0, "ENDSEC");
        put(0, "SECTION");
        put(2, "BLOCKS");
        put(0, "ENDSEC");
        put(0, "SECTION");
        put(2, "ENTITIES");
        for item in &self.items {
            match item {
                // A dashed line or circle is the one entity in CAD, its layer's line type dashing it.
                Item::Stroke { prim, layer } | Item::Dashed { whole: prim, layer, .. } => match prim {
                    Prim::Line { a, b } => {
                        put(0, "LINE");
                        put(8, layer.name());
                        let ((x0, y0), (x1, y1)) = (xy(*a)?, xy(*b)?);
                        put(10, &x0);
                        put(20, &y0);
                        put(30, "0.0");
                        put(11, &x1);
                        put(21, &y1);
                        put(31, "0.0");
                    }
                    Prim::Circle { c, r } => {
                        put(0, "CIRCLE");
                        put(8, layer.name());
                        let (x, y) = xy(*c)?;
                        put(10, &x);
                        put(20, &y);
                        put(30, "0.0");
                        put(40, &f(r * k)?);
                    }
                    Prim::Arc { c, r, a0, a1 } => {
                        put(0, "ARC");
                        put(8, layer.name());
                        let (x, y) = xy(*c)?;
                        put(10, &x);
                        put(20, &y);
                        put(30, "0.0");
                        put(40, &f(r * k)?);
                        // Turned over with the sheet: counter-clockwise from -a1 to -a0.
                        put(50, &f((-a1).to_degrees().rem_euclid(360.0))?);
                        put(51, &f((-a0).to_degrees().rem_euclid(360.0))?);
                    }
                    Prim::Poly { pts, closed } => {
                        put(0, "POLYLINE");
                        put(8, layer.name());
                        put(66, "1");
                        put(70, if *closed { "1" } else { "0" });
                        for p in pts {
                            put(0, "VERTEX");
                            put(8, layer.name());
                            let (x, y) = xy(*p)?;
                            put(10, &x);
                            put(20, &y);
                            put(30, "0.0");
                        }
                        put(0, "SEQEND");
                        put(8, layer.name());
                    }
                },
                Item::Text { at, h, text: t, anchor, angle, layer } => {
                    put(0, "TEXT");
                    put(8, layer.name());
                    let start = xy(Self::text_start(*at, *h, t, *anchor, *angle))?;
                    put(10, &start.0);
                    put(20, &start.1);
                    put(30, "0.0");
                    put(40, &f(h * k)?);
                    put(1, &dxf_text(t));
                    if *angle != 0.0 {
                        put(50, &f(*angle)?);
                    }
                    put(7, "STANDARD");
                }
                Item::Fill { pts, layer } if pts.len() <= 4 && pts.len() >= 3 => {
                    put(0, "SOLID");
                    put(8, layer.name());
                    // A SOLID's third and fourth corners are crossed; a triangle repeats its last.
                    let order: [usize; 4] = if pts.len() == 3 { [0, 1, 2, 2] } else { [0, 1, 3, 2] };
                    for (i, &j) in order.iter().enumerate() {
                        let (x, y) = xy(pts[j])?;
                        put(10 + i as u32, &x);
                        put(20 + i as u32, &y);
                        put(30 + i as u32, "0.0");
                    }
                }
                Item::Fill { pts, layer } => {
                    put(0, "POLYLINE");
                    put(8, layer.name());
                    put(66, "1");
                    put(70, "1");
                    for p in pts {
                        put(0, "VERTEX");
                        put(8, layer.name());
                        let (x, y) = xy(*p)?;
                        put(10, &x);
                        put(20, &y);
                        put(30, "0.0");
                    }
                    put(0, "SEQEND");
                    put(8, layer.name());
                }
            }
        }
        put(0, "ENDSEC");
        put(0, "EOF");
        Ok(s)
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Text as R12 carries it: ASCII, with its codes for diameter, degree and plus-or-minus, and
/// words for the symbols it has none for.
fn dxf_text(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\u{d8}' | '\u{2300}' => out.push_str("%%c"),
            '\u{b0}' => out.push_str("%%d"),
            '\u{b1}' => out.push_str("%%p"),
            '\u{d7}' => out.push('x'),
            '\u{b2}' => out.push_str("^2"),
            '\u{b3}' => out.push_str("^3"),
            '\u{2334}' => out.push_str("CBORE"),
            '\u{2335}' => out.push_str("CSINK"),
            '\u{21a7}' => out.push_str("DEEP "),
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            // An accent R12 has no way to say: the letter without it.
            c => out.push(text::accented(c).map_or('?', |(letter, _)| letter)),
        }
    }
    out
}

/// A DXF's entities read back: each one's type, layer and numbered values. For tests and checks;
/// reads what `to_dxf` writes (and any plain R12 ENTITIES section).
pub fn dxf_entities(dxf: &str) -> Vec<(String, String, Vec<(u32, String)>)> {
    let lines: Vec<&str> = dxf.lines().collect();
    let pairs: Vec<(u32, &str)> = lines.chunks(2).filter(|c| c.len() == 2).filter_map(|c| Some((c[0].trim().parse().ok()?, c[1]))).collect();
    let start = pairs.windows(2).position(|w| w[0] == (0, "SECTION") && w[1] == (2, "ENTITIES")).map_or(pairs.len(), |i| i + 2);
    let mut out: Vec<(String, String, Vec<(u32, String)>)> = Vec::new();
    for &(code, value) in &pairs[start..] {
        match code {
            0 if value == "ENDSEC" => break,
            0 => out.push((value.to_string(), String::new(), Vec::new())),
            8 => {
                if let Some(e) = out.last_mut() {
                    e.1 = value.to_string()
                }
            }
            _ => {
                if let Some(e) = out.last_mut() {
                    e.2.push((code, value.to_string()))
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Sheet {
        let mut s = Sheet::named("a4").unwrap();
        s.line([10.0, 10.0], [110.0, 10.0], Layer::Visible);
        s.stroke(Prim::Circle { c: [60.0, 50.0], r: 12.5 }, Layer::Visible);
        s.stroke(Prim::arc([60.0, 50.0], 20.0, [80.0, 50.0], [60.0, 70.0], true), Layer::Hidden);
        s.stroke(Prim::Poly { pts: vec![[0.0, 0.0], [5.0, 5.0], [9.0, 2.0]], closed: false }, Layer::Center);
        s.text([60.0, 100.0], 3.5, "\u{d8}25 \u{b1}0.1", Anchor::Middle, Layer::Text);
        s.arrow([10.0, 10.0], [-1.0, 0.0], Layer::Dimension);
        s
    }

    #[test]
    fn dxf_rejects_non_finite_values_including_transformed_coordinates() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut s = sample();
            s.line([1.0, 2.0], [bad, 0.0], Layer::Visible);
            assert!(s.to_dxf(1.0).unwrap_err().contains("non-finite DXF"));
            let mut s = sample();
            s.stroke(Prim::Arc { c: [0.0; 2], r: 5.0, a0: 0.0, a1: bad }, Layer::Hidden);
            assert!(s.to_dxf(1.0).is_err());
            assert!(sample().dxf_from(1.0, [0.0, bad]).is_err());
            assert!(sample().to_dxf(bad).is_err());
        }
        let mut s = sample();
        s.stroke(Prim::Circle { c: [0.0; 2], r: f64::MAX }, Layer::Visible);
        assert!(s.to_dxf(0.5).is_err());
        assert!(sample().to_dxf(0.0).is_err());
    }

    #[test]
    fn a_dxf_carries_true_entities_on_named_layers_at_model_size() {
        // At 1:2 the paper's 12.5 mm circle is a 25 mm circle in the model.
        let dxf = sample().to_dxf(0.5).unwrap();
        assert!(dxf.starts_with("  0\nSECTION\n  2\nHEADER\n  9\n$ACADVER\n  1\nAC1009\n"));
        assert!(dxf.trim_end().ends_with("EOF"));
        let ents = dxf_entities(&dxf);
        let kinds: Vec<(&str, &str)> = ents.iter().map(|e| (e.0.as_str(), e.1.as_str())).collect();
        assert_eq!(
            kinds,
            [
                ("LINE", "VISIBLE"),
                ("CIRCLE", "VISIBLE"),
                ("ARC", "HIDDEN"),
                ("POLYLINE", "CENTER"),
                ("VERTEX", "CENTER"),
                ("VERTEX", "CENTER"),
                ("VERTEX", "CENTER"),
                ("SEQEND", "CENTER"),
                ("TEXT", "TEXT"),
                ("SOLID", "DIMENSION")
            ]
        );
        let get = |e: &(String, String, Vec<(u32, String)>), code: u32| e.2.iter().find(|v| v.0 == code).map(|v| v.1.parse::<f64>().unwrap()).unwrap();
        // y turned up: paper y 50 of 210 is 160, doubled.
        assert_eq!((get(&ents[1], 10), get(&ents[1], 20), get(&ents[1], 40)), (120.0, 320.0, 25.0));
        // The sheet's arc runs from its 0 to 90 degrees down the page: up the page, from 270 to 0.
        assert_eq!((get(&ents[2], 50), get(&ents[2], 51)), (270.0, 0.0));
        assert_eq!(ents[8].2.iter().find(|v| v.0 == 1).unwrap().1, "%%c25 %%p0.1");
        // Every layer an entity names is declared.
        for (_, layer, _) in &ents {
            assert!(dxf.contains(&format!("LAYER\n  2\n{layer}\n")), "{layer}");
        }
    }

    #[test]
    fn an_svg_is_millimetres_with_a_group_per_layer() {
        let svg = sample().to_svg("sample");
        assert!(svg.contains(r#"width="297mm" height="210mm" viewBox="0 0 297 210""#));
        for layer in Layer::ALL {
            assert!(svg.contains(&format!(r#"<g id="{}""#, layer.name())));
        }
        assert!(svg.contains(r#"<circle cx="60" cy="50" r="12.5"/>"#));
        // The arc sweeps with the sheet's angles (clockwise as seen).
        assert!(svg.contains(r#"<path d="M80 50A20 20 0 0 1 60 70"/>"#), "{svg}");
        assert!(svg.contains(r#"stroke-dasharray="3 0.75""#));
        assert!(svg.contains(r##"<g id="TANGENT" fill="none" stroke="#666666" stroke-width="0.25""##), "{svg}");
    }

    #[test]
    fn a_centre_circle_is_dashed_arcs_on_paper_and_one_circle_in_cad() {
        let mut s = Sheet::named("a4").unwrap();
        s.centre_circle([100.0, 80.0], 30.0);
        let Item::Dashed { whole, pieces, layer } = &s.items[0] else { panic!() };
        assert_eq!((whole, *layer), (&Prim::Circle { c: [100.0, 80.0], r: 30.0 }, Layer::Center));
        // Long dashes and dots in turn, every one on the circle, a long one's middle at angle 0.
        assert!(pieces.len() >= 8 && pieces.len() % 2 == 0, "{}", pieces.len());
        let sweeps: Vec<f64> = pieces.iter().map(|p| if let Prim::Arc { r, a0, a1, .. } = p { r * (a1 - a0) } else { panic!("{p:?}") }).collect();
        assert!(sweeps.chunks(2).all(|w| (w[0] - 6.0).abs() < 0.5 && (w[1] - 0.25).abs() < 1e-9), "{sweeps:?}");
        let Prim::Arc { a0, a1, .. } = pieces[0] else { panic!() };
        assert!((a0 + a1).abs() < 1e-12);
        // Its gaps: the dashes fill all but 2 x 0.75 mm a dot.
        let total: f64 = sweeps.iter().sum();
        assert!((total + pieces.len() as f64 * 0.75 - TAU * 30.0).abs() < 1e-9, "{total}");
        let svg = s.to_svg("c");
        assert!(svg.contains("A30 30 0 0 1"), "{svg}");
        // In CAD at 1:2: one CIRCLE on CENTER, at model size.
        let ents = dxf_entities(&s.to_dxf(0.5).unwrap());
        assert_eq!(ents.iter().map(|e| (e.0.as_str(), e.1.as_str())).collect::<Vec<_>>(), [("CIRCLE", "CENTER")]);
        assert_eq!(ents[0].2.iter().find(|v| v.0 == 40).unwrap().1, "60.0");
        // Too small for a dash: drawn whole.
        let mut s = Sheet::named("a4").unwrap();
        s.centre_circle([10.0, 10.0], 1.0);
        assert!(matches!(&s.items[0], Item::Dashed { pieces, .. } if pieces == &[Prim::Circle { c: [10.0, 10.0], r: 1.0 }]));
        assert!(s.to_svg("c").contains("M11 10A1 1 0 0 1 9 10A1 1 0 0 1 11 10"));
    }
}
