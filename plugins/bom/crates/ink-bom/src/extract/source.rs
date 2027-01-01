//! Layer 4 of catalog resolution: which catalog import a body's own source form reads.
//!
//! Source files are read with Ink's own reader ([`ink::sexp::parse`]), so comments and string
//! literals (`(tag "clamp.paint")`) can never look like a read of a catalog alias.

use super::Extractor;
use crate::catalog::CatalogRecord;
use ink::lang::{Body, Item};
use ink::sexp::{self, SK, Sexp};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Per-file top-level forms and catalog imports, parsed once.
pub(super) struct SourceFile {
    forms: std::sync::Arc<[Sexp]>,
    /// `(alias, record, .ink path)` for imports whose `.ink` has a catalog record beside it.
    catalog_imports: Vec<(String, Rc<CatalogRecord>, String)>,
}

impl Extractor<'_> {
    /// The top-level forms of `file`: of a design held in memory, as it was read.
    pub(super) fn forms(&self, file: &Path) -> Option<std::sync::Arc<[Sexp]>> {
        if self.loaded_only { self.doc.parsed_forms(file) } else { Some(sexp::parse(&std::fs::read_to_string(file).ok()?).ok()?.into()) }
    }

    pub(super) fn json_record(&mut self, ink: &Path) -> Option<Rc<CatalogRecord>> {
        let json = ink.with_extension("json");
        if let Some(r) = self.json_records.get(&json) {
            return r.clone();
        }
        let r = std::fs::read_to_string(&json)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            // A family member (`WCP-0336.ink` listed in `families.json`) carries its record in the index.
            .or_else(|| ink::lang::family::member_of(ink).ok().flatten().map(|m| m.record))
            .and_then(|v| CatalogRecord::parse(&v, Some(&json.to_string_lossy())))
            .map(Rc::new);
        self.json_records.insert(json, r.clone());
        r
    }

    pub(super) fn source(&mut self, file: &Path) -> Option<Rc<SourceFile>> {
        if let Some(s) = self.sources.get(file) {
            return s.clone();
        }
        // Placeholder first: an import cycle reads as no file rather than recursing forever.
        self.sources.insert(file.to_path_buf(), None);
        let forms = self.forms(file);
        if forms.is_none() && self.loaded_only {
            self.missing_forms = Some(file.to_owned());
        }
        let forms = forms?;
        let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut catalog_imports = Vec::new();
        for (target, alias) in imports(&forms) {
            let candidates: Vec<PathBuf> = std::iter::once(dir.join(target)).chain(self.dirs.iter().map(|d| d.join(target))).collect();
            let Some(ink) = candidates.into_iter().find(|c| c.exists() || matches!(ink::lang::family::member_of(c), Ok(Some(_)))) else { continue };
            match alias {
                Some(alias) => {
                    if let Some(r) = self.json_record(&ink) {
                        catalog_imports.push((alias.to_owned(), r, ink.to_string_lossy().into_owned()));
                    }
                }
                // An import without a namespace hands its own names on, aliases included.
                None => {
                    if let Some(inner) = self.source(&ink) {
                        catalog_imports.extend(inner.catalog_imports.iter().cloned());
                    }
                }
            }
        }
        let parsed = Some(Rc::new(SourceFile { forms, catalog_imports }));
        self.sources.insert(file.to_path_buf(), parsed.clone());
        parsed
    }

    /// Looking through a call can reveal a borrowed weight or paint. That
    /// alone cannot authorize a new purchase. Check explicit offer constraints
    /// against every offer that could be picked when the quantity changes.
    /// A conflicting manufacturer or MPN is held by `disputed_product`.
    pub(super) fn confirms_source(&self, it: &Item, body: &Body, record: &CatalogRecord, require_number: bool) -> bool {
        let stated = |k| self.item_attr_text(it, Some(body), k).filter(|s| !crate::types::missing_identifier(s));
        let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
        let (mpn, sku, part) = (stated("mpn"), stated("sku"), stated("part-number"));
        if require_number && mpn.is_none() && sku.is_none() && part.is_none() {
            return false;
        }
        // disputed_product checks the maker alongside an explicit MPN, but
        // a supplier number alone can also be qualified by a maker.
        if mpn.is_none() && stated("manufacturer").is_some_and(|m| !record.manufacturer.as_ref().is_some_and(|n| same(&m, n))) {
            return false;
        }
        let all_offers = |n: &str| !record.offers.is_empty() && record.offers.iter().all(|o| o.sku.as_ref().is_some_and(|s| same(s, n)));
        let shop = |v: String| {
            let vendor = crate::catalog::canonical_vendor(&v);
            !record.offers.is_empty() && record.offers.iter().all(|o| same(&o.vendor, &vendor))
        };
        sku.as_deref().is_none_or(all_offers)
            && part.as_deref().is_none_or(|n| record.mpn.as_ref().is_some_and(|m| same(m, n)) || all_offers(n))
            && stated("supplier").is_none_or(shop)
            && stated("vendor").is_none_or(shop)
    }

    /// Layer 4: the catalog alias the body's own source form reads, if its import has a record:
    /// `(record, .ink path, alias, reads its shape)`.
    pub(super) fn source_reference(&mut self, b: &Body) -> Option<(Rc<CatalogRecord>, String, String, bool)> {
        let file = self.resolve_file(self.doc.home_of(b))?;
        let src = self.source(&file)?;
        if src.catalog_imports.is_empty() {
            return None;
        }
        let form = body_form(&src.forms, b.of.as_deref().unwrap_or(&b.name))?;
        let aliases: Vec<&str> = src.catalog_imports.iter().map(|(a, _, _)| a.as_str()).collect();
        let (i, draws) = part_alias(form, &aliases)?;
        let (alias, r, ink) = &src.catalog_imports[i];
        Some((r.clone(), ink.clone(), alias.clone(), draws))
    }

    /// For equal catalog solids, only the retained shape can identify the
    /// import. A cutter, paint or a spec on its own cannot break the tie.
    pub(super) fn retained_source(&mut self, b: &Body) -> Option<(String, Rc<CatalogRecord>)> {
        let file = self.resolve_file(self.doc.home_of(b))?;
        let src = self.source(&file)?;
        let def = b.of.as_deref().unwrap_or(&b.name);
        let symbol = retained_symbol(&src.forms, body_form(&src.forms, def)?)?;
        let (alias, record, _) = src.catalog_imports.iter().find(|(a, _, _)| member(symbol, a).is_some_and(|m| m != "spec"))?;
        let ns = match super::ns_of(def) {
            "" => alias.clone(),
            outer => format!("{outer}.{alias}"),
        };
        Some((ns, record.clone()))
    }

    /// The pitch-path length (mm) of the chain `b`'s source draws with a chain builder, for chain
    /// of `pitch` mm (see [`super::chain`]).
    pub(super) fn drawn_chain_mm(&mut self, b: &Body, pitch: f64) -> Option<f64> {
        let file = self.resolve_file(self.doc.home_of(b))?;
        let src = self.source(&file)?;
        // The shape belongs to the definition, but argument expressions can name
        // the caller's bindings. Never evaluate those names in the other file.
        if self.doc.home_of(b) != &*b.file && b.params.iter().any(|(_, text)| sexp::number(text).is_err()) {
            return None;
        }
        super::chain::drawn_length_mm(body_form(&src.forms, b.of.as_deref().unwrap_or(&b.name))?, &src.forms, &b.params, pitch)
    }
}

