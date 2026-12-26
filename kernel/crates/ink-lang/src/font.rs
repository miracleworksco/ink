mod bidi;
mod bound;
mod ext_pict;
mod face;
mod outline;
mod region;
mod shape;

use crate::v2::{P, mul, norm, sub};
use crate::*;
use face::Face;
use outline::{Glyph, Outline, arc, area, edge_box, edges, fit, inside, interior, starts, widen};

pub(crate) const VENDORED: &[(&str, &str, &[u8])] = &[
    ("sans", "Lexend", include_bytes!("../../../std/fonts/Lexend-wght.ttf")),
    ("rounded", "Fredoka", include_bytes!("../../../std/fonts/Fredoka-wdth-wght.ttf")),
    ("serif", "Bitter", include_bytes!("../../../std/fonts/Bitter-wght.ttf")),
    ("script", "Pacifico", include_bytes!("../../../std/fonts/Pacifico-Regular.ttf")),
];

const TOL: f64 = 4e-4;

#[derive(Clone, Default)]
pub(crate) struct Fonts {
    pub(crate) files: HashMap<String, Arc<[u8]>>,
    glyphs: HashMap<String, NodeId>,
    outlines: HashMap<String, Arc<Glyph>>,
    /// Each glyph's metrics (`metrics_json`), by its glyph's id.
    metrics: HashMap<String, Result<serde_json::Map<String, serde_json::Value>, String>>,
    shapers: HashMap<String, harfrust::Font>,
}

/// Its files and the glyphs set. The rest is made again of those where it is asked for.
impl ink_core::save::Save for Fonts {
    fn save(&self, w: &mut ink_core::save::Saver) {
        let Fonts { files, glyphs, outlines: _, metrics: _, shapers: _ } = self;
        files.len().save(w);
        for (k, v) in files {
            k.save(w);
            w.bytes(v);
        }
        glyphs.save(w);
    }
    fn load(r: &mut ink_core::save::Loader) -> Option<Fonts> {
        let files = (0..r.count()?).map(|_| Some((String::load(r)?, r.bytes()?.into()))).collect::<Option<_>>()?;
        Some(Fonts { files, glyphs: ink_core::save::Save::load(r)?, ..Fonts::default() })
    }
}

struct Spec {
    key: String,
    axes: Vec<(String, f64)>,
}

impl Spec {
    fn of(d: &Data) -> Result<Spec, String> {
        let v = d.value();
        let key = v.get("font").and_then(|k| k.as_str()).ok_or("a font is what (font NAME) gives: data with its \"font\"")?;
        let axes = v.get("axes").and_then(|a| a.as_object()).map(|o| o.iter().filter_map(|(k, x)| Some((k.clone(), x.as_f64()?))).collect()).unwrap_or_default();
        Ok(Spec { key: key.to_string(), axes })
    }

    fn id(&self) -> String {
        let axes: Vec<String> = self.axes.iter().map(|(k, v)| format!("{k}={v}")).collect();
        format!("{}|{}", self.key, axes.join(","))
    }
}

/// Font `s` set at its axes, for shaping: a vendored font's bytes are compiled in, another's are `bytes()`.
fn new_shaper(s: &Spec, bytes: impl FnOnce() -> Result<Vec<u8>, String>) -> Result<harfrust::Font, String> {
    let font = match VENDORED.iter().find(|v| v.0 == s.key) {
        Some((_, _, b)) => harfrust::Font::new(*b, 0),
        None => harfrust::Font::new(bytes()?, 0),
    };
    let font = font.ok_or_else(|| format!("{} is not a font ink reads", s.key))?;
    for (k, _) in &s.axes {
        tag(k).filter(|t| font.axes().get_by_tag(*t).is_some()).ok_or_else(|| format!("font {} has no axis '{k}'", s.key))?;
    }
    Ok(font.instance_builder().variations(s.axes.iter().map(|(k, v)| (k.as_str(), *v as f32))).build())
}

