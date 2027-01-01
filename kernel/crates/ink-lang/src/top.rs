use super::*;
use load_reads::{Passed, Read, ReadSet};

impl Doc {
    pub(super) fn top(&mut self, form: &Sexp, base: &Path) -> R<()> {
        let items = form.list().ok_or_else(|| self.err(form, format!("top-level forms must be lists: one of {}", self.registry.top_forms())))?;
        let head = items.first().and_then(|h| h.sym()).ok_or_else(|| self.err(form, "expected a form name"))?;
        let args = &items[1..];
        if head != "require" {
            self.shape_of.clear();
        }
        match head {
            "import" => {
                let usage = "usage: (import \"std\"), (import \"path.ink\") or (import \"path.ink\" as ns): with a namespace \
                             its names read ns.name; then (name value [(tol lo hi)]) ... sets the file's params";
                let (target, ns, as_, values) = match args {
                    [t, a, n, values @ ..] if a.sym() == Some("as") => {
                        let at = n;
                        let n = self.name_of(n)?;
                        self.check_param_name(at, &n, "the namespace")?;
                        (t, Some(self.public(&n)), Some(n), values)
                    }
                    [t, values @ ..] => (t, self.files[self.scope.file as usize].ns.clone(), None, values),
                    [] => return Err(self.err_hint(form, "bad import", Some(usage.into()))),
                };
                let SK::Str(p) = &target.k else { return Err(self.err(target, "import path must be a string")) };
                if p == "std" {
                    if args.len() > 1 {
                        return Err(self.err(target, "std is imported as it is, (import \"std\"): your names shadow its names"));
                    }
                    if !self.std_imported {
                        self.std_imported = true;
                        self.run_source_as(STD_SRC, "std", None, base, None, Vec::new())?;
                    }
                } else {
                    let given = self.import_values(values, usage)?;
                    let mut path = self.find(target, p)?;
                    let mut member = family::lookup(&path, Some(&mut self.lookups)).map_err(|e| self.err(target, e))?;
                    if let Some(why) = self.path_gone(&path, p, member.is_some() || path.exists()) {
                        return Err(self.err(target, why));
                    }
                    if member.is_none()
                        && (!path.exists() || family::is_template(&path))
                        && let Some(now) = self.path_now(&path, p)
                    {
                        path = self.find(target, &now)?;
                        member = family::lookup(&path, Some(&mut self.lookups)).map_err(|e| self.err(target, e))?;
                    }
                    self.record_import(p, &path);
                    let canon = canonical(&path);
                    let source = member.as_ref().map_or(path.as_path(), |m| m.family.as_path());
                    if let Some(i) = self.running.iter().position(|&r| self.files[r as usize].path == canon) {
                        let chain: Vec<&str> = self.running[i..].iter().map(|&r| &*self.files[r as usize].name).chain([&*self.files[self.running[i] as usize].name]).collect();
                        return Err(self.err_hint(
                            target,
                            format!("import cycle: {}", chain.join(" -> ")),
                            Some("a file cannot import itself, directly or through the files it imports".into()),
                        ));
                    }
                    let key = (canon, ns.clone());
                    let dir = path.parent().unwrap_or(base);
                    let (i, first) = if let Some((i, first)) = self.namespaces.get(&key).cloned() {
                        let previous = &self.files[i].dir;
                        let real_dir = |d: &Path| if d.as_os_str().is_empty() { Path::new(".") } else { d }.canonicalize();
                        if dir != previous && real_dir(dir).ok().zip(real_dir(previous).ok()).is_none_or(|(a, b)| a != b) {
                            return Err(self.err_hint(
                                target,
                                format!("{} was imported at {first} from a different directory", shown(&path)),
                                Some("import the second copy under its own namespace so its relative paths are read beside it".into()),
                            ));
                        }
                        self.read_again(&path);
                        (i, Some(first))
                    } else {
                        let src = self.read_text(source).map_err(|e| {
                            if member.is_some() {
                                return self.err(target, format!("cannot read {} for {}: {e}", shown(source), shown(&path)));
                            }
                            let dirs = installed_import_dirs();
                            let std = (!p.contains(['/', '.']) && crate::words::near(p, ["std"].into_iter()).len() == 1).then(|| "did you mean \"std\"?".to_string());
                            let hint = std::iter::once(path.clone()).chain(load::in_import_dirs(p)).find_map(|f| sibling(&f, p)).or(std).or_else(|| {
                                let dirs_empty = dirs.is_empty();
                                let dirs: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
                                let dirs = if dirs_empty { "none: INK_PATH is unset".into() } else { dirs.join(", ") };
                                let from = if self.given_import_dirs().is_empty() { "INK_PATH's directories" } else { "the directories given its load, then INK_PATH's" };
                                Path::new(p).is_relative().then(|| {
                                    if !dirs_empty && p.starts_with("parts/") {
                                        format!("catalog import not found beside its file or in {from} ({dirs}). Search exact import paths with `ink parts`")
                                    } else {
                                        format!("an import is read beside its file, else from {from} ({dirs})")
                                    }
                                })
                            });
                            let hint = match load::why_not_sent(p) {
                                Some(why) => Some(hint.map_or(why.clone(), |h| format!("{why}. {h}"))),
                                None => hint,
                            };
                            self.files_read.push(index_read(&path.with_file_name(family::INDEX)));
                            self.err_hint(target, not_read(&path, &e), hint)
                        })?;
                        self.import_depth += 1;
                        self.member = member.clone();
                        let chose = load_reads::both(&self.form_reads(form, target), &target.reads);
                        let outer = std::mem::replace(&mut self.load_reads.file, chose);
                        let read = self.run_source_as(&src, &shown(&path), Some(&path), dir, ns.as_deref(), given.iter().map(|(v, _)| v.clone()).collect());
                        self.load_reads.file = outer;
                        let i = read?;
                        self.import_depth -= 1;
                        self.namespaces.insert(key, (i, format!("{}:{}", self.file, form.line)));
                        (i, None)
                    };
                    self.imports_span_of(i);
                    if !self.refused.is_empty() {
                        return Ok(());
                    }
                    // A partial import may not yet have declared every parameter it was given.
                    if !self.made_for_weighing() {
                        for (v, at) in &given {
                            self.import_sets(i, v, at, p, first.as_deref())?;
                        }
                    }
                    self.import_names(i, as_.as_deref());
                }
            }
            "param" => {
                let usage = "usage: (param name default-value [(tol lo hi)] [(limits lo hi)] [(cases v ...)]). tol: deviations from the value, lo <= hi. (param d 8 (tol 0 0.022)) is 8.000..8.022. \
                             limits: the values it may take, lo < hi, the default between (a viewer's slider runs over them). \
                             cases: other values ink require checks every claim at. A text param: (param name \"Ada\" [(chars \"ABC...\")] [(len lo hi)] [(cases \"...\" ...)])";
                let (name, default, opts) = match args {
                    [name, default, opts @ ..] => (name, default, opts),
                    _ => {
                        let name = args.first().map_or("NAME".into(), |n| n.to_string());
                        return Err(self.err_hint(form, format!("a param needs a name and a default value: (param {name} VALUE)"), Some(usage.into())));
                    }
                };
                let n = self.name_of(name)?;
                self.check_param_name(name, &n, "the param")?;
                self.check_new_value_name(name, &n)?;
                let (dv, read) = self.reading(|me| me.eval(default, &mut Vec::new()));
                let mut reads = load_reads::both(&read, &self.form_reads(form, name));
                if let Value::Str(text) = dv? {
                    self.given_by(&self.public(&n), Read::Text(self.texts.len()), reads);
                    return self.text_param(form, name, n, text, opts, usage);
                }
                let (mut tol, mut cases, mut limits) = (None, None, None);
                for o in opts {
                    match o.list().and_then(|l| l.first()).and_then(|h| h.sym()) {
                        Some("tol") if tol.is_none() => tol = Some(o),
                        Some("cases") if cases.is_none() => cases = Some(o),
                        Some("limits") if limits.is_none() => limits = Some(o),
                        _ => {
                            if let (Some(u), SK::Num(_, None, _)) = (o.sym().filter(|u| crate::units::unit(u).is_some()), &default.k) {
                                return Err(self.err(o, format!("a unit is written onto its number, with no space: {default}{u}")));
                            }
                            return Err(self.err_hint(o, "a number param takes (tol lo hi), (limits lo hi) and (cases v ...)", Some(usage.into())));
                        }
                    }
                }
                let (w, n) = (n.clone(), self.public(&n));
                if let Some((_, g)) = self.overrides.iter().find(|(k, _)| *k == n)
                    && g.value.is_nan()
                    && g.case.is_none()
                {
                    let m = crate::command::not_a_number(&n, g.text.as_deref().unwrap_or(""));
                    return Err(self.err_hint(form, m, Some(format!("{n} is a number param: give it a number, --param {n}=6.2"))));
                }
                let (mut v, mut said, exact) = self.constant(default, "param default must be a constant finite number")?;
                let mut exacts: Vec<(u64, ink_core::exact::Ratio)> = exact.map(|r| (v.to_bits(), r)).into_iter().collect();
                let requirement = units::UnitRequirement::of(default, v, said.as_deref());
                let (mut tol, mut ends) = match tol.map(|t| self.tol(&n, t, said.as_deref(), requirement.as_ref(), usage)).transpose()? {
                    Some((b, ends)) => (Some(b), ends),
                    None => (None, Vec::new()),
                };
                let limits = limits.map(|l| self.param_limits_of(&n, l, v, default, said.as_deref(), requirement.as_ref(), usage)).transpose()?;
                // Before anything reads the value: a count read at load is never built at a value the limits refuse.
                if let Some(l) = limits
                    && let Some((_, g)) = self.overrides.iter().find(|(k, _)| *k == n)
                    && !g.value.is_nan()
                    && let Some(m) = given_beyond_limits(&n, l, crate::command::given_ends(g))
                {
                    return Err(self.err_hint(form, m, Some(format!("give {n} values in its limits, or widen them where it is declared"))));
                }
                if let Some(rule) = requirement {
                    self.param_requirements.insert(n.clone(), rule);
                }
                let mut case_said = None;
                if let Some(c) = cases {
                    let selected = self.overrides.iter().find(|(k, _)| *k == n).and_then(|(_, g)| g.case);
                    let mut vs = Vec::new();
                    for e in &c.list().expect("a list")[1..] {
                        let mut x = self.case_value(e, selected == Some(vs.len()), Read::Param(self.params.len()))?;
                        if let Some(s) = &said {
                            self.fits(&mut x, e, s.unit.quantity, "a case")?;
                        }
                        let unit = match &x {
                            Value::Field(_, s) => {
                                if selected == Some(vs.len()) {
                                    case_said = s.clone();
                                }
                                s.as_ref().map(|s| s.unit)
                            }
                            _ => None,
                        };
                        let f = self.as_field(x, e)?;
                        let x = self.g.as_const(f).filter(|x| x.is_finite()).ok_or_else(|| self.err(e, "a case is a constant finite number, as the default is"))?;
                        if let Some(l) = limits
                            && !(l.0 <= x && x <= l.1)
                        {
                            return Err(self.err(e, format!("a case of {n} is {x}, beyond its (limits {} {})", l.0, l.1)));
                        }
                        exacts.extend(self.g.real_value(f).and_then(|r| r.ratio).map(|r| (x.to_bits(), r)));
                        vs.push(Given { unit, ..Given::from(x) });
                    }
                    self.param_cases(&n, vs, form)?;
                }
                if let Some(g) = self.files[self.scope.file as usize].given.iter().find(|g| g.name == w).cloned() {
                    if g.text.is_some() {
                        return Err(g.error(format!("{}'s {w} is a number param, but this import gives it text", self.file), g.line, 0));
                    }
                    if let Some(s) = said.as_ref().or(g.said.as_ref()) {
                        g.fits(s.unit.quantity, &format!("{}'s {w}", self.file))?;
                    }
                    if let Some(rule) = self.param_requirements.get(&n) {
                        g.check_units(rule, &n)?;
                    }
                    if let Some(rule) = g.requirement.clone() {
                        self.param_requirements.entry(n.clone()).or_insert(rule);
                    }
                    if let Some(l) = limits
                        && !(l.0 <= g.value && g.value <= l.1)
                    {
                        return Err(g.error(format!("{}'s {}, given by this import", self.file, beyond_limits(&w, l, g.value)), g.line, 0));
                    }
                    self.set_at.insert(self.params.len(), (v, format!("{}:{}", g.file, g.line)));
                    reads = load_reads::both(&g.reads, &self.form_reads(form, name));
                    exacts.extend(g.exact.map(|r| (g.value.to_bits(), r)));
                    if g.tol.is_some() {
                        ends = g.ends.clone();
                    }
                    (v, said, tol) = (g.value, g.said.or_else(|| said.map(|s| Arc::new(units::Said { explicit_when: Some(self.g.constant(0.0)), ..(*s).clone() }))), g.tol.or(tol));
                }
                self.defined(&w, name.line, BoundName::Param(self.params.len()));
                if let Some(rule) = self.param_requirements.get(&n)
                    && let Some(case) = &case_said
                    && let Some((_, g)) = self.overrides.iter().find(|(k, _)| k == &n)
                {
                    rule.check(&n, "every term of the selected case", case.explicit_when.is_none(), g.value == 0.0).map_err(|m| self.err(form, m))?;
                }
                let given = self.param_given(&n, v, said, form)?;
                if let Some(s) = case_said.or(given) {
                    self.param_said.insert(self.params.len(), s);
                }
                if let Some((_, g)) = self.overrides.iter().find(|(k, _)| k == &n) {
                    // An override replaces the default even if both round to the same float.
                    for (bits, value) in g.written() {
                        exacts.retain(|(b, _)| *b != bits);
                        exacts.push((bits, value));
                    }
                    if let Some(s) = g.text.as_deref().map(str::trim)
                        && let Ok((x, u)) = sexp::number(s)
                        && sexp::number_written(s).is_none()
                        && let Some(d) = sexp::decimal(s, u)
                    {
                        exacts.retain(|(bits, _)| *bits != x.to_bits());
                        self.param_decimal.insert(self.params.len(), (x.to_bits(), d));
                    }
                } else if let SK::Num(_, _, Some(lit)) = &default.k
                    && lit.exact.ratio.is_none()
                    && let Some(d) = &lit.decimal
                    && !self.set_at.contains_key(&self.params.len())
                {
                    self.param_decimal.insert(self.params.len(), (v.to_bits(), d.clone()));
                }
                if let [TolEnd { exact: Some(lo), .. }, TolEnd { exact: Some(hi), .. }] = ends[..] {
                    self.tol_exact.insert(self.params.len(), (lo, hi));
                }
                if ends.iter().any(|e| e.exact.is_none())
                    || !exacts.iter().any(|(b, _)| *b == v.to_bits()) && matches!(default.k, SK::Num(..))
                    || self.overrides.iter().any(|(k, g)| k == &n && g.rough())
                {
                    self.param_rough.insert(self.params.len());
                }
                if !exacts.is_empty() {
                    self.param_exact.insert(self.params.len(), exacts);
                }
                if let Some(l) = limits {
                    self.param_limits.insert(self.params.len(), l);
                }
                let file = &self.files[self.scope.file as usize];
                let at = file.member.as_ref().map_or_else(|| file.path.clone(), |m| m.family.clone());
                self.param_source.insert(self.params.len(), ParamSource { file: at, line: default.line, col: default.col });
                self.given_by(&n, Read::Param(self.params.len()), reads);
                let p = Param { name: n, default: v, tol };
                if let Some(w) = p.outside_band() {
                    let w = format!("{}:{}: {w}", self.file, form.line);
                    self.warn_once(w);
                }
                self.add_param(p);
            }
            "members" => {
                let usage = "usage: (members NAME [ITS-NAME]): the file draws a family, a part for each member of its table in the families.json beside it, \
                             NAME the record of the member it is drawn as and ITS-NAME that member's name, a string (`ink spec --section Families`)";
                let (name, its_name) = match args {
                    [name] => (name, None),
                    [name, its_name] => (name, Some(its_name)),
                    _ => return Err(self.err_hint(form, "bad members", Some(usage.into()))),
                };
                let me = self.scope.file as usize;
                if self.files[me].members_read {
                    return Err(self.err_hint(form, "a file declares its members once", Some(usage.into())));
                }
                self.file_mut(me as u32).members_read = true;
                let n = self.name_of(name)?;
                self.check_new_value_name(name, &n)?;
                let (w, n) = (n.clone(), self.public(&n));
                let (record, member) = match self.files[me].member.clone() {
                    Some(m) => (m.record, m.name),
                    None => {
                        let index = self.dir().join(family::INDEX);
                        let file = self.files[me].path.clone();
                        // Each template asks for its own first member, even when several share one index.
                        self.note_request(&file, &index);
                        let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
                        let (fams, content) = match family::read_index(self.dir()) {
                            Ok(Some(f)) => f,
                            Ok(None) => {
                                self.files_read.push((index.clone(), None));
                                return Err(self.err_hint(
                                    form,
                                    format!("no {} beside {}: a family's members are in its table there", family::INDEX, self.file),
                                    Some(usage.into()),
                                ));
                            }
                            Err((e, key)) => {
                                self.files_read.push((index, key));
                                return Err(self.err(form, e));
                            }
                        };
                        let Some((first, record)) = fams.first_of_family(&stem) else {
                            self.files_read.push((index.clone(), Some(content)));
                            return Err(self.err(form, format!("{} has no members of family {stem}", shown(&index))));
                        };
                        self.read_member_index(&index, content, &first, &record);
                        (record, first)
                    }
                };
                let v = self.json_value(&Data::new(record), name)?;
                self.defined(&w, name.line, BoundName::Def(self.defs.len()));
                self.defs.push((n, v));
                if let Some(its_name) = its_name {
                    let n = self.name_of(its_name)?;
                    self.check_new_value_name(its_name, &n)?;
                    let (w, n) = (n.clone(), self.public(&n));
                    self.defined(&w, its_name.line, BoundName::Def(self.defs.len()));
                    self.defs.push((n, Value::Str(member.as_str().into())));
                }
            }
            "def" => {
                if let Some(written) = fn_written_as_def(args) {
                    return Err(self.err_hint(form, "a function is defined by fn, not def", Some(format!("write {written}"))));
                }
                let [name, e] = args else { return Err(self.err(form, "usage: (def name expr)")) };
                let n = self.name_of(name)?;
                self.check_new_value_name(name, &n)?;
                let (w, n) = (n.clone(), self.public(&n));
                let made = self.ranged.len();
                let (v, reads) = self.reading(|me| me.eval_named(e, &mut Vec::new()));
                let mut v = v?;
                if let Some(reads) = load_reads::both(&reads, &self.form_reads(form, name)) {
                    self.load_reads.defs.insert(self.defs.len(), reads);
                }
                if let Some((k, _)) = self.ranged_of(&v).filter(|r| self.ranged[made..].contains(r)) {
                    self.params[k].name = n.clone();
                    self.g.name_param(k as u32, &n);
                    if let Value::Field(f, said) = v {
                        let said = self.param_given(&n, self.params[k].default, said, e)?;
                        self.param_said.remove(&k);
                        self.param_said.extend(said.clone().map(|s| (k, s)));
                        v = Value::Field(f, said);
                    }
                }
                if let Value::Field(f, said) = &v
                    && self.g.depends_on_spatial(*f)
                {
                    if let Some(sheet) = self.native_sheet(e) {
                        self.sheet_defs.insert(self.defs.len(), sheet);
                    }
                    let orig = *f;
                    let tagged = self.g.tag(&n, orig);
                    self.record_transparent(orig, tagged);
                    v = Value::Field(tagged, said.clone());
                }
                self.defined(&w, name.line, BoundName::Def(self.defs.len()));
                self.defs.push((n, v));
            }
            "fn" => {
                let [name, ps, body] = args else {
                    let brackets = args.iter().filter_map(Sexp::sym).any(|s| s.contains(['[', ']']));
                    let hint = brackets.then(|| "its arguments go in parentheses: (fn f (x y) body), not [x y]".to_string());
                    return Err(self.err_hint(form, "usage: (fn name (arg ...) body)", hint));
                };
                let n = self.name_of(name)?;
                self.check_new_value_name(name, &n)?;
                let (w, n) = (n.clone(), self.public(&n));
                let (params, rest) = self.arg_names(ps, "fn")?;
                let body = Sexp { reads: load_reads::both(&body.reads, &self.form_reads(form, name)), ..body.clone() };
                let def = Arc::new(FnDef { params, rest, body, file: self.file.clone(), scope: self.scope });
                self.defined(&w, name.line, BoundName::Function(def.clone()));
                if !self.origin.contains_key(&n) || self.scope.file != 0 {
                    self.fns.insert(n, def);
                }
            }
            "body" => self.top_def(form, args, true)?,
            "assembly" => self.top_def(form, args, false)?,
            "assert" => {
                let rest: Vec<String> = args.iter().map(|a| a.to_string()).collect();
                return Err(self.err_hint(form, "`assert` is now `require`", Some(format!("write (require {}): the form is the same, only the word changed", rest.join(" ")))));
            }
            "require" => {
                let usage = "usage: (require NAME (within-ratings PATH [(excluding P ...)])): asks whether every rating of every part at or under PATH (an assembly or an \
                             instance path) holds, less the parts P under it left out on purpose; (require NAME CLAIM [(accuracy x)] [(res r)]): asks whether CLAIM holds (Claims). Of what is wired (Wiring): (unpowered PATH (state PART STATE) ...), (earthed PATH), (pin-map (PIN PIN) ...)";
                let [name, asked, options @ ..] = args else {
                    let msg = match args {
                        [asked] if asked.list().is_some() => format!("a requirement needs a name before what it asks: (require NAME {asked})"),
                        _ => "a requirement is (require NAME CLAIM): a name, then what it asks".into(),
                    };
                    return Err(self.err_hint(form, msg, Some(usage.into())));
                };
                let n = self.public(&self.name_of(name)?);
                if self.requires.iter().any(|r| r.name == n) {
                    return Err(self.err(name, format!("require '{n}' already exists")));
                }
                if self.drawing.is_some() && self.claim_has_no_reads(form) {
                    return Ok(());
                }
                let (mut excluding, mut wired) = (Vec::new(), None);
                let within = match asked.list() {
                    Some([head, ..]) if matches!(head.sym(), Some("unpowered" | "earthed" | "pin-map")) => {
                        if let Some(o) = options.first() {
                            return Err(self.err_hint(o, format!("what is asked of wiring takes no other clause than its own, not {o}"), Some(usage.into())));
                        }
                        wired = Some(self.asked_wired(asked)?);
                        None
                    }
                    Some([head, path @ ..]) if head.sym() == Some("within-ratings") => {
                        let ([path, left @ ..], []) = (path, options) else {
                            return Err(self.err_hint(
                                asked,
                                "a requirement of ratings asks (within-ratings PATH [(excluding P ...)]), and takes no other clause",
                                Some(usage.into()),
                            ));
                        };
                        let within = self.path_of(path)?;
                        self.items(&within).map_err(|m| self.err(path, m))?;
                        for clause in left {
                            let Some(("excluding", parts @ [_, ..])) = clause.head_args() else {
                                return Err(self.err_hint(
                                    clause,
                                    "a requirement of ratings takes (excluding P ...), the parts under PATH left out on purpose",
                                    Some(usage.into()),
                                ));
                            };
                            for part in parts {
                                let left = self.path_of(part)?;
                                self.items(&left).map_err(|m| self.err(part, m))?;
                                if !left.strip_prefix(within.as_str()).is_some_and(|rest| rest.starts_with('/')) {
                                    return Err(self.err(part, format!("{left} is not under {within}: (excluding ...) leaves out parts under the path asked")));
                                }
                                excluding.push(left);
                            }
                        }
                        Some(within)
                    }
                    _ => {
                        self.state_claim(form, name, asked, options)?;
                        None
                    }
                };
                self.requires.push(Require { name: n, within, excluding, wired, file: self.file.clone(), line: form.line });
            }
            "t-span" => {
                let usage = "usage: (t-span A B): claims that read t are checked at every moment from A to B";
                let [a, b] = args else { return Err(self.err_hint(form, "wrong arguments", Some(usage.into()))) };
                let end = |d: &mut Doc, e: &Sexp| -> R<(f64, (u64, Option<ink_core::exact::Ratio>))> {
                    let f = d.field_of(e, Quantity::Time, "t-span", &mut Vec::new())?;
                    let x = d.const_of(e, f)?;
                    Ok((x, (x.to_bits(), d.exact_value(f, &d.load_params()))))
                };
                let ((a, first), (b, last)) = (end(self, a)?, end(self, b)?);
                if !(a < b && a.is_finite() && b.is_finite()) {
                    return Err(self.err_hint(form, "a time span needs finite A < B", Some(usage.into())));
                }
                if self.import_depth == 0 {
                    self.t_span = Some((a, b));
                    self.t_ends = vec![first, last];
                }
                self.file_mut(self.scope.file).span = Some((a, b));
            }
            other => {
                if let Some((package, head)) = self.registry.package(other) {
                    let (made, read) = self.reading(|me| {
                        let mut r = Reader::new(me);
                        package.read(&mut r, form, head, args).map(|f| (f, r.into_reads()))
                    });
                    let (f, reads) = made?;
                    // (What it answers comes of what it was given: `form_metric`.)
                    if let Some(read) = read.filter(|r| r.iter().any(|r| matches!(r, Read::Mass(_) | Read::ByBody(_)))) {
                        self.load_reads.forms.insert(self.public(f.name()), read);
                    }
                    return self.keep_form(package.name(), head, form, f, reads);
                }
                let all = self.registry.top_forms();
                if matches!(other, "solve" | "optimize") {
                    let hint = format!(
                        "({other} ...) left in 0.2: the constraint solver and optimiser return as a package. Until then give the value as a param and state what it must meet as a (require ...)"
                    );
                    return Err(self.err_hint(&items[0], format!("unknown top-level form '{other}'"), Some(hint)));
                }
                let claim = matches!(other, "claim" | "assert" | "check" | "constraint" | "constrain" | "ensure" | "expect" | "verify")
                    .then(|| "a claim is asked by (require NAME CLAIM), e.g. (require light (volume b < 5000)) (`ink spec --section Claims`)".to_string());
                let hint = claim.or_else(|| closest(other, all.split(", "))).or(Some(format!("top-level forms: {all}")));
                return Err(self.err_hint(&items[0], format!("unknown top-level form '{other}'"), hint));
            }
        }
        Ok(())
    }

