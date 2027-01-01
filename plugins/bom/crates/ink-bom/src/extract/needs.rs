//! What the bought parts need beside them that the model does not draw: contacts by the wires, fuses by the piece.
//!
//! A crimp contact is needed in each way of a housing that a wire ends in and that has none: none placed on that way's frame,
//! none the wiring puts on the wire, and none that came on a finished lead. All of it is by what the model names, never by
//! what stands near what. Where it names no way, the bill says so and orders nothing.

use super::custom::round3;
use super::placed::{Batch, Occurrence};
use super::{Extractor, Purchase, capped};
use crate::catalog::{CatalogRecord, Need, NeedPart, Tool, or_equal};
use ink::lang::ports::{Picked, Within, pick};
use ink::lang::wiring::Size;
use ink::lang::{Item, WireEnd};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// So many of one thing more to buy, and what for.
pub(super) struct Needed {
    pub record: Rc<CatalogRecord>,
    pub quantity: usize,
    pub paths: Vec<String>,
}

/// Is what is at `path` in what is at `of`, or that itself?
fn within(path: &str, of: &str) -> bool {
    path.strip_prefix(of).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// `1 x XHP-4, 2 x XHP-2`
fn counted(of: &BTreeMap<String, usize>) -> String {
    of.iter().map(|(name, n)| format!("{n} × {name}")).collect::<Vec<_>>().join(", ")
}

/// What is known of a lead is from its record and its housing's. Neither shows the lead in hand, nor how its maker wants it altered.
pub(super) const CHECK_FIRST: &str = "check the makers' sheets before altering a lead";

/// Of a housing that needs another contact than the one a lead came with. What becomes of the lead's end is not for the bill to say.
fn another_contact(own: &str, lead: &str) -> String {
    format!("the {own} on {lead} does not go in it: {CHECK_FIRST}")
}

/// What one kind of thing is needed by.
#[derive(Default)]
struct By {
    record: Rc<CatalogRecord>,
    quantity: usize,
    holders: BTreeMap<String, usize>,
    paths: BTreeSet<String>,
    why: BTreeSet<String>,
}

/// Why the contact of a way is none that can be ordered.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Unsaid {
    /// The housing names none.
    Contact,
    /// None of those it names, for this reason.
    Named(String, String),
}

fn said(size: Size) -> String {
    match size {
        Size::Awg(n) => format!("{n} AWG"),
        Size::Mm2(a) => format!("{a} mm²"),
    }
}

/// What closes `part` on `wires`, which go in together, where its maker says.
fn closed_by(part: &NeedPart, wires: &[&WireEnd]) -> Option<String> {
    let [least, most] = together(wires).over;
    let closes = |t: &&Tool| t.over[0] <= least + 1e-9 && most <= t.over[1] + 1e-9;
    part.tools.first()?;
    Some(part.tools.iter().find(closes).map_or_else(
        || format!("no tool {} lists closes it on wire {} mm over the insulation", part.manufacturer, round3(most)),
        |t| {
            let from = t.feeds_from.as_ref().map(|reel| format!(", which feeds from {reel}, and not loose ones")).unwrap_or_default();
            format!("on wire {} to {} mm over the insulation it is closed by {}{from}", t.over[0], t.over[1], t.name)
        },
    ))
}

fn together(wires: &[&WireEnd]) -> Within {
    let mut x = Within::default();
    wires.iter().filter_map(|w| Some((w.size?, w.over))).for_each(|(size, over)| x.with(size, over));
    x
}

