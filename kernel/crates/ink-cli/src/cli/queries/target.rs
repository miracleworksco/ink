use crate::{InkError, Item, Session};
use ink::view::Local;

pub(super) const EMPTY_CAUSE: &str = "(max a b) is the intersection of a and b, (min a b) their union. Shapes that only touch don't intersect";

pub(super) fn bounded_local(s: &mut Session, it: &Item) -> Result<Option<Local>, InkError> {
    let local = s.local(it);
    if local.is_none() {
        let f = s.doc.placed_field(it);
        s.reach(f).require_whole(&it.label)?;
    }
    Ok(local)
}

/// Finds, all at once, the bounds `item_bounds` and `rigid` ask of each of `items` one by one: each
/// placed body's own (a rigid placement reads them) and then each target's field's. The session
/// keeps the answers, the same answers as asked one by one, so asking after this reads them.
pub(crate) fn bound_all(s: &mut Session, items: &[Item]) {
    let fields = reach_all(s, items);
    s.bounds_all(&fields);
}

/// As `bound_all`, but of each target's field only its reach (`item_reach`); its fields.
pub(super) fn reach_all(s: &mut Session, items: &[Item]) -> Vec<u32> {
    let bodies: Vec<u32> = items
        .iter()
        .filter_map(|it| {
            let (body, xf) = it.instance.as_ref()?;
            if !s.placement_is_fixed(xf) {
                return None;
            }
            s.doc.body(body).map(|b| b.shape)
        })
        .collect();
    s.bounds_all(&bodies);
    let mut fields = Vec::with_capacity(items.len());
    for it in items {
        fields.push(s.local(it).map_or_else(|| s.doc.placed_field(it), |l| l.shape));
    }
    s.reach_all(&fields);
    fields
}

pub(super) fn whole_placed_field(s: &mut Session, it: &Item) -> Result<u32, InkError> {
    let f = s.doc.placed_field(it);
    let reach = s.reach(f);
    reach.check_stopped(&it.label)?;
    if !reach.whole {
        if let Some(local) = s.local(it) {
            let Some((lo, hi, _)) = s.bounds_checked(local.shape).map_err(|_| InkError::bounds_stopped(&it.label))? else {
                return Ok(s.doc.g.constant(1.0));
            };
            let (lo, hi) = local.world_box(lo, hi);
            let (lo, hi) = (lo.map(f64::next_down), hi.map(f64::next_up));
            if lo.into_iter().chain(hi).all(f64::is_finite) {
                let enclosed = s.doc.clip(f, lo, hi);
                s.reach(enclosed).require_whole(&it.label)?;
                return Ok(enclosed);
            }
        }
        reach.require_whole(&it.label)?;
    }
    Ok(f)
}
