use serde_json::{Map, Value as J};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

pub const INDEX: &str = "families.json";

#[derive(Debug, Default)]
pub struct Members {
    pub list: Vec<(String, J)>,
    at: HashMap<String, usize>,
}

impl Members {
    pub fn get(&self, name: &str) -> Option<&J> {
        self.at.get(name).map(|&i| &self.list[i].1)
    }

    pub fn first(&self) -> Option<&(String, J)> {
        self.list.first()
    }
}

#[derive(Debug, Default)]
pub struct Families {
    pub list: Vec<(String, Members)>,
    at: HashMap<String, usize>,
}

impl Families {
    pub fn family(&self, stem: &str) -> Option<&Members> {
        self.list.iter().find(|(f, _)| f == stem).map(|(_, m)| m)
    }

    pub fn member(&self, name: &str) -> Option<(&str, &J)> {
        let (f, m) = &self.list[*self.at.get(name)?];
        Some((f.as_str(), m.get(name)?))
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.list.iter().flat_map(|(_, m)| m.list.iter().map(|(k, _)| k.as_str()))
    }
}

const NAMES: &str = "not empty, no '/' or '\\', not hidden";
fn is_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\']) && !name.starts_with('.')
}

pub fn members(table: &J) -> Result<Members, String> {
    fn group(g: &J, at: &str, outer: &J, out: &mut Members) -> Result<(), String> {
        let J::Object(m) = g else { return Err(format!("{at}: a group is an object of \"record\", \"members\" and \"groups\"")) };
        if let Some(k) = m.keys().find(|k| !matches!(k.as_str(), "record" | "members" | "groups")) {
            return Err(format!("{at}: a group has \"record\", \"members\" and \"groups\", not \"{k}\""));
        }
        let record = match m.get("record") {
            None => outer.clone(),
            Some(r @ J::Object(_)) => merge(outer, r),
            Some(_) => return Err(format!("{at}/record: a record is an object")),
        };
        match m.get("members") {
            None => {}
            Some(J::Object(ms)) => {
                for (name, own) in ms {
                    if !matches!(own, J::Object(_)) {
                        return Err(format!("{at}/members/{name}: a member's record is an object"));
                    }
                    if !is_name(name) {
                        return Err(format!("{at}/members/{name}: a member's name is a file's name less .ink: {NAMES}"));
                    }
                    if out.at.insert(name.clone(), out.list.len()).is_some() {
                        return Err(format!("{at}/members/{name}: the table has member {name} twice"));
                    }
                    out.list.push((name.clone(), merge(&record, own)));
                }
            }
            Some(_) => return Err(format!("{at}/members: an object of each member's name and record")),
        }
        match m.get("groups") {
            None => Ok(()),
            Some(J::Array(gs)) => gs.iter().enumerate().try_for_each(|(i, g)| group(g, &format!("{at}/groups/{i}"), &record, out)),
            Some(_) => Err(format!("{at}/groups: a list of groups")),
        }
    }
    let mut out = Members::default();
    group(table, "#", &J::Object(Map::new()), &mut out)?;
    Ok(out)
}

pub fn families(index: &J) -> Result<Families, String> {
    let J::Object(fs) = index else { return Err("an object of each family file's name (less .ink) and its table".into()) };
    let mut out = Families::default();
    for (stem, table) in fs {
        if !is_name(stem) {
            return Err(format!("{stem}: a family's name is its file's name less .ink: {NAMES}"));
        }
        let m = members(table).map_err(|e| format!("{stem}{}", e.trim_start_matches('#')))?;
        for (name, _) in &m.list {
            if let Some(&i) = out.at.get(name) {
                return Err(format!("member {name} is in both {} and {stem}", out.list[i].0));
            }
            if fs.contains_key(name) {
                return Err(format!("{stem}: member {name} has a family's name"));
            }
            out.at.insert(name.clone(), out.list.len());
        }
        out.list.push((stem.clone(), m));
    }
    Ok(out)
}

pub fn merge(outer: &J, inner: &J) -> J {
    match (outer, inner) {
        (J::Object(o), J::Object(i)) => {
            let mut m: Map<String, J> = o.iter().map(|(k, v)| (k.clone(), i.get(k).map_or_else(|| v.clone(), |x| merge(v, x)))).collect();
            m.extend(i.iter().filter(|(k, _)| !o.contains_key(*k)).map(|(k, v)| (k.clone(), v.clone())));
            J::Object(m)
        }
        _ => inner.clone(),
    }
}

