use super::{COMMANDS, check_share, share_error};
use ink::InkError;
use ink::lang::command::{Args, Command};
use ink::lang::{Form, Package, Reader};
use ink::sexp::Sexp;
use std::sync::Arc;

pub struct Share;

impl Package for Share {
    fn name(&self) -> &'static str {
        "share"
    }

    // As for ink-ext's Withheld, only this file and ink can affect a load.
    // The viewport and the rest of the exporter run only on the share command.
    fn code(&self) -> Option<u128> {
        Some(ink::graph::Fingerprint::default().key(ink::code()).raw(include_bytes!("package.rs")).value())
    }

    fn forms(&self) -> &'static [&'static str] {
        &[]
    }

    fn read(&self, _: &mut Reader, _: &Sexp, head: &str, _: &[Sexp]) -> Result<Arc<dyn Form>, InkError> {
        Err(InkError::msg(format!("the share package reads no form '{head}'")))
    }

    fn commands(&self) -> &'static [Command] {
        &COMMANDS
    }

    fn check_command(&self, cmd: &str, a: &Args) -> Result<(), InkError> {
        if cmd != "share" {
            return Ok(());
        }
        check_share(a).map_err(|e| share_error(e, a))
    }
}
