//! The operator's `printers.json`: which printers there are, and what each may be asked to print.

use super::bambu::Bambu;
use super::moonraker::Moonraker;
use super::octoprint::OctoPrint;
use super::printers::{HttpSetup, Printer};
use super::prusalink::PrusaLink;
use super::{Error, Result, problem};
use crate::profile::BuiltInProfile;
use serde_json::{Map, Value};
use std::fmt::Write;
use std::path::Path;
use std::sync::Mutex;

/// One printer: how the operator set it up, and how to reach it.
pub struct Entry {
    pub config: Config,
    pub device: Box<dyn Printer>,
    /// Held from the first check of a printer to the last thing sent to it.
    pub(super) lock: Mutex<()>,
}

impl Entry {
    pub fn new(config: Config, device: Box<dyn Printer>) -> Self {
        Self { config, device, lock: Mutex::new(()) }
    }
}

/// Every printer, in the operator's order.
pub struct Registry(Vec<Entry>);

impl Registry {
    pub fn new(entries: Vec<Entry>) -> Self {
        Self(entries)
    }

    /// Reads the file at `path`. `secret` looks up a credential by its `secret_env` name: the
    /// file itself never holds one.
    pub fn load(path: &Path, secret: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let Some(entries) = std::fs::read(path).ok().and_then(|text| serde_json::from_slice::<Value>(&text).ok()) else {
            return problem("invalid printer registry JSON");
        };
        let Value::Array(entries) = entries else { return problem("printer registry must be a JSON array") };
        let mut registry = Self(Vec::new());
        for entry in entries {
            let Value::Object(entry) = entry else { return problem("each printer registry entry must be an object") };
            let config = Config::check(entry)?;
            if registry.get(&config.id).is_some() {
                return problem("invalid or duplicate printer id");
            }
            let device = config.connect(&secret)?;
            registry.0.push(Entry::new(config, device));
        }
        Ok(registry)
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.0.iter().find(|entry| entry.config.id == id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Entry> {
        self.0.iter()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Driver {
    Moonraker,
    OctoPrint,
    PrusaLink,
    Bambu,
}

impl Driver {
    pub fn name(self) -> &'static str {
        match self {
            Self::Moonraker => "moonraker",
            Self::OctoPrint => "octoprint",
            Self::PrusaLink => "prusalink",
            Self::Bambu => "bambu",
        }
    }

    fn settings(self) -> &'static [&'static str] {
        match self {
            Self::Moonraker | Self::OctoPrint => &["url"],
            Self::PrusaLink => &["url", "username"],
            Self::Bambu => &["host", "serial"],
        }
    }
}

/// One entry of `printers.json`, checked.
#[derive(Clone, Debug)]
pub struct Config {
    pub id: String,
    pub driver: Driver,
    /// The built-in profile's own name, whatever alias the file used.
    pub machine: String,
    pub material: String,
    fields: Map<String, Value>,
}

impl Config {
    pub fn check(mut fields: Map<String, Value>) -> Result<Self> {
        let text = |key: &str| fields.get(key).and_then(Value::as_str);
        let Some(id) = text("id").filter(|id| (1..=48).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))) else {
            return problem("invalid or duplicate printer id");
        };
        let drivers = [Driver::Moonraker, Driver::OctoPrint, Driver::PrusaLink, Driver::Bambu];
        let Some(driver) = drivers.into_iter().find(|driver| Some(driver.name()) == text("driver")) else { return problem("unknown printer driver") };
        let known = |key: &str| ["id", "driver", "machine", "material", "secret_env", "certificate"].contains(&key) || driver.settings().contains(&key);
        if !fields.keys().all(|key| known(key)) {
            return problem("unknown setting in printer registry entry");
        }
        const INCOMPATIBLE: &str = "unknown setting or incompatible printer profile";
        let (Some(profile), Some(material)) = (text("machine").and_then(BuiltInProfile::lookup), text("material")) else { return problem(INCOMPATIBLE) };
        let machine = profile.id;
        if !profile.qualification.managed_service_drivers.iter().any(|managed| managed == driver.name()) {
            // It may be sliced for, but no print is sent until supervised trials (GRADUATION.md).
            if driver == Driver::Bambu && profile.vendor == "Bambu Lab" {
                return problem(format!("machine preset '{machine}' is verified for file export only; managed Bambu LAN control currently supports only 'x2d'"));
            }
            return problem(INCOMPATIBLE);
        }
        if !profile.supported_materials.iter().any(|supported| supported == material) {
            if !["pla", "petg", "abs"].contains(&material) {
                return problem(INCOMPATIBLE);
            }
            return problem(format!("machine preset '{machine}' does not support {material}; use {}", profile.supported_materials.join(" or ")));
        }
        let (id, material) = (id.to_owned(), material.to_owned());
        fields.insert("machine".into(), Value::String(machine.clone()));
        Ok(Self { id, driver, machine, material, fields })
    }

