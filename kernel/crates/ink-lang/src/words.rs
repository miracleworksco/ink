use super::*;

#[derive(Clone, Copy)]
pub(super) enum Builtin {
    Un(UnOp),
    Bin(BinOp),
    Variadic(BinOp),
    Minus,
    Select,
}

pub(super) const BUILTINS: &[(&str, Builtin)] = {
    use Builtin::*;
    &[
        ("+", Variadic(BinOp::Add)),
        ("*", Variadic(BinOp::Mul)),
        ("min", Variadic(BinOp::Min)),
        ("max", Variadic(BinOp::Max)),
        ("emax", Variadic(BinOp::Emax)),
        ("-", Minus),
        ("/", Bin(BinOp::Div)),
        ("atan2", Bin(BinOp::Atan2)),
        ("pow", Bin(BinOp::Pow)),
        ("neg", Un(UnOp::Neg)),
        ("abs", Un(UnOp::Abs)),
        ("sqrt", Un(UnOp::Sqrt)),
        ("square", Un(UnOp::Square)),
        ("exp", Un(UnOp::Exp)),
        ("ln", Un(UnOp::Ln)),
        ("sin", Un(UnOp::Sin)),
        ("cos", Un(UnOp::Cos)),
        ("tan", Un(UnOp::Tan)),
        ("floor", Un(UnOp::Floor)),
        ("deg->rad", Un(UnOp::Rad)),
        ("rad->deg", Un(UnOp::Deg)),
        ("select", Select),
    ]
};

#[inline]
pub(super) fn builtin(name: &str) -> Option<Builtin> {
    use Builtin::*;
    Some(match name {
        "+" => Variadic(BinOp::Add),
        "*" => Variadic(BinOp::Mul),
        "min" => Variadic(BinOp::Min),
        "max" => Variadic(BinOp::Max),
        "emax" => Variadic(BinOp::Emax),
        "-" => Minus,
        "/" => Bin(BinOp::Div),
        "atan2" => Bin(BinOp::Atan2),
        "pow" => Bin(BinOp::Pow),
        "neg" => Un(UnOp::Neg),
        "abs" => Un(UnOp::Abs),
        "sqrt" => Un(UnOp::Sqrt),
        "square" => Un(UnOp::Square),
        "exp" => Un(UnOp::Exp),
        "ln" => Un(UnOp::Ln),
        "sin" => Un(UnOp::Sin),
        "cos" => Un(UnOp::Cos),
        "tan" => Un(UnOp::Tan),
        "floor" => Un(UnOp::Floor),
        "deg->rad" => Un(UnOp::Rad),
        "rad->deg" => Un(UnOp::Deg),
        "select" => Select,
        _ => return None,
    })
}

pub(super) const SPECIAL: &[&str] = &[
    "let",
    "vec",
    "unit",
    "sin-cos-deg",
    "nth",
    "data",
    "warp",
    "estimate-when",
    "shape-of",
    "lambda",
    "map",
    "reduce",
    "apply",
    "range",
    "len",
    "concat",
    "char-codes",
    "slice",
    "if",
    "read-json",
    "get",
    "at",
    "axes",
    "frame-of",
    "member-frames",
    "place",
    "fold",
    "flatten",
    "bounds",
    "tag",
    "real",
    "lipschitz",
    "corner-reach",
    "grid-bake",
    "import-stl",
    "redistance",
    "study-field",
    "diff",
    "material",
    "by-body",
    "attr",
    "attr-of",
    "met-by",
    "check",
    "offset-shape",
    "error",
    "profile-reach",
    "polygon",
    "revolve-z",
    "probe",
    "relation",
    "ranged",
    "font",
    "glyph-2d",
    "glyph-metrics",
    "glyph-run",
    "glyph-reach",
];
pub(super) const FORM_FUNCTIONS: &[&str] = &[
    "vec",
    "unit",
    "nth",
    "map",
    "reduce",
    "fold",
    "flatten",
    "apply",
    "range",
    "len",
    "concat",
    "char-codes",
    "slice",
    "get",
    "warp",
    "lipschitz",
    "corner-reach",
    "offset-shape",
    "bounds",
    "profile-reach",
    "polygon",
    "revolve-z",
    "probe",
    "ranged",
    "glyph-2d",
    "glyph-metrics",
    "glyph-run",
    "glyph-reach",
];
pub(super) const COMPARISONS: &[&str] = &["<", "<=", ">", ">=", "=="];
pub(super) const CONSTANTS: &[&str] = &["x", "y", "z", "t", "pi", "inf", "true", "false"];