    /// A selected case supplies the value just as an import does. An explicit override reads neither.
    fn case_value(&mut self, e: &Sexp, selected: bool, param: Read) -> R<Value> {
        if !selected {
            return self.eval(e, &mut Vec::new());
        }
        let (v, read) = self.reading(|me| me.eval(e, &mut Vec::new()));
        self.load_reads.given.extend(read.map(|r| (param, r)));
        v
    }

    fn param_cases(&mut self, n: &str, vs: Vec<Given>, form: &Sexp) -> R<()> {
        if let Some((_, g)) = self.overrides.iter_mut().find(|(k, _)| k == n)
            && let Some(k) = g.case
        {
            let v = vs.get(k).ok_or_else(|| InkError {
                file: self.file.to_string(),
                line: form.line,
                col: form.col,
                ..InkError::msg(format!("{n} has {} cases, not a case {}", vs.len(), k + 1))
            })?;
            *g = Given { case: Some(k), ..v.clone() };
        }
        self.cases.push((n.to_owned(), vs));
        Ok(())
    }

    fn text_param(&mut self, form: &Sexp, name: &Sexp, n: String, text: String, opts: &[Sexp], usage: &str) -> R<()> {
        let (mut chars, mut len, mut cases) = (None, None, None);
        for o in opts {
            match o.list() {
                Some([h, v]) if h.sym() == Some("chars") => match self.eval(v, &mut Vec::new())? {
                    Value::Str(c) if chars.is_none() => chars = Some(c),
                    Value::Str(_) => return Err(self.err(o, "(chars S) is given twice")),
                    other => return Err(self.err_hint(v, format!("(chars S) takes a text, the characters allowed, not a {}", other.kind()), Some(usage.into()))),
                },
                Some([h, lo, hi]) if h.sym() == Some("len") && len.is_none() => {
                    let (lo, hi) = (self.const_num(lo, &mut Vec::new())?, self.const_num(hi, &mut Vec::new())?);
                    let whole = |x: f64| x >= 0.0 && x.fract() == 0.0 && x < 1e9;
                    if !(whole(lo) && whole(hi) && lo <= hi) {
                        return Err(self.err_hint(o, format!("(len lo hi) takes whole numbers 0 <= lo <= hi, not {lo} {hi}"), Some(usage.into())));
                    }
                    len = Some((lo as usize, hi as usize));
                }
                Some([h, vs @ ..]) if h.sym() == Some("cases") && cases.is_none() => {
                    let public = self.public(&n);
                    let selected = self.overrides.iter().find(|(k, _)| *k == public).and_then(|(_, g)| g.case);
                    let mut c = Vec::new();
                    for v in vs {
                        match self.case_value(v, selected == Some(c.len()), Read::Text(self.texts.len()))? {
                            Value::Str(t) => c.push(Given::text(&t)),
                            other => return Err(self.err_hint(v, format!("a text param's case is a text, not a {}", other.kind()), Some(usage.into()))),
                        }
                    }
                    cases = Some(c);
                }
                Some([h, ..]) if h.sym() == Some("tol") => return Err(self.err_hint(o, "a text param has no tolerance", Some(usage.into()))),
                _ => return Err(self.err_hint(o, "a text param takes (chars S), (len lo hi) and (cases \"...\" ...)", Some(usage.into()))),
            }
        }
        let (w, n) = (n.clone(), self.public(&n));
        let mut p = TextParam { name: n.clone(), default: text.clone(), value: text, chars, len, set_at: None };
        let at_case = self.overrides.iter().any(|(_, g)| g.case.is_some());
        if !at_case && let Some(m) = p.refused(&p.default, &format!("{}'s default", n)) {
            return Err(self.err(form, m));
        }
        if let Some(c) = cases {
            self.param_cases(&n, c, form)?;
        }
        if let Some(g) = self.files[self.scope.file as usize].given.iter().find(|g| g.name == w).cloned() {
            let at = format!("{}:{}", g.file, g.line);
            let bad = |m| g.error(m, g.line, 0);
            let Some(t) = g.text.as_deref() else { return Err(bad(format!("{}'s {w} is a text param: give it text, ({w} \"...\")", self.file))) };
            if !at_case && let Some(m) = p.refused(t, &format!("the import at {at}")) {
                return Err(bad(m));
            }
            (p.value, p.set_at) = (t.to_string(), Some(at));
            let reads = load_reads::both(&g.reads, &self.form_reads(form, name));
            self.given_by(&n, Read::Text(self.texts.len()), reads);
        }
        if let Some((_, g)) = self.overrides.iter().find(|(k, _)| *k == n).cloned() {
            let t = g.text.as_deref().unwrap_or_default().to_string();
            match p.refuses(&t) {
                Some(r) if !at_case => return Err(self.err(form, format!("--param {n}: {}", r.said(&p, &t)))),
                _ => p.value = t,
            }
        }
        if at_case && let Some(r) = p.refuses(&p.value) {
            self.refused.push((p.clone(), p.value.clone(), r));
            return Ok(());
        }
        self.defined(&w, name.line, BoundName::Text { param: self.texts.len(), def: self.defs.len() });
        self.defs.push((n, Value::Str(p.value.clone())));
        self.texts.push(p);
        Ok(())
    }

