//! The user's Shop Profile store: plain Markdown memory under a three-key frontmatter (`name`,
//! `altitude`, `capabilities`). `~/.ink/profiles/<id>.md` holds one profile each,
//! `~/.ink/active-profile` names the active one, a project's `.ink/shop.md` overrides it, and a
//! legacy `~/.ink/bench.json` migrates once into `profiles/default.md` (and stays as a backup).
//!
//! Shared by `ink shop`, the legacy `ink-bench` command and tools that read stock from a profile.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::{env, fs};

pub const ALTITUDES: [&str; 3] = ["adaptive", "guided", "direct"];

/// One shop: who it is, how much to explain (`altitude`), coarse capability tags, and Markdown.
#[derive(Clone, Debug, PartialEq)]
pub struct ShopProfile {
    pub id: String,
    pub name: String,
    pub altitude: String,
    pub capabilities: Vec<String>,
    pub body: String,
    pub path: Option<PathBuf>,
    pub is_project_override: bool,
}

impl ShopProfile {
    pub fn new(id: &str) -> Self {
        let (name, altitude) = ("My Shop".to_owned(), "adaptive".to_owned());
        Self { id: id.to_owned(), name, altitude, capabilities: Vec::new(), body: String::new(), path: None, is_project_override: false }
    }

    /// Nothing remembered yet.
    pub fn is_empty(&self) -> bool {
        self.capabilities.is_empty() && self.body.trim().is_empty()
    }

    /// Every field, plus the profile as `markdown`.
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "name": self.name, "altitude": self.altitude, "capabilities": self.capabilities, "body": self.body,
               "path": self.path, "is_project_override": self.is_project_override, "markdown": render_shop_markdown(self)})
    }
}

// ---------------------------------------------------------------- format

/// A lowercase kebab slug (`[a-z0-9-]`), the shape of profile ids and capability tags.
pub fn slug(raw: &str) -> Option<String> {
    let mut out = String::new();
    for c in raw.trim().chars().map(|c| c.to_ascii_lowercase()) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if matches!(c, '-' | '_' | ' ' | '.' | '/') && !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    (!out.is_empty()).then(|| out.to_owned())
}

pub fn parse_altitude(raw: &str) -> Result<String, String> {
    let a = raw.trim().to_ascii_lowercase();
    ALTITUDES.contains(&a.as_str()).then_some(a).ok_or_else(|| format!("altitude must be one of {}, got {raw:?}", ALTITUDES.join(", ")))
}

fn push_capability(caps: &mut Vec<String>, raw: &str) {
    if let Some(c) = slug(raw)
        && !caps.contains(&c)
    {
        caps.push(c);
    }
}

/// A YAML scalar: quotes removed, or a trailing ` # comment` when unquoted.
fn unquote(v: &str) -> String {
    let v = v.trim();
    let Some(q) = v.chars().next().filter(|c| matches!(c, '"' | '\'')) else { return v.split(" #").next().unwrap_or(v).trim_end().to_owned() };
    let (mut out, mut it) = (String::new(), v[1..].chars().peekable());
    while let Some(c) = it.next() {
        match c {
            '\\' if q == '"' => out.extend(it.next()),
            '\'' if q == '\'' && it.peek() == Some(&'\'') => out.extend(it.next()),
            _ if c == q => break,
            _ => out.push(c),
        }
    }
    out
}

pub fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Reads a profile; tolerant of missing keys, unknown keys, and block (`- a`) capability lists.
pub fn parse_shop_markdown(id: &str, text: &str) -> ShopProfile {
    let mut p = ShopProfile::new(id);
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let (mut front, mut body) = ("", text.as_str());
    if let Some((_, rest)) = text.split_once('\n').filter(|(first, _)| first.trim_end() == "---") {
        let mut at = 0;
        for l in rest.split_inclusive('\n') {
            if l.trim_end() == "---" {
                (front, body) = (&rest[..at], &rest[at + l.len()..]);
                break;
            }
            at += l.len();
        }
    }
    let mut in_list = false;
    for line in front.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some(item) = line.strip_prefix('-').filter(|_| in_list) {
            push_capability(&mut p.capabilities, &unquote(item));
            continue;
        }
        let Some((k, v)) = line.split_once(':') else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        in_list = k == "capabilities" && v.is_empty();
        match k.as_str() {
            "name" if !unquote(v).is_empty() => p.name = one_line(&unquote(v)),
            "altitude" => p.altitude = parse_altitude(&unquote(v)).unwrap_or_else(|_| "adaptive".to_owned()),
            "capabilities" => unquote(v).trim_start_matches('[').trim_end_matches(']').split(',').for_each(|c| push_capability(&mut p.capabilities, &unquote(c))),
            _ => {}
        }
    }
    p.body = body.trim().to_owned();
    p
}

