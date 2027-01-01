//! What joins the parts of a scene, each fact measured once and kept with the scene.
//!
//! A check asks its own question of a measurement here and never takes its own, so two checks cannot differ on what is
//! there, only on what they make of it. A measurement says what it rests on, and `None` where it could not be taken:
//! that is not known, which is neither held nor loose.

pub(crate) mod probe;
pub(crate) mod screw;

use crate::scene::{AssemblyScene, ThreadedReceiverKind};
use crate::spatial::retention::solid_at;
use ink_core::V3;
use screw::{Layer, Screw, ScrewSlot};
use std::sync::OnceLock;

/// The measurements of one scene, each taken when first asked for.
#[derive(Default)]
pub(crate) struct Joints {
    inserts: OnceLock<Vec<Insert>>,
    /// By part. Each fills its own, asking nothing else of the record and starting no parallel work: a thread that waited here could
    /// be the one the answer waits for.
    screws: OnceLock<Vec<ScrewSlot>>,
}

impl AssemblyScene {
    /// Catalog screw `s`, if that is what the part is and its record gives it a thread.
    pub(crate) fn screw(&self, s: usize) -> Option<Screw<'_>> {
        let slots = self.joints.screws.get_or_init(|| screw::slots(self));
        let like = slots[s].like?;
        let profile = slots[like].profile.get_or_init(|| screw::profile_of(self, like));
        Some(Screw { profile, thread: slots[s].thread.get_or_init(|| screw::thread_of(self, s, profile)).as_ref(), stated: slots[s].stated })
    }

    /// Every part round that screw from its head to its tip, and how far up it is first met.
    pub(crate) fn round(&self, s: usize) -> Option<&[(usize, f64)]> {
        let profile = self.screw(s)?.profile;
        Some(self.joints.screws.get()?[s].round.get_or_init(|| screw::round_of(self, s, profile)))
    }

    /// What it goes through, layer by layer.
    pub(crate) fn layers(&self, s: usize) -> Option<&[Layer]> {
        let profile = self.screw(s)?.profile;
        Some(self.joints.screws.get()?[s].layers.get_or_init(|| screw::layers_of(self, s, profile)))
    }

    /// Every heat-set insert.
    pub(crate) fn inserts(&self) -> &[Insert] {
        self.joints.inserts.get_or_init(|| {
            let is = |p: &&crate::scene::PlacedPart| p.receiver_kind == Some(ThreadedReceiverKind::HeatSetInsert);
            self.parts.iter().filter(is).map(|p| Insert { part: p.id, bites: bites(self, p.id) }).collect()
        })
    }
}

/// A heat-set insert, and what its knurl bites halfway up it.
pub(crate) struct Insert {
    pub part: usize,
    /// The parts that reach the knurl, each with which of 16 rays round it do: a ray and the one eight on are opposite.
    /// `None` where its record gives no knurl to measure at.
    bites: Option<Vec<(usize, u16)>>,
}

fn bites(scene: &AssemblyScene, q: usize) -> Option<Vec<(usize, u16)>> {
    let (parts, h) = (&scene.parts, scene.parts[q].heat_set.as_deref()?);
    let (r, z) = (0.5 * h.outer_dia_mm, 0.5 * h.installed_length_mm);
    // The surface itself does not grip. Step inside by the roundoff of the two transforms.
    let inside = r - h.roundoff(parts[q].pose.apply_point([0., 0., z])) / 2.;
    let rays: [V3; 16] = std::array::from_fn(|i| {
        let (sn, cs) = (std::f64::consts::TAU * i as f64 / 16.0).sin_cos();
        parts[q].pose.apply_point([inside * cs, inside * sn, z])
    });
    let bite = |k: usize| (0..16).filter(|&i| solid_at(scene, k, rays[i])).map(|i| 1 << i).sum();
    Some((0..parts.len()).filter(|&k| k != q && !parts[k].is_fastener()).map(|k| (k, bite(k))).filter(|b| b.1 != 0).collect())
}

/// Do these rays reach material on two opposite sides, so that it grips?
fn grips(rays: u16) -> bool {
    rays & rays.rotate_left(8) != 0
}

impl Insert {
    /// Is it gripped, by one part or by the two a split hole is in?
    pub fn gripped(&self) -> Option<bool> {
        Some(grips(self.bites.as_ref()?.iter().fold(0, |all, b| all | b.1)))
    }

    /// The most it can be pulled with before what is round it lets go, N, and the part that does: all of a cylinder of it as wide and as long as
    /// the insert sheared, at half its tensile strength. A real knurl holds less. `None` where that is not known.
    pub fn pulls_out_at(&self, scene: &AssemblyScene) -> Option<(f64, usize)> {
        let h = scene.parts[self.part].heat_set.as_deref()?;
        let round = std::f64::consts::PI * h.outer_dia_mm * h.installed_length_mm;
        let part = |k: usize| scene.parts[k].material.as_deref().or(scene.parts[k].record_material.as_deref()).and_then(ink::materials::strength);
        self.hosts().filter_map(|k| Some((0.5 * round * part(k)?.mpa, k))).max_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// All parts touching the knurl, including each half of a split hole.
    pub fn contacts(&self) -> impl Iterator<Item = usize> {
        self.bites.iter().flatten().map(|b| b.0)
    }

    /// The parts that each grip it alone, so that it leaves none of them. The halves of a split hole do not.
    pub fn hosts(&self) -> impl Iterator<Item = usize> {
        self.bites.iter().flatten().filter(|b| grips(b.1)).map(|b| b.0)
    }
}
