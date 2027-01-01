use crate::part::{ACCESSORY_WORDS, DOWNSTREAM_WORDS, FIRST_UNBUYABLE, Part};
use crate::record::{Index, KIND, LEAD};
use crate::score::{Fit, Fits, Hit, Kind, Refused, Term, missing, said, score, scores, terms, word_hit};
use crate::text::{closest, letter_pair, spaced_runs};
#[cfg(feature = "par")]
use rayon::prelude::*;
use serde_json::{Map, Value as J, json};
use std::collections::BTreeSet;

const LOADED: [&str; 5] = ["params", "bodies", "assemblies", "rated", "error"];
const EXPORT_ONLY: [&str; 3] = ["hash", "shape", "held"];

const FRAMES: &str = "each body's frames in its own coordinates (origin, x, z): a frame sits on the face it connects by, z out of the part \
    and meets WHERE face to face in (instance n part WHERE FRAME); frame-of-reference says where the part's own origin and axes are";

const VIRTUAL: &str = "a member a directory's families.json generates (\"virtual\": true) has no .ink or .json file of its own on disk, \
    only its family file (its \"family_template\"): it imports as any part does, (import \"parts/FAMILY/NAME.ink\")";

/// Show the first undisputed offers and count only those (a stock pin's lengths).
const SHOWN_OFFERS: usize = 3;

pub struct Catalog {
    pub parts: Vec<Part>,
    pub(crate) words: Index,
}

impl Catalog {
    /// Each word of every part, in order, and the parts that have it, in theirs.
    pub fn new(mut parts: Vec<Part>) -> Catalog {
        parts.iter_mut().enumerate().for_each(|(i, p)| p.index = i);
        // Each word's first 8 bytes before it, zeros after a shorter one: sorted, as the words
        // would be, by an integer's compare for nearly all.
        let first = |w: &str| {
            let mut b = [0u8; 8];
            b.iter_mut().zip(w.bytes()).for_each(|(b, c)| *b = c);
            u64::from_be_bytes(b)
        };
        #[cfg(feature = "par")]
        let mut all: Vec<(u64, &str, u32, u8)> = parts.par_iter().enumerate().flat_map_iter(|(i, p)| p.data.words().map(move |(w, k)| (first(w), w, i as u32, k))).collect();
        #[cfg(not(feature = "par"))]
        let mut all: Vec<(u64, &str, u32, u8)> = parts.iter().enumerate().flat_map(|(i, p)| p.data.words().map(move |(w, k)| (first(w), w, i as u32, k))).collect();
        #[cfg(feature = "par")]
        all.par_sort_unstable();
        #[cfg(not(feature = "par"))]
        all.sort_unstable();
        let words = Index::of(all.iter().map(|&(_, w, i, k)| (w, i, k)));
        Catalog { parts, words }
    }
}

#[derive(Default)]
pub struct Query<'a> {
    pub words: &'a [String],
    pub family: Option<&'a str>,
    pub limit: Option<&'a str>,
    pub offset: Option<&'a str>,
    pub most_terms: Option<usize>,
    pub strict: bool,
    /// Only parts whose model has one: `port` or `hold`.
    pub with: Option<&'a str>,
    pub fields: Option<&'a str>,
}

pub type Show<'a> = dyn Fn(&Part) -> Option<Map<String, J>> + Sync + 'a;

/// The words a query searches: each split at white space, less a leading command word said
/// as on a command line (`list` alone, the families; `search WORDS`, `info PATHS`).
pub fn searched(words: &[String]) -> Vec<String> {
    let said: Vec<String> = words.iter().flat_map(|w| w.split_whitespace()).map(String::from).collect();
    match said.split_first() {
        Some((w, [])) if w == "list" => Vec::new(),
        Some((w, rest)) if !rest.is_empty() && (w == "search" || w == "info") => rest.to_vec(),
        _ => said,
    }
}

/// The import paths a query asks about in full (`info PATHS`, or import paths alone), if it does.
pub fn paths(words: &[String]) -> Option<Vec<String>> {
    let text = searched(words);
    let info = words.iter().flat_map(|w| w.split_whitespace()).next() == Some("info");
    (info || (!text.is_empty() && text.iter().all(|t| t.starts_with("parts/") && t.ends_with(".ink")))).then_some(text)
}

/// Whether a query lists (the families, or a family's parts) rather than searches: it has no terms.
pub fn lists(words: &[String]) -> bool {
    terms(&searched(words)).is_ok_and(|t| t.is_empty())
}

fn stem(p: &Part) -> &str {
    p.rel.rsplit('/').next().unwrap_or_default().trim_end_matches(".ink")
}