pub fn in_dir(dir: &Path) -> Result<Option<(Arc<Families>, u128)>, String> {
    read_full_index(dir).map_err(|(message, _)| message)
}

#[cfg(unix)]
type Stamp = (u64, std::time::SystemTime, i64, i64);
#[cfg(not(unix))]
type Stamp = (u64, std::time::SystemTime);
/// The file itself, however its path is spelled.
#[cfg(unix)]
type Id = (u64, u64);
#[cfg(not(unix))]
type Id = PathBuf;

fn file_id_stamp(path: &Path) -> Result<Option<(Id, Stamp)>, (String, Option<u128>)> {
    let meta = match std::fs::metadata(path) {
        Ok(m) if m.is_file() => m,
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err((format!("cannot read {}: {e}", crate::shown(path)), None)),
    };
    #[cfg(unix)]
    let (id, stamp): (Id, Stamp) = {
        use std::os::unix::fs::MetadataExt;
        // Match the viewer's change detection even when a sync restores mtime.
        ((meta.dev(), meta.ino()), (meta.len(), meta.modified().unwrap_or(std::time::UNIX_EPOCH), meta.ctime(), meta.ctime_nsec()))
    };
    #[cfg(not(unix))]
    let (id, stamp): (Id, Stamp) = {
        let p = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        (p, (meta.len(), meta.modified().unwrap_or(std::time::UNIX_EPOCH)))
    };
    Ok(Some((id, stamp)))
}

fn read_full_index(dir: &Path) -> Result<Option<(Arc<Families>, u128)>, (String, Option<u128>)> {
    type Read = (Stamp, u128, Arc<Families>);
    type Kept = HashMap<Id, (Option<Read>, Arc<Mutex<()>>)>;
    static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
    let path = dir.join(INDEX);
    let Some((id, stamp)) = file_id_stamp(&path)? else { return Ok(None) };
    let kept = || {
        let mut all = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        let (read, reading) = all.get_or_insert_with(HashMap::new).entry(id.to_owned()).or_default();
        read.as_ref().filter(|r| r.0 == stamp).map(|r| (r.2.clone(), r.1)).ok_or_else(|| reading.clone())
    };
    let reading = match kept() {
        Ok(known) => return Ok(Some(known)),
        Err(reading) => reading,
    };
    let _one = reading.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(known) = kept() {
        return Ok(Some(known));
    }
    let bytes = std::fs::read(&path).map_err(|e| (format!("cannot read {}: {e}", crate::shown(&path)), None))?;
    let key = crate::Doc::content_key(&bytes);
    let j: J = serde_json::from_slice(&bytes).map_err(|e| (format!("invalid JSON in {}: {e}", crate::shown(&path)), Some(key)))?;
    let f = Arc::new(families(&j).map_err(|e| (format!("{}: {e}", crate::shown(&path)), Some(key)))?);
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(id, (Some((stamp, key, f.clone())), reading.clone()));
    Ok(Some((f, key)))
}

static EMPTY_OBJ: LazyLock<J> = LazyLock::new(|| J::Object(Map::new()));

struct GroupNode {
    parent: Option<u32>,
    record_span: Option<(usize, usize)>,
    merged: OnceLock<J>,
}

struct MemberEntry {
    name: String,
    family: u32,
    group: u32,
    span: (usize, usize),
}

pub(crate) struct LazyFamilies {
    bytes: Vec<u8>,
    stems: Vec<String>,
    /// First member index in `members` for each family stem (if non-empty).
    first_member: Vec<Option<usize>>,
    groups: Vec<GroupNode>,
    members: Vec<MemberEntry>,
    at: HashMap<String, usize>,
}

impl LazyFamilies {
    fn group_merged(&self, gid: usize) -> &J {
        self.groups[gid].merged.get_or_init(|| {
            let outer = match self.groups[gid].parent {
                Some(p) => self.group_merged(p as usize),
                None => &EMPTY_OBJ,
            };
            match self.groups[gid].record_span {
                None => outer.clone(),
                Some((s, e)) => {
                    let own: J = serde_json::from_slice(&self.bytes[s..e]).expect("validated JSON object");
                    merge(outer, &own)
                }
            }
        })
    }