pub(super) fn has_point(v: &Value) -> bool {
    match v {
        Value::Point(..) => true,
        Value::Vec(items) => items.iter().any(has_point),
        _ => false,
    }
}

#[inline]
pub(super) fn is_special(name: &str) -> bool {
    matches!(
        name,
        "let"
            | "vec"
            | "unit"
            | "sin-cos-deg"
            | "nth"
            | "data"
            | "warp"
            | "estimate-when"
            | "shape-of"
            | "lambda"
            | "map"
            | "reduce"
            | "apply"
            | "range"
            | "len"
            | "concat"
            | "char-codes"
            | "slice"
            | "if"
            | "read-json"
            | "get"
            | "at"
            | "axes"
            | "frame-of"
            | "member-frames"
            | "place"
            | "fold"
            | "flatten"
            | "bounds"
            | "tag"
            | "real"
            | "lipschitz"
            | "corner-reach"
            | "grid-bake"
            | "import-stl"
            | "redistance"
            | "study-field"
            | "diff"
            | "material"
            | "by-body"
            | "attr"
            | "attr-of"
            | "met-by"
            | "check"
            | "offset-shape"
            | "error"
            | "profile-reach"
            | "polygon"
            | "revolve-z"
            | "probe"
            | "relation"
            | "ranged"
            | "font"
            | "glyph-2d"
            | "glyph-metrics"
            | "glyph-run"
            | "glyph-reach"
    )
}

#[inline]
pub(super) fn is_constant(name: &str) -> bool {
    matches!(name, "x" | "y" | "z" | "t" | "pi" | "inf" | "true" | "false")
}

#[inline]
pub(super) fn is_comparison(name: &str) -> bool {
    matches!(name, "<" | "<=" | ">" | ">=" | "==")
}

#[inline]
pub(super) fn is_reserved(name: &str) -> bool {
    builtin(name).is_some() || is_special(name) || is_constant(name) || is_comparison(name)
}

pub fn builtin_words() -> Vec<&'static str> {
    let mut words: Vec<&str> = BUILTINS.iter().map(|(n, _)| *n).chain(SPECIAL.iter().copied()).filter(|n| n.starts_with(char::is_alphabetic)).collect();
    words.sort();
    words.dedup();
    words
}

pub(super) fn reserved_hint() -> String {
    format!("the built-in names: {}; {}", CONSTANTS.join(" "), builtin_words().join(" "))
}

pub(super) fn fn_written_as_def(args: &[Sexp]) -> Option<String> {
    let names = |e: &Sexp| e.list().filter(|l| l.iter().all(|a| a.sym().is_some())).map(|l| l.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(" "));
    let (name, ps) = match args {
        [head, _] if head.list().is_some_and(|l| l.len() > 1) => {
            let all = names(head)?;
            let (n, ps) = all.split_once(' ')?;
            (n.to_string(), ps.to_string())
        }
        [n, ps, _] => (n.sym()?.to_string(), names(ps)?),
        [n, e] => match e.list()? {
            [h, ps, _] if h.sym() == Some("fn") => (n.sym()?.to_string(), names(ps)?),
            _ => return None,
        },
        _ => return None,
    };
    Some(format!("(fn {name} ({ps}) body)"))
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (mut before, mut prev): (Vec<usize>, Vec<usize>) = (Vec::new(), (0..=b.len()).collect());
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let c = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + c);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                cur[j] = cur[j].min(before[j - 2] + 1);
            }
        }
        before = std::mem::replace(&mut prev, cur);
    }
    prev[b.len()]
}

pub(super) fn std_forms() -> &'static std::sync::Arc<[Sexp]> {
    static STD: std::sync::OnceLock<std::sync::Arc<[Sexp]>> = std::sync::OnceLock::new();
    STD.get_or_init(|| parse(STD_SRC).expect("std parses").into())
}