pub fn render_shop_markdown(p: &ShopProfile) -> String {
    let name = one_line(&p.name);
    let plain = !name.is_empty() && !name.starts_with(['-', '?', ' ']) && !name.contains([':', '#', '"', '\'', '[', ']', '{', '}', ',', '&', '*', '!', '|', '>', '%', '@', '`']);
    let name = if plain { name } else { format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\"")) };
    let body = p.body.trim();
    let body = if body.is_empty() { String::new() } else { format!("\n{body}\n") };
    format!("---\nname: {name}\naltitude: {}\ncapabilities: [{}]\n---\n{body}", p.altitude, p.capabilities.join(", "))
}

/// Adds `- note` at the end of `## section` (made if absent); a note already there is kept once.
pub fn append_note(body: &str, section: &str, note: &str) -> String {
    let (section, bullet) = (one_line(section.trim().trim_start_matches('#')), format!("- {}", one_line(note.trim().trim_start_matches(['-', '*']))));
    let mut lines: Vec<&str> = body.trim().lines().collect();
    let Some(h) = lines.iter().position(|l| l.strip_prefix("## ").is_some_and(|t| t.trim().eq_ignore_ascii_case(&section))) else {
        let base = body.trim();
        return if base.is_empty() { format!("## {section}\n{bullet}") } else { format!("{base}\n\n## {section}\n{bullet}") };
    };
    let end = lines[h + 1..].iter().position(|l| l.starts_with("# ") || l.starts_with("## ")).map_or(lines.len(), |i| h + 1 + i);
    if !lines[h + 1..end].iter().any(|l| l.trim() == bullet) {
        let at = (h + 1..end).rev().find(|&i| !lines[i].trim().is_empty()).map_or(h + 1, |i| i + 1);
        lines.insert(at, &bullet);
    }
    lines.join("\n")
}

/// `(6–20 mm)`: a length range a kit line gives.
pub fn mm_range(line: &str) -> Option<(f64, f64)> {
    let c: Vec<char> = line.chars().collect();
    let num = |mut j: usize| {
        let start = j;
        while j < c.len() && (c[j].is_ascii_digit() || c[j] == '.') {
            j += 1;
        }
        c[start..j].iter().collect::<String>().parse::<f64>().ok().map(|v| (v, j))
    };
    let spaces = |mut j: usize| {
        while c.get(j) == Some(&' ') {
            j += 1;
        }
        j
    };
    (0..c.len()).filter(|&i| c[i].is_ascii_digit() && (i == 0 || (!c[i - 1].is_alphanumeric() && c[i - 1] != '.'))).find_map(|i| {
        let (lo, j) = num(i)?;
        let j = spaces(j);
        let (hi, k) = num(spaces(j + 1)).filter(|_| matches!(c.get(j), Some('-' | '–')))?;
        let k = spaces(k);
        (c.get(k) == Some(&'m') && c.get(k + 1) == Some(&'m')).then_some((lo, hi))
    })
}

// ---------------------------------------------------------------- presets

/// A starter profile, the Markdown `init` writes byte for byte.
pub struct ShopPreset {
    pub id: &'static str,
    pub markdown: &'static str,
}

impl ShopPreset {
    pub fn profile(&self) -> ShopProfile {
        parse_shop_markdown(self.id, self.markdown)
    }
}

macro_rules! preset {
    ($id:literal) => {
        ShopPreset { id: $id, markdown: include_str!(concat!("../../../shop-presets/", $id, ".md")) }
    };
}

pub const SHOP_PRESETS: [ShopPreset; 4] = [preset!("home-maker"), preset!("makerspace"), preset!("frc-team"), preset!("machine-shop")];