// A printed suffix can look like a unit (16064 MA). Require the actual
// maker number, preserving the case of a bare quantity such as 16064 mA.
fn prefer_part_number<'a>(c: &'a Catalog, parts: &mut Vec<&'a Part>, text: &[String], terms: &mut Vec<Term>) {
    let Some((i, (n, suffix))) = terms.iter().enumerate().find_map(|(i, t)| {
        if !matches!(t.kind, Kind::Quantity(..)) {
            return None;
        }
        let (n, suffix) = t.said.split_once(' ')?;
        (text.len() > 2 || crate::units::unit(suffix).is_none()).then_some((i, (n, suffix)))
    }) else {
        return;
    };
    let Some((_, candidates)) = c.words.prefix(n).next().filter(|(s, _)| *s == n) else { return };
    let named: Vec<_> = candidates
        .filter(|(_, weight)| *weight >= 4)
        .filter_map(|(i, _)| parts.binary_search_by_key(&(i as usize), |p| p.index).ok().map(|j| parts[j]))
        .filter(|p| {
            let mut tail = stem(p).rsplit('-');
            if !tail.next().is_some_and(|s| s.eq_ignore_ascii_case(suffix)) || tail.next() != Some(n) {
                return false;
            }
            let row = p.summary();
            let Some(code) = row.get("mpn").and_then(J::as_str) else { return false };
            let maker = row.get("manufacturer").and_then(J::as_str).is_some_and(|m| text.iter().any(|w| w.eq_ignore_ascii_case(m)));
            let width = code.split_whitespace().count();
            width > 1
                && text.windows(width).any(|words| {
                    let supplied = words.join(" ");
                    if maker { supplied.eq_ignore_ascii_case(code) } else { supplied == code }
                })
        })
        .collect();
    if !named.is_empty() {
        *parts = named;
        let words = [n, suffix].map(|w| Term { said: w.to_lowercase(), kind: Kind::Word(true) });
        terms.splice(i..=i, words);
    }
}

// Only enforce dimension order where the member itself uses that code
// pattern. A free description like NEMA17-48 can still ask for length.
fn dimension_code(s: &str) -> Option<(&str, &str)> {
    let s = s.strip_suffix("mm").unwrap_or(s);
    let i = s.find(|c: char| !c.is_ascii_alphabetic())?;
    let dims = s[i..].strip_prefix(['-', '–', '−']).unwrap_or(&s[i..]);
    let (first, _) = dims.split_once(['-', '–', '−'])?;
    (i >= 2 && crate::text::numeral(first)).then_some((&s[..i], dims))
}

fn matches_code((name, wanted): (&str, &str), (prefix, sizes): (&str, &str)) -> bool {
    if !prefix.get(..name.len()).is_some_and(|s| s.eq_ignore_ascii_case(name)) {
        return true;
    }
    // In SWG1.5-R2 the 1.5 is a complete size. In MCO20-6-12
    // the two bores are ordered, even if both occur in other fields.
    for (a, b) in wanted.split(['-', '–', '−']).zip(sizes.split('-')) {
        if !crate::text::numeral(a) || !crate::text::numeral(b) {
            break;
        }
        if a != b {
            return false;
        }
    }
    true
}

// File names can add a voltage (PA14-12-150-24IN) or pad a size
// (CR3213-4-04). A folded name can even carry a different standard.
// Accept the complete listed code in each case.
fn listed_number(p: &Part, id: &str) -> bool {
    let row = p.summary();
    let same = |v: &J| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(id));
    let entries = |key: &str| row.get(key).and_then(J::as_array).into_iter().flatten();
    row.get("mpn").is_some_and(same)
        || entries("suppliers").any(|x| x.get("number").is_some_and(same))
        || entries("aliases").any(|x| {
            x.get("mpn").is_some_and(same) || x.get("catalog-name").and_then(J::as_str).and_then(|s| s.rsplit('/').next()).is_some_and(|name| name.eq_ignore_ascii_case(id))
        })
}