/// Trace the single expression that supplies the solid. Each binding remembers
/// the names visible at its definition: a function argument belongs to the
/// caller, a let can see earlier bindings, and a file definition sees neither.
/// Unsupported expressions and cycles provide no evidence for choosing an import.
fn retained_symbol<'s>(forms: &'s [Sexp], body: &'s Sexp) -> Option<&'s str> {
    enum Scope<'a> {
        Body(&'a [Sexp]),
        Let(&'a [Sexp]),
        Call(&'a str, &'a [Sexp], &'a [Sexp]),
    }
    let mut expr = body;
    let mut scopes = Vec::new();
    let mut globals = std::collections::HashSet::new();
    'trace: loop {
        if scopes.is_empty() && !globals.insert((expr.line, expr.col)) {
            return None;
        }
        if let Some(name) = expr.sym() {
            while let Some(scope) = scopes.pop() {
                match scope {
                    Scope::Let(bindings) => {
                        for (i, binding) in bindings.iter().enumerate().rev() {
                            let [local, rhs] = binding.list()? else { return None };
                            if local.sym()? == name {
                                scopes.push(Scope::Let(&bindings[..i]));
                                expr = rhs;
                                continue 'trace;
                            }
                        }
                    }
                    Scope::Call(_, params, args) => {
                        if let Some(i) = params.iter().position(|p| p.sym() == Some(name)) {
                            expr = args.get(i)?;
                            continue 'trace;
                        }
                        break;
                    }
                    // An instance may override a body argument. Don't resolve a
                    // file-level definition shadowed by that argument.
                    Scope::Body(params) => {
                        if params.iter().any(|p| p.head_args().is_some_and(|(n, _)| n == name)) {
                            return None;
                        }
                    }
                }
            }
            let Some(rhs) = def_rhs(forms, name) else { return Some(name) };
            scopes.clear();
            expr = rhs;
        } else {
            let (head, args) = expr.head_args()?;
            match (head, args) {
                ("body", [signature, ..]) => {
                    if let Some([_, params @ ..]) = signature.list() {
                        scopes.push(Scope::Body(params));
                    }
                    expr = sub_form(expr, "shape")?;
                }
                ("shape" | "subtract" | "difference", [solid, ..]) | ("tag" | "lipschitz", [_, solid, ..]) => expr = solid,
                ("shape-of", [object]) => {
                    let name = object.sym()?;
                    if name.contains('.') {
                        return Some(name);
                    }
                    scopes.clear();
                    expr = body_form(forms, name)?;
                }
                ("let", [locals, result]) => {
                    scopes.push(Scope::Let(locals.list()?));
                    expr = result;
                }
                _ if head.contains('.') => return Some(head),
                _ => {
                    let (params, result) = forms.iter().find_map(|form| match form.head_args()? {
                        ("fn", [name, params, result]) if name.sym() == Some(head) => Some((params.list()?, result)),
                        _ => None,
                    })?;
                    if params.len() != args.len() || scopes.iter().any(|s| matches!(s, Scope::Call(n, _, _) if *n == head)) {
                        return None;
                    }
                    scopes.push(Scope::Call(head, params, args));
                    expr = result;
                }
            }
        }
    }
}

/// Right-hand expression of `(def NAME EXPR)` for `name`.
pub(super) fn def_rhs<'s>(forms: &'s [Sexp], name: &str) -> Option<&'s Sexp> {
    forms.iter().find_map(|f| match f.head_args()? {
        ("def", [n, rhs]) if n.sym() == Some(name) => Some(rhs),
        _ => None,
    })
}