type Metrics = Result<serde_json::Map<String, serde_json::Value>, String>;

/// A vendored font's glyph a load asked for: the next load of its file makes it ahead (`profile::prefetch`).
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct GlyphAsk {
    font: String,
    axes: Vec<(String, f64)>,
    glyph: u16,
}

impl GlyphAsk {
    fn spec(&self) -> Spec {
        Spec { key: self.font.clone(), axes: self.axes.clone() }
    }

    /// The glyph's id, as `Fonts` keys it.
    pub(crate) fn id(&self) -> String {
        format!("{}|{}", self.spec().id(), self.glyph)
    }
}

static VENDORED_BYTES: std::sync::LazyLock<Vec<(&'static str, Arc<[u8]>)>> = std::sync::LazyLock::new(|| VENDORED.iter().map(|v| (v.0, Arc::from(v.2))).collect());

/// The vendored fonts' glyph outlines and metrics made in this process, by glyph id: each a
/// function of its font (compiled in), the font's axes and the glyph alone, made by a load
/// or ahead of one (`glyph_ahead`). Emptied past `MADE_MOST`.
#[derive(Default)]
struct Made {
    outlines: HashMap<String, Arc<Glyph>>,
    metrics: HashMap<String, Metrics>,
    shapers: HashMap<String, harfrust::Font>,
    specs: HashMap<String, serde_json::Value>,
}

static MADE: std::sync::LazyLock<std::sync::Mutex<Made>> = std::sync::LazyLock::new(Default::default);
const MADE_MOST: usize = 1 << 16;

fn made() -> std::sync::MutexGuard<'static, Made> {
    let mut m = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if m.outlines.len() + m.metrics.len() >= MADE_MOST {
        *m = Made::default();
    }
    m
}

fn vendored(key: &str) -> bool {
    VENDORED.iter().any(|v| v.0 == key)
}

fn vendored_shaper(s: &Spec) -> Result<harfrust::Font, String> {
    let sid = s.id();
    if let Some(f) = made().shapers.get(&sid) {
        return Ok(f.clone());
    }
    let font = new_shaper(s, || Err(String::new()))?;
    made().shapers.entry(sid).or_insert_with(|| font.clone());
    Ok(font)
}

/// The glyph `a` asks outlined and measured, ahead of the load that will ask it.
pub(crate) fn glyph_ahead(a: &GlyphAsk) {
    let (s, id) = (a.spec(), a.id());
    if !vendored(&s.key) || made().metrics.contains_key(&id) {
        return;
    }
    let Some((_, _, bytes)) = VENDORED.iter().find(|v| v.0 == s.key) else { return };
    let Ok(font) = vendored_shaper(&s) else { return };
    let Ok(face) = Face::new(bytes, &font) else { return };
    let g = Arc::new(Doc::outline(&face, a.glyph));
    let m = Doc::measure(&g);
    let mut all = made();
    all.outlines.entry(id.clone()).or_insert(g);
    all.metrics.entry(id).or_insert(m);
}

fn tag(s: &str) -> Option<harfrust::Tag> {
    let b = s.as_bytes();
    (b.len() <= 4 && !b.is_empty()).then(|| {
        let mut t = [b' '; 4];
        t[..b.len()].copy_from_slice(b);
        harfrust::Tag::new(&t)
    })
}

fn char_name(code: u32) -> String {
    use unicode_properties::{GeneralCategory as G, GeneralCategoryGroup as Group, UnicodeGeneralCategory};
    match char::from_u32(code) {
        Some(c) if c.general_category_group() != Group::Other && !matches!(c.general_category(), G::LineSeparator | G::ParagraphSeparator) => {
            format!("'{c}' (U+{code:04X})")
        }
        _ => format!("U+{code:04X}"),
    }
}

impl Doc {
    fn font_bytes(&self, key: &str) -> Result<Arc<[u8]>, String> {
        if let Some((_, b)) = VENDORED_BYTES.iter().find(|v| v.0 == key) {
            return Ok(b.clone());
        }
        self.fonts.files.get(key).cloned().ok_or_else(|| format!("no font '{key}' was read: make one with (font NAME)"))
    }