pub fn answer(c: &Catalog, q: &Query, show: &Show) -> Result<Map<String, J>, Refused> {
    let limit = match q.limit {
        None => 10,
        Some(s) => s.parse::<usize>().ok().filter(|&n| n >= 1).ok_or_else(|| Refused::new(format!("--limit expects a count of 1 or more, got '{s}'"), None))?,
    };
    let offset = match q.offset {
        None => 0,
        Some(s) => s.parse::<usize>().map_err(|_| Refused::new(format!("--offset expects a count of matches to skip, got '{s}'"), None))?,
    };
    let words = searched(q.words);
    let text = words.as_slice();
    fn families(p: &Part) -> impl Iterator<Item = &str> {
        std::iter::once(p.family()).chain(p.record_family())
    }
    let with = match q.with {
        None => None,
        Some(w @ ("port" | "hold")) => Some(format!("{w}s")),
        Some(w) => return Err(Refused::new(format!("--with expects port (it takes a wire) or hold (it holds one), got '{w}'"), None)),
    };
    let mut parts: Vec<&Part> = match q.family.map(str::to_lowercase) {
        None => c.parts.iter().filter(|p| !p.held).collect(),
        Some(f) => c.parts.iter().filter(|p| !p.held && families(p).any(|n| if n.is_ascii() { n.eq_ignore_ascii_case(&f) } else { n.to_lowercase() == f })).collect(),
    };
    if let Some(f) = q.family.filter(|_| parts.is_empty()) {
        let names: BTreeSet<String> = c.parts.iter().filter(|p| !p.held).flat_map(families).map(str::to_lowercase).collect();
        let hint = closest(&f.to_lowercase(), names.iter().map(String::as_str)).unwrap_or_else(|| "ink parts lists the families".into());
        return Err(Refused::new(format!("the catalog has no family '{f}'"), Some(hint)));
    }
    if let Some(k) = with.as_deref().filter(|_| paths(q.words).is_none()) {
        parts.retain(|p| p.data.fields().any(|f| f.0 == k));
        if parts.is_empty() {
            return Err(Refused::new(format!("no part{} has a {}", q.family.map(|f| format!(" of the family '{f}'")).unwrap_or_default(), k.trim_end_matches('s')), None));
        }
    }
    let mut out = Map::new();
    if paths(q.words).is_some() {
        let info = q.words.iter().flat_map(|s| s.split_whitespace()).next() == Some("info");
        if info && text == ["info"] {
            return Err(Refused::new("parts info needs at least one import path".into(), None));
        }
        let compact = match q.fields {
            None | Some("full") => false,
            Some("compact") => true,
            _ => return Err(Refused::new("--fields expects compact or full".into(), None)),
        };
        if q.most_terms.is_some_and(|n| text.len() > n) {
            return Err(Refused { too_big: true, ..Refused::new("too many part paths".into(), None) });
        }
        let mut errors = Vec::new();
        let mut shown = Vec::new();
        for path in text {
            let rel = path.strip_prefix("parts/").filter(|s| s.ends_with(".ink"));
            if let Some(part) = rel.and_then(|rel| parts.iter().find(|p| p.rel == rel)) {
                shown.push(*part);
            } else {
                let hint = rel.and_then(|rel| closest(rel, parts.iter().map(|p| p.rel.as_str()))).map(|c| c.replacen('\'', "'parts/", 1));
                let message = format!("the catalog has no part {path}");
                // Keep the single bare path command's nonzero exit status.
                if !info && text.len() == 1 {
                    return Err(Refused::new(message, hint));
                }
                let mut error = json!({"path":path, "code":"part_not_found", "message":message});
                if let Some(hint) = hint {
                    error["suggestion"] = json!(hint);
                }
                errors.push(error);
            }
        }
        let rows = crate::load_parts(&shown, |p| show(p).map(|l| describe(p, l)));
        let mut good = Vec::new();
        for mut row in rows.into_iter().flatten() {
            if let Some(message) = row.get("error") {
                errors.push(json!({"path":row["import"], "code":"load_failed", "message":message}));
            } else {
                if compact {
                    project(&mut row);
                }
                good.push(row);
            }
        }
        out.insert("parts".into(), J::Array(good));
        out.insert("errors".into(), J::Array(errors));
        if !compact {
            out.insert("frames".into(), json!(FRAMES));
        }
        return Ok(out);
    }
    out.insert("parts_indexed".into(), json!(c.parts.iter().filter(|p| !p.held).count()));
    // A search's rows are compact already.
    if q.fields.is_some_and(|f| f != "compact") {
        return Err(Refused::new("--fields full needs import paths: a search gives each part in brief".into(), Some("ink parts parts/FAMILY/NAME.ink".into())));
    }
    let (intent, mut terms) = crate::intent::Intent::parse(text, q.family)?;
    let designation = text.join(" ");
    prefer_part_number(c, &mut parts, text, &mut terms);
    if let Some(parsed) = intent.describe(&terms) {
        out.insert("intent".into(), parsed);
    }
    if let Some(most) = q.most_terms {
        let mut asked: Vec<String> = terms.iter().map(Term::asks).collect();
        asked.sort();
        asked.dedup();
        if asked.len() > most {
            return Err(Refused { too_big: true, ..Refused::new(format!("a search here is at most {most} different words"), Some("use fewer words".into())) });
        }
    }
    if terms.is_empty() {
        fill_listing(&mut out, &parts, q.family);
        return Ok(out);
    }
    let constrained = intent.constrained(&terms);
    let counted = terms.iter().filter(|t| t.counted()).count();
    let fits: Vec<Option<Fits>> = terms.iter().map(|t| matches!(t.kind, Kind::Word(_)).then(|| word_hit(&t.said))).collect();
    let words: Vec<_> = each!(terms).zip(&fits).map(|(t, f)| scores(&c.words, c.parts.len(), t, f.as_ref())).collect();
    let required: Vec<_> = terms.iter().zip(&words).filter(|(t, _)| t.counted() && matches!(t.kind, Kind::Word(_) | Kind::PipeSize(_))).map(|(_, w)| w).collect();
    // A motor mentioned as the mating part of a bracket is not a motor.
    let asks_nema = terms.iter().any(|t| t.said == "nema");
    // On a collar or coupling a bare size usually names a shaft. A match
    // on the set screw or centre slider is still useful, but ranks below it.
    // Collars also live in the coupling folder. Require the product name or
    // kind to agree, and leave explicit field filters in control of their sizes.
    let collars = &["collar", "collars"][..];
    let couplings = &["coupling", "couplings", "coupler", "couplers"][..];
    let shaft_kind =
        [collars, couplings].into_iter().find(|kind| terms.iter().any(|t| kind.contains(&t.said.as_str()))).filter(|_| !terms.iter().any(|t| matches!(t.kind, Kind::Field(..))));
    let shafts = |p: &Part| shaft_kind.is_some_and(|kind| p.data.said(LEAD).chain(p.data.said(KIND)).any(|w| kind.contains(&w)));
    let asks_motor = terms.iter().any(|t| matches!(t.said.as_str(), "motor" | "motors"))
        && !terms.iter().any(|t| DOWNSTREAM_WORDS.contains(&t.said.as_str()) || t.said == "mounting")
        && q.family.is_none();
    // Every exact match needs every counted word. All its weighted terms match, so
    // their rarity adds the same constant to each exact hit. Alternatives can relax
    // one field but never a word. Only partial ranking needs the other parts too.
    let ordered: Vec<_> = text.iter().filter_map(|s| dimension_code(s).map(|code| (s, code))).collect();
    let collect = |partial: bool| -> Vec<(Hit, &Part)> {
        each!(parts)
            .filter(|p| partial || required.iter().all(|w| w[p.index] > 0))
            .filter(|p| !constrained || intent.accepts(p))
            .filter(|p| !asks_motor || !(matches!(p.family(), "mount" | "bracket") || p.data.said(LEAD).chain(p.data.said(KIND)).any(|w| matches!(w, "bracket" | "mount"))))
            .map(|p| (score(p, &terms, &words, shafts(p)), *p))
            .filter_map(|(mut h, p)| {
                if h.count == counted
                    && !ordered.is_empty()
                    && let Some(code) = dimension_code(stem(p))
                {
                    for &(id, wanted) in &ordered {
                        if !matches_code(wanted, code) {
                            if !listed_number(p, id) {
                                return None;
                            }
                            h.names_designation = true;
                        }
                    }
                }
                Some((h, p))
            })
            .filter(|(h, _)| h.count > 0 || counted == 1 && constrained)
            .collect()
    };
    let mut hits = collect(false);
    let every = hits.iter().any(|(h, _)| h.count == counted);
    if !every && !constrained && !q.strict && !required.is_empty() {
        hits = collect(true);
    }
    if !every && constrained {
        out.insert("exact_matches".into(), json!(0));
        out.insert("partial_matches".into(), json!(0));
        out.insert("matches".into(), json!(0));
        out.insert("parts".into(), json!([]));
        if !q.strict {
            out.insert("alternatives".into(), crate::intent::alternatives(&hits, &terms, counted, limit));
        }
        out.insert("hint".into(), json!(if q.strict { "No exact matches in strict mode." } else { "No exact matches. Each alternative replaces only the indicated constraint." }));
        return Ok(out);
    }
    let weight: Vec<f64> = (0..terms.len()).map(|i| (parts.len() as f64 / hits.iter().filter(|(h, _)| h.matched[i]).count().max(1) as f64).ln()).collect();
    let family_match =
        |i: usize, p: &Part| matches!(terms[i].kind, Kind::Word(true)) && fits[i].as_ref().is_some_and(|fit| matches!(fit(&p.family().to_lowercase()), Some(Fit::Whole)));
    let max_term_w = weight.iter().copied().fold(0.0, f64::max);
    let asks_any = |fams: &[&str], list: &[&str]| {
        q.family.is_some_and(|f| fams.contains(&f.to_lowercase().as_str()))
            || terms
                .iter()
                .zip(&fits)
                .any(|(t, fit)| matches!(t.kind, Kind::Word(..)) && fit.as_ref().is_some_and(|f| list.iter().any(|w| matches!(f(w), Some(Fit::Whole | Fit::Start)))))
    };
    let asks_accessory = asks_any(&["fastener", "fastener-imperial"], ACCESSORY_WORDS);
    let asks_downstream = asks_any(&["frc-gearbox", "frc-drive", "andymark-drive", "sds", "mount", "bracket"], DOWNSTREAM_WORDS);
    let (ambiguous, hits): (Vec<(Hit, &Part)>, Vec<(Hit, &Part)>) =
        hits.into_iter().filter(|(h, _)| h.count == counted || (!every && !q.strict)).partition(|(h, _)| h.count == counted && !h.ambiguous.is_empty());
    if !ambiguous.is_empty() {
        out.insert("ambiguous".into(), J::Array(ambiguous.iter().map(|(h, p)| json!({"import": format!("parts/{}", p.rel), "fields": h.ambiguous})).collect()));
    }
    let mut hits: Vec<(f64, Hit, &Part)> = hits
        .into_iter()
        .map(|(h, p)| {
            let mut w_sum: f64 = (0..terms.len()).filter(|i| terms[*i].weighted() && h.matched[*i]).map(|i| weight[i]).sum();
            if !every && h.count == 1 && (0..terms.len()).any(|i| h.matched[i] && family_match(i, p)) {
                w_sum = w_sum.max(max_term_w + 1e-3);
            }
            (w_sum, h, p)
        })
        .collect();
    let names = |w: &str| terms.iter().zip(&fits).any(|(t, f)| matches!(t.kind, Kind::Word(..)) && f.as_ref().is_some_and(|f| matches!(f(w), Some(Fit::Whole))));
    let all_words = terms.iter().all(|t| matches!(t.kind, Kind::Word(true)));
    // Prefer “E-stop” over an E in a part number and “stop” elsewhere.
    // Keep looser matches too: a universal joint may never say “U-joint”.
    let pairs: Vec<_> = text
        .iter()
        .filter_map(|s| letter_pair(&spaced_runs(s)))
        .map(|pair| {
            let (prefix, word) = pair.split_at(2);
            (prefix.to_owned(), word_hit(word))
        })
        .collect();
    // A distributor code can repeat a numeric token (bore and thickness, for
    // instance). Matching all its words does not preserve their positions.
    let codes: Vec<_> = text.iter().filter(|s| s.contains('-') && s.bytes().any(|b| b.is_ascii_digit())).collect();
    let joined = format!("-{}", text.join("-"));
    let mark = |(_, h, p): &mut (f64, Hit, &Part)| {
        h.said = said(p, &terms, &fits);
        let number = stem(p);
        h.names_part = matches!(text, [id] if number.eq_ignore_ascii_case(id));
        h.names_designation |= number.get(number.len().saturating_sub(joined.len())..).is_some_and(|s| s.eq_ignore_ascii_case(&joined))
            && p.summary().get("mpn").and_then(J::as_str).is_some_and(|id| id.eq_ignore_ascii_case(&designation))
            || codes.iter().any(|id| {
                number.split_once('-').is_some_and(|(_, rest)| rest.eq_ignore_ascii_case(id))
                    && p.summary().get("vendor-designation").and_then(J::as_str).is_some_and(|d| d.eq_ignore_ascii_case(id))
            });
        h.letter_pairs = pairs
            .iter()
            .filter(|(prefix, hit)| {
                p.data
                    .words()
                    .any(|(token, weight)| weight > crate::part::CONTEXT && token.strip_prefix(prefix).is_some_and(|word| matches!(hit(word), Some(Fit::Whole | Fit::Start))))
            })
            .count();
        h.names_kind = p.data.count(KIND) > 0 && p.data.said(KIND).all(names);
        h.demoted_accessory = !asks_accessory && p.is_accessory;
        h.demoted_downstream = !asks_downstream && p.is_downstream;
        h.starts_name =
            all_words && p.data.count(LEAD) >= terms.len() && fits.iter().zip(p.data.said(LEAD)).all(|(fit, lw)| fit.as_ref().is_some_and(|f| matches!(f(lw), Some(Fit::Whole))));
    };
    #[cfg(feature = "par")]
    hits.par_iter_mut().for_each(mark);
    #[cfg(not(feature = "par"))]
    hits.iter_mut().for_each(mark);
    type Match<'a> = (f64, Hit, &'a Part);
    let relevance = |(a, x, p): &Match, (b, y, q): &Match| {
        b.total_cmp(a)
            // A specific reference number beats a buyable near miss.
            .then(y.names_part.cmp(&x.names_part))
            .then(y.names_designation.cmp(&x.names_designation))
            .then((p.product_rank >= FIRST_UNBUYABLE).cmp(&(q.product_rank >= FIRST_UNBUYABLE)))
            .then(y.letter_pairs.cmp(&x.letter_pairs))
            .then(y.names_kind.cmp(&x.names_kind))
            .then_with(|| (asks_nema && x.demoted_downstream).cmp(&(asks_nema && y.demoted_downstream)))
            .then(x.demoted_accessory.cmp(&y.demoted_accessory))
            .then(y.shaft_fits.cmp(&x.shaft_fits))
            .then(y.score.cmp(&x.score))
            .then(p.product_rank.cmp(&q.product_rank))
            .then(p.is_unbranded_variant.cmp(&q.is_unbranded_variant))
            .then(y.starts_name.cmp(&x.starts_name))
            .then(x.demoted_downstream.cmp(&y.demoted_downstream))
            .then((y.said.0 * x.said.1).cmp(&(x.said.0 * y.said.1)))
    };
    hits.sort_by(|x, y| relevance(x, y).then(x.2.rel.len().cmp(&y.2.rel.len())).then(x.2.rel.cmp(&y.2.rel)));
    let exact_matches = if every { hits.len() } else { 0 };
    out.insert("exact_matches".into(), json!(exact_matches));
    out.insert("partial_matches".into(), json!(hits.len() - exact_matches));
    if !every && !hits.is_empty() {
        out.insert("partial".into(), json!(true));
    }
    out.insert("matches".into(), json!(hits.len()));
    if !every {
        let unmatched = match q.family {
            // Packs also index withheld records. Neither a match nor
            // a spelling suggestion should depend on words found only there.
            None => {
                let visible = c.words.iter().filter_map(|(w, mut hits)| hits.any(|(i, _)| !c.parts[i as usize].held).then_some(w));
                missing(visible, terms.iter().zip(&words).filter(|(_, w)| w.iter().zip(&c.parts).all(|(score, p)| *score == 0 || p.held)).map(|(t, _)| t))
            }
            Some(_) => missing(parts.iter().flat_map(|p| p.data.words().map(|(w, _)| w)).collect::<BTreeSet<_>>().iter().copied(), &terms),
        };
        let some = if q.strict {
            "no part matches every term (strict mode): omit --strict to see partial matches"
        } else if hits.is_empty() && ambiguous.is_empty() {
            "no part matches a term: try other words, or ink parts for the families"
        } else {
            "0 exact matches (no part matches every term): showing partial fallbacks, the rarer terms weighing more, each listing which it misses; pass --strict for exact matches only"
        };
        out.insert("hint".into(), json!(unmatched.map_or(some.to_string(), |u| format!("{u}; {some}"))));
    }
    // Grade the whole relevance tie crossing a page boundary. Sorting just
    // the displayed page would hide better-supported matches on later pages.
    let mut shown = Vec::new();
    let mut start = 0;
    for group in hits.chunk_by(|x, y| relevance(x, y).is_eq()) {
        if shown.len() == limit {
            break;
        }
        let skip = offset.saturating_sub(start);
        start += group.len();
        if skip >= group.len() {
            continue;
        }
        let mut ranked = crate::load_parts(group, |(_, h, p)| {
            let loaded = show(p);
            // A web catalog already has the grade in its exported summary.
            let supported = intent.rating.as_ref().map(|r| {
                if let Some(rated) = loaded.as_ref().and_then(|m| m.get("rated")) {
                    crate::intent::supports(Some(rated), r)
                } else {
                    crate::intent::supports(p.summary().get("rated"), r)
                }
            });
            let score = loaded.as_ref().and_then(|m| {
                let score = |t: &J| t["score"].as_u64();
                m.get("trust").map(score).unwrap_or_else(|| p.summary().get("trust").and_then(score))
            });
            (std::cmp::Reverse((supported, score)), p, h, loaded)
        });
        ranked.sort_by_key(|row| row.0);
        shown.extend(ranked.into_iter().skip(skip).take(limit - shown.len()).map(|(std::cmp::Reverse((supported, _)), p, h, l)| {
            l.map_or(J::Null, |l| {
                let mut row = compact(p, l, h, &terms);
                if let Some(known) = supported {
                    row["requested_rating"] = json!(if known { "rule_available" } else { "unknown" });
                }
                row
            })
        }));
    }
    if offset + shown.len() < hits.len() {
        out.insert("more".into(), json!(format!("matches {}-{} of {}, --offset {}", offset + 1, offset + shown.len(), hits.len(), offset + shown.len())));
    }
    out.insert("parts".into(), J::Array(shown));
    out.insert("details".into(), json!("ink parts info PATH"));
    Ok(out)
}