/// Which of `parts` takes all of `wires`, which go in together. Only one that surely does is ordered.
fn picked(parts: &[NeedPart], wires: &[&WireEnd]) -> Result<usize, Unsaid> {
    if parts.is_empty() {
        return Err(Unsaid::Contact);
    }
    let x = together(wires);
    let list = parts.iter().map(|p| p.mpn.as_str()).collect::<Vec<_>>().join(" and ");
    let of = |w: &WireEnd| w.size.map_or_else(|| w.wire.clone(), |s| format!("{} ({}, {} mm over its insulation)", w.wire, said(s), round3(w.over[1])));
    let wire = wires.iter().map(|w| of(w)).collect::<Vec<_>>().join(" with ");
    if let Some(w) = wires.iter().find(|w| w.size.is_none()) {
        return Err(Unsaid::Named("not known: the wire's size isn't said".into(), format!("{} does not say its size", w.wire)));
    }
    let found = pick(parts.iter().map(|p| p.takes.as_ref()), &x);
    if let Picked::One(k) = found {
        return Ok(k);
    }
    let unsaid: Vec<&str> = parts.iter().filter(|p| p.takes.is_none()).map(|p| p.mpn.as_str()).collect();
    Err(if !unsaid.is_empty() {
        Unsaid::Named(format!("not known: which wires {} takes", unsaid.join(" and ")), format!("wanted for {wire}"))
    } else if found == Picked::Refused {
        Unsaid::Named("none it names takes the wire".into(), format!("{wire} does not fit {list}"))
    } else {
        Unsaid::Named("none it names is sure to take the wire".into(), format!("{wire} may not fit {list}"))
    })
}

