//! What an export keeps for the next one, in the kernel's store (`ink_kernel::cache`): each part's solids, by all they are
//! built from, and what the check of a placed part found, by all it read. After an edit to one part, the others are neither
//! built nor checked again.
//!
//! The two are kept apart because only the second is a certificate, and it does not take the first's word: it is kept under
//! what the written file says of the part (`ParsedStep::said`), read back from that file, never under what was meant to be
//! written. Both hold this program and the `ink` that answered it, so nothing outlives a change to the exporter, the checker
//! or the kernel. A file that does not read back whole is no file (the store's checksum), and what does not come back from
//! its own text exactly is not kept.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) use ink_core::graph::Fingerprint;
use ink_kernel::cache;
pub(crate) use ink_kernel::cache::enabled;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use solidcore_record::brep::Brep;

use crate::brep_ops::Mat4;
use crate::ink_eval::ThreadRecord;
use crate::step_io::ProductPmi;

const KIND: &str = "step";

/// To say what `what` is made from: begun with this program and `ink`, the program whose answers it read.
pub(crate) fn inputs(what: &str, ink: u128) -> Option<(u128, Fingerprint)> {
    let mut fp = Fingerprint::default();
    fp.str(what).key(ink);
    Some((cache::program()?, fp))
}

/// The key of what `inputs` began, all of it said.
pub(crate) fn key((program, fp): (u128, Fingerprint)) -> u128 {
    cache::key(program, fp.value())
}

/// A 128-bit name as `ink` prints one.
pub(crate) fn named(hex: &Value) -> Option<u128> {
    u128::from_str_radix(hex.as_str()?, 16).ok()
}

/// A body as built: what the scene reads of it, and its solids as the file is written from them.
#[derive(Clone, Serialize, Deserialize)]
pub struct KeptBody {
    pub color: Option<[f32; 3]>,
    pub frames: BTreeMap<String, Mat4>,
    pub pmi: ProductPmi,
    pub provenance: Vec<String>,
    /// Each with the file it is written in, which a receipt leaves out.
    pub threads: Vec<(ThreadRecord, PathBuf)>,
    /// As drawn, and mirrored: each where an export has written it so.
    pub solids: [Option<Vec<Arc<Brep>>>; 2],
}

/// The body kept under `key`, where it has the solids of each hand asked for.
pub(crate) fn body(key: u128, hands: [bool; 2]) -> Option<KeptBody> {
    let mut b: KeptBody = cache::load(KIND, key)?;
    for (thread, file) in &mut b.threads {
        thread.source_file.clone_from(file);
    }
    hands.iter().zip(&b.solids).all(|(asked, has)| !asked || has.is_some()).then_some(b)
}

/// Keeps `b`; with `add`, beside what solids were kept under `key` before.
pub(crate) fn keep_body(key: u128, mut b: KeptBody, add: bool) {
    if let Some(before) = body(key, [false; 2]).filter(|_| add) {
        for (has, had) in b.solids.iter_mut().zip(before.solids) {
            *has = has.take().or(had);
        }
    }
    keep(key, &b);
}

/// What the check of a placed part that passed found.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Checked {
    /// Its report, but for what the file, the model and the part were called.
    pub report: Value,
    /// Of each of its solids as read, its area and how much of that is analytic (mm²).
    pub areas: Vec<[f64; 2]>,
}

pub(crate) fn checked(key: u128) -> Option<Checked> {
    cache::load(KIND, key)
}

pub(crate) fn keep_checked(key: u128, c: &Checked) {
    keep(key, c);
}

fn keep<T: Serialize + DeserializeOwned>(key: u128, value: &T) {
    let back = |text: &[u8]| serde_json::from_slice::<T>(text).ok().and_then(|v| serde_json::to_vec(&v).ok());
    if serde_json::to_vec(value).is_ok_and(|text| back(&text).as_ref() == Some(&text)) {
        cache::store(KIND, key, value);
    }
}