fn fill_listing(out: &mut Map<String, J>, parts: &[&Part], family: Option<&str>) {
    let generated = parts.iter().filter(|p| p.family_template.is_some()).count();
    match family {
        None => {
            let mut families = Map::new();
            for p in parts {
                let n = families.entry(p.family()).or_insert(json!(0));
                *n = json!(n.as_u64().unwrap_or(0) + 1);
            }
            out.insert("parts_standalone".into(), json!(parts.len() - generated));
            out.insert("parts_virtual".into(), json!(generated));
            out.insert("families_count".into(), json!(families.len()));
            out.insert("families".into(), J::Object(families));
            out.insert("note".into(), json!(format!("{VIRTUAL}; ink parts --family F lists a family's parts, ink parts parts/FAMILY/NAME.ink gives one in full")));
        }
        Some(f) => {
            let mut dir = parts[0].rel.as_str();
            for p in parts {
                let n = dir.split_inclusive('/').zip(p.rel.split_inclusive('/')).take_while(|(a, b)| a == b && a.ends_with('/')).map(|(a, _)| a.len()).sum::<usize>();
                dir = &dir[..n];
            }
            out.insert("family".into(), json!(f));
            out.insert("family_parts".into(), json!(parts.len()));
            out.insert("standalone_parts".into(), json!(parts.len() - generated));
            out.insert("virtual_parts".into(), json!(generated));
            out.insert("import".into(), json!(format!("parts/{dir}NAME.ink")));
            out.insert("parts".into(), J::Array(parts.iter().map(|p| &p.rel[dir.len()..]).map(|name| json!(name.strip_suffix(".ink").unwrap_or(name))).collect()));
            if generated > 0 {
                out.insert("note".into(), json!(format!("{generated} of these are members a families.json generates: no .ink or .json file of their own on disk, yet (import \"parts/{dir}NAME.ink\") imports each as any part")));
            }
        }
    }
}