    fn materialize(&self, idx: usize) -> (&str, J) {
        let entry = &self.members[idx];
        let family = self.stems[entry.family as usize].as_str();
        let group_rec = self.group_merged(entry.group as usize);
        let own: J = serde_json::from_slice(&self.bytes[entry.span.0..entry.span.1]).expect("validated JSON object");
        (family, merge(group_rec, &own))
    }

    fn parse(bytes: Vec<u8>) -> Result<Self, Vec<u8>> {
        match Self::parse_inner(&bytes) {
            Ok((stems, first_member, groups, members, at)) => Ok(Self { bytes, stems, first_member, groups, members, at }),
            Err(()) => Err(bytes),
        }
    }

    fn parse_inner(bytes: &[u8]) -> Result<(Vec<String>, Vec<Option<usize>>, Vec<GroupNode>, Vec<MemberEntry>, HashMap<String, usize>), ()> {
        if std::str::from_utf8(bytes).is_err() {
            return Err(());
        }
        let mut sc = JsonScanner { b: bytes, p: 0 };
        sc.ws();
        sc.expect(b'{')?;
        let mut stems = Vec::new();
        let mut stem_set = HashSet::new();
        let mut first_member = Vec::new();
        let mut groups = Vec::new();
        let mut members = Vec::new();
        let mut at = HashMap::new();

        sc.ws();
        if sc.peek() != Some(b'}') {
            loop {
                sc.ws();
                let stem = sc.parse_string()?;
                if !is_name(&stem) || !stem_set.insert(stem.clone()) {
                    return Err(());
                }
                sc.ws();
                sc.expect(b':')?;
                sc.ws();
                let fam_idx = stems.len() as u32;
                let mem_start = members.len();
                scan_group(&mut sc, fam_idx, None, &mut groups, &mut members, &mut at, 0)?;
                let first = (members.len() > mem_start).then_some(mem_start);
                stems.push(stem);
                first_member.push(first);
                sc.ws();
                match sc.peek() {
                    Some(b',') => sc.p += 1,
                    Some(b'}') => break,
                    _ => return Err(()),
                }
            }
        }
        sc.expect(b'}')?;
        sc.ws();
        if sc.p != sc.b.len() {
            return Err(());
        }
        for m in &members {
            if stem_set.contains(&m.name) {
                return Err(());
            }
        }
        Ok((stems, first_member, groups, members, at))
    }
}

