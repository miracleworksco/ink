use ink::lang::command::Command;
use ink::lang::sexp::Sexp;
use ink::lang::{Form, InkError, Package, Reader, Value};
use std::sync::Arc;

pub struct Withheld {
    pub name: &'static str,
    pub what: &'static str,
    pub forms: &'static [&'static str],
    pub values: &'static [&'static str],
    pub commands: &'static [Command],
}

pub static WITHHELD: [&Withheld; 1] = [&LEAST_TIME];

static LEAST_TIME: Withheld =
    Withheld { name: "least-time", what: "the least time to run a path within its actuators' limits", forms: &[], values: &["least-time"], commands: &[] };

impl Withheld {
    fn says(&self, used: &str) -> String {
        format!("{used} is not in this release of ink: {} is held back until it is ready to rely on", self.what)
    }
}

impl Package for Withheld {
    fn name(&self) -> &'static str {
        self.name
    }

    fn forms(&self) -> &'static [&'static str] {
        self.forms
    }

    /// This file, this package's fields, and the language: ink-ext has no `code()` (the crates of its commands have none).
    fn code(&self) -> Option<u128> {
        let mut fp = ink::graph::Fingerprint::default();
        fp.raw(include_bytes!("withheld.rs")).key(ink::code()).str(self.name).str(self.what).word(self.forms.len() as u64);
        for f in self.forms {
            fp.str(f);
        }
        fp.word(self.values.len() as u64);
        for v in self.values {
            fp.str(v);
        }
        Some(fp.value())
    }

    fn values(&self) -> &'static [&'static str] {
        self.values
    }

    fn commands(&self) -> &'static [Command] {
        self.commands
    }

    fn read(&self, r: &mut Reader, form: &Sexp, head: &str, _: &[Sexp]) -> Result<Arc<dyn Form>, InkError> {
        Err(r.err(form, self.says(&format!("({head} ...)"))))
    }

    fn value(&self, r: &mut Reader, e: &Sexp, head: &str, _: &[Sexp]) -> Result<Value, InkError> {
        Err(r.err(e, self.says(&format!("({head} ...)"))))
    }
}