    fn shaper(&mut self, s: &Spec) -> Result<harfrust::Font, String> {
        let sid = s.id();
        if let Some(f) = self.fonts.shapers.get(&sid) {
            return Ok(f.clone());
        }
        let font = if vendored(&s.key) { vendored_shaper(s)? } else { new_shaper(s, || Ok(self.font_bytes(&s.key)?.to_vec()))? };
        self.fonts.shapers.insert(sid, font.clone());
        Ok(font)
    }

    fn with_face<T>(&mut self, s: &Spec, f: impl FnOnce(&Face) -> Result<T, String>) -> Result<T, String> {
        let font = self.shaper(s)?;
        let bytes = self.font_bytes(&s.key)?;
        let face = Face::new(&bytes, &font).map_err(|m| format!("{} is {m}", s.key))?;
        f(&face)
    }

    fn glyph_id(face: &Face, s: &Spec, code: f64) -> Result<u16, String> {
        let c = (code >= 0.0 && code.fract() == 0.0 && code <= u32::MAX as f64)
            .then_some(code as u32)
            .ok_or_else(|| format!("a character is its code, a whole number (char-codes gives them), not {code}"))?;
        char::from_u32(c).and_then(|ch| face.glyph_index(ch)).ok_or_else(|| format!("font {} has no glyph for {}", s.key, char_name(c)))
    }

    fn pair_kern(&mut self, s: &Spec, a: char, b: char) -> Result<f64, String> {
        let font = self.shaper(s)?;
        // Kerning is between two drawn characters: a control of direction or
        // a character X9 removes (ZWJ, ZWNJ, ...) draws nothing to kern,
        // though it may change the form of the letter beside it. A format
        // character that draws (U+0600, say) kerns.
        if !shape::draws(a) || !shape::draws(b) {
            return Ok(0.0);
        }
        let pair = format!("{a}{b}");
        let Some(dir) = shape::direction(&pair)? else { return Ok(0.0) };
        let (placed, _, n) = shape::shape_in(&font, &s.key, &pair, dir, None)?;
        if n != 2 {
            return Ok(0.0);
        }
        let units = if dir == harfrust::Direction::RightToLeft {
            let (_, alone, _) = shape::shape_in(&font, &s.key, &b.to_string(), dir, None)?;
            let x = |c: usize| placed.iter().find(|g| g.cluster == c).map_or(0.0, |g| g.x);
            x(1) - x(0) - alone
        } else {
            let (_, alone, _) = shape::shape_in(&font, &s.key, &a.to_string(), dir, None)?;
            placed.iter().filter(|g| g.cluster == 0).map(|g| g.adv).sum::<f64>() - alone
        };
        Ok(units / font.units_per_em() as f64)
    }

    fn drawn_box(face: &Face, id: u16) -> Option<[f64; 4]> {
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for lp in Self::fitted(face, id) {
            for i in 0..lp.len() {
                let q = lp[(i + 1) % lp.len()];
                let (a, b) = edge_box([lp[i][0], lp[i][1]], [q[0], q[1]], lp[i][2]);
                widen(&mut lo, &mut hi, a, b);
            }
        }
        let w = 1e-6 * norm(sub(hi, lo)).max(1.0);
        (lo[0] <= hi[0]).then(|| [lo[0] - w, lo[1] - w, hi[0] + w, hi[1] + w])
    }

    fn fitted(face: &Face, id: u16) -> Vec<Vec<[f64; 3]>> {
        let upem = face.units_per_em() as f64;
        let mut o = Outline::default();
        face.outline_glyph(id, &mut o);
        o.contours
            .iter()
            .map(|c| {
                let mut lp = Vec::new();
                for seg in c {
                    let seg: Vec<P> = seg.iter().map(|p| mul(*p, 1.0 / upem)).collect();
                    fit(&seg, TOL, 0, &mut lp);
                }
                lp
            })
            .collect()
    }