fn fit_length(k: &str) -> bool {
    matches!(
        k.strip_prefix("geometry."),
        Some("hole-diameter" | "hole-spacing" | "hole-depth" | "pilot-diameter" | "pilot-height" | "bore-diameter" | "outer-diameter" | "shaft-diameter" | "shaft-length")
    )
}

fn numbers(p: &Part, named: &[String], limit: usize) -> Map<String, J> {
    let mut m = Map::new();
    for k in named {
        if let Some((lo, hi, _)) = p.data.range(k) {
            m.insert(k.to_string(), json!({"lower": lo, "upper": hi}));
        }
    }
    let named = p.data.fields().filter(|f| named.iter().any(|n| n == f.0)).take(8).map(|f| (f.0, f.1));
    // Zero can mean an absent feature or a computed default (gear20's tip).
    // Keep coordinates, shifts and explicit query matches as written.
    for (k, v) in named.chain(p.data.dims().filter(|&(k, v)| v > 0. || !fit_length(k))) {
        // Omit the trailing .0 only when the JSON number keeps its exact value.
        let v = if f64::from(v as i32) == v { json!(v as i32) } else { json!(v) };
        match m.get_mut(k) {
            Some(J::Array(a)) if !a.contains(&v) => a.push(v),
            Some(x) if !x.is_array() && *x != v => *x = json!([x.clone(), v]),
            Some(_) => {}
            None => _ = m.insert(k.to_string(), v),
        }
    }
    // A screw's geometry can be just its length. Its head is in dimensions,
    // and an insert's hole is in installation, distinct from its own pilot.
    // Keep every match and preview number, then fill the space left.
    if m.len() >= limit {
        return m;
    }
    // Prefer interfaces to construction details such as vent lengths or
    // chamfers. The fastener symbols are the ones in the standards tables.
    let direct = |k: &str| match k.split_once('.') {
        Some(("installation" | "mounting", key)) => !key.contains('.'),
        Some(("dimensions", key)) => matches!(key, "d" | "p" | "dk" | "k" | "s" | "m" | "h" | "d1" | "d2" | "ds"),
        Some(("geometry", _)) => fit_length(k),
        _ => false,
    };
    for (k, (lo, hi, _)) in p.data.ranges().filter(|(k, _)| direct(k)) {
        m.entry(k).or_insert_with(|| json!({"lower": lo, "upper": hi}));
        if m.len() == limit {
            return m;
        }
    }
    // Keep a one-sided limit under its own path. Flat lists have one
    // consecutive entry per value, so skip them instead of cutting one short.
    let include = |k: &str| direct(k) || matches!(k.rsplit_once('.'), Some((parent, "min" | "max" | "lower" | "upper")) if direct(parent) && !m.contains_key(parent));
    let fields: Vec<_> = p.data.fields().filter(|(k, _, _)| include(k)).collect();
    let singles = fields.chunk_by(|a, b| a.0 == b.0).filter(|g| g.len() == 1).map(|g| g[0]);
    // KFH records put other dimensions between the sheet hole and its
    // maximum. Reserve both slots before adding unrelated scalars.
    for (k, v, _) in singles.clone() {
        if let Some(base) = k.strip_suffix("-max")
            && base.starts_with("installation.")
            && let Some((_, nominal, _)) = singles.clone().find(|f| f.0 == base)
        {
            if m.len() + usize::from(!m.contains_key(base)) + usize::from(!m.contains_key(k)) > limit {
                return m;
            }
            m.entry(base).or_insert_with(|| json!(nominal));
            m.entry(k).or_insert_with(|| json!(v));
        }
    }
    for (k, v, _) in singles {
        if m.len() == limit {
            break;
        }
        if v > 0. || !fit_length(k) {
            m.entry(k).or_insert_with(|| json!(v));
        }
    }
    m
}