    fn top_def(&mut self, form: &Sexp, args: &[Sexp], body: bool) -> R<()> {
        let usage = if body {
            "usage: (body name (shape expr) (attr key value) (frame name F) ...), or with arguments (body (name (p default) ...) ...)"
        } else {
            "usage: (assembly name (instance name child [WHERE]) (frame name F) ...), or with arguments (assembly (name (p default) ...) ...)"
        };
        let Some((head, clauses)) = args.split_first() else { return Err(self.err(form, usage)) };
        let (name, ps) = match head.list() {
            Some([name, ps @ ..]) => (name, ps),
            Some([]) => return Err(self.err(head, usage)),
            None => (head, &[][..]),
        };
        let w = self.name_of(name)?;
        let n = self.public(&w);
        self.check_new_object_name(name, &n)?;
        self.load_reads.forms.extend(self.form_reads(form, name).map(|r| (n.clone(), r)));
        self.file_mut(self.scope.file).objects.insert(w.clone(), n.clone());
        let mut params: Vec<(String, Sexp)> = Vec::new();
        for p in ps {
            let Some([pn, d]) = p.list() else { return Err(self.err_hint(p, "an argument is (name default)", Some(usage.into()))) };
            let pn = self.name_of(pn)?;
            if params.iter().any(|(q, _)| *q == pn) {
                return Err(self.err(p, format!("duplicate argument '{pn}'")));
            }
            params.push((pn, d.clone()));
        }
        let def = Arc::new(ArgDef { params, clauses: clauses.to_vec(), file: self.file.clone(), scope: self.scope });
        if !body && self.files[self.scope.file as usize].ns.is_some() && (w == "root" || !def.params.is_empty()) && self.defer_wrapper(&def) {
            if !def.params.is_empty() {
                self.arg_defs.insert(n, def);
            }
            return Ok(());
        }
        let (env, texts, reads) = self.def_args(&def, &n, Vec::new(), form)?;
        let depth = env.iter().any(|(_, v)| crate::value_carries_depth(v)).then_some(self.asm_depth);
        let site = (!body).then_some((self.scope, depth));
        let key = (n.clone(), self.env_key(&env, &reads, form)?, site, Vec::new());
        self.build(n.clone(), None, &def, env, reads, texts, None, body, form, Vec::new())?;
        if !def.params.is_empty() {
            self.built.insert(key, n.clone());
        }
        // An assembly's definition is kept for a placement that swaps one of its instances; a body's only for its arguments.
        if !def.params.is_empty() || !body {
            self.arg_defs.insert(n, def);
        }
        Ok(())
    }