/// Which of `aliases` the body `form` is the catalog part of: its positive solid draws the part's
/// geometry (not when another part's shape is subtracted as a clearance cutout), it wears the
/// part's paint, or it takes the record's mass. Reading the record for sizes does not make a
/// custom part the part. The alias read first (in the positive shape, then the form) wins.
fn part_alias(form: &Sexp, aliases: &[&str]) -> Option<(usize, bool)> {
    let mut positive = Vec::new();
    if let Some(shape) = sub_form(form, "shape") {
        symbols(shape, true, &mut positive);
    }
    let mut all = Vec::new();
    symbols(form, false, &mut all);
    let draws = |a: &str| alias_members(&positive, a).iter().any(|m| *m != "spec");
    let is_part = |a: &str| draws(a) || alias_members(&all, a).iter().any(|m| m.starts_with("paint")) || reads_mass(form, &format!("{a}.spec"));
    let i = (0..aliases.len()).filter(|&i| is_part(aliases[i])).min_by_key(|&i| (first_read(&positive, aliases[i]), first_read(&all, aliases[i])))?;
    Some((i, draws(aliases[i])))
}

/// `(import "path" [as alias])` forms of a source file, `std` left out.
fn imports(forms: &[Sexp]) -> Vec<(&str, Option<&str>)> {
    forms
        .iter()
        .filter_map(|f| match f.head_args()? {
            ("import", [Sexp { k: SK::Str(path), .. }, rest @ ..]) if path != "std" => Some((
                path.as_str(),
                match rest {
                    [r#as, alias, ..] if r#as.sym() == Some("as") => alias.sym(),
                    _ => None,
                },
            )),
            _ => None,
        })
        .collect()
}

/// The `(body NAME ...)` or `(body (NAME args) ...)` form for `name`, trying it without its import
/// namespaces (`roller-floor.k-belt` is written `k-belt` in roller-floor.ink).
pub(super) fn body_form<'s>(forms: &'s [Sexp], name: &str) -> Option<&'s Sexp> {
    fn named(f: &Sexp) -> Option<&str> {
        match f.head_args()? {
            ("body", [n, ..]) => n.sym().or_else(|| n.list()?.first()?.sym()),
            _ => None,
        }
    }
    std::iter::successors(Some(name), |n| n.split_once('.').map(|(_, rest)| rest)).find_map(|cand| forms.iter().find(|f| named(f) == Some(cand)))
}

