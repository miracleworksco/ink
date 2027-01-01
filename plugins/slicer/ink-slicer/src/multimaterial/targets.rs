//! A tool selection is not a temperature command. Keep the command address
//! (T, filament I, or current) separate from the physical heater identity.
use super::MmPlan;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Heater {
    Explicit(usize),
    Nozzle(usize),
}

pub(crate) struct Targets {
    slots: BTreeMap<usize, Heater>,
    commanded: BTreeMap<Heater, f64>,
}

impl Targets {
    pub(crate) fn new(plan: &MmPlan, heater_t: impl Fn(usize) -> Option<usize>) -> Self {
        let slots = plan
            .zones
            .iter()
            .map(|z| {
                let key = match heater_t(z.slot) {
                    Some(t) => Heater::Explicit(t),
                    None => Heater::Nozzle(plan.nozzle_id_for_slot(z.slot)),
                };
                (z.slot, key)
            })
            .collect();
        Self {
            slots,
            commanded: BTreeMap::new(),
        }
    }

    pub(crate) fn record(
        &mut self,
        active: usize,
        args: &[&str],
        target: f64,
        startup: bool,
    ) -> bool {
        if args.contains(&"A") || args.contains(&"G") {
            // Startup resets parked tools before firmware initializes them.
            // No per-nozzle evidence survives a reset.
            self.commanded.clear();
            for &key in self.slots.values() {
                if !startup || matches!(key, Heater::Explicit(_)) {
                    self.commanded.insert(key, target);
                }
            }
            return true;
        }
        let index = |letter| args.iter().find_map(|a| a.strip_prefix(letter));
        let key = match (index('T'), index('I')) {
            (Some(t), None) => t.parse().ok().map(Heater::Explicit),
            (None, Some(i)) => i
                .parse::<usize>()
                .ok()
                .and_then(|slot| self.slots.get(&slot).copied()),
            (None, None) => self.slots.get(&active).copied(),
            _ => None,
        };
        let Some(key) = key else { return false };
        self.commanded.insert(key, target);
        true
    }

    /// Missing evidence is distinct from an explicitly off or cold heater.
    pub(crate) fn at(&self, slot: usize) -> Option<f64> {
        self.commanded.get(self.slots.get(&slot)?).copied()
    }
}
