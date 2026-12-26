//! Options that mean one thing in every command, whichever parser reads them: ink's own, a built-in tool's or an
//! external plugin's. A caller learns `--target` or `--compact` from one command and writes it to the next, so what
//! one takes the others take too, here rather than in each of them.

/// (what a caller may write, what a command may call it): read as the second by a command that takes that and not
/// the first. A name a command does take is never touched.
const MEANS: &[(&str, &str)] = &[
    ("targets", "target"),
    ("target", "targets"),
    ("t", "at-time"),
    ("at-time", "t"),
    ("at", "points"),
    ("point", "points"),
    ("origin", "from"),
    ("direction", "dir"),
    ("dist", "travel"),
    ("distance", "travel"),
    ("min", "min-wall"),
    ("name", "section"),
    ("names", "section"),
    ("list", "contents"),
    ("headings", "contents"),
    ("sections", "contents"),
];

/// The option a command that `takes` some reads `name` as.
pub fn option(name: &str, takes: impl Fn(&str) -> bool) -> &str {
    match takes(name) {
        true => name,
        false => MEANS.iter().find(|(said, means)| *said == name && takes(means)).map_or(name, |m| m.1),
    }
}

/// `words` with each option as the command that `takes` some names it. Words after `--` are not options.
pub fn words(words: &[String], takes: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out = Vec::with_capacity(words.len());
    let mut it = words.iter();
    while let Some(w) = it.next() {
        if w == "--" {
            out.push(w.clone());
            break;
        }
        let Some((name, value)) = w.strip_prefix("--").map(|o| o.split_once('=').map_or((o, None), |(k, v)| (k, Some(v)))) else {
            out.push(w.clone());
            continue;
        };
        // A plane, `--z 5` or `--plane z=5`, where it is an axis and a place along it.
        if takes("axis") && takes("at") && !takes(name) && matches!(name, "x" | "y" | "z" | "plane") {
            let value = value.or_else(|| it.next().map(String::as_str)).unwrap_or_default();
            let (axis, at) = if name == "plane" { value.split_once('=').map_or((value, None), |(k, v)| (k, Some(v))) } else { (name, Some(value)) };
            out.push(format!("--axis={axis}"));
            out.extend(at.map(|at| format!("--at={at}")));
            continue;
        }
        out.push(match (option(name, &takes), value) {
            (k, _) if k == name => w.clone(),
            (k, Some(v)) => format!("--{k}={v}"),
            (k, None) => format!("--{k}"),
        });
    }
    out.extend(it.cloned());
    out
}

/// The words to ask a tool that prints JSON its own way with, where `--compact` asks for it without whitespace: `None` where
/// it does not. `asks`: whether it prints JSON only where `--json` asks.
pub fn compact(words: &[String], asks: bool) -> Option<Vec<String>> {
    let options = words.iter().position(|w| w == "--").unwrap_or(words.len());
    let given = |k: &str| words[..options].iter().any(|w| w.strip_prefix("--").is_some_and(|o| o.split('=').next() == Some(k)));
    if !given("compact") {
        return None;
    }
    let mut asked: Vec<String> = words[..options].iter().filter(|w| !matches!(w.as_str(), "--compact" | "--compact=true")).cloned().collect();
    if asks && !given("json") && !given("format") {
        asked.push("--json".into());
    }
    asked.extend_from_slice(&words[options..]);
    Some(asked)
}

/// Runs `tool` and prints its JSON without whitespace, or what it said where that is no JSON. Its exit code.
pub fn print_compact(mut tool: std::process::Command) -> std::io::Result<i32> {
    let done = tool.stderr(std::process::Stdio::inherit()).stdin(std::process::Stdio::inherit()).output()?;
    let said = String::from_utf8_lossy(&done.stdout);
    match serde_json::from_str::<serde_json::Value>(&said) {
        Ok(v) => crate::out(&format!("{v}\n")),
        Err(_) => crate::out(&said),
    }
    Ok(done.status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spelled(line: &str, takes: &[&str]) -> String {
        words(&line.split(' ').map(str::to_owned).collect::<Vec<_>>(), |k| takes.contains(&k)).join(" ")
    }

    #[test]
    fn an_option_learnt_from_one_command_is_read_by_the_next() {
        for (line, takes, read) in [
            ("a.ink --targets root/a,root/b", &["target"][..], "a.ink --target root/a,root/b"),
            ("a.ink --target=root/a", &["targets"], "a.ink --targets=root/a"),
            ("a.ink --target root/a", &["target", "targets"], "a.ink --target root/a"),
            ("a.ink --z -3 --compact", &["axis", "at"], "a.ink --axis=z --at=-3 --compact"),
            ("a.ink --plane y=0.5", &["axis", "at"], "a.ink --axis=y --at=0.5"),
            ("a.ink --plane z --at 2", &["axis", "at"], "a.ink --axis=z --at 2"),
            ("a.ink --at 1,2,3", &["points"], "a.ink --points 1,2,3"),
            ("a.ink --at 5", &["axis", "at"], "a.ink --at 5"),
            ("a.ink --bogus 1 -- --targets", &["target"], "a.ink --bogus 1 -- --targets"),
        ] {
            assert_eq!(spelled(line, takes), read);
        }
    }

    #[test]
    fn compact_asks_a_tool_for_its_json() {
        let asked = |line: &str| compact(&line.split(' ').map(str::to_owned).collect::<Vec<_>>(), true).map(|w| w.join(" "));
        assert_eq!(asked("dfm a.ink --compact").unwrap(), "dfm a.ink --json");
        assert_eq!(asked("dfm a.ink --json --compact -- --compact").unwrap(), "dfm a.ink --json -- --compact");
        assert_eq!(asked("inspect a.ink --format csv --compact").unwrap(), "inspect a.ink --format csv");
        assert_eq!(asked("dfm a.ink"), None);
    }
}
