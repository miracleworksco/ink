use crate::part::{CONTEXT, Part};
use crate::record::{Index, KIND, LEAD, NAME};
use crate::text::{Gap, closest, dashed_numeric_query, number, numeral, numeric_code, spaced_runs, words};
use crate::units::{UNITS, Unit, unit, unit_any};
use std::collections::BTreeMap;

const FACT: u32 = 6;
const MIN_INNER_WORD: usize = 4;

pub(crate) struct Term {
    pub(crate) said: String,
    pub(crate) kind: Kind,
}

pub(crate) enum Kind {
    Word(bool),
    Number(f64),
    PipeSize(f64),
    PipeInches(f64),
    Quantity(f64, &'static str, String),
    Field(String, f64, f64),
}

#[derive(Debug)]
pub struct Refused {
    pub message: String,
    pub hint: Option<String>,
    pub too_big: bool,
}

impl Refused {
    pub(crate) fn new(message: String, hint: Option<String>) -> Refused {
        Refused { message, hint, too_big: false }
    }
}

impl Term {
    fn quantity(said: &str, whole: &str, v: f64, u: usize) -> Term {
        Term { said: said.to_string(), kind: Kind::Quantity(v * UNITS[u].2, UNITS[u].1, whole.to_string()) }
    }

    pub(crate) fn counted(&self) -> bool {
        self.weighted() || metric_size(&self.said).is_some()
    }

    // The diameter and length already contribute their rarity. Counting the
    // joined token again would put a different screw standard ahead of them.
    pub(crate) fn weighted(&self) -> bool {
        !matches!(self.kind, Kind::Word(false))
    }

    pub(crate) fn asks(&self) -> String {
        match &self.kind {
            Kind::Word(n) => format!("w{n}{}", self.said),
            Kind::Field(k, lo, hi) => format!("f{k}={lo}:{hi}"),
            _ => format!("n{}", self.said),
        }
    }
}

// The index keeps both the individual dimensions and the complete designation.
// M6×10 needs that complete word too, or a 10 mm head on M6×30 counts as a hit.
fn metric_size(w: &str) -> Option<&str> {
    let w = w.strip_suffix("mm").unwrap_or(w);
    w.strip_prefix('m')?.split('x').all(numeral).then_some(w)
}

fn push_word_terms(out: &mut Vec<Term>, raw: &str, merge_prev_num: bool) {
    let runs = spaced_runs(raw);
    let ws = words(runs.iter().map(|(r, _)| r.as_str()));
    if let [(n, true), (u, false), (whole, false)] = ws.as_slice()
        && let (Some(v), Some(u)) = (number(n), unit_any(u))
    {
        out.push(Term::quantity(raw, whole, v, u));
        return;
    }
    // Standalone hyphenated quantity (`19-inch`, `10-mm`, `150-g`), mirroring `text::quantities`:
    // multi-segment codes (`22873-150-G-LF-L-ST`, `PTR-1010-A`, `4-in-1`) and uppercase non-unit
    // suffixes (`150-G`) stay separate tokens instead of turning into mass/current/length queries.
    if let [(n_raw, _), (u_raw, Gap::Hyphen)] = runs.as_slice()
        && let (Some(v), Some(u)) = (number(n_raw), unit(u_raw))
    {
        let whole = format!("{}{}", n_raw.to_lowercase(), u_raw.to_lowercase());
        out.push(Term::quantity(raw, &whole, v, u));
        return;
    }
    if merge_prev_num
        && let [(w, true)] = ws.as_slice()
        && let Some(u) = unit_any(w)
        && let Some(Term { said, kind: Kind::Number(v) }) = out.last()
    {
        let (said, whole, v) = (format!("{said} {raw}"), format!("{said}{w}"), *v);
        out.pop();
        out.push(Term::quantity(&said, &whole, v, u));
        return;
    }
    for (w, needed) in ws {
        out.push(match number(&w) {
            Some(v) if needed => Term { said: w, kind: Kind::Number(v) },
            _ => Term { said: w, kind: Kind::Word(needed) },
        });
    }
}

fn unpunctuated(s: &str) -> &str {
    s.trim_matches([',', ';', '(', ')'])
}

fn inch_unit(s: &str) -> bool {
    s == "\"" || s.eq_ignore_ascii_case("in") || s.eq_ignore_ascii_case("inch")
}

fn inch_suffix(s: &str) -> (&str, bool) {
    let s = unpunctuated(s);
    let n = s.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '"');
    if inch_unit(&s[n.len()..]) { (n.trim_end_matches('-'), true) } else { (s, false) }
}

