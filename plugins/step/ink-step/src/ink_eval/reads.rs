//! All that a body built from its source reads, as one number: the program cut down to what the body can reach. Every
//! top-level form that defines a name the body says, or that such a form says, in the order of their files; the values
//! the imports and the command line gave the params among them; and the records it reads. Too much is kept rather than too
//! little (a name bound locally still brings in the file's own of that name), so a body may be built again for nothing but
//! never taken for another. What cannot be followed so (a name put together as it runs, a file named by a sum, a cable
//! Ink routes over the whole model) is not kept.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::kept::Fingerprint;

/// Names this evaluator puts in calls of its own making, or asks after, where the text says another.
const SAID_BY_REPLAY: [&str; 4] = ["let", "nth", "vec", "tube"];

/// A file's top-level forms, and where in it each name is made.
#[derive(Default)]
pub(super) struct Source {
    pub(super) forms: Vec<SExpr>,
    defines: HashMap<String, Vec<usize>>,
    /// Imports by the alias they give, and those whose names come in bare.
    aliases: HashMap<String, Vec<usize>>,
    bare: Vec<usize>,
    /// Read whatever is asked: a form that is no definition, and one of a name this evaluator itself reads.
    always: Vec<usize>,
}

impl Source {
    fn of(forms: Vec<SExpr>) -> Self {
        let mut to = Self::default();
        for (i, form) in forms.iter().enumerate() {
            let items: &[SExpr] = if let SExpr::List(items) = form { items } else { &[] };
            let sym = |k: usize| match items.get(k) {
                Some(SExpr::Sym(s)) => Some(s.as_str()),
                Some(SExpr::List(call)) => call.first().and_then(|s| if let SExpr::Sym(s) = s { Some(s.as_str()) } else { None }),
                _ => None,
            };
            let mut define = |name: &str| {
                to.defines.entry(name.to_owned()).or_default().push(i);
                if SAID_BY_REPLAY.contains(&name) {
                    to.always.push(i);
                }
            };
            match (sym(0), items.get(1)) {
                (Some("import"), Some(SExpr::Str(file))) if file == "std" => {}
                (Some("import"), Some(SExpr::Str(_))) => match (sym(2), items.get(3)) {
                    (Some("as"), Some(SExpr::Sym(alias))) => to.aliases.entry(alias.clone()).or_default().push(i),
                    _ => to.bare.push(i),
                },
                (Some("param" | "def" | "fn" | "body" | "assembly"), Some(_)) if let Some(name) = sym(1) => define(name),
                (Some("members"), Some(_)) => [sym(1), sym(2)].into_iter().flatten().for_each(define),
                (Some("require" | "attr"), _) => {}
                _ => to.always.push(i),
            }
        }
        to.forms = forms;
        to
    }
}

/// A file as one import loads it, and what of it is read so far.
type Module = Arc<ModuleKey>;

struct Walk<'a> {
    ev: &'a mut InkEvaluator,
    read: BTreeMap<(PathBuf, Option<String>, Option<String>), Read>,
    /// The records read, by file, as text.
    records: BTreeMap<PathBuf, String>,
    asked: BTreeSet<(PathBuf, Option<String>, Option<String>, String)>,
    /// A loop is read, which makes names no form shows.
    looped: bool,
    ranged: bool,
}

/// What a body built from its source is kept under, and whether it reads a range (which a receipt says).
#[derive(Clone, Copy)]
pub(super) struct SourceKey {
    pub(super) key: u128,
    pub(super) ranged: bool,
}

struct Read {
    source: Rc<Source>,
    /// The record it is drawn from, where it is a family's member.
    member: String,
    forms: BTreeSet<usize>,
}

impl InkEvaluator {
    /// The forms of `file`, whose text is `src`, remembered as this evaluator reads them.
    pub(super) fn read_source(&mut self, file: &Path, src: &str) -> Result<Rc<Source>, EvalError> {
        let source = Rc::new(Source::of(parse_sexp(src).map_err(EvalError::Runtime)?));
        // Edited while the export runs: which text a body was built from can no longer be told.
        if self.sources.insert(file.to_owned(), Rc::clone(&source)).is_some_and(|before| before.forms != source.forms) {
            self.keeping = None;
        }
        Ok(source)
    }