pub(super) fn in_std(name: &str) -> bool {
    static FNS: std::sync::OnceLock<std::collections::HashSet<String>> = std::sync::OnceLock::new();
    FNS.get_or_init(|| {
        std_forms()
            .iter()
            .filter_map(|f| match f.list() {
                Some([h, n, ..]) if h.sym() == Some("fn") => n.sym().map(String::from),
                _ => None,
            })
            .collect()
    })
    .contains(name)
}

pub fn closest<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> Option<String> {
    near(name, candidates).first().map(|c| format!("did you mean '{c}'?"))
}

/// Whether a name asked for is this one, where each `*` in it stands for any run of characters, `/` among them.
pub fn matches(asked: &str, name: &str) -> bool {
    let Some((head, rest)) = asked.split_once('*') else { return asked == name };
    let Some(mut left) = name.strip_prefix(head) else { return false };
    let (middle, tail) = rest.rsplit_once('*').unwrap_or(("", rest));
    for piece in middle.split('*') {
        let Some(at) = left.find(piece) else { return false };
        left = &left[at + piece.len()..];
    }
    left.ends_with(tail)
}

/// The nearest of `names` to one that is none of them: for one with a `*`, those that have the most of what is written
/// between its stars; else as `choices`.
pub fn nearest<'a>(asked: &str, what: &str, names: impl Iterator<Item = &'a str> + Clone) -> String {
    let pieces: Vec<&str> = asked.split('*').filter(|p| p.chars().any(char::is_alphanumeric)).collect();
    let has = |name: &str| pieces.iter().filter(|p| name.contains(**p)).count();
    let most = names.clone().map(has).max().unwrap_or(0);
    if !asked.contains('*') || most == 0 {
        return choices(asked, what, names);
    }
    let near: Vec<&str> = names.filter(|n| has(n) == most).collect();
    let more = if near.len() > 3 { format!(", ... ({} like these)", near.len()) } else { String::new() };
    format!("the nearest: {}{more}", near[..near.len().min(3)].join(", "))
}

/// The name `name` may mean, else `what` lists them: a dozen and how many, of a big design's thousands.
/// A wrong name of an import (`m4.screw`) is answered with that import's (`m4.part`). Otherwise the file's
/// own names come first, then its imports', then those a form made for itself (`polygon allowance 0`).
pub fn choices<'a>(name: &str, what: &str, names: impl Iterator<Item = &'a str> + Clone) -> String {
    if let Some(near) = closest(name, names.clone()) {
        return near;
    }
    let import = name.rfind('.').map(|i| &name[..=i]);
    let theirs: Vec<&str> = names.clone().filter(|n| import.is_some_and(|i| n.starts_with(i))).collect();
    let (what, all) = match import.filter(|_| !theirs.is_empty()) {
        Some(import) => (format!("{} has", &import[..import.len() - 1]), theirs),
        None => {
            let mut all: Vec<&str> = names.collect();
            all.sort_by_key(|n| (n.contains(' '), n.contains('.')));
            (what.to_string(), all)
        }
    };
    match all.len() {
        0 => format!("{what}: none"),
        1..=12 => format!("{what}: {}", all.join(", ")),
        n => format!("{what}: {}, ... ({n} in all)", all[..10].join(", ")),
    }
}

pub(super) fn near<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let n = name.chars().count();
    let most = (n / 3).max(1);
    let mut c: Vec<(usize, &str)> = candidates
        .map(|c| (c, c.chars().count()))
        .filter(|(_, k)| k.abs_diff(n) <= most)
        .filter_map(|(c, k)| Some((edit_distance(name, c), c)).filter(|&(d, _)| d <= most && d < n.max(k)))
        .collect();
    // A typo seldom changes the first letter: 'mn' is 'mm' before 'in'.
    let first = |c: &str| c.chars().next() != name.chars().next();
    c.sort_by_key(|&(d, c)| (d, first(c), c));
    c.into_iter().map(|(_, c)| c).collect()
}

/// The attribute ink reads that `key` is one typo from, when it is none of them: `materal` is `material`.
pub(super) fn attr_typo(key: &str) -> Option<&'static str> {
    const READ: &[&str] =
        &["material", "material-note", "mass", "mass-params", "density", "tolerance", "spin-inertia", "color", "roughness", "metallic", "ratings", "no-rating", "spec", "derives"];
    let n = key.chars().count();
    (!READ.contains(&key)).then(|| READ.iter().copied().find(|r| r.len().abs_diff(n) <= 1 && edit_distance(key, r) == 1)).flatten()
}