// Read one size, including both pieces of "1 1/2" or "1-1/2".
// The NPS designation implies inches. A free size must state the unit.
fn inches<'a>(s: &str, words: &mut (impl Iterator<Item = &'a str> + Clone), nominal: bool) -> Option<f64> {
    let mut rest = words.clone();
    let (n, mut unit) = inch_suffix(s);
    let fraction = |s: &str| {
        let (f, u) = inch_suffix(s);
        Some((number(f).filter(|x| *x < 1.0 && f.contains('/'))?, u))
    };
    let size = if let Some((a, b)) = n.split_once('-') {
        a.parse::<u32>().ok()? as f64 + fraction(b)?.0
    } else if !unit
        && !s.ends_with([',', ';', ')'])
        && let Ok(a) = n.parse::<u32>()
        && let Some((f, u)) = rest.clone().next().and_then(fraction)
    {
        rest.next();
        unit = u;
        a as f64 + f
    } else {
        number(n)?
    };
    if !unit && rest.clone().next().is_some_and(|s| inch_unit(unpunctuated(s))) {
        rest.next();
        unit = true;
    }
    if !unit && !nominal {
        return None;
    }
    *words = rest;
    Some(size)
}

fn pipe_size<'a>(t: &str, words: &mut (impl Iterator<Item = &'a str> + Clone)) -> Option<f64> {
    let (prefix, size) = unpunctuated(t).split_at_checked(3)?;
    if !prefix.eq_ignore_ascii_case("nps") {
        return None;
    }
    let mut rest = words.clone();
    let s = if size.is_empty() { rest.next()? } else { size.strip_prefix('-').unwrap_or(size) };
    let n = inches(s, &mut rest, true)?;
    *words = rest;
    Some(n)
}

fn nominal_size(p: &Part) -> Option<f64> {
    let mut title = p.data.said(NAME);
    let mut prev = ("", "");
    while let Some(word) = title.next() {
        if word == "nps"
            && inch_unit(prev.1)
            && let Some(n) = number(prev.0)
        {
            return Some(n);
        }
        if let Some(n) = pipe_size(word, &mut title) {
            return Some(n);
        }
        prev = (prev.1, word);
    }
    None
}

fn schedule_number(w: &str) -> bool {
    let n = w.strip_suffix(['s', 'S']).unwrap_or(w);
    !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())
}

fn schedule(w: &str) -> Option<&str> {
    w.strip_prefix("schedule").or_else(|| w.strip_prefix("sch")).filter(|n| schedule_number(n))
}

// A scheduled pipe can be ordered by its nominal inch size in any word
// order. Explicit NPS leaves all other dimensions as physical measures.
fn scheduled_pipe<'a>(mut words: impl Iterator<Item = &'a str> + Clone) -> bool {
    if !words.clone().map(unpunctuated).any(|s| s.eq_ignore_ascii_case("pipe") || s.eq_ignore_ascii_case("pipes")) {
        return false;
    }
    let mut scheduled = false;
    while let Some(t) = words.next() {
        if pipe_size(t, &mut words).is_some() {
            return false;
        }
        let label = unpunctuated(t).to_ascii_lowercase();
        scheduled |= schedule(&label).is_some() || matches!(label.as_str(), "sch" | "schedule") && words.clone().next().is_some_and(|n| schedule_number(unpunctuated(n)));
    }
    scheduled
}

