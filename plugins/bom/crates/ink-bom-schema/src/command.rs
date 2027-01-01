//! The `ink` commands a parts list hands a person. Each runs as printed: on the list's own file, at what its numbers were
//! worked out with, its words quoted for a shell.

use crate::{BomReport, MachinedPart, PrintPart, markdown};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// What a list was worked out with, other than what its file has.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MadeWith {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<GivenParam>,
    /// The moment, s, of a model that starts at another than 0.
    #[serde(default, skip_serializing_if = "is_start")]
    pub t: f64,
}

/// `--param NAME=VALUE`, `value` as Ink reads that. `number` is what a number is in Ink's own unit, where
/// the param takes one with no unit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GivenParam {
    pub name: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<f64>,
}

fn is_start(t: &f64) -> bool {
    *t == 0.0
}

/// How to make a part's own file.
#[derive(Clone, Debug, PartialEq)]
pub struct MakeFile {
    /// In Markdown: the command, and what it cannot say.
    pub how: String,
    pub file: String,
}

/// `word` as one word of a POSIX shell.
pub fn shell_word(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if !word.is_empty() && word.chars().all(plain) { word.to_owned() } else { format!("'{}'", word.replace('\'', r"'\''")) }
}

impl MadeWith {
    /// The options that give another command the same: none, where the file was read as it is.
    pub fn options(&self) -> String {
        self.with_moment("--t")
    }

    fn with_moment(&self, flag: &str) -> String {
        let mut out: Vec<String> = self.params.iter().map(|p| format!("--param {}", shell_word(&format!("{}={}", p.name, p.value)))).collect();
        out.extend((self.t != 0.0).then(|| format!("{flag} {}", self.t)));
        out.join(" ")
    }
}

/// A list's file, and the options to give with it for the same numbers.
fn source(file: &str, options: Option<String>) -> String {
    let file = shell_word(&if file.starts_with('-') { format!("./{file}") } else { file.to_owned() });
    match options.filter(|o| !o.is_empty()) {
        Some(options) => format!("{file} {options}"),
        None => file,
    }
}

/// What to call the file of `part`.
pub fn file_named(part: &str, ext: &str) -> String {
    format!("{}.{ext}", stem(part))
}

fn stem(part: &str) -> String {
    let stem: String = part.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c.to_ascii_lowercase() } else { '-' }).collect();
    match stem.trim_matches('-') {
        "" => "part".to_owned(),
        stem => stem.to_owned(),
    }
}

impl BomReport {
    /// What to call the file of the part `id`: no two parts of a list have one name, so neither is made over the other.
    fn file_of(&self, id: &str, ext: &str) -> String {
        let mut taken: HashSet<String> = HashSet::new();
        let parts = self.print_3d.iter().map(|p| (&p.id, &p.name, p.body_target_name())).chain(self.cnc_laser.iter().map(|p| (&p.id, &p.name, p.body_target_name())));
        for (of, name, target) in parts {
            let base = stem(target.filter(|t| t.contains('/')).unwrap_or(name));
            let mut own = base.clone();
            let mut n = 1;
            while !taken.insert(own.clone()) {
                n += 1;
                own = format!("{base}-{n}");
            }
            if of == id {
                return format!("{own}.{ext}");
            }
        }
        file_named(id.strip_prefix("custom:").unwrap_or(id), ext)
    }

    pub fn print_file(&self, part: &PrintPart) -> Option<MakeFile> {
        let (body, file) = (shell_word(part.body_target_name()?), self.file_of(&part.id, "stl"));
        Some(self.make_file(format!("ink mesh {} --target {body} --out {file}", self.source()), file, None))
    }

    /// The flat profile of a sheet cut straight through, and any other part as a solid, or this one for a shop that takes
    /// no profile (`solid`).
    pub fn machined_file(&self, part: &MachinedPart, solid: bool) -> Option<MakeFile> {
        let body = shell_word(part.body_target_name()?);
        if !solid && let Some(axis) = part.dxf_axis() {
            let file = self.file_of(&part.id, "dxf");
            return Some(self.make_file(format!("ink slice {} --target {body} --axis {} --cut-only --out {file}", self.source(), shell_word(axis)), file, None));
        }
        let file = self.file_of(&part.id, "step");
        let mut made = self.made_with.clone();
        let mut others = Vec::new();
        for p in made.iter_mut().flat_map(|m| &mut m.params) {
            match p.number {
                // (It reads a number with no unit.)
                Some(x) => p.value = x.to_string(),
                None => others.push(p.name.clone()),
            }
        }
        let note = (!others.is_empty()).then(|| {
            let names = others.join(", ");
            format!("`ink step export` takes only plain numbers, and not {names}: write that in the file as its default first, and leave its `--param` out.")
        });
        Some(self.make_file(format!("ink step export {} {file} --target {body}", source(&self.source_file, made.map(|m| m.options()))), file, note))
    }