    /// A setting's text, or None when it is left out. Anything but text is refused.
    fn text(&self, key: &str) -> Result<Option<&str>> {
        match self.fields.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => problem(match key {
                "url" => "expected an HTTP(S) printer origin",
                "username" => "invalid printer username",
                "host" => "invalid printer host",
                "serial" => "invalid serial",
                "certificate" => "invalid printer TLS certificate path",
                _ => "unknown setting or incompatible printer profile",
            }),
        }
    }

    fn connect(&self, lookup: impl Fn(&str) -> Option<String>) -> Result<Box<dyn Printer>> {
        let secret = match self.fields.get("secret_env") {
            None => None,
            Some(Value::String(name)) if !name.is_empty() && !name.contains(['=', '\0']) => {
                Some(lookup(name).filter(|secret| !secret.is_empty()).ok_or_else(|| Error::Problem("missing printer credential".into()))?)
            }
            Some(_) => return problem("invalid secret_env name"),
        };
        check_secret(secret.as_deref())?;
        let (certificate, secret) = (self.text("certificate")?, secret.as_deref());
        if self.driver == Driver::Bambu {
            return Ok(Box::new(Bambu::new(self.text("host")?, self.text("serial")?, certificate, secret)?));
        }
        let setup = HttpSetup { machine: &self.machine, url: self.text("url")?, certificate, username: self.text("username")?, secret };
        Ok(match self.driver {
            Driver::Moonraker => Box::new(Moonraker::new(&setup)?),
            Driver::OctoPrint => Box::new(OctoPrint::new(&setup)?),
            _ => Box::new(PrusaLink::new(&setup)?),
        })
    }

    /// Names this exact configuration in the queue: a job sliced under another is refused. Queues
    /// from the Python server have the same names, which hash Python's own JSON text.
    pub fn fingerprint(&self) -> String {
        let mut fields: Vec<_> = self.fields.iter().collect();
        fields.sort_unstable_by_key(|(key, _)| *key);
        let mut text = String::from("{");
        for (key, value) in fields {
            if text.len() > 1 {
                text += ", ";
            }
            quote(&mut text, key);
            text += ": ";
            match value {
                Value::String(value) => quote(&mut text, value),
                value => text += &value.to_string(),
            }
        }
        text += "}";
        super::hex(ring::digest::digest(&ring::digest::SHA256, text.as_bytes()).as_ref())
    }
}

/// Refuses a credential that could end the header or line of a protocol it goes into.
pub(super) fn check_secret(secret: Option<&str>) -> Result<()> {
    if secret.is_some_and(|secret| secret.contains(['\r', '\n', '\0'])) { problem("invalid printer credential") } else { Ok(()) }
}

/// Appends a JSON string as Python writes it, in ASCII only.
fn quote(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => *out += "\\n",
            '\r' => *out += "\\r",
            '\t' => *out += "\\t",
            '\x08' => *out += "\\b",
            '\x0c' => *out += "\\f",
            ' '..='~' => out.push(c),
            c => c.encode_utf16(&mut [0; 2]).iter().for_each(|unit| write!(out, "\\u{unit:04x}").expect("a String takes any text")),
        }
    }
    out.push('"');
}