pub(crate) fn terms(text: &[String]) -> Result<Vec<Term>, Refused> {
    let mut out: Vec<Term> = Vec::new();
    let mut can_merge = false;
    let mut words = text.iter().flat_map(|s| s.split_whitespace()).peekable();
    let scheduled = scheduled_pipe(words.clone());
    while let Some(t) = words.next() {
        if let Some(size) = pipe_size(t, &mut words) {
            out.push(Term { said: format!("NPS {size}"), kind: Kind::PipeSize(size) });
            can_merge = false;
            continue;
        }
        if scheduled && let Some(size) = inches(t, &mut words, false) {
            out.push(Term { said: format!("{size}in"), kind: Kind::PipeInches(size) });
            can_merge = false;
            continue;
        }
        let label = unpunctuated(t);
        if (label.eq_ignore_ascii_case("sch") || label.eq_ignore_ascii_case("schedule"))
            && let Some(n) = words.next_if(|n| schedule_number(unpunctuated(n)))
        {
            out.push(Term { said: format!("sch{}", unpunctuated(n).to_ascii_lowercase()), kind: Kind::Word(true) });
            can_merge = false;
            continue;
        }
        // A standard number is part of the designation, never a free dimension.
        if t.eq_ignore_ascii_case("din")
            && let Some(n) = words.next_if(|n| numeral(n))
        {
            out.push(Term { said: format!("din{n}"), kind: Kind::Word(true) });
            can_merge = false;
            continue;
        }
        // The command line may split a designation across three arguments.
        // Join it before parsing, so the separator cannot become a search term.
        if matches!(t, "x" | "X" | "×")
            && let Some(prev) = out.last()
            && matches!(prev.kind, Kind::Word(_))
            && metric_size(&prev.said).is_some()
            && let Some(n) = words.next_if(|n| numeral(n.strip_suffix("mm").unwrap_or(n)))
        {
            let joined = format!("{}x{n}", prev.said);
            if matches!(prev.kind, Kind::Word(false)) {
                out.pop(); // Replace the shorter joined term when another dimension follows.
            }
            push_word_terms(&mut out, n.strip_suffix("mm").unwrap_or(n), false);
            out.push(Term { said: joined, kind: Kind::Word(false) });
            can_merge = false;
            continue;
        }
        if let Some((k, v)) = t.split_once('=') {
            let num = |s: &str| s.parse::<f64>().map_err(|_| Refused::new(format!("'{t}': a field term is KEY=VALUE or KEY=LO:HI, numbers in the record's units"), None));
            let (lo, hi) = match v.split_once(':') {
                Some((lo, hi)) => (num(lo)?, num(hi)?),
                None => {
                    let v = num(v)?;
                    (v, v)
                }
            };
            out.push(Term { said: t.to_string(), kind: Kind::Field(k.to_string(), lo, hi) });
            can_merge = false;
            continue;
        }
        if let Some((code, tail)) = dashed_numeric_query(t) {
            out.push(Term { said: code, kind: Kind::Word(true) });
            if let Some(rest) = tail {
                push_word_terms(&mut out, rest, false);
            }
            can_merge = tail.is_some_and(|rest| !rest.contains('-'));
            continue;
        }
        push_word_terms(&mut out, t, can_merge);
        can_merge = !t.contains('-');
    }
    Ok(out)
}

pub(crate) enum Fit {
    Whole,
    Start,
    Inside,
}

impl Fit {
    pub(crate) fn score(&self, k: u8) -> u32 {
        if k == CONTEXT {
            return 1;
        }
        let k = k as u32;
        match self {
            Fit::Whole => 2 * k,
            // A weight is 1 or more: a pack's, whatever it says, scores none below 0.
            Fit::Start => (2 * k).saturating_sub(1),
            Fit::Inside => k,
        }
    }
}

pub(crate) type Fits = Box<dyn Fn(&str) -> Option<Fit> + Sync>;