fn split(p: &Part, loaded: Map<String, J>) -> (Map<String, J>, Map<String, J>) {
    let (mut head, mut load) = (Map::new(), Map::new());
    for (k, v) in p.summary().into_iter().chain(loaded) {
        match k.as_str() {
            k if LOADED.contains(&k) => _ = load.insert(k.to_string(), v),
            k if EXPORT_ONLY.contains(&k) => {}
            _ => _ = head.insert(k, v),
        }
    }
    (head, load)
}

fn describe(p: &Part, loaded: Map<String, J>) -> J {
    let (head, load) = split(p, loaded);
    let mut o = Map::new();
    o.insert("import".into(), json!(format!("parts/{}", p.rel)));
    for (k, v) in head {
        let index = (k == "family_template").then(|| Some(format!("{}/families.json", v.as_str()?.rsplit_once('/')?.0))).flatten();
        o.insert(k, v);
        if let Some(i) = index {
            o.insert("families_index".into(), json!(i));
        }
    }
    let m = numbers(p, &[], 12);
    if !m.is_empty() {
        o.insert("fields".into(), J::Object(m));
    }
    o.extend(load);
    J::Object(o)
}

/// Preserve the full body and assembly namespaces, including empty frame sets.
/// Integral coordinates need no decimal suffix, fractional axes retain every digit.
fn project(row: &mut J) {
    let Some(o) = row.as_object_mut() else { return };
    o.retain(|k, _| {
        matches!(
            k.as_str(),
            "import"
                | "name"
                | "params"
                | "ports"
                | "holds"
                | "frame-of-reference"
                | "mounting-warning"
                | "warning"
                | "fields"
                | "bodies"
                | "assemblies"
                | "trust"
                | "suppliers"
                | "purchase-warning"
                | "rated"
        )
    });
    if let Some(t) = o.get_mut("trust") {
        *t = json!({"score":t["score"]});
    }
    if let Some(why) = why_no_offer(o) {
        o.insert("purchase-warning".into(), why);
    }
    if let Some(s) = o.get_mut("suppliers") {
        *s = J::Array(s.as_array().into_iter().flatten().filter_map(offer).collect());
    }
    fn shorten(value: &mut J) {
        match value {
            J::Object(o) => o.values_mut().for_each(shorten),
            J::Array(a) => a.iter_mut().for_each(shorten),
            J::Number(n) if n.is_f64() => {
                let v = n.as_f64().unwrap();
                if v.fract() == 0.0 && v.abs() < 1e15 {
                    *value = json!(v as i64);
                }
            }
            _ => {}
        }
    }
    shorten(row);
}

