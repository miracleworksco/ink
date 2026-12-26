//! What the springs' gives leave unread. The forces are read to first order in them (`springs::Give`): as a joint gives, the
//! inertia between what it carries and what carries it changes, and the springs' own accelerations ask more by that. Told
//! as a band on each stepped row, zero where no give changes an inertia.

use super::forces::Eval;
use super::types::Layout;
use crate::model::Model;

#[derive(Clone, Copy, Default)]
pub(super) struct Unread {
    /// The largest share of its motion left out: that of the inertia a give has changed, or the square of a turn's own give,
    /// which meets its forces, and bends them, by its sine.
    share: f64,
    /// How far it has been from where its motion is written.
    far: f64,
    /// How many times further it gives than its springs alone would let it, the motion of what carries it easing them.
    eased: f64,
    /// How far it would give to the largest force left out.
    pushed: f64,
}

/// Past this share, what the first order leaves out is not told by it.
const LARGE: f64 = 0.2;

fn own(lay: &Layout, ev: &Eval, k: usize) -> f64 {
    if k < lay.ns { ev.inertia[k] } else { ev.mss[k][k] }
}

/// What each sprung joint's give leaves out, as a share, and of which row.
fn shares<'a>(lay: &'a Layout, y: &'a [f64], ev: &'a Eval) -> impl Iterator<Item = (usize, usize, f64)> + 'a {
    let give = |i: usize| y[lay.ns + i];
    let bent = (0..lay.w.len()).filter(|&i| lay.turn[i]).map(move |i| (i, lay.ns + i, give(i) * give(i)));
    let size = |k: usize, l: usize| (own(lay, ev, k) * own(lay, ev, l)).sqrt();
    bent.chain(ev.swung.iter().map(move |&(i, k, l, change)| (i, k, (change * give(i)).abs() / size(k, l)))).filter(|s| s.2.is_finite())
}

/// The joint, and why its motion is not followed past here: a part gives too far for the forces on it to be told.
pub(super) fn too_far(model: &Model, lay: &Layout, y: &[f64], ev: &Eval) -> Option<(usize, String)> {
    let (i, _, _) = shares(lay, y, ev).filter(|s| s.2 > LARGE).max_by(|a, b| a.2.total_cmp(&b.2))?;
    let j = lay.w[i];
    let (name, turn) = model.released()[j];
    let far = if turn { format!("{:.3} deg", y[lay.ns + i].abs().to_degrees()) } else { format!("{:.3} mm", y[lay.ns + i].abs()) };
    let why = format!(
        "its springs let {name} {far} from where its motion is written, and Ink knows the forces there only while that is small: hold it stiffer \
         or slow what throws it"
    );
    Some((j, why))
}

impl Unread {
    pub(super) fn band(&self) -> f64 {
        match (self.share, self.far) {
            (0.0, _) | (_, 0.0) => self.pushed,
            (share, far) => share * far * self.eased + self.pushed,
        }
    }
}

/// `before`, and what is left out at this state.
pub(super) fn unread(before: &[Unread], lay: &Layout, y: &[f64], ev: &Eval) -> Vec<Unread> {
    let (n, ns) = (lay.n(), lay.ns);
    let (mut share, mut force) = (vec![0.0f64; n], vec![0.0f64; n]);
    shares(lay, y, ev).for_each(|(_, k, s)| share[k] = share[k].max(s));
    // A simulated coordinate's own acceleration is read with the give.
    for &(i, k, l, change) in ev.swung.iter().filter(|s| s.2 >= ns) {
        force[k] += (change * (y[ns + i] * ev.acc[l] + y[n + ns + i] * y[n + l])).abs();
    }
    // What moves together is read as well as the worst of it is.
    loop {
        let worst: Vec<f64> = (0..n).map(|k| (0..n).filter(|&l| ev.mss[k][l] != 0.0).map(|l| share[l]).fold(share[k], f64::max)).collect();
        if worst == share {
            break;
        }
        share = worst;
    }
    let row = |(k, b): (usize, &Unread)| {
        let (mut eased, mut pushed) = (1.0, 0.0);
        if k >= ns && share[k] > 0.0 {
            let spring = 1e6 * ev.keff[k - ns][k - ns];
            // What falls is eased by nothing: its motion grows, and what is left out with it.
            let held = if lay.falls.is_some() { spring } else { spring + ev.give[0][k][k - ns] };
            eased = if held > 0.0 { (spring / held).max(1.0) } else { f64::INFINITY };
            pushed = if held > 0.0 { force[k] / held } else { f64::INFINITY };
        }
        Unread { eased: b.eased.max(eased), share: b.share.max(share[k]), far: b.far.max(y[k].abs()), pushed: b.pushed.max(pushed) }
    };
    before.iter().enumerate().map(row).collect()
}