    fn outline(face: &Face, id: u16) -> Glyph {
        let upem = face.units_per_em() as f64;
        let drawn: Vec<Vec<region::Edge>> = Self::fitted(face, id).iter().filter(|lp| lp.len() >= 2).map(|lp| edges(lp)).collect();
        let loops: Vec<Vec<[f64; 3]>> = region::filled(&drawn).iter().map(|l| starts(l)).filter(|l| area(l).abs() > 1e-12).collect();
        let advance = face.advance(id) / upem;
        Glyph { loops, advance }
    }

    pub(super) fn eval_font(&mut self, name: &str, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        if name == "font" {
            return self.eval_font_spec(e, args, env);
        }
        let usage = match name {
            "glyph-run" => {
                "usage: (glyph-run FONT TEXT): TEXT shaped in FONT, (font NAME)'s: its lines (split at Unicode paragraph breaks), each its glyphs, each (vec outline metrics), placed, in ems"
            }
            "glyph-reach" => "usage: (glyph-reach FONT CHARS): bounds on any line of the characters CHARS set in FONT, in ems",
            "glyph-2d" => "usage: (glyph-2d FONT CODE): character CODE's outline in FONT, (font NAME)'s, in ems, its pen at the origin on the baseline",
            _ => {
                "usage: (glyph-metrics FONT CODE [NEXT]): character CODE's advance, its kerning before NEXT (0 where the two run in opposite directions), its box and a point in each hole, in ems"
            }
        };
        let (f, a, next) = match args {
            [f, a] => (f, a, None),
            [f, a, n] if name == "glyph-metrics" => (f, a, Some(n)),
            _ => return Err(self.err_hint(e, "wrong arguments", Some(usage.into()))),
        };
        let Value::Data(d) = self.eval(f, env)? else { return Err(self.err_hint(f, "FONT is a font, as (font NAME) gives", Some(usage.into()))) };
        let s = Spec::of(&d).map_err(|m| self.err_hint(f, m, Some(usage.into())))?;
        if name == "glyph-run" || name == "glyph-reach" {
            let Value::Str(t) = self.eval(a, env)? else { return Err(self.err_hint(a, "a text", Some(usage.into()))) };
            let r = if name == "glyph-run" { self.glyph_run(&s, &t) } else { self.glyph_reach(&s, &t) };
            return r.map_err(|m| self.err(e, m));
        }
        let code = self.const_num(a, env)?;
        let next = next.map(|n| self.const_num(n, env)).transpose()?;
        let ids = self.with_face(&s, |face| Ok((Self::glyph_id(face, &s, code)?, next.map(|n| Self::glyph_id(face, &s, n)).transpose()?)));
        let (id, next_id) = ids.map_err(|m| self.err(e, m))?;
        if name == "glyph-2d" {
            return self.glyph_2d(&s, id).map_err(|m| self.err(e, m));
        }
        let as_char = |c: f64| char::from_u32(c as u32).unwrap_or('\0');
        let kern = match (next, next_id) {
            (Some(n), Some(_)) => self.pair_kern(&s, as_char(code), as_char(n)).map_err(|m| self.err(e, m))?,
            _ => 0.0,
        };
        self.glyph_metrics(&s, id, kern).map_err(|m| self.err(e, m))
    }

