use ink::InkError;
use ink::lang::command::{Args, Command, Opt, Run};
use ink::lang::{Form, Package, Reader};
use ink::sexp::Sexp;
use std::sync::Arc;

mod search;

pub use ink_parts_search::{discontinued, each_on_loaders, substitution_warning, weaker_offer};
pub use search::info_trust;

pub struct Parts;

static COMMANDS: [Command; 1] = [Command {
    name: "parts",
    options: &[
        Opt::reads("family"),
        Opt::reads("limit"),
        Opt::reads("offset"),
        Opt::reads("strict"),
        Opt::reads("with"),
        Opt::reads("fields"),
        Opt::writes("export"),
        Opt::reads("help"),
    ],
    help: "Search the installed parts catalog by WORDS, numbers with units (24V, 30mm) and fields
                (bore=5, teeth=18:22). Gives each part's import path, name, numbers and frames.
                Import paths give those parts in full (or --fields compact); no words, the families.
                [--family F] (a catalog directory or a record's family) [--limit N] (default 10)
                [--offset N] (skip N) [--strict] (return only parts matching every term)
                [--with port] (only parts a wire goes on; --with hold: that hold one)
                [--export FILE] (write what it searches and shows, every part;
                given import paths, it loads only those) [--help] (the whole usage)",
    tool: r#"Searches the parts catalog by words, numbers with units (24V, 30mm) and fields (bore=5, teeth=18:22), given as {"query": "608 bearing"}. Use info PATHS with fields compact for frames or full for sources, with per-path errors; no words, the families. {"family": "bearing", "limit": 10, "offset": 10, "strict": true, "with": "port"}"#,
    run: Run::Words { run: search::cmd_parts, here: searched_here },
}];

fn searched_here(a: &Args) -> bool {
    a.get("help").is_some() || a.get("export").is_none()
}

/// `ink parts --help` (`-h`, `help`): printed as it is, needing no catalog installed.
pub(crate) const HELP: &str = r#"usage: ink parts [WORDS] [KEY=VALUE|KEY=LO:HI ...] [--family F] [--limit N] [--offset N] [--strict]
                 [--with port|hold]

Searches the parts catalog installed (parts/ in the first directory of INK_PATH holding one),
or where none is, the one at https://ink.parts, and answers in JSON.

  ink parts                        the families, with how many parts each has: parts_indexed in
                                   all, parts_standalone (a file of their own) and parts_virtual
                                   (generated from a families.json)
  ink parts --family F             family F's parts by name, and the import path they share
                                   (F: a catalog directory, or a record's family)
  ink parts WORDS [KEY=VALUE ...]  the best matches first: each its import path, name, offers,
                                   the numbers its terms matched, params and frames by name.
                                   WORDS are names, makers' and suppliers' numbers and numbers
                                   with units (608 bearing, M3 socket head, 24V, 30mm, 5/8");
                                   KEY=VALUE and KEY=LO:HI match a record's numbers
                                   (bore=5, teeth=18:22)
  ink parts parts/FAMILY/NAME.ink  those parts in full: the record's summary, sources, offers,
                                   params, and every frame with its origin and axes

  ink parts info PATHS --fields compact --compact   frame axes and evidence in minified JSON
  ink parts bearing for 8 mm shaft in 22 mm housing rating=life
  ink parts 19T GT2 pulley 5mm bore
  ink parts limit switch --with port

Bearing fits, pulley teeth and servo splines are field constraints. Alternatives say which
field would change. A requested rating ranks rules ahead of unknowns in relevance ties.
Use list for families or search WORDS for the same search.

Options:
  --family F     only family F's parts
  --limit N      show N matches (default 10)
  --offset N     skip the first N matches (an answer's "more" says the next)
  --fields MODE  for info PATHS, compact keeps frame axes, fields, suppliers, ratings and trust score;
                 full (default) adds sources and caveats. Bad paths appear in errors alongside parts.
  --strict       only return parts matching every term (no partial fallbacks)
  --with port    only parts that say where a wire goes and what its pins do; --with hold, only
                 those that hold a wire (tie mounts, clips, glands). A match names its ports and
                 holds; a part without says nothing of them: give it yours, (port ...) on a body
  --export FILE  write every part as the search reads and shows it, and the catalog's text
                 files, to FILE (requires an installed catalog). Given import paths, load only those.
  -h, --help     this text

Family members: a directory's families.json generates parts from one family file
(parts/FAMILY/TEMPLATE.ink). Such a member has no .ink or .json file of its own on disk, so ls
does not find it: its answers say "virtual": true and its "family_template". It imports as any
part does. Substitute the import path from your search result in

  (import "parts/FAMILY/NAME.ink" as item)

A part found imports where ink finds the catalog: its directory on INK_PATH, else ink.parts.
The reference: ink spec --section 'parts package' (as the parts plugin: --section Parts)
"#;

impl Package for Parts {
    fn name(&self) -> &'static str {
        "parts"
    }
    fn forms(&self) -> &'static [&'static str] {
        &[]
    }

    fn parts_with_estimates(&self, doc: &ink::lang::Doc, items: &[ink::lang::Item]) -> Vec<String> {
        search::parts_with_estimates(doc, items)
    }
    fn code(&self) -> Option<u128> {
        Some(crate::code())
    }
    fn read(&self, _: &mut Reader, _: &Sexp, head: &str, _: &[Sexp]) -> Result<Arc<dyn Form>, InkError> {
        Err(InkError::msg(format!("the parts package reads no form '{head}'")))
    }
    fn commands(&self) -> &'static [Command] {
        &COMMANDS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_is_a_process() {
        let here = |argv: &str| searched_here(&Args::parse(&argv.split(' ').map(String::from).collect::<Vec<_>>()));
        assert!(here("parts 608 bearing --limit=3 --compact"));
        assert!(here("parts --family=nema"));
        assert!(!here("parts --export=x.json --compact"));
        assert!(!here("parts 608 --export x.json"));
        assert!(here("parts --export x.json --help"), "help is answered here, never written");
    }
}

// `code()` (build.rs), last so it hashes the rest of the crate.
include!(concat!(env!("OUT_DIR"), "/code.rs"));