/// The first `(head ...)` form inside `form`, in reading order.
pub(super) fn sub_form<'s>(form: &'s Sexp, head: &str) -> Option<&'s Sexp> {
    form.list()?.iter().find_map(|f| if f.head_args().is_some_and(|(h, _)| h == head) { Some(f) } else { sub_form(f, head) })
}

/// Every symbol in `form`, in reading order. `positive` keeps only the first operand of
/// `(subtract A B ...)` / `(difference A B ...)`, so a cutout of a catalog part is not the part.
fn symbols<'s>(form: &'s Sexp, positive: bool, out: &mut Vec<&'s str>) {
    if let Some(s) = form.sym() {
        out.push(s);
    } else if let Some(items) = form.list() {
        let children = match form.head_args() {
            Some(("subtract" | "difference", [solid, ..])) if positive => std::slice::from_ref(solid),
            // get reads a data record or a frame. Neither the record nor the
            // string key supplies a solid. An optional fallback still can.
            Some(("get", [_, _, fallback @ ..])) if positive => fallback,
            _ => items,
        };
        children.iter().for_each(|f| symbols(f, positive, out));
    }
}

/// Where `alias.something` is first read in `symbols` (`usize::MAX` when never).
fn first_read(symbols: &[&str], alias: &str) -> usize {
    symbols.iter().position(|s| member(s, alias).is_some()).unwrap_or(usize::MAX)
}

/// The members `symbols` read from `alias` (`c-wcp-0613.spec` gives `spec`).
fn alias_members<'s>(symbols: &[&'s str], alias: &str) -> Vec<&'s str> {
    symbols.iter().filter_map(|s| member(s, alias)).collect()
}

fn member<'s>(symbol: &'s str, alias: &str) -> Option<&'s str> {
    symbol.strip_prefix(alias)?.strip_prefix('.')
}