    fn source(&self) -> String {
        source(&self.source_file, self.made_with.as_ref().map(MadeWith::options))
    }

    /// The command that makes this list again for `units` builds, in Markdown.
    pub(crate) fn list_command(&self, units: usize) -> String {
        let file = source(&self.source_file, self.made_with.as_ref().map(|m| m.with_moment("--at-time")));
        let target = self.target.as_ref().map_or_else(String::new, |t| format!(" --target {}", shell_word(t)));
        markdown::code(&format!("ink bom {file}{target} --units {units}"))
    }

    fn make_file(&self, command: String, file: String, note: Option<String>) -> MakeFile {
        let unknown = "This list does not say which `--param` values it was made with: add them, or make the list again.";
        let note = note.or_else(|| self.made_with.is_none().then(|| unknown.to_owned()));
        MakeFile { how: format!("{}.{}", markdown::code(&command), note.map_or_else(String::new, |n| format!(" {n}"))), file }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_quoted_where_a_shell_would_read_more_in_it() {
        for (word, quoted) in [
            ("lid.ink", "lid.ink"),
            ("w=3.5mm", "w=3.5mm"),
            ("my lid.ink", "'my lid.ink'"),
            ("sign=It's $5", r"'sign=It'\''s $5'"),
            ("sign=\"a, b\"", "'sign=\"a, b\"'"),
            ("", "''"),
        ] {
            assert_eq!(shell_word(word), quoted);
        }
    }

    #[test]
    fn a_list_that_does_not_say_what_it_was_made_with_says_so_beside_a_command() {
        let part: PrintPart = serde_json::from_str(r#"{"id": "custom:lid", "name": "Lid A", "quantity": 1, "material": "pla"}"#).unwrap();
        let mut list = BomReport { source_file: "box.ink".into(), print_3d: vec![part.clone()], ..Default::default() };
        let how = list.print_file(&part).unwrap().how;
        assert!(how.starts_with("`ink mesh box.ink --target lid --out lid-a.stl`. This list does not say"), "{how}");
        list.made_with = Some(MadeWith { params: vec![GivenParam { name: "w".into(), value: "3in".into(), number: Some(76.2) }], t: 0.5 });
        assert_eq!(list.print_file(&part).unwrap().how, "`ink mesh box.ink --param w=3in --t 0.5 --target lid --out lid-a.stl`.");
    }

    #[test]
    fn a_generated_part_can_take_its_name_from_the_other_hand() {
        let mut bracket = PrintPart { id: "custom:root/reflected".into(), instance_paths: vec!["root/normal".into()], ..Default::default() };
        assert_eq!(bracket.body_target_name(), Some("root/normal"));
        bracket.instance_paths.clear();
        assert_eq!(bracket.body_target_name(), None);
        bracket.id = "mirror:root/reflected".into();
        bracket.instance_paths.push("root/reflected".into());
        assert_eq!(bracket.body_target_name(), None);
    }

    #[test]
    fn no_two_parts_are_made_into_one_file() {
        let part = |id: &str, name: &str| -> PrintPart { serde_json::from_value(serde_json::json!({"id": id, "name": name, "quantity": 1})).unwrap() };
        let parts = vec![part("custom:lid", "lid"), part("custom:Lid", "Lid"), part("custom:q.lid", "lid"), part("custom:lid-2", "lid-2")];
        let list = BomReport { print_3d: parts.clone(), ..Default::default() };
        let files: Vec<String> = parts.iter().map(|p| list.print_file(p).unwrap().file).collect();
        assert_eq!(files, ["lid.stl", "lid-2.stl", "lid-3.stl", "lid-2-2.stl"]);
    }
}