fn compact(p: &Part, loaded: Map<String, J>, h: &Hit, terms: &[Term]) -> J {
    let (head, load) = split(p, loaded);
    let mut o = Map::new();
    o.insert("import".into(), json!(format!("parts/{}", p.rel)));
    for k in ["name", "product", "virtual", "family_template", "ports", "holds"] {
        if let Some(v) = head.get(k).filter(|v| v.is_string() || matches!(k, "virtual" | "ports" | "holds")) {
            o.insert(k.into(), v.clone());
        }
    }
    if head.contains_key("warning") {
        o.insert("warning".into(), J::Bool(true));
    }
    if let Some(warning) = head.get("mounting-warning") {
        o.insert("mounting-warning".into(), warning.clone());
    }
    if let Some(trust) = head.get("trust") {
        o.insert("trust".into(), crate::trust::compact(trust));
    }
    let offers: Vec<J> = head.get("suppliers").and_then(J::as_array).into_iter().flatten().filter_map(offer).collect();
    if let Some(why) = why_no_offer(&head) {
        o.insert("purchase-warning".into(), why);
    }
    if offers.len() > SHOWN_OFFERS {
        o.insert("suppliers-count".into(), json!(offers.len()));
    }
    if !offers.is_empty() {
        o.insert("suppliers".into(), J::Array(offers.into_iter().take(SHOWN_OFFERS).collect()));
    }
    let missed: Vec<_> = terms.iter().zip(&h.matched).filter_map(|(t, &hit)| (!hit && t.counted()).then_some(&t.said)).collect();
    if !missed.is_empty() {
        o.insert("missed".into(), json!(missed));
    }
    let m = numbers(p, &h.shown, 6);
    if !m.is_empty() {
        o.insert("fields".into(), J::Object(m));
    }
    for (k, v) in load {
        match (k.as_str(), v) {
            ("params" | "error", v) => _ = o.insert(k, v),
            ("rated", J::Object(bodies)) => {
                let short = bodies.iter().map(|(n, r)| {
                    let state = r["state"].as_array().filter(|s| !s.is_empty());
                    (n.clone(), state.map_or(r["ratings"].clone(), |s| json!({"ratings": r["ratings"], "state": s})))
                });
                o.insert(k, J::Object(short.collect()));
            }
            ("bodies" | "assemblies", J::Object(items)) if !items.is_empty() => {
                // A port or a hold is a frame too, said already under its own key.
                let said = |n: &str| ["ports", "holds"].iter().any(|k| head.get(*k).and_then(J::as_array).is_some_and(|a| a.iter().any(|v| v == n)));
                let named = items.iter().map(|(n, fs)| (n.clone(), json!(runs(fs.as_object().into_iter().flat_map(|fs| fs.keys()).filter(|n| !said(n)))))).collect();
                o.insert(k, J::Object(named));
            }
            _ => {}
        }
    }
    J::Object(o)
}

