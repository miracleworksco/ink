use super::*;
use ink::lang::interfere::{Answer, Pair};

/// A small machine's clash check takes 1–2 s; 800 parts take minutes, left to `ink interfere`.
/// Loose parts are found at any size.
pub(super) const PLACEMENT_PARTS: usize = 60;

pub(super) fn placement(view: &mut Session, target: Option<&str>) -> Result<Placed, String> {
    if view.motion.or(view.doc.t_span).is_none() {
        return Err("the file states no motion, (t-span A B): it is read as parts asked as stated, not as a machine assembled".into());
    }
    let items = match target {
        Some(target) => view.doc.items(target)?,
        None => ink::lang::interfere::default_items(view).map_err(|e| e.message)?,
    };
    let many = (items.len() > PLACEMENT_PARTS).then(|| format!("it places {} parts, over the {PLACEMENT_PARTS} whose clashes are checked unasked", items.len()));
    let start = view.motion.or(view.doc.t_span).map_or(view.ctx.t, |(a, _)| a);
    let check = |view: &mut Session| -> Result<Placed, InkError> {
        let stopped = || InkError::msg("the time limit passed before placement finished");
        view.set_motion(None)?;
        view.set_moment(start)?;
        if ink::stop::reached() {
            return Err(stopped());
        }
        let target = view.doc.target(target.unwrap_or("root"));
        let relations: Vec<ink::lang::loose::Tied> = target.as_ref().map_or_else(Vec::new, |t| view.doc.relations_of(t)).iter().map(Into::into).collect();
        let Some(loose) = ink::lang::loose::loose(view, &items, &relations, ink::lang::loose::GAP)? else { return Err(stopped()) };
        if ink::stop::reached() {
            return Err(stopped());
        }
        if let Some(why) = many {
            return Ok(Placed { clashes: Err(why), contacts: vec![], loose, incomplete: false });
        }
        let plan = crate::cli::fastener::plan(view, items.clone(), target.as_ref(), None, None)?;
        if plan.planning_incomplete || ink::stop::reached() {
            return Err(stopped());
        }
        let (skipped, accuracy) = (plan.spring_unchecked > 0 || !plan.unsolved_items.is_empty(), plan.accuracy);
        let mut allowed = Vec::new();
        // Each pair not told yet is asked before it is searched for long, and every one once more at the end.
        let mut excuse = |view: &mut Session, rows: &mut [Option<Pair>], all: bool| {
            let asked: Vec<usize> = (0..rows.len()).filter(|&k| rows[k].as_ref().is_some_and(|p| all || matches!(p.answer, Answer::Open { .. }))).collect();
            let mut pairs: Vec<Pair> = asked.iter().map(|&k| rows[k].take().expect("answered")).collect();
            let found = crate::cli::fastener::exempt(view, &items, &mut pairs, accuracy);
            allowed.extend(found.into_iter().map(|f| crate::cli::fastener::Allowed { pair: asked[f.pair], ..f }));
            asked.into_iter().zip(pairs).for_each(|(k, p)| rows[k] = Some(p));
        };
        let pairs = plan.run_watched(view, None, &|_| None, &mut |view, rows, _| excuse(view, rows, false))?;
        if ink::stop::reached() {
            return Err(stopped());
        }
        // A clash here is one `ink interfere` would report: a catalog fastener's overlap proven inside its own
        // zone is contact, by the same proof. A proof the time limit cut short allows nothing.
        let mut pairs: Vec<Option<Pair>> = pairs.into_iter().map(Some).collect();
        excuse(view, &mut pairs, true);
        let pairs: Vec<Pair> = pairs.into_iter().flatten().collect();
        if ink::stop::reached() {
            return Err(stopped());
        }
        let names = param_names(view);
        let contact = |a: &crate::cli::fastener::Allowed| {
            let mut row = json!({"pair": pairs[a.pair].items});
            if let Some(overlap) = a.overlap_json(&names) {
                row["allowed_overlap"] = overlap;
            }
            row
        };
        let contacts = allowed.iter().map(contact).collect();
        let incomplete = skipped || pairs.iter().any(|p| p.status() == ink::lang::claims::Status::Unknown);
        let clashes = pairs.iter().filter(|p| p.overlaps()).map(|p| format!("{} and {} overlap in solid", p.items[0], p.items[1])).collect();
        Ok(Placed { clashes: Ok(clashes), contacts, loose, incomplete })
    };
    let held = view.held();
    let found = check(view).map_err(|e| e.message);
    view.put_back(held);
    found
}

pub(super) struct Placed {
    /// Err: the pairs were not asked, and why (the file places too many parts).
    pub(super) clashes: Result<Vec<String>, String>,
    /// The overlapping pairs that are no clash: each a catalog fastener's contact, with the overlap allowed.
    pub(super) contacts: Vec<J>,
    pub(super) loose: ink::lang::loose::Found,
    pub(super) incomplete: bool,
}

impl Placed {
    /// What a start pose with no clash shows of overlap: none at all, or none but the fastener contacts accepted.
    pub(super) fn clear(&self) -> String {
        match self.contacts.len() {
            0 => "no two parts overlap".into(),
            n => format!("no unallowed clashes ({n} fastener contact{} accepted)", if n == 1 { "" } else { "s" }),
        }
    }

    /// What nothing holds, and what is left open, in words.
    pub(super) fn loose(&self) -> String {
        self.loose.for_placement()
    }
}
