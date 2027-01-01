//! Embedded vendor logos, CAD part-kind line-art glyphs, and inline SVG data-URI stylesheet generation.

use std::collections::BTreeSet;
use std::fmt::Write;

use super::text::esc;

/// A vendor Ink knows by sight: its logo drawn for light and for dark pages.
pub struct Vendor {
    pub key: &'static str,
    pub name: &'static str,
    pub(super) light: &'static str,
    pub(super) dark: &'static str,
    /// Height in px at row size, tuned so every logo carries the same visual weight.
    height: f32,
    /// The logo is a mark without the name, so the name is set beside it.
    mark_only: bool,
}

macro_rules! vendor {
    ($key:literal, $name:literal, $height:literal, $mark_only:literal) => {
        Vendor {
            key: $key,
            name: $name,
            light: include_str!(concat!("../assets/logos/", $key, "-light.svg")),
            dark: include_str!(concat!("../assets/logos/", $key, "-dark.svg")),
            height: $height,
            mark_only: $mark_only,
        }
    };
}

/// Every vendor with an embedded logo. Any other vendor is set as its name in the UI sans.
pub const VENDORS: &[Vendor] = &[
    vendor!("cubemars", "CubeMars", 22.0, false),
    vendor!("mcmaster", "McMaster-Carr", 13.0, false),
    vendor!("wcp", "WestCoast Products", 28.0, true),
    vendor!("oshcut", "OSH Cut", 21.0, false),
    vendor!("slant3d", "Slant 3D", 30.0, false),
    vendor!("sendcutsend", "SendCutSend", 17.0, false),
    vendor!("andymark", "AndyMark", 19.0, false),
    vendor!("gobilda", "goBILDA", 30.0, false),
    vendor!("servocity", "ServoCity", 24.0, false),
    vendor!("thorlabs", "Thorlabs", 14.0, false),
];

/// Look a vendor up by any spelling of its name (`McMaster-Carr`, `mcmaster carr`, `WCP`).
pub fn vendor(name: &str) -> Option<&'static Vendor> {
    let name = canonical_vendor(name);
    VENDORS.iter().find(|vendor| vendor.name == name)
}

/// Every vendor's canonical name and the [`slug`]s that spell it. The one table both `ink bom`
/// and `ink buy` group, route, and draw vendors by.
const VENDOR_NAMES: &[(&str, &[&str])] = &[
    ("DigiKey", &["digikey", "digikeyelectronics", "digikeycorp"]),
    ("McMaster-Carr", &["mcmaster", "mcmastercarr", "mcmastercarrsupply"]),
    ("WestCoast Products", &["wcp", "westcoastproducts", "westcoast", "wcproducts"]),
    ("REV Robotics", &["rev", "revrobotics"]),
    ("AndyMark", &["andymark", "andymarkinc"]),
    ("KHK", &["khk", "khkgears", "khkusa", "koharagear"]),
    ("SDP/SI", &["sdpsi", "stockdriveproducts", "stockdriveproductssterlinginstrument"]),
    ("goBILDA", &["gobilda"]),
    ("Pololu", &["pololu", "pololurobotics"]),
    ("Mouser", &["mouser", "mouserelectronics"]),
    ("LCSC", &["lcsc", "lcscelectronics"]),
    ("JLCPCB", &["jlcpcb", "jlc"]),
    ("VEX Robotics", &["vex", "vexrobotics", "vexpro"]),
    ("igus", &["igus"]),
    ("ServoCity", &["servocity"]),
    ("Thorlabs", &["thorlabs"]),
    ("Aircraft Spruce", &["aircraftspruce", "aircraftspruceandspecialty"]),
    ("Amazon", &["amazon", "amazoncom"]),
    ("Adafruit", &["adafruit", "adafruitindustries"]),
    ("SparkFun", &["sparkfun", "sparkfunelectronics"]),
    ("CTR Electronics", &["ctre", "ctrelectronics"]),
    ("Swerve Drive Specialties", &["sds", "swervedrivespecialties"]),
    ("The Thrifty Bot", &["thriftybot", "thethriftybot"]),
    ("ROBOTIS", &["robotis", "robotisamerica"]),
    ("Newark", &["newark", "newarkelement14"]),
    ("MISUMI", &["misumi", "misumiusa", "misumijapan", "misumijp", "misumiasia", "misumieurope", "misumiuk", "misumiindia"]),
    ("Seeed Studio", &["seeed", "seeedstudio"]),
    ("OpenBuilds", &["openbuilds", "openbuildspartstore"]),
    ("80/20", &["8020", "8020inc", "8020llc"]),
    ("Omron", &["omron", "omronelectronics"]),
    ("KB3D", &["kb3d"]),
    ("Same Sky", &["samesky", "cuidevices"]),
    ("HIWIN", &["hiwin"]),
    ("LDO Motors", &["ldo", "ldomotors"]),
    ("CubeMars", &["cubemars"]),
    ("Motedis", &["motedis"]),
    ("RobotShop", &["robotshop"]),
    ("Ruthex", &["ruthex"]),
    ("DFRobot", &["dfrobot"]),
    ("Limelight", &["limelight", "limelightvision"]),
    ("T-Motor", &["tmotor"]),
    ("SendCutSend", &["sendcutsend", "scs"]),
    ("OSH Cut", &["oshcut"]),
    ("Slant 3D", &["slant3d"]),
    ("Fabworks", &["fabworks"]),
    ("Craftcloud", &["craftcloud", "craftcloud3d"]),
    ("SSG MFG", &["ssgmfg", "ssg", "ssgmanufacturing"]),
];