pub(super) const BY_NAME: &str = "ink takes arguments by position, not by name (no :key or key=value)";

/// How ink writes what a name `s` was meant to be: a keyword argument or a bracketed list.
pub(super) fn misread_hint(s: &str) -> Option<&'static str> {
    let keyword = s.strip_prefix(':').is_some_and(|k| k.starts_with(char::is_alphabetic))
        || s.split_once('=').is_some_and(|(k, v)| k.starts_with(char::is_alphabetic) && !v.is_empty() && !k.ends_with(['<', '>', '!', '=']));
    if keyword {
        Some(BY_NAME)
    } else if s.contains(['[', ']', '{', '}']) || (s.len() > 1 && s.ends_with(',')) {
        Some("ink has no [ ] { } or commas: a list is (vec 1 2 3)")
    } else {
        None
    }
}

pub(super) fn comment_hint(at: &Sexp) -> Option<String> {
    let opens = |e: &Sexp| e.sym().is_some_and(|w| w.starts_with("//") || w.starts_with("/*") || w.starts_with('#'));
    (opens(at) || at.list().is_some_and(|l| l.iter().any(opens))).then(|| "a comment runs from ';' to the line's end".to_string())
}

const DRIVE: &str = "a timing belt is one drive in its assembly, after the wheels it runs round: (drive belt (timing-belt gt2-2mm 6) (pulley motor-pulley 20) (pulley driven 60) (teeth 140) (tension installed-tension 0.95)). Define installed-tension from the belt and drive requirements. Check the combined pull of both runs against the motor's radial load limit at the pulley's position on the shaft. See `ink spec --section Drives`";
const CHAIN: &str = "a roller chain is one drive in its assembly, after the sprockets it runs round: (drive chain (chain ANSI-25) (sprocket motor-sprocket 16) (sprocket driven 32) (links 48) (tension 0N 0.98)); `ink spec --section Drives`";
const WIRING: &str = "wires are one clause of their assembly, between pins its parts name with (port ...): (wiring loom (wire plus psu/out/+ lamp/in/+ (pvc-wire 20 \"red\") tie-1)); see `ink spec --section Wiring`. By themselves, connect two (port-at frame lead) ports with wire-bundle or ribbon-cable, (length MM) for a bought cable, (folded RADIUS) for a flat ribbon that creases instead of twisting, or let loose wires hang and rest by their weight with settle-wires, then use (cable-shape run) and (cut-lengths run). See `ink spec --section 'Routed wiring'`";
const CABLE: &str = "a cable or tendon is one drive in its assembly, after the wheels it runs round, in any planes: (drive tendon (cable 0.6 wire-rope-7x19) (anchor drum (vec 0 9 0)) (capstan drum 9) (sheave idler -8) (anchor link tip) (tension 20N 0.97)); `ink spec --section Drives`";

const PATTERNS: &str =
    "copies of a shape: (pattern-linear f n dx dy dz), (pattern-polar f n) about z; (for i (range n) ...) repeats forms; (bolt-pattern ...) places fasteners in an assembly";