fn scan_group(
    sc: &mut JsonScanner<'_>,
    fam_idx: u32,
    parent: Option<u32>,
    groups: &mut Vec<GroupNode>,
    members: &mut Vec<MemberEntry>,
    at: &mut HashMap<String, usize>,
    depth: usize,
) -> Result<(), ()> {
    if depth > 48 {
        return Err(());
    }
    sc.expect(b'{')?;
    let gid = groups.len() as u32;
    groups.push(GroupNode { parent, record_span: None, merged: OnceLock::new() });
    let mut seen_record = false;
    let mut seen_members = false;
    let mut seen_groups = false;
    let mut groups_insert_at: Option<usize> = None;
    let mut deferred_own: Vec<MemberEntry> = Vec::new();

    sc.ws();
    if sc.peek() != Some(b'}') {
        loop {
            sc.ws();
            let key = sc.parse_string()?;
            sc.ws();
            sc.expect(b':')?;
            sc.ws();
            match key.as_str() {
                "record" => {
                    if seen_record {
                        return Err(());
                    }
                    seen_record = true;
                    let start = sc.p;
                    sc.skip_object(depth + 1)?;
                    groups[gid as usize].record_span = Some((start, sc.p));
                }
                "members" => {
                    if seen_members {
                        return Err(());
                    }
                    seen_members = true;
                    sc.expect(b'{')?;
                    sc.ws();
                    if sc.peek() != Some(b'}') {
                        loop {
                            sc.ws();
                            let name = sc.parse_string()?;
                            if !is_name(&name) {
                                return Err(());
                            }
                            sc.ws();
                            sc.expect(b':')?;
                            sc.ws();
                            let start = sc.p;
                            sc.skip_object(depth + 1)?;
                            let span = (start, sc.p);
                            if groups_insert_at.is_some() {
                                if at.contains_key(&name) || deferred_own.iter().any(|m| m.name == name) {
                                    return Err(());
                                }
                                deferred_own.push(MemberEntry { name, family: fam_idx, group: gid, span });
                            } else {
                                if at.insert(name.clone(), members.len()).is_some() {
                                    return Err(());
                                }
                                members.push(MemberEntry { name, family: fam_idx, group: gid, span });
                            }
                            sc.ws();
                            match sc.peek() {
                                Some(b',') => sc.p += 1,
                                Some(b'}') => break,
                                _ => return Err(()),
                            }
                        }
                    }
                    sc.expect(b'}')?;
                }
                "groups" => {
                    if seen_groups {
                        return Err(());
                    }
                    seen_groups = true;
                    if !seen_members {
                        groups_insert_at = Some(members.len());
                    }
                    sc.expect(b'[')?;
                    sc.ws();
                    if sc.peek() != Some(b']') {
                        loop {
                            sc.ws();
                            scan_group(sc, fam_idx, Some(gid), groups, members, at, depth + 1)?;
                            sc.ws();
                            match sc.peek() {
                                Some(b',') => sc.p += 1,
                                Some(b']') => break,
                                _ => return Err(()),
                            }
                        }
                    }
                    sc.expect(b']')?;
                }
                _ => return Err(()),
            }
            sc.ws();
            match sc.peek() {
                Some(b',') => sc.p += 1,
                Some(b'}') => break,
                _ => return Err(()),
            }
        }
    }
    sc.expect(b'}')?;
    if let Some(pos) = groups_insert_at
        && !deferred_own.is_empty()
    {
        let shift = deferred_own.len();
        for m in &members[pos..] {
            if let Some(idx) = at.get_mut(&m.name) {
                *idx += shift;
            }
        }
        for (i, m) in deferred_own.iter().enumerate() {
            if at.insert(m.name.clone(), pos + i).is_some() {
                return Err(());
            }
        }
        members.splice(pos..pos, deferred_own);
    }
    Ok(())
}