fn inner(w: &str) -> bool {
    w.chars().count() >= MIN_INNER_WORD && w.chars().all(char::is_alphabetic)
}

pub(crate) fn word_hit(w: &str) -> Fits {
    if let Some(size) = metric_size(w) {
        let size = size.to_string();
        // Stop at a numeric boundary. M10x1.25 can precede another x and
        // the length, and M2022 can start a switch code like M2022SS1W01.
        return Box::new(move |x| match x.strip_suffix("mm").unwrap_or(x).strip_prefix(&size)? {
            "" => Some(Fit::Whole),
            tail if tail.starts_with(crate::text::is_num_char) => None,
            _ => Some(Fit::Start),
        });
    }
    // SCH40S is a different wall schedule from SCH40.
    if let Some(n) = schedule(w) {
        let n = n.to_string();
        return Box::new(move |x| (schedule(x)? == n).then_some(Fit::Whole));
    }
    let w = w.to_string();
    if numeric_code(&w) || w.strip_prefix("din").is_some_and(numeral) {
        return Box::new(move |x| (x == w).then_some(Fit::Whole));
    }
    let long = inner(&w);
    let plural = long && w.ends_with('s') && !w.ends_with("ss");
    let singular: Vec<String> = if plural {
        [w.strip_suffix('s'), w.strip_suffix("es")].into_iter().flatten().map(str::to_string).chain(w.strip_suffix("ies").map(|s| format!("{s}y"))).collect()
    } else {
        vec![]
    };
    Box::new(move |x| match x.starts_with(&w) {
        true => Some(if x == w { Fit::Whole } else { Fit::Start }),
        false if singular.iter().any(|s| s == x) => Some(Fit::Whole),
        false => (long && x.len() > w.len() && x.contains(&w)).then_some(Fit::Inside),
    })
}

/// Word scores, or the exact spelling's weight for a number (it may also match a field).
pub(crate) fn scores(words: &Index, parts: usize, term: &Term, fit: Option<&Fits>) -> Vec<u32> {
    let prefix = match &term.kind {
        Kind::Field(..) | Kind::PipeInches(_) => return Vec::new(),
        Kind::Quantity(_, _, whole) => whole.as_str(),
        Kind::PipeSize(_) => "nps",
        Kind::Word(_) if schedule(&term.said).is_some() => "sch",
        Kind::Word(_) if inner(&term.said) => "",
        _ => metric_size(&term.said).unwrap_or(&term.said),
    };
    let mut best = vec![0; parts];
    let mut found = words.prefix(prefix);
    if let Some(fit) = fit {
        for (x, has) in found {
            let Some(f) = fit(x) else { continue };
            for (i, k) in has {
                best[i as usize] = best[i as usize].max(f.score(k));
            }
        }
    } else if let Some((_, has)) = found.next().filter(|(w, _)| *w == prefix) {
        for (i, k) in has {
            best[i as usize] = k as u32;
        }
    }
    best
}

#[derive(Default)]
pub(crate) struct Hit {
    pub(crate) matched: Vec<bool>,
    pub(crate) count: usize,
    pub(crate) score: u32,
    pub(crate) said: (usize, usize),
    pub(crate) names_part: bool,
    pub(crate) names_designation: bool,
    pub(crate) letter_pairs: usize,
    pub(crate) names_kind: bool,
    pub(crate) shaft_fits: usize,
    pub(crate) demoted_accessory: bool,
    pub(crate) demoted_downstream: bool,
    pub(crate) starts_name: bool,
    pub(crate) shown: Vec<String>,
    pub(crate) ambiguous: BTreeMap<String, Vec<String>>,
}

