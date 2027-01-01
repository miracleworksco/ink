//! Refusals and where they arose: the instance path, the part's definition and the innermost
//! named `fn`, each with its source line, so an agent can act on the first refusal.

use super::*;

/// Structured Class 2 / Class 3 refusal (never silently approximated!).
#[derive(Clone, Debug, Serialize)]
pub struct Refusal {
    pub op: String,
    pub category: String,
    pub message: String,
    pub route_to: String,
    /// The assembly instance path whose shape refused (`root/idler-pin`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// The body or assembly definition that refused, and where it is written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<Site>,
    /// The innermost named Ink `fn` the refusal arose in (not one it only passed through).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_fn: Option<Site>,
    /// The operation's own message, kept when a std helper restates the refusal in its terms.
    #[serde(skip)]
    pub detail: Option<String>,
    /// If this refusal arose from `(max solid opaque)` (a pure subset of `solid`, e.g. a surface
    /// lettering inlay), holds `solid`'s ID so an enclosing union containing `solid` absorbs it
    /// via the exact lattice identity `min(U, max(A, B)) ≡ U` for `A ⊆ U`.
    #[serde(skip)]
    pub subset_of: Option<u64>,
    /// Sets the refused shape is known to hold and to lie in (see `bounds`).
    #[serde(skip)]
    pub bounds: Option<Rc<super::bounds::Bounds>>,
}

/// A named definition and the source line it starts on.
#[derive(Clone, Debug, Serialize)]
pub struct Site {
    /// `body`, `assembly` or `fn`.
    pub kind: String,
    pub name: String,
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

impl Site {
    /// The `(KIND NAME ...)` definition in `file`, its line found by `locate`.
    pub fn of(kind: &str, name: &str, file: &Path) -> Self {
        Self { kind: kind.to_string(), name: name.to_string(), file: file.display().to_string(), line: None }
    }

    /// Finds the line it starts on (read only when reported).
    fn locate(&mut self) {
        let src = if self.file == "std.ink" { Some(STD_SRC.to_string()) } else { fs::read_to_string(&self.file).ok() };
        self.line = src.and_then(|s| def_line(&s, &self.kind, &self.name));
    }
}

impl std::fmt::Display for Site {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let file = Path::new(&self.file).file_name().map_or(self.file.clone(), |n| n.to_string_lossy().into_owned());
        match self.line {
            Some(l) => write!(f, "{} `{}` at {file}:{l}", self.kind, self.name),
            None => write!(f, "{} `{}` in {file}", self.kind, self.name),
        }
    }
}

/// The 1-based line of `(KIND NAME` (or `(KIND (NAME` for a parameterized one) in `src`.
fn def_line(src: &str, kind: &str, name: &str) -> Option<usize> {
    let open = format!("({kind}");
    src.lines()
        .position(|l| {
            let Some(rest) = l.trim_start().strip_prefix(&open) else { return false };
            let rest = rest.trim_start().trim_start_matches('(');
            rest.strip_prefix(name).is_some_and(|after| after.is_empty() || after.starts_with(|c: char| c.is_whitespace() || c == ')'))
        })
        .map(|i| i + 1)
}

impl Refusal {
    pub fn new(op: impl Into<String>, category: impl Into<String>, message: impl Into<String>, route_to: impl Into<String>) -> Self {
        Self {
            op: op.into(),
            category: category.into(),
            message: message.into(),
            route_to: route_to.into(),
            instance: None,
            part: None,
            in_fn: None,
            detail: None,
            subset_of: None,
            bounds: None,
        }
    }

    /// The refusal as a field is read: a leaf an offset consumed is empty only as a region (to a
    /// union, a subtraction, a move); summed, scaled or complemented its field is needed, which
    /// is refused.
    pub fn read_as_field(mut self) -> Self {
        if self.category == OFFSET_GONE {
            self.category = "class-2-offset".into();
        }
        self.subset_of = None;
        self.bounds = None;
        self
    }