/// Canonical spelling for a supplier name, so one vendor's lines group together; a name the
/// table does not know comes back trimmed.
pub fn canonical_vendor(raw: &str) -> String {
    let key = slug(raw);
    VENDOR_NAMES.iter().find(|(_, spellings)| spellings.contains(&key.as_str())).map_or_else(|| raw.trim().to_owned(), |(name, _)| (*name).to_owned())
}

impl Vendor {
    pub(super) fn aspect(&self) -> f32 {
        let view_box = self.light.split("viewBox=\"").nth(1).and_then(|rest| rest.split('"').next()).unwrap_or("0 0 1 1");
        let mut numbers = view_box.split_whitespace().skip(2).map(|n| n.parse::<f32>().unwrap_or(1.0));
        let (width, height) = (numbers.next().unwrap_or(1.0), numbers.next().unwrap_or(1.0));
        if height > 0.0 { width / height } else { 1.0 }
    }
}

/// Lowercase letters and digits only, the key vendors are matched and tagged by.
pub fn slug(name: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).map(|ch| ch.to_ascii_lowercase()).collect()
}

/// A vendor's logo, or its name as plain text when Ink has no logo for it.
pub(super) fn brand(h: &mut String, name: &str, short: bool) {
    match vendor(name) {
        Some(known) => {
            let _ = write!(h, "<span class=\"logo lg-{}\" role=\"img\" aria-label=\"{}\"></span>", known.key, esc(known.name));
            if known.mark_only {
                let _ = write!(h, "<span class=\"lockup\" aria-hidden=\"true\">{}</span>", if short { "WCP" } else { known.name });
            }
        }
        None => h.push_str(&esc(name)),
    }
}

/// The line-art glyph a part gets when its line carries no image: one path on a 28-unit grid,
/// stroked at a single weight, tinted by the page so it reads in light and dark alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Thumb {
    Motor,
    Screw,
    Bearing,
    Bushing,
    Spring,
    Grommet,
    Plate,
    Print,
    Extrusion,
    Pcb,
    Solid,
    Shaft,
    Connector,
    Cable,
    Gear,
}