    fn eval_font_spec(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let names: Vec<&str> = VENDORED.iter().map(|v| v.0).collect();
        let usage = format!(
            "usage: (font NAME [(AXIS v) ...]): NAME one std vendors ({}) or a .ttf or .otf file (a path relative to this file); \
             AXIS a variation axis the font has, wght its weight (100 thin .. 400 regular .. 900 black)",
            names.join(", ")
        );
        let Some((n, axes)) = args.split_first() else { return Err(self.err_hint(e, "wrong arguments", Some(usage))) };
        let Value::Str(n_) = self.eval(n, env)? else { return Err(self.err_hint(n, "a font's NAME is a text", Some(usage))) };
        let key = if VENDORED.iter().any(|v| v.0 == n_) {
            n_.clone()
        } else if [".ttf", ".otf", ".TTF", ".OTF"].iter().any(|x| n_.ends_with(x)) {
            let path = self.find(n, &n_)?;
            let key = path.canonicalize().unwrap_or(path.clone()).to_string_lossy().to_string();
            if self.fonts.files.contains_key(&key) {
                self.read_again(&path);
            } else {
                let bytes =
                    load::read_file(&path).inspect_err(|_| self.files_read.push((path.clone(), None))).map_err(|er| self.err(n, format!("cannot read {}: {er}", shown(&path))))?;
                self.read(&shown(&path), Some(&path), &bytes);
                if harfrust::Font::new(bytes.clone(), 0).is_none_or(|font| Face::new(&bytes, &font).is_err()) {
                    return Err(self.err(n, format!("{} is not a font ink reads", shown(&path))));
                }
                self.fonts.files.insert(key.clone(), Arc::from(bytes));
            }
            key
        } else {
            return Err(self.err_hint(n, format!("no font '{n_}'"), Some(usage)));
        };
        let mut set: Vec<(String, f64)> = Vec::new();
        for a in axes {
            let Some([t, v]) = a.list() else { return Err(self.err_hint(a, "an axis is (AXIS v), (wght 700)", Some(usage))) };
            let Some(t) = t.sym().map(String::from) else { return Err(self.err_hint(a, "an axis is (AXIS v), (wght 700)", Some(usage))) };
            let v = self.const_num(v, env)?;
            set.push((t, v));
        }
        let is_vendored = vendored(&key);
        let spec_cache_key = is_vendored.then(|| {
            let mut k = key.clone();
            for (t, v) in &set {
                k.push('|');
                k.push_str(t);
                k.push('=');
                k.push_str(&v.to_bits().to_string());
            }
            k
        });
        if let Some(ref ck) = spec_cache_key
            && let Some(cached) = made().specs.get(ck)
        {
            return Ok(Value::Data(Data::new(cached.clone())));
        }
        let s = Spec { key: key.clone(), axes: Vec::new() };
        let mut out = self
            .with_face(&s, |face| {
                let upem = face.units_per_em() as f64;
                let mut ranges = serde_json::Map::new();
                let mut axes = serde_json::Map::new();
                for ax in face.font.axes().iter() {
                    let t = ax.tag().to_string().trim().to_string();
                    ranges.insert(t.clone(), serde_json::json!([ax.min_value(), ax.default_value(), ax.max_value()]));
                    axes.insert(t, serde_json::json!(ax.default_value()));
                }
                for (t, v) in &set {
                    let Some(r) = ranges.get(t) else {
                        let have: Vec<&String> = ranges.keys().collect();
                        return Err(format!(
                            "font {key} has no axis '{t}'{}",
                            if have.is_empty() { ": it has none".to_string() } else { format!("; it has {}", have.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")) }
                        ));
                    };
                    let (lo, hi) = (r[0].as_f64().unwrap_or(0.0), r[2].as_f64().unwrap_or(0.0));
                    if !(lo..=hi).contains(v) {
                        return Err(format!("font {key}'s {t} runs from {lo} to {hi}, not {v}"));
                    }
                    axes.insert(t.clone(), serde_json::json!(v));
                }
                let em = |v: Option<f64>| v.map_or(serde_json::Value::Null, |v| serde_json::json!(v / upem));
                let family =
                    VENDORED.iter().find(|v| v.0 == key).map(|v| v.1.to_string()).or_else(|| {
                        face.font.names().get(harfrust::font::name::NameId::FAMILY_NAME).and_then(|n| n.english_or_first()).map(|l| l.name().chars().collect::<String>())
                    });
                let m = face.font.metrics();
                let line = m.h_line();
                Ok(serde_json::json!({
                    "font": key,
                    "family": family,
                    "axes": axes,
                    "axis-ranges": ranges,
                    "ascender": em(Some(line.map_or(0.0, |l| l.ascender.to_f64()))),
                    "descender": em(Some(line.map_or(0.0, |l| l.descender.to_f64()))),
                    "line-gap": em(Some(line.map_or(0.0, |l| l.line_gap.to_f64()))),
                    "cap-height": em(m.cap_height.map(|v| v.to_f64())),
                    "x-height": em(m.x_height.map(|v| v.to_f64())),
                }))
            })
            .map_err(|m| self.err_hint(e, m, Some(usage.clone())))?;
        if out["cap-height"].is_null() || out["cap-height"] == 0.0 {
            let s = Spec::of(&Data::new(out.clone())).map_err(|m| self.err(e, m))?;
            let h = self.with_face(&s, |face| Ok(Self::outline(face, face.glyph_index('H').ok_or("no H")?).loops.iter().flatten().fold(0.0f64, |m, p| m.max(p[1])))).unwrap_or(0.7);
            out["cap-height"] = serde_json::json!(h);
        }
        if let Some(ck) = spec_cache_key {
            made().specs.entry(ck).or_insert_with(|| out.clone());
        }
        Ok(Value::Data(Data::new(out)))
    }

    fn glyph_2d(&mut self, s: &Spec, glyph: u16) -> Result<Value, String> {
        let id = format!("{}|{glyph}", s.id());
        if let Some(&f) = self.fonts.glyphs.get(&id) {
            return Ok(Value::Field(f, None));
        }
        let g = self.glyph_outline(s, glyph)?;
        let what = || format!("font {}'s glyph {glyph}", s.key);
        if g.loops.is_empty() {
            let f = self.g.constant(f64::INFINITY);
            self.fonts.glyphs.insert(id, f);
            return Ok(Value::Field(f, None));
        }
        // Outsides run counter-clockwise, holes clockwise (region::filled).
        let areas: Vec<f64> = g.loops.iter().map(|l| area(l)).collect();
        let outer: Vec<bool> = areas.iter().map(|a| *a > 0.0).collect();
        let mut fields: Vec<NodeId> = Vec::new();
        for l in &g.loops {
            let f = self.flat_polygon(l).map_err(|m| format!("{}: {m}", what()))?;
            self.record_polygon(&l.iter().map(|p| [p[0], p[1], p[2], 0.0]).collect::<Vec<_>>(), None, f);
            fields.push(f);
        }
        let mut cut: Vec<NodeId> = fields.clone();
        for (h, l) in g.loops.iter().enumerate().filter(|(i, _)| !outer[*i]) {
            let p = interior(l);
            let parent = (0..g.loops.len()).filter(|&o| outer[o] && inside(p, &g.loops[o])).min_by(|&a, &b| areas[a].abs().total_cmp(&areas[b].abs()));
            if let Some(o) = parent {
                let (n, whole) = (self.g.neg(fields[h]), cut[o]);
                self.record_builtin_neg(fields[h], n);
                cut[o] = self.g.max(whole, n);
                self.record_builtin_min_max(BinOp::Max, &[whole, n], cut[o]);
            }
        }
        let outers: Vec<NodeId> = (0..g.loops.len()).filter(|&i| outer[i]).map(|i| cut[i]).collect();
        let f = self.reduce(BinOp::Min, &outers);
        self.record_union_nodes(&outers, f);
        self.fonts.glyphs.insert(id, f);
        Ok(Value::Field(f, None))
    }

    fn glyph_outline(&mut self, s: &Spec, glyph: u16) -> Result<Arc<Glyph>, String> {
        let id = format!("{}|{glyph}", s.id());
        if let Some(g) = self.fonts.outlines.get(&id) {
            return Ok(g.clone());
        }
        self.asked_glyph(s, glyph);
        let shared = vendored(&s.key).then(|| made().outlines.get(&id).cloned()).flatten();
        let g = match shared {
            Some(g) => g,
            None => {
                let g = Arc::new(self.with_face(s, |face| Ok(Self::outline(face, glyph)))?);
                if vendored(&s.key) {
                    made().outlines.entry(id.clone()).or_insert_with(|| g.clone());
                }
                g
            }
        };
        self.fonts.outlines.insert(id, g.clone());
        Ok(g)
    }

    /// A vendored font's glyph asked by this load: its file's next load makes it ahead (`glyph_ahead`).
    fn asked_glyph(&self, s: &Spec, glyph: u16) {
        if let Some(o) = &self.source
            && vendored(&s.key)
        {
            o.polygons.glyphs.lock().unwrap_or_else(|e| e.into_inner()).push(GlyphAsk { font: s.key.clone(), axes: s.axes.clone(), glyph });
        }
    }

    fn metrics_json(&mut self, s: &Spec, glyph: u16) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        let id = format!("{}|{glyph}", s.id());
        if let Some(m) = self.fonts.metrics.get(&id) {
            return m.clone();
        }
        self.asked_glyph(s, glyph);
        let shared = vendored(&s.key).then(|| made().metrics.get(&id).cloned()).flatten();
        let m = match shared {
            Some(m) => m,
            None => {
                let m = self.glyph_outline(s, glyph).and_then(|g| Self::measure(&g));
                if vendored(&s.key) {
                    made().metrics.entry(id.clone()).or_insert_with(|| m.clone());
                }
                m
            }
        };
        self.fonts.metrics.insert(id, m.clone());
        m
    }

    /// A glyph's metrics but its kerning (`metrics_json`): its advance, whether it draws, its box and a point in each hole.
    fn measure(g: &Glyph) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for l in &g.loops {
            let (a, b) = crate::profile::polygon_box_cached(l)?;
            widen(&mut lo, &mut hi, a, b);
        }
        let holes: Vec<serde_json::Value> = g.loops.iter().filter(|l| area(l) < 0.0).map(|l| serde_json::json!(interior(l))).collect();
        let j = serde_json::json!({
            "advance": g.advance,
            "ink": if g.loops.is_empty() { 0 } else { 1 },
            "box": if g.loops.is_empty() { serde_json::json!([0, 0, 0, 0]) } else { serde_json::json!([lo[0], lo[1], hi[0], hi[1]]) },
            "holes": holes,
        });
        Ok(j.as_object().expect("an object").clone())
    }