pub(super) const CAD_WORDS: &[(&str, &[&str], &str)] = &[
    ("list", &["vec"], "a list is (vec a b ...)"),
    (
        "for",
        &["map", "reduce"],
        "in an expression, map over a list: (reduce min (map (lambda (i) (move s (* 10 i) 0 0)) (range n))); (for ...) repeats forms, at top level and among clauses",
    ),
    ("hole", &["subtract", "cylinder-z"], "a hole is the part minus a cylinder: (subtract part (move (cylinder-z r h) x y z))"),
    ("bore", &["subtract", "cylinder-z"], "a bore is the part minus a cylinder: (subtract part (move (cylinder-z r h) x y z))"),
    ("drill", &["subtract", "cylinder-z"], "a drilled hole is the part minus a cylinder: (subtract part (move (cylinder-z r h) x y z))"),
    ("cut", &["subtract"], ""),
    ("difference", &["subtract"], ""),
    ("minus", &["subtract"], ""),
    ("fillet", &["fillet-union", "corner-fillet", "smooth-union", "rounded-box"], ""),
    ("round", &["floor", "fillet-union", "corner-fillet", "smooth-union", "rounded-box"], "a number rounds as (floor (+ v 0.5)); an edge, with a fillet"),
    ("chamfer", &["chamfer-union", "chamfer-intersect"], ""),
    ("bevel", &["chamfer-union", "chamfer-intersect"], ""),
    ("extrude", &["extrude-z", "sweep", "loft-z"], ""),
    ("prism", &["extrude-z"], ""),
    ("pad", &["extrude-z"], ""),
    ("revolve", &["revolve-z"], ""),
    ("lathe", &["revolve-z"], ""),
    ("translate", &["move"], ""),
    ("rotate", &["rotate-x", "rotate-y", "rotate-z"], ""),
    ("mirror", &["mirror-x", "mirror-y", "mirror-z"], ""),
    ("cube", &["box"], ""),
    ("cuboid", &["box"], ""),
    ("block", &["box", "rounded-box"], ""),
    ("ball", &["sphere"], ""),
    ("union", &["min"], "a union is the min of its shapes: (min a b ...)"),
    ("join", &["min"], "a union is the min of its shapes: (min a b ...)"),
    ("combine", &["min"], "a union is the min of its shapes: (min a b ...)"),
    ("intersect", &["max"], "an intersection is the max of its shapes: (max a b ...)"),
    ("intersection", &["max"], "an intersection is the max of its shapes: (max a b ...)"),
    ("or", &["max"], "a condition is 1 or 0: (max a b) is a or b, (min a b) a and b"),
    ("and", &["min"], "a condition is 1 or 0: (min a b) is a and b, (max a b) a or b"),
    ("array", &["pattern-linear", "pattern-polar", "repeat-linear", "repeat-x"], PATTERNS),
    ("pattern", &["pattern-linear", "pattern-polar", "repeat-linear", "repeat-polar"], PATTERNS),
    ("repeat", &["pattern-linear", "pattern-polar", "repeat-linear", "repeat-polar"], PATTERNS),
    ("grid", &["pattern-linear", "repeat-x", "repeat-y"], "a grid is a pattern of a pattern: (pattern-linear (pattern-linear f nx dx 0 0) ny 0 dy 0)"),
    ("belt", &["timing-belt", "belt-along"], DRIVE),
    ("timing-belt-drive", &["timing-belt"], DRIVE),
    ("belt-loop", &["timing-belt", "belt-loop-path"], DRIVE),
    ("pulley-belt", &["timing-belt"], DRIVE),
    ("chain", &["roller-chain-around", "roller-chain-path"], CHAIN),
    ("roller-chain", &["roller-chain-around", "roller-chain-path"], CHAIN),
    ("sprocket", &["roller-sprocket-2d"], CHAIN),
    ("chain-loop", &["roller-chain-around"], CHAIN),
    ("wire-rope", &["wire-rope-7x19", "cable-along"], CABLE),
    ("wire", &["loose-wire", "wire-bundle", "ribbon-cable"], WIRING),
    ("ribbon", &["ribbon-cable"], WIRING),
    (
        "harness",
        &["settle-wires", "wire-bundle", "cut-lengths"],
        "a harness is a clause of an assembly: (wiring loom (wire plus psu/out/+ lamp/in/+ (pvc-wire 20 \"red\") tie-1)); see `ink spec --section Wiring`. Of cables laid by themselves it is (harness NAME CABLE); `ink spec --section Harness`",
    ),
    ("jumper", &["wire-bundle", "ribbon-cable"], WIRING),
    ("ffc", &["ribbon-cable"], WIRING),
    ("color", &["coloured"], "a loose wire's colour is (coloured COLOR); a body's is (attr color COLOR)"),
    ("colour", &["coloured"], "a loose wire's colour is (coloured COLOR); a body's is (attr color COLOR)"),
    ("crease", &["ribbon-cable", "folded"], WIRING),
    ("cable", &["wire-bundle", "ribbon-cable", "cable-along", "cable-run"], CABLE),
    ("tendon", &["cable-along", "cable-run"], CABLE),
    ("rope", &["wire-rope-7x19", "braided-rope", "rope-span"], CABLE),
    ("sheave", &["cable-wheel", "cable-along"], CABLE),
    ("capstan", &["cable-wheel", "cable-along"], CABLE),
    ("bolt-circle", &["pattern-polar", "repeat-polar"], "holes on a circle: (pattern-polar (move hole r 0 0) n); fasteners in an assembly: (bolt-pattern ...)"),
    ("hollow", &["shell"], ""),
    ("thicken", &["shell", "offset-shape"], ""),
    ("offset", &["offset-shape"], "a shape grown by d is (offset-shape f d), shrunk for d < 0"),
    ("plane", &["half-space"], ""),
    ("ring", &["ring-2d", "torus-z"], ""),
    ("annulus", &["ring-2d"], ""),
    ("hex", &["hexagon-2d"], ""),
    ("hexagon", &["hexagon-2d"], ""),
    ("cone", &["cone-z"], ""),
    ("frustum", &["cone-z"], ""),
    ("taper", &["cone-z"], ""),
    ("countersink", &["cone-z"], ""),
    ("rectangle", &["rect-2d"], ""),
    ("screw", &["thread-iso"], ""),
    ("spring", &["helix-points", "sweep"], ""),
];