pub(crate) fn score(p: &Part, terms: &[Term], words: &[Vec<u32>], shafts: bool) -> Hit {
    let mut hit = Hit::default();
    // A dimension anywhere on a radio cannot turn its list of components
    // into products. Only a word identifying the part can use that context.
    let identified = terms.iter().zip(words).any(|(t, w)| matches!(t.kind, Kind::Word(true)) && w[p.index] > 1);
    for (i, t) in terms.iter().enumerate() {
        let ident = || {
            let k = words[i][p.index];
            if k == CONTEXT as u32 && !identified { 0 } else { 2 * k }
        };
        let mut numeric = |id: u32, v: f64, dim: Option<&str>| {
            let at = |x, u: Unit| match dim {
                Some(d) => u.scale_for(d).is_some_and(|k| field_in(x * k, v, v)),
                None => field_in(x, v, v),
            };
            let mut fact = None;
            for (path, _, _) in p.data.fields().filter(|(_, x, u)| at(*x, *u)) {
                fact.get_or_insert(path);
                if !shafts {
                    break;
                }
                // Two equal shafts need two matching ends, even if a reducer
                // repeats the requested size elsewhere in its description.
                if matches!(path, "geometry.bore" | "geometry.bore-a" | "geometry.bore-b") && !hit.shown.iter().any(|k| k == path) {
                    hit.shaft_fits += 1;
                    fact = Some(path);
                    break;
                }
            }
            let mut score = id;
            if let Some(d) = dim {
                let written = p.data.quantities().filter(|(x, u, k)| (*k != CONTEXT || identified) && at(*x, Unit::Of(*u))).map(|q| 2 * q.2 as u32).max().unwrap_or(0);
                score = score.max(written);
                fact = fact.or_else(|| p.data.ranges().find(|(_, (lo, hi, u))| u.scale_for(d).is_some_and(|k| field_in(v, lo * k, hi * k))).map(|r| r.0));
            }
            let fact_score = fact.map_or(0, |path| {
                hit.shown.push(path.to_string());
                FACT
            });
            (score > 0 || fact.is_some(), score.max(fact_score))
        };
        let (matched, s) = match &t.kind {
            Kind::Word(..) => {
                let s = words[i][p.index];
                // Prefix hits ("connector" for C) and exclusions in parentheses
                // ("no standoffs") do not establish the requested product kind.
                let supported = (s > 1 || s == 1 && identified)
                    && match t.said.as_str() {
                        "standoff" | "standoffs" => p.data.said(LEAD).chain(p.data.said(KIND)).any(|w| matches!(w, "standoff" | "standoffs")),
                        "c" if terms.get(i + 1).is_some_and(|next| next.said == "clamp") => {
                            let title = p.data.said(NAME);
                            title.clone().zip(title.skip(1)).any(|(a, b)| a == "c" && matches!(b, "clamp" | "clamps"))
                        }
                        _ => true,
                    };
                (supported, s)
            }
            Kind::Number(v) => numeric(ident(), *v, None),
            Kind::PipeSize(v) => {
                let s = words[i][p.index];
                (s > 1 && nominal_size(p) == Some(*v), 2 * s)
            }
            Kind::PipeInches(inches) => match nominal_size(p) {
                Some(n) => (n == *inches, FACT),
                None => numeric(0, *inches * 25.4, Some("length")),
            },
            Kind::Quantity(v, dim, _) => numeric(ident(), *v, Some(dim)),
            Kind::Field(k, lo, hi) => {
                let keys = match field_key(p, k) {
                    Ok(key) => key.into_iter().collect(),
                    Err(keys) => keys,
                };
                let at = keys.iter().find(|key| field_matches(p, key, *lo, *hi));
                if let Some(at) = at {
                    if keys.len() == 1 {
                        hit.shown.push(at.to_string());
                    } else {
                        hit.ambiguous.insert(k.clone(), keys.iter().map(|k| k.to_string()).collect());
                    }
                }
                (at.is_some(), FACT)
            }
        };
        hit.matched.push(matched);
        if matched {
            hit.score += s;
            hit.count += t.counted() as usize;
        }
    }
    hit
}

