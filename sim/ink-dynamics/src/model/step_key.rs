//! Inputs of the default kinematic step choice. Read the compiled mechanism so
//! that an edit which leaves it unchanged can keep its subdivision. Exhaustive
//! patterns make additions to the model an explicit decision.
use super::*;
use ink_core::graph::Fingerprint;
use ink_core::tape::Names;
use ink_kernel::cache;

pub(super) trait InputKey {
    fn put(&self, fp: &mut Fingerprint);
}

macro_rules! fields {
    ($t:ident { $($field:ident),* $(; $($skip:ident),*)? }) => {
        impl InputKey for $t {
            fn put(&self, fp: &mut Fingerprint) {
                let Self { $($field,)* $($($skip: _,)*)? } = self;
                $($field.put(fp);)*
            }
        }
    };
}

macro_rules! words {
    ($($t:ty),*) => {$(
        impl InputKey for $t {
            fn put(&self, fp: &mut Fingerprint) { fp.word(*self as u64); }
        }
    )*};
}
words!(usize, bool, i8);
impl InputKey for f64 {
    fn put(&self, fp: &mut Fingerprint) {
        fp.f64(*self);
    }
}
impl InputKey for String {
    fn put(&self, fp: &mut Fingerprint) {
        fp.str(self);
    }
}
impl<T: InputKey> InputKey for Option<T> {
    fn put(&self, fp: &mut Fingerprint) {
        self.is_some().put(fp);
        if let Some(value) = self {
            value.put(fp);
        }
    }
}
impl<T: InputKey> InputKey for [T] {
    fn put(&self, fp: &mut Fingerprint) {
        self.len().put(fp);
        for x in self {
            x.put(fp);
        }
    }
}
impl<T: InputKey, const N: usize> InputKey for [T; N] {
    fn put(&self, fp: &mut Fingerprint) {
        self.as_slice().put(fp);
    }
}
impl<T: InputKey> InputKey for Vec<T> {
    fn put(&self, fp: &mut Fingerprint) {
        self.as_slice().put(fp);
    }
}
impl<T: InputKey> InputKey for Arc<T> {
    fn put(&self, fp: &mut Fingerprint) {
        (**self).put(fp);
    }
}
macro_rules! tuple {
    ($($t:ident $i:tt),*) => {
        impl<$($t: InputKey),*> InputKey for ($($t),*) {
            fn put(&self, fp: &mut Fingerprint) { $(self.$i.put(fp);)* }
        }
    };
}
tuple!(A 0, B 1);
tuple!(A 0, B 1, C 2);
tuple!(A 0, B 1, C 2, D 3);

impl InputKey for Tape {
    fn put(&self, fp: &mut Fingerprint) {
        let names = Names::of(&[self], &Ctx::new(0., vec![]));
        names.raw(fp);
        self.fingerprint(fp, &names);
    }
}
impl InputKey for Num {
    fn put(&self, fp: &mut Fingerprint) {
        match self {
            Num::C(c) => c.put(fp.word(0)),
            Num::T(t) => t.put(fp.word(1)),
            Num::S(t, r) => {
                t.put(fp.word(2));
                r.put(fp);
            }
        }
    }
}
impl InputKey for Rides {
    fn put(&self, fp: &mut Fingerprint) {
        match *self {
            Rides::Span(a, b) => (a, b).put(fp.word(0)),
            Rides::Wrap(a, b, c) => (a, b, c).put(fp.word(1)),
        }
    }
}

fields!(Placement { reads_time_solve, r, dr, p, dp, dt2, dq; pose });
fields!(Body { label, mass, center, inertia, at, spin, rest, unknown, measure_pivot, measure, of, apart, released; reach });
fields!(Applied { force, torque, at, on, dq, of, apart, path, released, rest, stays, within, leans });
fields!(Coupled { name, lines, torque, link, line_rates, first, pretension, held, efficiency, share, side, carries, holds, ends });
fields!(End { path, on, dt, dt2, dq, input, outside, carriers, meets });
fields!(Meets { at, along });
fields!(Input { joint, frame, axis, turn, rate, partial_t, along });
fields!(Balancing { reaction, axis, turn, rate });
fields!(Thread { coupling, pitch, e, eb, explicit_reverse });
fields!(Reaction { guide_thread, unverified_load, path, frame, carries, without_mass, unbounded, leaves_out, coords, moves_with, moved_by_t, belts });
fields!(MadeRound { body, first, second });
fields!(SpinCentre { body, within, of });
fields!(Strip { label, mass, err, shift, length, closed, total, starts, lengths, sweeps, pieces, ends, on, of, apart });
fields!(Point { pos, acc, dq });
fields!(Coordinate { unverified_load, name, q, dq, ddq, dddq, d4q, moves });
fields!(Actuator { accuracy, path, unavailable, unverified_load, turn, along, drive, rate, lo, hi, gap, coupled, holding_screw, leaves_out, command; source, rms_refusal, estimated_join, estimated_inputs, estimated_motion });
fields!(Speed { path, rate, lo, hi });
fields!(Turn { link, axis, frame, dt, dt2, dq, angle, rate, acc, along });
fields!(Group { turn, members, effort });
fields!(Tracked { curvature, values, rates, unit, least, group, serves, of });
fields!(Model {
    gravity, coords, actuators, bodies, strips, loads, reactions, couplings, balances, drives, joints, unseparated, trains, tracked, groups, reads, reads_carried, span, params,
    driven_by_nothing, held_by_nothing, unlinked, made_round, spin_centres, deforming, left_out, carried, measured, published, spin_inertia, res, unsettled,
    unsettled_carried, massless, sets, solves, simulated, leaves, speeds, reads_moment;
    load_stops, estimated_inputs, wires, wires_off, rubs, follow, states, roots, springs, moments, cache_steps, chosen, swept, static_bodies, twin
});

impl Model {
    // On a fresh kinematic model, only solves can call Follow or use prior roots.
    // The twin and the actuator source location only explain crossed limits.
    // Shared drives classify at fixed moments of the declared span. The remaining
    // caches derive from the keyed model, including each placement's joined tape.
    pub(super) fn step_key(&self, span: (f64, f64)) -> Option<u128> {
        if !cache::enabled() || !self.solves.is_empty() || self.states.is_some() || self.springs.is_some() || ink_kernel::stop::reached() {
            return None;
        }
        // Without a declared span, shared drives are classified at the first
        // moment read. A caller's span alone cannot say which worker got there first.
        if self.span.is_none() && !self.drives.is_empty() {
            return None;
        }
        cache::ask(crate::code(), "kinematic steps", |fp| {
            rayon::current_num_threads().put(fp);
            span.put(fp);
            self.put(fp);
            true
        })
    }
}