    pub(super) fn def_args(&mut self, def: &ArgDef, name: &str, args: Vec<Passed>, at: &Sexp) -> R<(Env, Vec<(String, String)>, Vec<ReadSet>)> {
        if args.len() > def.params.len() {
            let ps: Vec<&str> = def.params.iter().map(|p| p.0.as_str()).collect();
            return Err(self.err(at, format!("'{name}' takes {} argument(s) ({}), got {}", ps.len(), ps.join(" "), args.len())));
        }
        let mut env = Env::new();
        let mut texts = Vec::new();
        let mut reads: Vec<ReadSet> = Vec::new();
        let mut args = args.into_iter();
        let local = self.local_assembly.take();
        let saved = (std::mem::replace(&mut self.file, def.file.clone()), std::mem::replace(&mut self.scope, def.scope));
        let r = (|| {
            for (p, d) in &def.params {
                let (v, text, read) = match args.next() {
                    Some(a) => a,
                    None => {
                        let (v, mut read) = self.reading(|me| me.eval(d, &mut env));
                        for (_, theirs) in env.iter().zip(&reads).filter(|((n, _), r)| r.is_some() && load_reads::mentions(d, n)) {
                            read = load_reads::both(&read, theirs);
                        }
                        (v?, self.form_text(d)?, read)
                    }
                };
                reads.push(read);
                env.push((p.clone(), v));
                texts.push((p.clone(), text));
            }
            Ok(())
        })();
        self.local_assembly = local;
        (self.file, self.scope) = saved;
        r.map(|_| (env, texts, reads))
    }
}