pub fn find_shop_preset(id: &str) -> Option<&'static ShopPreset> {
    SHOP_PRESETS.iter().find(|p| p.id.eq_ignore_ascii_case(id.trim()))
}

// ---------------------------------------------------------------- storage

pub fn ink_home() -> PathBuf {
    env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")).map_or_else(|| PathBuf::from("."), PathBuf::from).join(".ink")
}

pub fn profile_path(id: &str) -> PathBuf {
    ink_home().join("profiles").join(format!("{}.md", slug(id).unwrap_or_else(|| "default".to_owned())))
}

/// The id `~/.ink/active-profile` names.
pub fn active_profile_id() -> Option<String> {
    fs::read_to_string(ink_home().join("active-profile")).ok().and_then(|s| slug(s.lines().next()?))
}

fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("profile");
    let tmp = path.with_file_name(format!(".{name}.tmp.{}", std::process::id()));
    fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("cannot write {}: {e}", path.display())
    })
}

fn is_json(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"))
}

/// Explicit, `INK_SHOP_PROFILE`, `INK_BENCH`, the project's `.ink/shop.md`, the active profile, a
/// legacy `~/.ink/bench.json` (migrated), else a fresh profile written only when saved.
pub fn load_active_shop_profile(explicit: Option<&str>, cwd: Option<&Path>) -> Result<ShopProfile, String> {
    let named = |raw: &str| if raw.contains(['/', '\\']) || raw.ends_with(".md") || raw.ends_with(".json") { PathBuf::from(raw) } else { profile_path(raw) };
    let var = |k: &str| env::var(k).ok().filter(|v| !v.trim().is_empty());
    let given = explicit
        .filter(|r| !r.trim().is_empty())
        .map(|r| named(r.trim()))
        .or_else(|| var("INK_SHOP_PROFILE").map(|r| named(r.trim())))
        .or_else(|| var("INK_BENCH").map(PathBuf::from));
    match given {
        Some(p) if is_json(&p) && p.exists() => return Ok(ShopProfile { path: Some(p.clone()), ..legacy_profile(&read_legacy(&p)?) }),
        Some(p) if is_json(&p) => return Ok(ShopProfile { path: Some(p), ..ShopProfile::new("default") }),
        Some(p) => return load_shop_profile_from_path(&p),
        None => {}
    }
    let home = ink_home();
    if let Some(p) = cwd.into_iter().flat_map(Path::ancestors).filter(|d| Some(*d) != home.parent()).map(|d| d.join(".ink/shop.md")).find(|p| p.is_file()) {
        return Ok(ShopProfile { is_project_override: true, ..load_shop_profile_from_path(&p)? });
    }
    let active = active_profile_id().unwrap_or_else(|| "default".to_owned());
    if profile_path(&active).is_file() {
        return load_shop_profile_from_path(&profile_path(&active));
    }
    let old = home.join("bench.json");
    if old.is_file() && list_shop_profiles()?.is_empty() {
        let mut p = legacy_profile(&read_legacy(&old)?);
        save_shop_profile(&mut p)?;
        write_atomic(&home.join("active-profile"), "default\n")?;
        return Ok(p);
    }
    Ok(ShopProfile::new(&active))
}

/// A profile file; a missing one is a fresh profile that saves there.
pub fn load_shop_profile_from_path(path: &Path) -> Result<ShopProfile, String> {
    let id = path.file_stem().and_then(|s| s.to_str()).and_then(slug).unwrap_or_else(|| "default".to_owned());
    let mut p = match path.exists() {
        true => parse_shop_markdown(&id, &fs::read_to_string(path).map_err(|e| format!("cannot read shop profile {}: {e}", path.display()))?),
        false => ShopProfile::new(&id),
    };
    p.path = Some(path.to_path_buf());
    Ok(p)
}

/// Every `~/.ink/profiles/*.md`, by id.
pub fn list_shop_profiles() -> Result<Vec<ShopProfile>, String> {
    let Ok(dir) = fs::read_dir(ink_home().join("profiles")) else { return Ok(Vec::new()) };
    let mut all =
        dir.filter_map(|e| Some(e.ok()?.path())).filter(|p| p.extension().is_some_and(|e| e == "md")).map(|p| load_shop_profile_from_path(&p)).collect::<Result<Vec<_>, _>>()?;
    all.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(all)
}