/// `form` reads `spec "mass-g"` (as in `(get alias.spec "mass-g")`).
fn reads_mass(form: &Sexp, spec: &str) -> bool {
    form.list()
        .is_some_and(|items| items.windows(2).any(|w| w[0].sym() == Some(spec) && matches!(&w[1].k, SK::Str(k) if k == "mass-g")) || items.iter().any(|f| reads_mass(f, spec)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"(import "std")
(import "parts/frc-structure/WCP-0613.ink" as c-wcp-0613)
(import "../gt2/gt2.ink" as gt2)
; a comment with (body fake (shape c-wcp-0613.part))
(body k-belt (shape (gt2.belt 10 "x)")) (attr mass (* 1g (get c-wcp-0613.spec "mass-g"))))
(body (k-arm (n 1)) (shape (box 1 2 3)))
(body k-belt-2 (shape (shape-of c-wcp-0613.part)))
"#;

    fn parse(src: &str) -> Vec<Sexp> {
        sexp::parse(src).expect("valid Ink")
    }

    fn syms(form: &Sexp) -> Vec<&str> {
        let mut out = Vec::new();
        symbols(form, false, &mut out);
        out
    }

    fn reads_alias(form: &Sexp, alias: &str) -> bool {
        first_read(&syms(form), alias) != usize::MAX
    }

    #[test]
    fn imports_and_body_forms_are_read_from_source() {
        let forms = parse(SRC);
        assert_eq!(imports(&forms), vec![("parts/frc-structure/WCP-0613.ink", Some("c-wcp-0613")), ("../gt2/gt2.ink", Some("gt2"))]);
        assert_eq!(imports(&parse("(import \"links.ink\")\n; (import \"old.ink\" as o)")), vec![("links.ink", None)]);
        let belt = body_form(&forms, "roller-floor.k-belt").unwrap();
        let shown = belt.to_string();
        assert!(shown.starts_with("(body k-belt (shape") && shown.ends_with("\"mass-g\"))))"), "{shown}");
        assert!(reads_alias(belt, "c-wcp-0613") && reads_alias(belt, "gt2") && !reads_alias(belt, "c-wcp"));
        assert_eq!(sub_form(belt, "shape").map(Sexp::to_string).as_deref(), Some("(shape (gt2.belt 10 \"x)\"))"));
        assert!(!reads_alias(sub_form(belt, "shape").unwrap(), "c-wcp-0613"));
        assert!(body_form(&forms, "k-arm").unwrap().to_string().starts_with("(body (k-arm"));
        assert!(body_form(&forms, "k-belt-2").unwrap().to_string().contains("shape-of c-wcp-0613.part"));
        assert!(body_form(&forms, "fake").is_none());
        assert_eq!(alias_members(&syms(belt), "c-wcp-0613"), vec!["spec"]);
        let painted = parse("(shape (c-wcp-0336.nut-strip 1)) (paint s.painted 1) xs.painted");
        assert_eq!(alias_members(&painted.iter().flat_map(syms).collect::<Vec<_>>(), "s"), vec!["painted"]);
        assert_eq!(alias_members(&syms(&parse("(shape (c-wcp-0336.nut-strip 1))")[0]), "c-wcp-0336"), vec!["nut-strip"]);
    }

    #[test]
    fn a_positive_shape_read_distinguishes_a_part_from_borrowed_paint_or_weight() {
        let part = |src: &str| part_alias(&parse(src)[0], &["c", "m"]);
        // Draws the part's geometry; the first alias its positive shape reads wins.
        assert_eq!(part("(body b (shape (union (m.part) (c.part))))"), Some((1, true)));
        // A clearance cutout of the part, or sizes read from its spec, do not make it the part.
        assert_eq!(part("(body b (shape (subtract (box 1 2 3) (c.part) (m.part))))"), None);
        assert_eq!(part("(body b (shape (difference (box (get c.spec \"w\") 2 3) c.part)))"), None);
        assert_eq!(part("(body b (shape (subtract (c.part) (m.part))))"), Some((0, true)));
        // The tie in hardware bench 06 borrows a clamp dimension without becoming a clamp.
        assert_eq!(part(r#"(body tie (shape (band (get c.g "bridge-thickness"))))"#), None);
        assert_eq!(part(r#"(body tie (shape (band (get c.g "bridge-thickness" 1.5))))"#), None);
        assert_eq!(part(r#"(body b (shape (let ((x (get c.geometry "length"))) (move (m.part) x 0 0))))"#), Some((1, true)));
        assert_eq!(part(r#"(body b (shape (get c.g "missing" (m.part))))"#), Some((1, true)));
        // Paint or the record's mass suggest a candidate without establishing the shape.
        assert_eq!(part("(body b (shape (box 1 2 3)) (paint m.painted))"), Some((1, false)));
        assert_eq!(part("(body b (shape (box 1 2 3)) (attr mass (*   1g (get c.spec\n \"mass-g\"))))"), Some((0, false)));
        // Strings and comments never count as reads.
        assert_eq!(part("(body b (shape (box 1 2 3)) (tag \"c.paint\" (get c.spec \"mass-g-ish\")) ; m.part\n)"), None);
    }
}