impl Doc {
    /// A number param's `(limits lo hi)`: each end a constant of the default's quantity, lo < hi, the default between.
    #[allow(clippy::too_many_arguments)]
    fn param_limits_of(
        &mut self,
        name: &str,
        l: &Sexp,
        default: f64,
        written: &Sexp,
        said: Option<&units::Said>,
        rule: Option<&units::UnitRequirement>,
        usage: &str,
    ) -> R<(f64, f64)> {
        let Some([_, lo, hi]) = l.list() else {
            return Err(self.err_hint(l, "expected (limits lo hi): the values the param may take", Some(usage.into())));
        };
        let end = |d: &mut Doc, e: &Sexp| -> R<f64> {
            let mut v = d.eval(e, &mut Vec::new())?;
            match said {
                Some(s) => d.fits(&mut v, e, s.unit.quantity, "a limit")?,
                None => {
                    if let Value::Field(_, Some(s)) = &v
                        && !matches!(s.unit.quantity, Quantity::Length | Quantity::Other)
                    {
                        return Err(d.err(e, format!("a limit of {name} is {}, but its default {written} is a bare number (mm, or a pure number)", s.unit.quantity.name())));
                    }
                }
            }
            let explicit = matches!(&v, Value::Field(_, Some(s)) if s.explicit_when.is_none());
            let f = d.as_field(v, e)?;
            let x = d.g.as_const(f).filter(|x| x.is_finite()).ok_or_else(|| d.err(e, "a limit is a constant finite number, as the default is"))?;
            if let Some(rule) = rule {
                rule.check(name, &format!("limit {e}"), explicit, x == 0.0).map_err(|m| d.err(e, m))?;
            }
            Ok(x)
        };
        let (a, b) = (end(self, lo)?, end(self, hi)?);
        if a >= b {
            return Err(self.err_hint(l, format!("limits need lo < hi, got {a} >= {b}"), Some(usage.into())));
        }
        if !(a <= default && default <= b) {
            return Err(self.err_hint(
                l,
                format!("{name}'s default {written} is beyond its (limits {a} {b})"),
                Some("the default is one of the values the param may take: lo <= default <= hi".into()),
            ));
        }
        Ok((a, b))
    }
}