pub(super) fn unknown_function_hint(name: &str, names: &[String], std_imported: bool) -> Option<String> {
    let known = |c: &str| names.iter().any(|n| n == c) || in_std(c);
    let mut pick: Vec<String> = Vec::new();
    let mut add = |c: &str| {
        if !pick.iter().any(|p| p == c) {
            pick.push(c.to_string());
        }
    };
    let words: Vec<&(&str, &[&str], &str)> = CAD_WORDS.iter().filter(|(w, ..)| name == *w || name.split('-').any(|s| s == *w || s == format!("{w}s"))).collect();
    for (_, std_names, _) in &words {
        std_names.iter().filter(|c| known(c)).for_each(|c| add(c));
    }
    if name.len() >= 3 {
        names.iter().filter(|c| c.contains('-') && !near(name, c.split('-')).is_empty()).for_each(|c| add(c));
    }
    near(name, names.iter().map(String::as_str)).into_iter().take(3).for_each(&mut add);
    if pick.is_empty() {
        return None;
    }
    pick.truncate(6);
    let quoted: Vec<String> = pick.iter().map(|c| format!("'{c}'")).collect();
    let mut hint = match quoted.as_slice() {
        [one] => format!("did you mean {one}?"),
        all => format!("did you mean one of {}?", all.join(", ")),
    };
    if let Some((.., how)) = words.iter().find(|(.., how)| !how.is_empty()) {
        hint += &format!(" ({how})");
    }
    if !std_imported && pick.iter().any(|c| in_std(c) && !names.contains(c)) {
        hint += " (std's: add (import \"std\"))";
    }
    Some(hint + " `ink std --section NAME` shows one.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_star_stands_for_any_run_of_characters() {
        let laid = "wiring:root/bay/laid/m-l";
        assert!(["wiring:*/laid/*", "*", "**m-l", "wiring:root/bay/laid/m-l*", "*laid*"].iter().all(|a| matches(a, laid)));
        assert!(["wiring:*/laid", "laid/*", "*m-l*l", "wiring:root/bay/laid", ""].iter().all(|a| !matches(a, laid)));
        assert!(!matches("ab*ba", "aba"), "the ends do not share a letter");
    }

    #[test]
    fn a_name_not_near_any_lists_a_dozen_not_thousands() {
        let many: Vec<String> = (0..2492).map(|i| format!("p{i}")).collect();
        let said = choices("depth", "Its params", many.iter().map(String::as_str));
        assert_eq!(said, "Its params: p0, p1, p2, p3, p4, p5, p6, p7, p8, p9, ... (2492 in all)");
        assert_eq!(choices("depth", "Its params", ["w", "h"].into_iter()), "Its params: w, h");
        assert_eq!(choices("widht", "Its params", ["width", "h"].into_iter()), "did you mean 'width'?");
        let mixed = ["polygon allowance 0", "m4.finish", "m4.length", "travel"];
        assert_eq!(choices("carriage", "Its params", mixed.into_iter()), "Its params: travel, m4.finish, m4.length, polygon allowance 0", "the file's own first");
        assert_eq!(choices("m4.screw-head", "Its params", mixed.into_iter()), "m4 has: m4.finish, m4.length");
        assert_eq!(closest("mn", ["in", "mm"].into_iter()).unwrap(), "did you mean 'mm'?", "a typo keeps its first letter");
    }
}