struct JsonScanner<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> JsonScanner<'a> {
    #[inline]
    fn peek(&self) -> Option<u8> {
        self.b.get(self.p).copied()
    }

    #[inline]
    fn ws(&mut self) {
        while let Some(&c) = self.b.get(self.p) {
            if matches!(c, b' ' | b'\t' | b'\r' | b'\n') {
                self.p += 1;
            } else {
                break;
            }
        }
    }

    #[inline]
    fn expect(&mut self, byte: u8) -> Result<(), ()> {
        if self.peek() == Some(byte) {
            self.p += 1;
            Ok(())
        } else {
            Err(())
        }
    }

    fn parse_string(&mut self) -> Result<String, ()> {
        let start = self.p;
        let has_escape = self.skip_string()?;
        if !has_escape {
            // Validated UTF-8 at start of `parse`; slice excludes surrounding quotes.
            let s = unsafe { std::str::from_utf8_unchecked(&self.b[start + 1..self.p - 1]) };
            Ok(s.to_owned())
        } else {
            serde_json::from_slice(&self.b[start..self.p]).map_err(|_| ())
        }
    }

    fn skip_string(&mut self) -> Result<bool, ()> {
        self.expect(b'"')?;
        let mut has_escape = false;
        let b = self.b;
        let mut p = self.p;
        while p < b.len() {
            let c = b[p];
            if c == b'"' {
                self.p = p + 1;
                return Ok(has_escape);
            }
            if c == b'\\' {
                has_escape = true;
                p += 1;
                if p >= b.len() {
                    return Err(());
                }
                match b[p] {
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => p += 1,
                    b'u' => {
                        if p + 4 >= b.len() {
                            return Err(());
                        }
                        let hex = &b[p + 1..p + 5];
                        if !hex.iter().all(u8::is_ascii_hexdigit) {
                            return Err(());
                        }
                        // Bail on UTF-16 surrogates (D800..=DFFF) so `serde_json` handles pairing rules identically.
                        if matches!(hex[0], b'd' | b'D') && matches!(hex[1], b'8' | b'9' | b'a'..=b'f' | b'A'..=b'F') {
                            return Err(());
                        }
                        p += 5;
                    }
                    _ => return Err(()),
                }
            } else if c < 0x20 {
                return Err(());
            } else {
                p += 1;
            }
        }
        Err(())
    }

    fn skip_object(&mut self, depth: usize) -> Result<(), ()> {
        if depth > 64 {
            return Err(());
        }
        self.expect(b'{')?;
        self.ws();
        if self.peek() == Some(b'}') {
            self.p += 1;
            return Ok(());
        }
        loop {
            self.ws();
            self.skip_string()?;
            self.ws();
            self.expect(b':')?;
            self.ws();
            self.skip_value(depth + 1)?;
            self.ws();
            match self.peek() {
                Some(b',') => self.p += 1,
                Some(b'}') => {
                    self.p += 1;
                    return Ok(());
                }
                _ => return Err(()),
            }
        }
    }

    fn skip_array(&mut self, depth: usize) -> Result<(), ()> {
        if depth > 64 {
            return Err(());
        }
        self.expect(b'[')?;
        self.ws();
        if self.peek() == Some(b']') {
            self.p += 1;
            return Ok(());
        }
        loop {
            self.ws();
            self.skip_value(depth + 1)?;
            self.ws();
            match self.peek() {
                Some(b',') => self.p += 1,
                Some(b']') => {
                    self.p += 1;
                    return Ok(());
                }
                _ => return Err(()),
            }
        }
    }

    fn skip_number(&mut self) -> Result<(), ()> {
        let start = self.p;
        if self.peek() == Some(b'-') {
            self.p += 1;
        }
        match self.peek() {
            Some(b'0') => self.p += 1,
            Some(b'1'..=b'9') => {
                self.p += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.p += 1;
                }
            }
            _ => return Err(()),
        }
        if self.peek() == Some(b'.') {
            self.p += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.p += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.p += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.p += 1;
            }
            let exp_start = self.p;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.p += 1;
            }
            if self.p - exp_start > 2 {
                return Err(());
            }
        }
        if self.p - start > 32 {
            return Err(());
        }
        Ok(())
    }

    fn skip_value(&mut self, depth: usize) -> Result<(), ()> {
        match self.peek() {
            Some(b'{') => self.skip_object(depth),
            Some(b'[') => self.skip_array(depth),
            Some(b'"') => self.skip_string().map(|_| ()),
            Some(b'-' | b'0'..=b'9') => self.skip_number(),
            Some(b't') if self.b[self.p..].starts_with(b"true") => {
                self.p += 4;
                Ok(())
            }
            Some(b'f') if self.b[self.p..].starts_with(b"false") => {
                self.p += 5;
                Ok(())
            }
            Some(b'n') if self.b[self.p..].starts_with(b"null") => {
                self.p += 4;
                Ok(())
            }
            _ => Err(()),
        }
    }
}

pub(crate) enum FamilyIndex {
    Lazy(LazyFamilies),
    Full(Families),
}

impl FamilyIndex {
    pub(crate) fn contains_member(&self, name: &str) -> bool {
        match self {
            Self::Lazy(l) => l.at.contains_key(name),
            Self::Full(f) => f.at.contains_key(name),
        }
    }

    pub(crate) fn member(&self, name: &str) -> Option<(&str, J)> {
        match self {
            Self::Lazy(l) => l.at.get(name).map(|&idx| l.materialize(idx)),
            Self::Full(f) => f.member(name).map(|(s, j)| (s, j.clone())),
        }
    }

    pub(crate) fn first_of_family(&self, stem: &str) -> Option<(String, J)> {
        match self {
            Self::Lazy(l) => {
                let pos = l.stems.iter().position(|s| s == stem)?;
                let idx = l.first_member[pos]?;
                let (_, rec) = l.materialize(idx);
                Some((l.members[idx].name.clone(), rec))
            }
            Self::Full(f) => f.family(stem).and_then(|m| m.first()).cloned(),
        }
    }

    pub(crate) fn names(&self) -> Vec<&str> {
        match self {
            Self::Lazy(l) => l.members.iter().map(|m| m.name.as_str()).collect(),
            Self::Full(f) => f.names().collect(),
        }
    }
}