impl Thumb {
    pub const ALL: [Self; 15] = [
        Self::Motor,
        Self::Screw,
        Self::Bearing,
        Self::Bushing,
        Self::Spring,
        Self::Grommet,
        Self::Plate,
        Self::Print,
        Self::Extrusion,
        Self::Pcb,
        Self::Solid,
        Self::Shaft,
        Self::Connector,
        Self::Cable,
        Self::Gear,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Motor => "motor",
            Self::Screw => "screw",
            Self::Bearing => "bearing",
            Self::Bushing => "bushing",
            Self::Spring => "spring",
            Self::Grommet => "grommet",
            Self::Plate => "plate",
            Self::Print => "print",
            Self::Extrusion => "extrusion",
            Self::Pcb => "pcb",
            Self::Solid => "solid",
            Self::Shaft => "shaft",
            Self::Connector => "connector",
            Self::Cable => "cable",
            Self::Gear => "gear",
        }
    }

    pub(super) fn svg(self) -> &'static str {
        match self {
            Self::Motor => include_str!("../assets/thumbs/motor.svg"),
            Self::Screw => include_str!("../assets/thumbs/screw.svg"),
            Self::Bearing => include_str!("../assets/thumbs/bearing.svg"),
            Self::Bushing => include_str!("../assets/thumbs/bushing.svg"),
            Self::Spring => include_str!("../assets/thumbs/spring.svg"),
            Self::Grommet => include_str!("../assets/thumbs/grommet.svg"),
            Self::Plate => include_str!("../assets/thumbs/plate.svg"),
            Self::Print => include_str!("../assets/thumbs/print.svg"),
            Self::Extrusion => include_str!("../assets/thumbs/extrusion.svg"),
            Self::Pcb => include_str!("../assets/thumbs/pcb.svg"),
            Self::Solid => include_str!("../assets/thumbs/solid.svg"),
            Self::Shaft => include_str!("../assets/thumbs/shaft.svg"),
            Self::Connector => include_str!("../assets/thumbs/connector.svg"),
            Self::Cable => include_str!("../assets/thumbs/cable.svg"),
            Self::Gear => include_str!("../assets/thumbs/gear.svg"),
        }
    }

    /// Pick the kind from a part's own words (name, family, process), or `fallback` when none tell.
    ///
    /// The first rule that matches wins, so a "socket head cap screw" is a screw and not a
    /// socket, and a panel-mount jack is a connector and not a panel.
    pub fn classify(text: &str, fallback: Self) -> Self {
        const RULES: &[(Thumb, &[&str])] = &[
            (Thumb::Screw, &["screw", "bolt", "shcs", "fastener", "nut", "washer", "rivet", "insert"]),
            (Thumb::Motor, &["motor", "servo", "actuator", "stepper", "gearmotor"]),
            (Thumb::Pcb, &["encoder", "sensor", "camera", "imu", "lidar"]),
            (Thumb::Bearing, &["bearing"]),
            (Thumb::Bushing, &["bushing", "sleeve"]),
            (Thumb::Spring, &["spring"]),
            (Thumb::Grommet, &["grommet", "oring", "gasket", "seal"]),
            (Thumb::Gear, &["gear", "sprocket", "pulley", "pinion"]),
            (Thumb::Extrusion, &["extrusion", "tslot", "slot", "profile", "rail", "tube", "channel"]),
            (Thumb::Shaft, &["shaft", "rod", "axle", "spindle", "dowel", "standoff", "spacer", "turn", "turned"]),
            (Thumb::Cable, &["cable", "wire", "harness", "cord", "jumper"]),
            (Thumb::Connector, &["connector", "header", "receptacle", "jack", "plug", "socket", "terminal", "usb"]),
            (Thumb::Print, &["print", "printed", "fdm", "filament"]),
            (Thumb::Plate, &["plate", "bracket", "sheet", "gusset", "panel", "cover", "laser", "waterjet"]),
            (Thumb::Pcb, &["pcb", "board", "controller", "module", "resistor", "capacitor", "led", "driver", "breakout", "microcontroller", "circuit"]),
        ];
        let lower = text.to_lowercase();
        let words: Vec<&str> = lower.split(|ch: char| !ch.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
        let has = |keyword: &str| words.iter().any(|word| *word == keyword || word.strip_suffix('s') == Some(keyword));
        RULES.iter().find(|(_, keywords)| keywords.iter().any(|keyword| has(keyword))).map_or(fallback, |(kind, _)| *kind)
    }
}

/// Logo and glyph rules for exactly what this page shows, as inline SVG data URIs.
pub(super) fn asset_css(vendors: &BTreeSet<&str>, thumbs: &BTreeSet<Thumb>) -> String {
    let mut css = String::new();
    for vendor in VENDORS.iter().filter(|vendor| vendors.contains(vendor.key)) {
        let _ = writeln!(
            css,
            ".lg-{}{{--lg-l:url(\"{}\");--lg-d:url(\"{}\");--ar:{:.3};--lh:{}px}}",
            vendor.key,
            svg_uri(vendor.light),
            svg_uri(vendor.dark),
            vendor.aspect(),
            vendor.height
        );
    }
    for thumb in thumbs {
        let _ = writeln!(css, ".th-{}{{--glyph:url(\"{}\")}}", thumb.key(), svg_uri(thumb.svg()));
    }
    css
}

/// An SVG as a `data:` URI that is safe inside a double-quoted CSS `url("…")` in a `<style>`.
fn svg_uri(svg: &str) -> String {
    let mut uri = String::with_capacity(svg.len() + svg.len() / 8 + 24);
    uri.push_str("data:image/svg+xml,");
    for ch in svg.trim().chars() {
        match ch {
            '%' => uri.push_str("%25"),
            '#' => uri.push_str("%23"),
            '"' => uri.push('\''),
            '<' => uri.push_str("%3C"),
            '>' => uri.push_str("%3E"),
            '\\' => uri.push_str("%5C"),
            '\n' | '\r' | '\t' => uri.push(' '),
            ch => uri.push(ch),
        }
    }
    uri
}