    /// What `bd` called with `args` is kept under, where all it reads can be told.
    pub(super) fn source_key(&mut self, bd: &BodyDef, args: &[Val]) -> Option<SourceKey> {
        let (program, mut to) = kept::inputs("body from source", self.keeping?)?;
        let args = encode_cacheable_args(args)?;
        self.settings(&mut to);
        to.f64(self.moment()).str(&bd.name).str(&args).word(bd.clauses.len() as u64);
        bd.clauses.iter().for_each(|c| say(c, &mut to));
        let mut walk = Walk { ev: self, read: BTreeMap::new(), records: BTreeMap::new(), asked: BTreeSet::new(), looped: false, ranged: false };
        walk.exprs(&bd.env_snapshot.module, &bd.clauses)?;
        walk.name(&bd.env_snapshot.module, &bd.name)?;
        walk.say(&mut to)?;
        let (ranged, files) = (walk.ranged, walk.records.into_keys().collect::<Vec<PathBuf>>());
        self.loaded_files.extend(files);
        Some(SourceKey { key: kept::key((program, to)), ranged })
    }

    /// What every body reads of how the export was asked for.
    pub(super) fn settings(&self, to: &mut Fingerprint) {
        to.str(&self.thread_mode).word(u64::from(self.freeform)).word(u64::from(self.certified));
    }
}