/// Keep the key of a rejected index. Reading it again after a parse error
/// could mistake a repair for the bytes that failed.
pub(crate) fn read_index(dir: &Path) -> Result<Option<(Arc<FamilyIndex>, u128)>, (String, Option<u128>)> {
    type Read = (Stamp, u128, Arc<FamilyIndex>);
    type Kept = HashMap<Id, (Option<Read>, Arc<Mutex<()>>)>;
    static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
    let path = dir.join(INDEX);
    let Some((id, stamp)) = file_id_stamp(&path)? else { return Ok(None) };
    // By its file, however an import spells its path (a catalog's index is reached from
    // many directories): its stamp is that file's. Read by one thread at a time (a load's,
    // or one reading it ahead), the others waiting for it.
    let kept = || {
        let mut all = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        let (read, reading) = all.get_or_insert_with(HashMap::new).entry(id.to_owned()).or_default();
        read.as_ref().filter(|r| r.0 == stamp).map(|r| (r.2.clone(), r.1)).ok_or_else(|| reading.clone())
    };
    let reading = match kept() {
        Ok(known) => return Ok(Some(known)),
        Err(reading) => reading,
    };
    let _one = reading.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(known) = kept() {
        return Ok(Some(known));
    }
    let bytes = std::fs::read(&path).map_err(|e| (format!("cannot read {}: {e}", crate::shown(&path)), None))?;
    let key = crate::Doc::content_key(&bytes);
    let idx = match LazyFamilies::parse(bytes) {
        Ok(lazy) => Arc::new(FamilyIndex::Lazy(lazy)),
        Err(bytes) => {
            let j: J = serde_json::from_slice(&bytes).map_err(|e| (format!("invalid JSON in {}: {e}", crate::shown(&path)), Some(key)))?;
            let f = families(&j).map_err(|e| (format!("{}: {e}", crate::shown(&path)), Some(key)))?;
            Arc::new(FamilyIndex::Full(f))
        }
    };
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(id, (Some((stamp, key, idx.clone())), reading.clone()));
    Ok(Some((idx, key)))
}

pub(crate) fn has_member(path: &Path) -> Result<bool, String> {
    if path.extension().is_none_or(|x| x != "ink") {
        return Ok(false);
    }
    let Some(name) = path.file_stem().and_then(|s| s.to_str()) else { return Ok(false) };
    let dir = path.parent().unwrap_or(Path::new(""));
    let Some((fams, _)) = read_index(dir).map_err(|(m, _)| m)? else { return Ok(false) };
    Ok(fams.contains_member(name))
}

#[derive(Debug, Clone)]
pub struct Member {
    pub family: PathBuf,
    pub name: String,
    pub index: PathBuf,
    pub content: u128,
    pub record: J,
}

pub fn member_of(path: &Path) -> Result<Option<Member>, String> {
    lookup(path, None)
}