impl Extractor<'_> {
    /// Takes out the contacts that came on a ready-made lead, by what that lead's record says of its ends: they are drawn, and
    /// bought with it.
    pub(super) fn came_on_a_lead(&mut self, items: &[Item], root: Option<&str>, batches: &mut Vec<Batch<Purchase>>) {
        let ends = root.map_or_else(Vec::new, |root| self.doc.wire_ends(root));
        // The crimp on each such end, with the lead's own contact; and whether that goes in there as well as the one that was picked.
        let mut on: Vec<(&str, Option<String>, bool)> = Vec::new();
        for w in &ends {
            let Some(own) = self.lead_of(w).and_then(|lead| lead.own_contact.clone()) else { continue };
            let own = self.number(&own);
            // (The pin is the housing's, or of an assembly that has that one housing.)
            let mut housings = batches.iter().flat_map(|b| &b.units).filter(|u| u.record.record.needs.iter().any(|n| !n.parts.is_empty()));
            let its = housings.clone().find(|u| within(&w.part, &u.path)).or_else(|| {
                let mut inside = housings.by_ref().filter(|u| within(&u.path, &w.part));
                inside.next().filter(|_| inside.next().is_none())
            });
            let takes_own = its.is_some_and(|u| u.record.record.needs.iter().flat_map(|n| &n.parts).any(|p| own == self.number(&p.mpn)));
            // That one housing is in an assembly says nothing of a pin there, unless it and its contacts are all there is in it.
            let its_pin = its.is_some_and(|u| {
                let whats: Vec<&String> = u.record.record.needs.iter().map(|n| &n.what).collect();
                let contacts = batches.iter().flat_map(|b| &b.units).filter(|c| c.record.record.serves.as_ref().is_some_and(|s| whats.contains(&s)));
                let of_it: Vec<usize> = contacts.chain([u]).flat_map(|u| u.members.iter().copied()).collect();
                within(&w.part, &u.path) || !(0..items.len()).any(|i| within(&items[i].label, &w.part) && !of_it.contains(&i))
            });
            let mut used = takes_own && its_pin;
            if let Some(crimp) = w.crimp.as_deref() {
                let is_own = batches.iter().flat_map(|b| &b.units).any(|u| within(&u.path, crimp) && u.record.record.mpn == own);
                used = is_own || w.picked && used;
                on.push((crimp, own, w.picked && takes_own));
            }
            if !used {
                self.other_ends.push((w.bodies.clone(), format!("{}/{}", w.part, w.at)));
            }
        }
        for batch in batches.iter_mut() {
            let units = std::mem::take(&mut batch.units);
            let (came, bought): (Vec<_>, Vec<_>) =
                units.into_iter().partition(|u| on.iter().any(|(crimp, own, goes)| within(&u.path, crimp) && (*goes || u.record.record.mpn == *own)));
            batch.units = bought;
            batch.order.retain(|k| !came.iter().any(|u| u.members.contains(k)));
        }
        batches.retain(|b| !b.units.is_empty());
    }

    /// A maker's number as the catalog has it, by whatever name of that it is given.
    fn number(&mut self, given: &str) -> Option<String> {
        self.lookup_catalog_sku(given).and_then(|r| r.0.mpn).or(Some(given.into()))
    }

    /// What the bought parts in `batches` need, and by path the note of each housing whose contacts are not all known.
    pub(super) fn needed(&mut self, items: &[Item], batches: &[Batch<Purchase>], root: Option<&str>) -> (Vec<Needed>, BTreeMap<String, String>) {
        struct Holder<'a> {
            path: &'a str,
            name: String,
            need: &'a Need,
            unit: &'a Occurrence<Purchase>,
        }
        let units: Vec<&Occurrence<Purchase>> = batches.iter().flat_map(|b| &b.units).collect();
        let name = |r: &CatalogRecord| r.mpn.clone().unwrap_or_else(|| r.display_name());
        let holders: Vec<Holder> = units
            .iter()
            .flat_map(|&u| u.record.record.needs.iter().map(move |need| (u, need)))
            .map(|(unit, need)| Holder { path: &unit.path, name: name(&unit.record.record), need, unit })
            .collect();
        if holders.is_empty() {
            return Default::default();
        }
        let (mut by, mut notes): (BTreeMap<(String, String), By>, BTreeMap<String, String>) = Default::default();
        let mut add = |key: (String, String), record: &dyn Fn() -> CatalogRecord, n: usize, holder: &Holder, why: Option<String>| {
            let x = by.entry(key).or_insert_with(|| By { record: Rc::new(record()), ..Default::default() });
            x.quantity += n;
            if x.paths.insert(holder.path.to_owned()) {
                *x.holders.entry(holder.name.clone()).or_insert(0) += 1;
            }
            x.why.extend(why);
        };
        let nameless = |name: String| CatalogRecord { name: Some(name), ..Default::default() };

        let mut drawn: BTreeMap<&str, usize> = BTreeMap::new();
        for what in units.iter().filter_map(|u| u.record.record.serves.as_deref()) {
            *drawn.entry(what).or_insert(0) += 1;
        }
        for h in &holders {
            let Some(each) = h.need.each else { continue };
            // One that is drawn is on the bill already.
            let there = drawn.get_mut(h.need.what.as_str()).map_or(0, |left| {
                let n = each.min(*left);
                *left -= n;
                n
            });
            if each > there {
                add((h.need.what.clone(), String::new()), &|| nameless(format!("{}, which one isn't said", h.need.what)), each - there, h, None);
            }
        }

        let housings: Vec<&Holder> = holders.iter().filter(|h| h.need.each.is_none()).collect();
        let ends = root.filter(|_| !housings.is_empty()).map_or_else(Vec::new, |root| self.doc.wire_ends(root));
        // The ready-made leads among the wires, by maker and number, with the contact each has on its ends.
        let leads: BTreeMap<&[String; 2], Option<String>> = ends.iter().filter_map(|w| Some((w.made_by.as_ref()?, self.lead_of(w)?.own_contact.clone()))).collect();
        let own = |w: &WireEnd| w.made_by.as_ref().and_then(|by| Some((by[1].clone(), leads.get(by)?.clone())));
        // Up from what is at `path` to what is bought.
        let bought = |path: &str| units.iter().filter(|u| within(path, &u.path)).max_by_key(|u| u.path.len());
        let housing = |path: &str| bought(path).map(|u| housings.iter().position(|h| std::ptr::eq(h.unit, *u)));
        let contacts: Vec<&&Occurrence<Purchase>> = units.iter().filter(|u| housings.iter().any(|h| u.record.record.serves.as_ref() == Some(&h.need.what))).collect();

        // The wires in each way, by its housing and its pin; the pins that may or may not be a housing's; and whose ways an
        // assembly round it draws anew.
        let mut ways: BTreeMap<(usize, String), Vec<&WireEnd>> = BTreeMap::new();
        let (mut beside, mut redrawn): (BTreeMap<usize, BTreeSet<String>>, BTreeSet<usize>) = Default::default();
        for end in &ends {
            let pin = format!("{}/{}", end.part, end.at);
            let k = match housing(&end.part) {
                Some(None) => continue,
                Some(Some(k)) => k,
                // An assembly's own pin is a housing's where that, and its contacts, are all there is in the assembly.
                None => {
                    let inside: Vec<usize> = (0..housings.len()).filter(|&k| within(housings[k].path, &end.part)).collect();
                    let own: Vec<usize> = inside.iter().map(|&k| housings[k].unit).chain(contacts.iter().map(|u| **u)).flat_map(|u| u.members.iter().copied()).collect();
                    let alone = !(0..items.len()).any(|i| within(&items[i].label, &end.part) && !own.contains(&i));
                    match inside[..] {
                        [k] if alone => {
                            redrawn.insert(k);
                            k
                        }
                        _ => {
                            inside.into_iter().for_each(|k| _ = beside.entry(k).or_default().insert(pin.clone()));
                            continue;
                        }
                    }
                }
            };
            ways.entry((k, pin)).or_default().push(end);
        }

        // The contact in each way: one, by the frame it is placed on. One whose place names no way may be in any there is.
        let mut there: BTreeMap<(usize, String), &str> = BTreeMap::new();
        let mut loose: BTreeMap<usize, &str> = BTreeMap::new();
        for contact in contacts.iter().filter(|c| !ends.iter().any(|e| e.crimp.as_ref().is_some_and(|crimp| within(&c.path, crimp)))) {
            let seat = self.doc.seat(&contact.path);
            let on = seat.as_ref().map(|(part, frame)| (part, frame, housing(part)));
            match on {
                Some((part, frame, Some(Some(k)))) => {
                    // On a wired pin itself, or on the frame the housing's record says is that pin's.
                    let on_pin = Some(format!("{part}/{frame}")).filter(|pin| ways.contains_key(&(k, pin.clone())));
                    let pin = on_pin.or_else(|| housings[k].need.at.get(frame).map(|pin| format!("{part}/{pin}")));
                    if pin.is_none_or(|pin| there.insert((k, pin), &contact.path).is_some()) {
                        loose.insert(k, &contact.path);
                    }
                }
                // On some other part: it is there.
                Some((.., Some(None))) => {}
                _ => {
                    // Placed by numbers: it may be in any housing it goes in, of the least assembly round it that has one.
                    let takes = |k: &usize| housings[*k].need.parts.is_empty() || housings[*k].need.parts.iter().any(|p| Some(&p.mpn) == contact.record.record.mpn.as_ref());
                    let round = contact.path.match_indices('/').map(|(i, _)| &contact.path[..i]).rev();
                    let near = |of: &str| (0..housings.len()).filter(|&k| within(housings[k].path, of)).filter(takes).collect::<Vec<_>>();
                    round.map(near).find(|all| !all.is_empty()).into_iter().flatten().for_each(|k| _ = loose.insert(k, &contact.path));
                }
            }
        }

        for (k, h) in housings.iter().enumerate() {
            let mut picks: BTreeMap<(Result<usize, Unsaid>, Option<String>), usize> = BTreeMap::new();
            let within_it: Vec<_> = ways.iter().filter(|((of, _), _)| *of == k).collect();
            // A lead's own contact is in a way it fits; a housing that takes another needs that one.
            let takes = |contact: &str| h.need.parts.iter().any(|p| p.mpn == contact);
            let fitted = |w: &WireEnd| w.crimp.is_some() || own(w).is_some_and(|(_, contact)| contact.is_some_and(|c| takes(&c)));
            let bare = |wires: &[&WireEnd]| wires.iter().find_map(|w| own(w)).map(|(lead, contact)| (lead, contact.filter(|_| !h.need.parts.is_empty())));
            let without: Vec<_> = within_it.iter().filter(|(way, wires)| !there.contains_key(way) && !wires.iter().any(|w| fitted(w))).collect();
            // A way an assembly draws anew is not known for the one a contact is in, nor for one the housing itself has.
            let drawn_and_own = redrawn.contains(&k) && (there.keys().any(|(of, _)| *of == k) || within_it.iter().any(|((_, pin), _)| within(pin, h.path)));
            let at = loose.get(&k).or_else(|| there.iter().find(|((of, _), _)| drawn_and_own && *of == k).map(|(_, path)| path));
            let mut note = |text: String| {
                let all = notes.entry(h.path.to_owned()).or_default();
                *all = [std::mem::take(all), text].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("; ");
            };
            // What closes the contact that the wires picked, and the lead whose own does not go in there.
            let mut drawn = |crimp: &str| units.iter().find(|u| within(&u.path, crimp)).and_then(|u| h.need.parts.iter().position(|p| self.number(&p.mpn) == u.record.record.mpn));
            let on_wires: BTreeSet<String> = within_it
                .iter()
                .filter_map(|(_, wires)| wires.iter().filter(|w| w.picked).find_map(|w| drawn(w.crimp.as_ref()?)).map(|p| (p, wires)))
                .flat_map(|(p, wires)| {
                    let part = &h.need.parts[p];
                    let cut = bare(wires).and_then(|(lead, contact)| Some(another_contact(&contact?, &lead)));
                    [closed_by(part, wires).map(|how| format!("{} {how}", part.mpn)), cut]
                })
                .flatten()
                .collect();
            on_wires.into_iter().for_each(&mut note);
            if !without.is_empty() && (at.is_some() || drawn_and_own) {
                let pins = without.iter().map(|((_, pin), _)| pin.as_str()).collect::<Vec<_>>().join(", ");
                let why = at.map_or("whether those are ways it has by another name".to_owned(), |at| format!("whether {at} is in one"));
                note(format!("not known: the {} of {} of its ways ({pins}), for the model does not say {why}", h.need.what, without.len()));
            } else {
                for (_, wires) in &without {
                    let bare = bare(wires);
                    let which = match &bare {
                        Some((lead, None)) => Err(Unsaid::Named(format!("not known: whether the end of {lead} goes in it"), format!("its wire is the ready-made lead {lead}"))),
                        _ => picked(&h.need.parts, wires),
                    };
                    let tool = which.as_ref().ok().and_then(|&p| closed_by(&h.need.parts[p], wires));
                    let cut = bare.and_then(|(lead, contact)| Some(another_contact(&contact?, &lead)));
                    let tool = Some([tool, cut].into_iter().flatten().collect::<Vec<_>>().join("; ")).filter(|t| !t.is_empty());
                    *picks.entry((which, tool)).or_insert(0) += 1;
                }
            }
            if let Some(pins) = beside.get(&k) {
                let pins = pins.iter().map(String::as_str).collect::<Vec<_>>().join(", ");
                note(format!("not known: whether it needs a {} for the wires at {pins}, for the model does not say which part has those pins", h.need.what));
            } else if within_it.is_empty() {
                note(format!("needs a {} for each wire in it, and no wire is drawn to it", h.need.what));
            }
            for ((which, tool), n) in picks {
                match which {
                    Ok(p) if h.need.parts[p].or_equal => {
                        let part = &h.need.parts[p];
                        let name = format!("{} for {}", h.need.what, h.name);
                        let record = || CatalogRecord { or_equal: Some(or_equal(&part.manufacturer, &part.mpn)), ..nameless(name.clone()) };
                        add((name.clone(), part.mpn.clone()), &record, n, h, tool);
                    }
                    Ok(p) => {
                        let part = &h.need.parts[p];
                        let found = self.lookup_catalog_sku(&part.mpn).map(|r| r.0).filter(|r| r.mpn.as_deref() == Some(&part.mpn));
                        let record = || {
                            found.clone().unwrap_or_else(|| CatalogRecord {
                                name: Some(format!("{} {} {}", part.manufacturer, part.mpn, h.need.what)),
                                manufacturer: Some(part.manufacturer.clone()),
                                mpn: Some(part.mpn.clone()),
                                ..Default::default()
                            })
                        };
                        add((part.manufacturer.clone(), part.mpn.clone()), &record, n, h, tool);
                    }
                    Err(why) => {
                        let (end, why) = match why {
                            Unsaid::Contact => ("which one isn't said".to_owned(), None),
                            Unsaid::Named(end, why) => (end, Some(why)),
                        };
                        let name = format!("{} for {}, {end}", h.need.what, h.name);
                        add((name.clone(), String::new()), &|| nameless(name.clone()), n, h, why);
                    }
                }
            }
        }
        let needed = by.into_values().map(|x| {
            let mut record = Rc::unwrap_or_clone(x.record);
            record.notes.push(format!("for {}, not drawn", counted(&x.holders)));
            record.notes.extend(x.why);
            Needed { record: Rc::new(record), quantity: x.quantity, paths: capped(x.paths.into_iter().collect()) }
        });
        (needed.collect(), notes)
    }
}