impl Walk<'_> {
    fn id(m: &ModuleKey) -> (PathBuf, Option<String>, Option<String>) {
        (m.file.clone(), m.member.clone(), m.ns.clone())
    }

    /// Everything `name` can be in `m`: each definition of it there, and in the files whose names come in bare.
    fn name(&mut self, m: &Module, name: &str) -> Option<()> {
        let (file, member, ns) = Self::id(m);
        if !self.asked.insert((file, member, ns, name.to_owned())) {
            return Some(());
        }
        // `post-$i` is a name only once its loop runs, and a cable's way is Ink's to find, from the whole model.
        if name.contains('$') || matches!(name, "wire-bundle" | "ribbon-cable") {
            return None;
        }
        let source = self.open(m)?;
        for &i in source.defines.get(name).into_iter().flatten() {
            self.form(m, &source, i)?;
        }
        for &i in &source.bare {
            if let Some(other) = self.import(m, &source.forms[i])? {
                self.name(&other, name)?;
            }
        }
        // A whole module, handed on by its bare name.
        if source.aliases.contains_key(name) {
            return None;
        }
        // `asm/part`: a part of an assembly, by its path.
        if let Some((whole, _)) = name.split_once('/').filter(|(whole, _)| !whole.is_empty()) {
            self.name(m, whole)?;
        }
        if let Some((alias, rest)) = name.split_once('.') {
            for &i in source.aliases.get(alias).into_iter().flatten() {
                self.form(m, &source, i)?;
                if let Some(other) = self.import(m, &source.forms[i])? {
                    self.name(&other, rest)?;
                }
            }
            if source.defines.contains_key(alias) {
                self.name(m, alias)?;
            }
        }
        Some(())
    }

    /// `m`, with what is read of it whatever is asked.
    fn open(&mut self, m: &Module) -> Option<Rc<Source>> {
        if let Some(read) = self.read.get(&Self::id(m)) {
            return Some(Rc::clone(&read.source));
        }
        let source = Rc::clone(self.ev.sources.get(&m.file)?);
        let member = match &m.member {
            None => String::new(),
            Some(name) => self.ev.member_record(&m.file, name)?,
        };
        self.read.insert(Self::id(m), Read { source: Rc::clone(&source), member, forms: BTreeSet::new() });
        for &i in source.always.iter().chain(&source.bare) {
            self.form(m, &source, i)?;
        }
        for &i in &source.bare {
            if let Some(other) = self.import(m, &source.forms[i])? {
                self.open(&other)?;
            }
        }
        Some(source)
    }

    fn form(&mut self, m: &Module, source: &Source, i: usize) -> Option<()> {
        if !self.read.get_mut(&Self::id(m))?.forms.insert(i) {
            return Some(());
        }
        // An import's own words (its file, `as`) are no names; what it gives the file's params is.
        match &source.forms[i] {
            SExpr::List(items) if matches!(items.first(), Some(SExpr::Sym(head)) if head == "import") => {
                items.iter().filter(|x| matches!(x, SExpr::List(_))).try_for_each(|x| self.expr(m, x))
            }
            // A loop makes its forms as it runs: one that loads a file or takes what an import gives is not followed.
            SExpr::List(items) if !matches!(items.first(), Some(SExpr::Sym(head)) if head != "for") => {
                self.looped = true;
                if says(items, &["import", "param"]) { None } else { self.exprs(m, items) }
            }
            form => self.expr(m, form),
        }
    }

    fn exprs(&mut self, m: &Module, all: &[SExpr]) -> Option<()> {
        all.iter().try_for_each(|e| self.expr(m, e))
    }

    fn expr(&mut self, m: &Module, e: &SExpr) -> Option<()> {
        match e {
            SExpr::Num(..) | SExpr::Str(_) => Some(()),
            SExpr::Sym(s) if s == "read-json" => None,
            SExpr::Sym(s) => {
                self.ranged |= s == "ranged";
                self.name(m, s)
            }
            SExpr::For(binds) => binds.iter().try_for_each(|b| {
                self.name(m, &b.name)?;
                self.expr(m, &b.value)
            }),
            SExpr::List(items) => match items.as_slice() {
                [SExpr::Sym(head), SExpr::Str(file)] if head == "read-json" => {
                    let (at, Val::Map(record)) = self.ev.read_json(file, &m.file).ok()? else { return None };
                    let text = encode_cacheable_args(&[Val::Map(record)])?;
                    self.records.insert(at, text);
                    Some(())
                }
                items => self.exprs(m, items),
            },
        }
    }

    /// The module an import form loads, or `None` where there is none to find (what reads it fails, and is not kept).
    fn import(&mut self, m: &Module, form: &SExpr) -> Option<Option<Module>> {
        let SExpr::List(items) = form else { return None };
        let [_, SExpr::Str(spec), rest @ ..] = items.as_slice() else { return None };
        let alias = match rest {
            [SExpr::Sym(kw), SExpr::Sym(alias), ..] if kw == "as" => Some(alias.as_str()),
            _ => None,
        };
        let ns = match (alias, m.ns.as_deref()) {
            (Some(alias), Some(outer)) => Some(format!("{outer}.{alias}")),
            (Some(alias), None) => Some(alias.to_owned()),
            (None, outer) => outer.map(str::to_owned),
        };
        let Some((path, member)) = self.ev.resolve_import(spec, &m.file).ok()? else { return Some(None) };
        let file = fs::canonicalize(&path).unwrap_or(path);
        Some(Some(Arc::new(ModuleKey { file, member: member.map(|(name, _)| name), ns })))
    }

    /// What was read, in an order of its own.
    fn say(&self, to: &mut Fingerprint) -> Option<()> {
        to.word(self.read.len() as u64);
        for ((file, member, ns), read) in &self.read {
            to.str(file.to_str()?).str(member.as_deref().unwrap_or("")).str(ns.as_deref().unwrap_or("")).str(&read.member);
            to.word(read.forms.len() as u64);
            for &i in &read.forms {
                say(&read.source.forms[i], to);
                // What the command line gives a name made here (a param, or a def that is a range).
                if let SExpr::List(items) = &read.source.forms[i]
                    && let [SExpr::Sym(_), SExpr::Sym(name), ..] = items.as_slice()
                {
                    let public = ns.as_ref().map_or_else(|| name.clone(), |ns| format!("{ns}.{name}"));
                    let given = self.ev.param_overrides.get(&public);
                    to.word(u64::from(given.is_some())).f64(given.copied().unwrap_or(0.0));
                }
            }
            // What its importer gave its params. The file exported is given nothing by an import.
            let key = ModuleKey { file: file.clone(), member: member.clone(), ns: ns.clone() };
            let Some(module) = self.ev.module_cache.get(&key) else {
                (*file == self.ev.entry_file && ns.is_none()).then_some(())?;
                continue;
            };
            for &i in &read.forms {
                if let SExpr::List(items) = &read.source.forms[i]
                    && let [SExpr::Sym(head), SExpr::Sym(name), ..] = items.as_slice()
                    && head == "param"
                {
                    to.str(&encode_cacheable_args(std::slice::from_ref(module.bindings.get(name)?))?);
                }
            }
        }
        // A name a loop makes can be given a value too, and only running it tells which: all that is given is said.
        let given: BTreeMap<_, _> = self.ev.param_overrides.iter().filter(|_| self.looped).collect();
        to.word(given.len() as u64);
        given.into_iter().for_each(|(name, value)| _ = to.str(name).f64(*value));
        to.word(self.records.len() as u64);
        for (file, text) in &self.records {
            to.str(file.to_str()?).str(text);
        }
        Some(())
    }
}