/// Names one after another that differ by a count, as one: bolt-0, bolt-1, bolt-2 are `bolt-0..2`.
fn runs<'a>(names: impl Iterator<Item = &'a String>) -> Vec<String> {
    let count = |n: &str| n.rsplit_once('-').and_then(|(stem, i)| Some((stem.to_string(), i.parse::<u32>().ok().filter(|v| v.to_string() == i)?)));
    let mut out: Vec<(String, Option<(String, u32)>, u32)> = vec![]; // the first name, its stem and count, how many follow it
    for n in names {
        let c = count(n);
        match (out.last_mut(), &c) {
            (Some((_, Some((stem, first)), more)), Some((s, i))) if stem == s && *i == *first + *more + 1 => *more += 1,
            _ => out.push((n.clone(), c, 0)),
        }
    }
    out.into_iter()
        .flat_map(|(n, c, more)| match c {
            Some((stem, first)) if more == 1 => vec![n, format!("{stem}-{}", first + 1)],
            Some((_, first)) if more > 1 => vec![format!("{n}..{}", first + more)],
            _ => vec![n],
        })
        .collect()
}

/// Where every offer of a part is left out of what is shown, or it has none, what its record or the first of them says of why.
fn why_no_offer(part: &Map<String, J>) -> Option<J> {
    let offers = || part.get("suppliers").and_then(J::as_array).into_iter().flatten();
    if offers().any(|o| offer(o).is_some()) {
        return None;
    }
    part.get("purchase-warning").or_else(|| offers().find_map(|o| o.get("purchase-warning"))).cloned()
}

/// An offer as a match shows it: who sells it under what number
/// (`supplier`, `number`) and the model parameters it overrides (`params`);
/// its `url` and the rest of the listing are in the part in full, so ten
/// matches stay an agent's answer.
fn offer(listing: &J) -> Option<J> {
    let o = listing.as_object()?;
    if o.contains_key("purchase-warning") {
        return None;
    }
    Some(J::Object(["supplier", "number", "params"].into_iter().filter_map(|k| Some((k.to_string(), o.get(k)?.clone()))).collect()))
}