/// Writes the profile (a legacy JSON source saves as `profiles/<id>.md`); the first profile saved
/// becomes the active one.
pub fn save_shop_profile(p: &mut ShopProfile) -> Result<PathBuf, String> {
    let target = p.path.clone().filter(|x| !is_json(x)).unwrap_or_else(|| profile_path(&p.id));
    write_atomic(&target, &render_shop_markdown(p))?;
    if target.parent() == Some(ink_home().join("profiles").as_path()) && active_profile_id().is_none() {
        write_atomic(&ink_home().join("active-profile"), &format!("{}\n", p.id))?;
    }
    p.path = Some(target.clone());
    Ok(target)
}

pub fn set_active_profile(raw: &str) -> Result<ShopProfile, String> {
    let id = slug(raw).filter(|id| profile_path(id).is_file()).ok_or_else(|| format!("no saved profile '{raw}'; see ink shop list, or ink shop init <preset> --as <id>"))?;
    write_atomic(&ink_home().join("active-profile"), &format!("{id}\n"))?;
    load_shop_profile_from_path(&profile_path(&id))
}

/// Writes a starter preset as `profiles/<as_id or preset>.md` and makes it active.
pub fn init_profile_from_preset(preset: &str, as_id: Option<&str>, name: Option<&str>, force: bool) -> Result<ShopProfile, String> {
    let pre = find_shop_preset(preset).ok_or_else(|| format!("unknown preset '{preset}'; presets: {}", SHOP_PRESETS.map(|p| p.id).join(", ")))?;
    let id = match as_id {
        Some(raw) => slug(raw).ok_or_else(|| format!("{raw:?} is no profile id"))?,
        None => pre.id.to_owned(),
    };
    let mut p = ShopProfile { id: id.clone(), path: Some(profile_path(&id)), ..pre.profile() };
    if let Some(n) = name.map(one_line).filter(|n| !n.is_empty()) {
        p.name = n;
    }
    if profile_path(&id).exists() && !force {
        return Err(format!("profile '{id}' already exists; pass --force to replace it, or --as <new-id>"));
    }
    save_shop_profile(&mut p)?;
    write_atomic(&ink_home().join("active-profile"), &format!("{id}\n"))?;
    Ok(p)
}

/// One `remember`: a note under a section, and/or a new name, altitude, or capabilities.
#[derive(Clone, Debug, Default)]
pub struct Remember {
    pub note: Option<String>,
    pub section: Option<String>,
    pub name: Option<String>,
    pub altitude: Option<String>,
    pub add_capabilities: Vec<String>,
    pub remove_capabilities: Vec<String>,
}

/// Loads the active profile (`default.md` when there is none yet), applies `r`, and saves it.
pub fn remember_in_profile(explicit: Option<&str>, cwd: Option<&Path>, r: &Remember) -> Result<ShopProfile, String> {
    let note = r.note.as_deref().map(str::trim).filter(|n| !n.is_empty());
    if r.section.is_some() && note.is_none() {
        return Err("--section needs a note to file under it".to_owned());
    }
    if note.is_none() && r.name.is_none() && r.altitude.is_none() && r.add_capabilities.is_empty() && r.remove_capabilities.is_empty() {
        return Err("nothing to remember: give a note, --name, --altitude, --add-capability, or --remove-capability".to_owned());
    }
    let mut p = load_active_shop_profile(explicit, cwd)?;
    if let Some(n) = &r.name {
        p.name = Some(one_line(n)).filter(|n| !n.is_empty()).ok_or("--name needs a name")?;
    }
    if let Some(a) = &r.altitude {
        p.altitude = parse_altitude(a)?;
    }
    for c in r.add_capabilities.iter().flat_map(|c| c.split(',')).map(str::trim).filter(|c| !c.is_empty()) {
        slug(c).ok_or_else(|| format!("{c:?} is no capability tag"))?;
        push_capability(&mut p.capabilities, c);
    }
    let gone: Vec<String> = r.remove_capabilities.iter().flat_map(|c| c.split(',')).filter_map(slug).collect();
    p.capabilities.retain(|c| !gone.contains(c));
    if let Some(note) = note {
        p.body = append_note(&p.body, r.section.as_deref().unwrap_or("Notes"), note);
    }
    save_shop_profile(&mut p)?;
    Ok(p)
}