/// Whether any of `names` stands anywhere in `all`.
fn says(all: &[SExpr], names: &[&str]) -> bool {
    all.iter().any(|e| match e {
        SExpr::Sym(s) => names.contains(&s.as_str()),
        SExpr::List(items) => says(items, names),
        SExpr::For(binds) => binds.iter().any(|b| says(std::slice::from_ref(&b.value), names)),
        SExpr::Num(..) | SExpr::Str(_) => false,
    })
}

fn say(e: &SExpr, to: &mut Fingerprint) {
    match e {
        SExpr::Num(v, deg) => _ = to.word(1).f64(*v).word(u64::from(*deg)),
        SExpr::Str(s) => _ = to.word(2).str(s),
        SExpr::Sym(s) => _ = to.word(3).str(s),
        SExpr::List(items) => {
            to.word(4).word(items.len() as u64);
            items.iter().for_each(|e| say(e, to));
        }
        SExpr::For(binds) => {
            to.word(5).word(binds.len() as u64);
            for b in binds {
                to.str(&b.name).word(u64::from(b.hidden)).word(u64::from(b.text.is_some())).str(b.text.as_deref().unwrap_or(""));
                say(&b.value, to);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What each part of a model placed by its source would be kept under.
    fn keys(dir: &Path, files: &[(&str, &str)], params: &[&str]) -> BTreeMap<String, Option<u128>> {
        fs::create_dir_all(dir).unwrap();
        files.iter().for_each(|(name, text)| fs::write(dir.join(name), text).unwrap());
        let mut ev = InkEvaluator::new("refuse", &params.iter().map(|p| p.to_string()).collect::<Vec<_>>()).unwrap();
        ev.keeping = Some(1);
        // Exercise source keys directly. A supported solid now goes through the
        // construction adapter even when a source evaluator requested the scene.
        let env = ev.scope(&dir.join("m.ink")).unwrap().0;
        let Some(Val::AssemblyDef(root)) = env.get("root") else { panic!() };
        root.clauses
            .iter()
            .map(|clause| {
                let SExpr::List(items) = clause else { panic!() };
                let (name, args) = match &items[2] {
                    SExpr::Sym(n) => (n, vec![]),
                    SExpr::List(v) => {
                        let SExpr::Sym(n) = &v[0] else { panic!() };
                        (n, v[1..].iter().map(|arg| ev.eval_expr(arg, &env, &dir.join("m.ink")).unwrap()).collect())
                    }
                    _ => panic!(),
                };
                let Some(Val::BodyDef(bd)) = ev.lookup(&env, name) else { panic!() };
                (bd.name.clone(), ev.source_key(&bd, &args).map(|k| k.key))
            })
            .collect()
    }

    const MODEL: &str = r#"(import "std")
(import "lib.ink" as lib (len 60))
(import "bare.ink")
(param w 10)
(def wall 2)
(def high (+ wall 1))
(def unused 7)
(fn slab (a) (box a a deep))
(body plate (shape (slab w)))
(body post (shape (cylinder-z high 20)))
(body lone (shape (box 3 3 (get (read-json "rec.json") "h"))))
(assembly root (instance a plate) (instance b post (at (move 40 0 0))) (instance c lib.rod (at (move 80 0 0))) (instance d lone (at (move 0 40 0))))"#;
    const LIB: &str = "(import \"std\")\n(param len 40)\n(def r 3)\n(def unread 1)\n(body rod (shape (cylinder-z r len)))\n";
    const FILES: [(&str, &str); 4] = [("m.ink", MODEL), ("lib.ink", LIB), ("bare.ink", "(def deep 4)\n(def other 5)\n"), ("rec.json", r#"{"h": 6}"#)];

    #[test]
    fn a_body_is_kept_by_the_part_of_the_program_it_reads() {
        let dir = std::env::temp_dir().join(format!("ink-step-reads-{}", std::process::id()));
        let base = keys(&dir, &FILES, &[]);
        assert!(base.len() == 4 && base.values().all(Option::is_some), "{base:?}");
        // Which keys an edit of one file, or a param given, changes.
        let changed = |file: &str, from: &str, to: &str, params: &[&str]| {
            let files = FILES.map(|(name, text)| if name == file { (name, text.replacen(from, to, 1)) } else { (name, text.to_owned()) });
            assert!(files.iter().zip(FILES).any(|(a, b)| a.1 != b.1) || !params.is_empty(), "{from}");
            let now = keys(&dir, &files.each_ref().map(|(name, text)| (*name, text.as_str())), params);
            base.iter().filter(|(name, key)| now[*name] != **key).map(|(name, _)| name.clone()).collect::<Vec<_>>()
        };
        let edits: [(&str, &str, &str, &[&str]); 13] = [
            ("m.ink", "(def unused 7)", "(def unused 8)", &[]),
            ("m.ink", "(move 40 0 0)", "(move 41 0 0)", &[]),
            ("m.ink", "(def unused 7)", "(def new 1)", &[]),
            ("lib.ink", "unread 1", "unread 2", &[]),
            ("m.ink", "(param w 10)", "(param w 11)", &["plate"]),
            ("m.ink", "(box a a deep)", "(box a (+ a 1) deep)", &["plate"]),
            ("bare.ink", "deep 4", "deep 5", &["plate"]),
            ("m.ink", "(def wall 2)", "(def wall 2.5)", &["post"]),
            // The same forms in another order.
            ("m.ink", "(def wall 2)\n(def high (+ wall 1))", "(def high 3)\n(def wall 2)", &["post"]),
            ("m.ink", "(len 60)", "(len 61)", &["rod"]),
            ("lib.ink", "(def r 3)", "(def r 4)", &["rod"]),
            ("rec.json", "6", "7", &["lone"]),
            // A name replay itself says is every body's to read.
            ("m.ink", "(def unused 7)", "(fn tube (a b) (box a a b))", &["lone", "plate", "post"]),
        ];
        for (file, from, to, expected) in edits {
            assert_eq!(changed(file, from, to, &[]), expected, "{from} -> {to}");
        }
        assert_eq!(changed("m.ink", "", "", &["w=12"]), ["plate"]);
        assert_eq!(changed("m.ink", "", "", &["lib.len=12"]), ["rod"]);
        // What cannot be followed is not kept: neither the part that reads it nor, of a loop, any of its file's.
        let given = |from: &str, to: &str| {
            let text = MODEL.replacen(from, to, 1);
            assert_ne!(text, MODEL);
            keys(&dir, &[("m.ink", &text)], &[]).into_iter().filter(|(_, key)| key.is_none()).map(|(name, _)| name).collect::<Vec<_>>()
        };
        assert_eq!(given("(read-json \"rec.json\")", "(read-json (nth (vec \"rec.json\") 0))"), ["lone"]);
        assert_eq!(given("(slab w)", "(slab (if (> w 100) wire-bundle w))"), ["plate"]);
        for made in ["(import \"bare.ink\")", "(import \"bare.ink\" as b)", "(param other 20)"] {
            assert_eq!(given("(def unused 7)", &format!("(for i (vec 1) {made})")), ["lone", "plate", "post"], "{made}");
        }
        assert_eq!(given("(def unused 7)", "(for i (vec 1) (def other i))"), [""; 0]);
        // A value given to a name a loop makes, as a range or through a function that makes one.
        for made in ["(for i (vec 40) (def deep (ranged 1 i 3)))", "(fn rr (a) (ranged 1 a 3)) (for i (vec 40) (def deep (rr i)))"] {
            let text = MODEL.replacen("(import \"bare.ink\")", made, 1);
            let [plain, one, other] = [&[][..], &["deep=5"], &["deep=6"]].map(|params| keys(&dir, &[("m.ink", &text)], params));
            assert!(plain["plate"].is_some() && plain["plate"] != one["plate"] && one["plate"] != other["plate"], "{made}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    /// `-0` is another number than `0` to what may be built of it, so a body of the one is not taken for the other's.
    #[test]
    fn a_zero_and_its_negative_are_two_arguments_and_one_angle() {
        let dir = std::env::temp_dir().join(format!("ink-step-zero-{}", std::process::id()));
        let of = |u: &str| {
            let model = format!("(import \"std\")\n(body (p (u 1)) (shape (box (+ 4 (atan2 u -1)) 1 1)))\n(assembly root (instance a (p {u})))");
            let key = keys(&dir, &[("m.ink", &model)], &[])["p"].unwrap();
            let scene = InkEvaluator::new("refuse", &[]).unwrap().evaluate_file(&dir.join("m.ink"), None).unwrap_or_else(|e| panic!("{e}"));
            (key, scene.products[0].bodies[0].1.bounds().unwrap())
        };
        let (plus, minus) = (of("0"), of("-0"));
        assert!(plus.0 != minus.0 && plus.1 == minus.1 && plus.1.1[0] > 3.5, "{plus:?} {minus:?}");
        let _ = fs::remove_dir_all(dir);
    }
}