    fn glyph_metrics(&mut self, s: &Spec, glyph: u16, kern: f64) -> Result<Value, String> {
        let mut m = self.metrics_json(s, glyph)?;
        m.insert("kern".into(), serde_json::json!(kern));
        Ok(Value::Data(Data::new(serde_json::Value::Object(m))))
    }

    /// The outlines and metrics of `glyphs` this load has not made, each made on a thread of its
    /// own where no load or `glyph_ahead` has: each what `glyph_outline` and `metrics_json` make
    /// of it, a function of the font and the glyph alone.
    fn outline_ahead(&mut self, s: &Spec, glyphs: &[u16]) {
        use rayon::prelude::*;
        let sid = s.id();
        let key = |g: u16| format!("{sid}|{g}");
        let mut todo: Vec<u16> = glyphs.iter().copied().filter(|&g| !self.fonts.outlines.contains_key(&key(g))).collect();
        todo.sort_unstable();
        todo.dedup();
        if todo.is_empty() {
            return;
        }
        todo.iter().for_each(|&g| self.asked_glyph(s, g));
        if vendored(&s.key) {
            let all = made();
            todo.retain(|&g| match (all.outlines.get(&key(g)), all.metrics.get(&key(g))) {
                (Some(o), m) => {
                    self.fonts.outlines.insert(key(g), o.clone());
                    if let Some(m) = m {
                        self.fonts.metrics.entry(key(g)).or_insert_with(|| m.clone());
                    }
                    false
                }
                _ => true,
            });
        }
        if todo.len() < 2 {
            return;
        }
        let (Ok(font), Ok(bytes)) = (self.shaper(s), self.font_bytes(&s.key)) else { return };
        if Face::new(&bytes, &font).is_err() {
            return;
        }
        let made_here: Vec<(u16, Arc<Glyph>, Metrics)> = todo
            .par_iter()
            .map_init(
                || Face::new(&bytes, &font).expect("read above"),
                |face, &g| {
                    let o = Arc::new(Self::outline(face, g));
                    let m = Self::measure(&o);
                    (g, o, m)
                },
            )
            .collect();
        let mut all = vendored(&s.key).then(made);
        for (g, o, m) in made_here {
            if let Some(all) = all.as_mut() {
                all.outlines.entry(key(g)).or_insert_with(|| o.clone());
                all.metrics.entry(key(g)).or_insert_with(|| m.clone());
            }
            self.fonts.outlines.insert(key(g), o);
            self.fonts.metrics.entry(key(g)).or_insert(m);
        }
    }