// ---------------------------------------------------------------- legacy bench.json

fn read_legacy(path: &Path) -> Result<Value, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("cannot read legacy bench profile {}: {e}", path.display()))?;
    match raw.trim() {
        "" => Ok(Value::Null),
        t => serde_json::from_str(t).map_err(|e| format!("invalid legacy bench profile JSON at {}: {e} (fix or remove it)", path.display())),
    }
}

/// A `bench.json` as a profile: machines and tools, then stock on hand, one readable bullet each.
pub fn legacy_profile(v: &Value) -> ShopProfile {
    let mut p = ShopProfile::new("default");
    p.altitude = v["builder_altitude"].as_str().and_then(|a| parse_altitude(a).ok()).unwrap_or(p.altitude);
    let (mut machines, mut stock) = (Vec::new(), Vec::new());
    for item in v["items"].as_array().into_iter().flatten() {
        let s = |k: &str| item[k].as_str().map(str::trim).filter(|s| !s.is_empty());
        let Some(mut line) = s("name").or(s("id")).map(one_line) else { continue };
        let lengths: Vec<f64> = item["spec"]["lengths_mm"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
        if item["spec"]["thread"].is_string() && !lengths.is_empty() && mm_range(&line.to_ascii_lowercase()).is_none() {
            line += &format!(" ({}–{} mm)", lengths.iter().copied().fold(f64::MAX, f64::min), lengths.iter().copied().fold(0.0, f64::max));
        }
        let includes: Vec<&str> = item["spec"]["includes"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !includes.is_empty() {
            line += &format!(" with {}", includes.join(", "));
        }
        for (k, sep) in [("summary", " — "), ("sku", " · SKU "), ("mpn", " · MPN "), ("vendor", " · from "), ("notes", " — ")] {
            if let Some(x) = s(k) {
                line += &format!("{sep}{}", one_line(x));
            }
        }
        let category = s("category").unwrap_or("other");
        if !matches!(category, "printer" | "tool") {
            stock.push(format!("- {line}"));
            continue;
        }
        let t = line.to_ascii_lowercase();
        let has = |ws: &[&str]| ws.iter().any(|w| t.contains(w));
        for (cap, yes) in [
            ("3d-printer", category == "printer" || has(&["3d print", "fdm", "resin"])),
            ("laser", has(&["laser"])),
            ("cnc-router", has(&["cnc router", "router"])),
            ("cnc-mill", has(&["vmc", "cnc mill", "milling"])),
            ("lathe", has(&["lathe"])),
            ("welder", has(&["weld"])),
            ("sheet-metal", has(&["press brake", "sheet metal"])),
            ("pcb-assembly", has(&["reflow", "pick and place", "pick-and-place"])),
            ("hand-tools", category == "tool"),
        ] {
            if yes {
                push_capability(&mut p.capabilities, cap);
            }
        }
        machines.push(format!("- {line}"));
    }
    let sections = [("Machines & Capabilities", machines), ("On-Hand Stock & Hardware", stock)];
    p.body = sections.into_iter().filter(|(_, l)| !l.is_empty()).map(|(h, l)| format!("## {h}\n{}", l.join("\n"))).collect::<Vec<_>>().join("\n\n");
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmatter_round_trips_and_tolerates_block_lists_quotes_and_no_frontmatter() {
        let mut p = ShopProfile::new("garage");
        (p.name, p.altitude, p.capabilities, p.body) =
            ("Bob's Garage: East".into(), "direct".into(), vec!["3d-printer".into(), "laser".into()], "## Notes\n- likes PETG\n\nFreeform *text* stays.".into());
        assert_eq!(parse_shop_markdown("garage", &render_shop_markdown(&p)), p);
        let block = parse_shop_markdown("x", "---\r\nname: 'Shop'\r\naltitude: GUIDED\r\nfoo: bar\r\ncapabilities:\r\n  - 3D Printer\r\n  - laser\r\n  - laser\r\n---\r\nbody\r\n");
        assert_eq!(
            (block.name.as_str(), block.altitude.as_str(), block.capabilities.clone(), block.body.as_str()),
            ("Shop", "guided", vec!["3d-printer".into(), "laser".into()], "body")
        );
        let bare = parse_shop_markdown("y", "# Just notes\n- hi");
        assert_eq!((bare.name.as_str(), bare.altitude.as_str(), bare.body.as_str()), ("My Shop", "adaptive", "# Just notes\n- hi"));
        assert_eq!(parse_shop_markdown("z", "---\naltitude: sideways\n---\n").altitude, "adaptive");
        let commented = parse_shop_markdown("c", "---\nname: \"Shop #2\" # quoted\naltitude: direct  # terse\ncapabilities: [laser] # one\n---\n");
        assert_eq!((commented.name.as_str(), commented.altitude.as_str(), commented.capabilities.clone()), ("Shop #2", "direct", vec!["laser".to_owned()]));
    }

    #[test]
    fn notes_land_at_the_end_of_their_section_once() {
        let body = "## Machines & Capabilities\n- printer\n\n## Notes\n- a\n\n## Later\n- z";
        let once = append_note(body, "notes", "- b");
        assert_eq!(once, "## Machines & Capabilities\n- printer\n\n## Notes\n- a\n- b\n\n## Later\n- z");
        assert_eq!(append_note(&once, "Notes", "b"), once, "a note already there is kept once");
        assert_eq!(append_note("", "Notes", "first\nline"), "## Notes\n- first line");
        assert_eq!(append_note("- loose", "Vendors", "WCP"), "- loose\n\n## Vendors\n- WCP");
        assert_eq!(append_note("## Notes\n- a\n\n## B\n- b", "notes", "c"), "## Notes\n- a\n- c\n\n## B\n- b");
    }

    #[test]
    fn presets_parse_with_their_frontmatter() {
        let ids: Vec<&str> = SHOP_PRESETS.iter().map(|p| p.id).collect();
        assert_eq!(ids, ["home-maker", "makerspace", "frc-team", "machine-shop"]);
        let frc = find_shop_preset("FRC-Team").unwrap().profile();
        assert_eq!((frc.name.as_str(), frc.altitude.as_str(), frc.capabilities.join(",")), ("FRC Robotics Team", "direct", "3d-printer,cnc-router,hand-tools".into()));
        const CAPABILITIES: [&str; 9] = ["3d-printer", "laser", "cnc-router", "cnc-mill", "sheet-metal", "lathe", "welder", "pcb-assembly", "hand-tools"];
        assert!(
            SHOP_PRESETS.iter().all(|p| p.profile().body.contains("## On-Hand Stock & Hardware") && p.profile().capabilities.iter().all(|c| CAPABILITIES.contains(&c.as_str())))
        );
    }

    #[test]
    fn legacy_bench_json_becomes_readable_markdown() {
        let v = json!({"builder_altitude": "direct", "items": [
            {"id": "m3", "name": "M3 SHCS Kit", "category": "fasteners", "spec": {"thread": "M3", "lengths_mm": [6, 8, 20], "includes": ["nuts"]}},
            {"id": "x1c", "name": "Bambu Lab X1C", "category": "printer", "summary": "0.4 mm nozzle", "mpn": "X1C"},
            {"id": "laser", "name": "xTool laser", "category": "tool"},
            {"id": "esp", "name": "ESP32 board", "category": "electronics", "mpn": "ESP32-S3"},
        ]});
        let p = legacy_profile(&v);
        assert_eq!((p.altitude.as_str(), p.capabilities.clone()), ("direct", vec!["3d-printer".into(), "laser".into(), "hand-tools".into()]));
        assert_eq!(
            render_shop_markdown(&p),
            "---\nname: My Shop\naltitude: direct\ncapabilities: [3d-printer, laser, hand-tools]\n---\n\n## Machines & Capabilities\n- Bambu Lab X1C — 0.4 mm nozzle · MPN X1C\n- xTool laser\n\n## On-Hand Stock & Hardware\n- M3 SHCS Kit (6–20 mm) with nuts\n- ESP32 board · MPN ESP32-S3\n"
        );
    }
}