    /// Finds the source lines of where it arose (read only when reported).
    pub fn locate(&mut self) {
        for s in [&mut self.part, &mut self.in_fn].into_iter().flatten() {
            s.locate();
        }
    }

    /// The message with where it arose: `root/pin: MSG (body `pin` at m.ink:3; in fn `f` at lib.ink:9)`.
    pub fn located_message(&self) -> String {
        let mut at = Vec::new();
        if let Some(p) = &self.part {
            at.push(p.to_string());
        }
        if let Some(f) = &self.in_fn {
            at.push(format!("in {f}"));
        }
        let head = match &self.instance {
            Some(i) => format!("{i}: {}", self.message),
            None => self.message.clone(),
        };
        if at.is_empty() { head } else { format!("{head} ({})", at.join("; ")) }
    }
}

impl EvalError {
    /// The error located at the instance `path` (when placed in an assembly) of `part`: a
    /// refusal keeps the innermost place it has, a runtime error says it first.
    pub(crate) fn at_part(self, path: Option<&str>, part: impl FnOnce() -> Site) -> Self {
        match self {
            EvalError::Refused(mut r) => {
                if r.part.is_none() {
                    r.part = Some(part());
                    if r.instance.is_none() {
                        r.instance = path.map(str::to_string);
                    }
                }
                EvalError::Refused(r)
            }
            // Already located, by an instance inside this one.
            EvalError::Runtime(m) if path.is_some_and(|p| m.starts_with(&format!("{LOCATED}{p}/"))) => EvalError::Runtime(m),
            EvalError::Runtime(m) => {
                let mut site = part();
                site.locate();
                EvalError::Runtime(match path {
                    Some(p) => format!("{LOCATED}{p} ({site}): {m}"),
                    None => format!("{LOCATED}{site}: {m}"),
                })
            }
        }
    }
}

/// How a located runtime error starts.
const LOCATED: &str = "at ";

impl Closure {
    /// `r` located in this fn when it arose here: a named fn none of whose arguments had
    /// already refused (a fn that only passes a refusal on is not where it arose).
    pub(super) fn arose_in(&self, mut r: Refusal, args: &[Val]) -> Refusal {
        fn refused(v: &Val) -> bool {
            match v {
                Val::Opaque(_) => true,
                Val::Vec(vs) => vs.iter().any(refused),
                _ => false,
            }
        }
        if r.in_fn.is_none() && !self.name.is_empty() && r.category != EVAL_ERROR && !args.iter().any(refused) {
            r.in_fn = Some(Site::of("fn", &self.name, &self.source_file));
            if r.op == "atan2" && matches!(self.name.as_str(), "involute-external-2d" | "involute-ring-2d") && Rc::ptr_eq(&self.env, &std_lib().env) {
                r.route_to = if self.name == "involute-external-2d" && level() >= 0.0 {
                    "For nonnegative field levels with gaps between the tooth roots, try --freeform for a fitted STEP profile. Use `ink mesh` for a faceted model."
                } else {
                    "Use `ink mesh` for a faceted model."
                }
                .into();
                r.message = format!("This involute gear tooth profile has no exact analytic STEP representation. {}", r.route_to);
            }
        }
        r
    }

    /// `v` with each refusal it is or holds (a catalog part's `(vec shape color ...)`) located.
    pub(super) fn locate_refusals(&self, v: Val, args: &[Val]) -> Val {
        fn unlocated(v: &Val) -> bool {
            match v {
                Val::Opaque(r) => r.in_fn.is_none(),
                Val::Vec(vs) => vs.iter().any(unlocated),
                _ => false,
            }
        }
        if self.name.is_empty() || !unlocated(&v) {
            return v;
        }
        match v {
            Val::Opaque(r) => Val::Opaque(self.arose_in(r, args)),
            Val::Vec(vs) => Val::Vec(vs.into_iter().map(|x| self.locate_refusals(x, args)).collect()),
            v => v,
        }
    }
}