/// Watch the index even when it doesn't name this file yet or the family
/// source it names fails to load. Either can be repaired in the index alone.
pub(crate) fn lookup(path: &Path, mut probes: Option<&mut Vec<(PathBuf, Option<u128>)>>) -> Result<Option<Member>, String> {
    if path.extension().is_none_or(|x| x != "ink") {
        return Ok(None);
    }
    let Some(name) = path.file_stem().and_then(|s| s.to_str()) else { return Ok(None) };
    let dir = path.parent().unwrap_or(Path::new(""));
    let found = read_index(dir);
    if let Some(files) = &mut probes {
        let key = match &found {
            Ok(known) => known.as_ref().map(|(_, key)| *key),
            Err((_, key)) => *key,
        };
        let entry = (dir.join(INDEX), key);
        if !files.contains(&entry) {
            files.push(entry);
        }
    }
    let Some((fams, content)) = found.map_err(|(message, _)| message)? else { return Ok(None) };
    let Some((family, record)) = fams.member(name) else { return Ok(None) };
    let index = dir.join(INDEX);
    if let Some(f) = [path.to_path_buf(), path.with_extension("json")].into_iter().find(|f| f.exists()) {
        if let Some(files) = probes {
            files.push(if f.is_file() { crate::index_read(&f) } else { (f.clone(), None) });
        }
        return Err(format!(
            "{} is a file, and {} names member {name} of {family}.ink too: remove the file or the member (one name, one part)",
            crate::shown(&f),
            crate::shown(&index)
        ));
    }
    Ok(Some(Member { family: dir.join(format!("{family}.ink")), name: name.to_string(), index, content, record }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_member_is_its_groups_records_then_its_own() {
        let cases: J = serde_json::from_str(include_str!("family_cases.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let why = &case["why"];
            let raw = serde_json::to_vec(&case["index"]).unwrap();
            match families(&case["index"]) {
                Err(e) if case["error"] == J::Bool(true) => {
                    assert!(!e.is_empty(), "{why}");
                    assert!(LazyFamilies::parse(raw).is_err(), "lazy accepted invalid case: {why}");
                }
                Err(e) => panic!("{why}: {e}"),
                Ok(_) if case["error"] == J::Bool(true) => panic!("{why}: read, not refused"),
                Ok(fs) => {
                    let lazy = LazyFamilies::parse(raw).unwrap_or_else(|_| panic!("lazy rejected valid case: {why}"));
                    let got: Vec<J> = fs.list.iter().flat_map(|(f, m)| m.list.iter().map(move |(n, r)| json!([n, f, r]))).collect();
                    let lazy_got: Vec<J> = lazy
                        .members
                        .iter()
                        .enumerate()
                        .map(|(i, m)| {
                            let (f, r) = lazy.materialize(i);
                            json!([m.name, f, r])
                        })
                        .collect();
                    let want = case["members"].as_array().unwrap();
                    assert_eq!(serde_json::to_string(&got).unwrap(), serde_json::to_string(want).unwrap(), "{why}");
                    assert_eq!(serde_json::to_string(&lazy_got).unwrap(), serde_json::to_string(want).unwrap(), "lazy mismatch: {why}");
                    for w in want {
                        let name = w[0].as_str().unwrap();
                        assert_eq!(fs.member(name).map(|m| m.0), w[1].as_str(), "{why}: {name}");
                        let idx = FamilyIndex::Lazy(LazyFamilies::parse(serde_json::to_vec(&case["index"]).unwrap()).ok().unwrap());
                        let (lf, lr) = idx.member(name).unwrap();
                        assert_eq!(lf, w[1].as_str().unwrap(), "lazy family mismatch: {why}: {name}");
                        assert_eq!(serde_json::to_string(&lr).unwrap(), serde_json::to_string(&w[2]).unwrap(), "lazy record mismatch: {why}: {name}");
                    }
                    for (stem, m) in &fs.list {
                        let idx = FamilyIndex::Lazy(LazyFamilies::parse(serde_json::to_vec(&case["index"]).unwrap()).ok().unwrap());
                        assert_eq!(idx.first_of_family(stem), m.first().cloned(), "lazy first mismatch: {why}: {stem}");
                    }
                }
            }
        }
        // Reversed key order in JSON: groups before members before record.
        let reversed = br#"{"F":{"groups":[{"members":{"G1":{"x":2}},"record":{"a":2}}],"members":{"M1":{"x":1}},"record":{"a":1,"b":9}}}"#;
        let lazy = LazyFamilies::parse(reversed.to_vec()).ok().unwrap();
        let full = families(&serde_json::from_slice::<J>(reversed).unwrap()).unwrap();
        let idx = FamilyIndex::Lazy(lazy);
        assert_eq!(idx.first_of_family("F"), full.family("F").and_then(|m| m.first()).cloned());
        for name in ["M1", "G1"] {
            let (lf, lr) = idx.member(name).unwrap();
            let (ff, fr) = full.member(name).unwrap();
            assert_eq!(lf, ff);
            assert_eq!(serde_json::to_string(&lr).unwrap(), serde_json::to_string(fr).unwrap());
        }
        assert!(members(&json!({"members": {"A": {}}, "groups": [{"members": {"A": {}}}]})).unwrap_err().contains("twice"));
        assert!(families(&json!({"F": {"members": {"X": {}}}, "G": {"members": {"X": {}}}})).unwrap_err().contains("in both F and G"));
        assert!(families(&json!({"../f/f": {}})).unwrap_err().contains("a family's name"));
    }
}