    fn glyph_run(&mut self, s: &Spec, t: &str) -> Result<Value, String> {
        let mut lines = Vec::new();
        // UAX #9 P1. CRLF is one break. Keep empty and trailing lines
        // so each paragraph advances the baseline exactly once.
        for line in t.split("\r\n").flat_map(|part| part.split(bidi::paragraph_break)) {
            let font = self.shaper(s)?;
            let (placed, adv, clusters) = shape::shape(&font, &s.key, line)?;
            self.outline_ahead(s, &placed.iter().map(|p| p.id).collect::<Vec<_>>());
            let upem = font.units_per_em() as f64;
            let mut glyphs = Vec::new();
            for p in placed {
                let outline = self.glyph_2d(s, p.id)?;
                let mut m = self.metrics_json(s, p.id)?;
                m.insert("glyph".into(), serde_json::json!(p.id));
                m.insert("x".into(), serde_json::json!(p.x / upem));
                m.insert("y".into(), serde_json::json!(p.y / upem));
                m.insert("cluster".into(), serde_json::json!(p.cluster));
                glyphs.push(Value::Vec(Arc::new(vec![outline, Value::Data(Data::new(serde_json::Value::Object(m)))])));
            }
            let (a, c) = (self.g.constant(adv / upem), self.g.constant(clusters as f64));
            lines.push(Value::Vec(Arc::new(vec![Value::Vec(Arc::new(glyphs)), Value::Field(a, None), Value::Field(c, None)])));
        }
        Ok(Value::Vec(Arc::new(lines)))
    }