pub(crate) fn said(p: &Part, terms: &[Term], fits: &[Option<Fits>]) -> (usize, usize) {
    let says = |w: &str| {
        terms.iter().zip(fits).any(|(t, fit)| match &t.kind {
            Kind::Word(..) => fit.as_ref().is_some_and(|f| f(w).is_some()),
            Kind::Number(v) => number(w) == Some(*v),
            Kind::PipeSize(_) => w.starts_with("nps"),
            Kind::PipeInches(v) => number(w) == Some(*v),
            Kind::Quantity(.., whole) => number(w).is_some() && number(whole.trim_end_matches(char::is_alphabetic)) == number(w),
            Kind::Field(..) => false,
        })
    };
    let n = p.data.count(NAME);
    if n == 0 { (1, 1) } else { (p.data.said(NAME).filter(|w| says(w)).count(), n) }
}

pub(crate) fn missing<'a, 'b>(vocabulary: impl Iterator<Item = &'a str> + Clone, terms: impl IntoIterator<Item = &'b Term>) -> Option<String> {
    let said: Vec<String> = terms
        .into_iter()
        .filter_map(|t| match &t.kind {
            Kind::Word(true) => {
                let hit = word_hit(&t.said);
                (!vocabulary.clone().any(|x| hit(x).is_some())).then_some(&t.said)
            }
            _ => None,
        })
        .map(|w| {
            let near = (!numeral(w)).then(|| closest(w, vocabulary.clone())).flatten();
            format!("no part has '{w}'{}", near.map(|c| format!(": {c}")).unwrap_or_default())
        })
        .collect();
    (!said.is_empty()).then(|| said.join("; "))
}

fn field_matches(p: &Part, key: &str, lo: f64, hi: f64) -> bool {
    match p.data.range(key) {
        Some((a, b, _)) => field_in(lo.max(a), lo, hi) && field_in(lo.max(a), a, b),
        None => p.data.fields().any(|(f, v, _)| f == key && field_in(v, lo, hi)),
    }
}

pub(crate) fn field_key<'a>(p: &'a Part, key: &str) -> Result<Option<&'a str>, Vec<&'a str>> {
    let keys = || p.data.fields().map(|f| f.0).chain(p.data.ranges().map(|r| r.0));
    // The first of these any key is: the key itself, then a geometry or dimensions leaf of
    // that name (a key with no '.'), then one of its -diameter; each as said, then in any case.
    let diameter = format!("{key}-diameter");
    let mut named: [[Vec<&str>; 3]; 2] = Default::default();
    for k in keys() {
        let leaf = k.split_once('.').filter(|(section, _)| !key.contains('.') && matches!(*section, "geometry" | "dimensions")).map(|(_, leaf)| leaf);
        for (c, same) in [|a: &str, b: &str| a == b, |a: &str, b: &str| a.eq_ignore_ascii_case(b)].into_iter().enumerate() {
            for (j, is) in [same(k, key), leaf.is_some_and(|l| same(l, key)), leaf.is_some_and(|l| same(l, &diameter))].into_iter().enumerate() {
                if is {
                    named[c][j].push(k);
                }
            }
        }
    }
    let mut found = named.into_iter().flatten().find(|f| !f.is_empty()).unwrap_or_default();
    found.sort_unstable();
    found.dedup();
    let Some(&first) = found.first() else { return Ok(None) };
    if found.len() == 1 {
        return Ok(Some(first));
    }
    let values = |key: &str| {
        let mut vs: Vec<f64> = p.data.fields().filter(|f| f.0 == key).map(|f| f.1).collect();
        vs.sort_by(f64::total_cmp);
        vs.dedup();
        (p.data.range(key).map(|r| (r.0, r.1)), vs)
    };
    let first_values = values(first);
    if found.iter().skip(1).all(|k| values(k) == first_values) { Ok(Some(first)) } else { Err(found) }
}

fn field_in(v: f64, lo: f64, hi: f64) -> bool {
    let tol = 1e-6 * lo.abs().max(hi.abs()).max(1.0);
    v >= lo - tol && v <= hi + tol
}