    fn glyph_reach(&mut self, s: &Spec, chars: &str) -> Result<Value, String> {
        let (b, upem, (lo, hi), (b0, b1)) = self.with_face(s, |face| {
            let upem = face.units_per_em() as f64;
            let (mut lo, mut hi) = (f64::MAX, 0.0f64);
            let (mut b0, mut b1) = ([f64::MAX; 2], [f64::MIN; 2]);
            for g in 0..face.number_of_glyphs() {
                let [a_lo, a_hi] = bound::rounded(face.advance(g));
                (lo, hi) = (lo.min(a_lo / upem), hi.max(a_hi / upem));
                if let Some(x) = Self::drawn_box(face, g) {
                    widen(&mut b0, &mut b1, [x[0], x[1]], [x[2], x[3]]);
                }
            }
            Ok((bound::bound(face, &s.key, chars)?, upem, (lo, hi), (b0, b1)))
        })?;
        let bx = if b0[0] == f64::MAX {
            serde_json::json!([0, 0, 0, 0])
        } else {
            serde_json::json!([b0[0] + b.dx[0] / upem, b0[1] + b.dy[0] / upem, b1[0] + b.dx[1] / upem, b1[1] + b.dy[1] / upem])
        };
        let step = [(lo + b.advance[0] / upem).min(0.0), (hi + b.advance[1] / upem).max(0.0)];
        Ok(Value::Data(Data::new(serde_json::json!({ "glyphs-per-char": b.per_char, "step": step, "box": bx }))))
    }
}

#[cfg(test)]
mod tests;
