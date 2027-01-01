//! Cut-to-length stock and parametric sizes: how long a stock SKU is, how its cuts pack into
//! what is sold, and which SKU (if any) a part drawn at a non-default size still names.

use super::offer::number;
use super::{CatalogRecord, Offer};
use serde_json::{Map, Value};

/// Linear stock families whose SKUs are sold in full-length bars/sticks and cut to length.
const LINEAR_STOCK_FAMILIES: &[&str] = &[
    "shaft",
    "hex-shaft",
    "tube",
    "round-tube",
    "extrusion",
    "stock",
    "angle",
    "channel",
    "bar",
    "rod",
    "rail",
    "strut",
    "pipe",
    "churro",
    "c-channel",
    "tubing",
    "hose",
    "rope",
    "cord",
    "cable",
    "wire",
    "threaded-rod",
];

/// Head nouns of families sold as lengths and cut (or broken) to size. A record of such a family whose
/// only length is `geometry.length` (e.g. `PTFE-2x4-100`, family `tube`) is stock of that length.
/// Only the family's last word counts, so `tube-plug`, `extrusion-nut`, `angle-bracket` or
/// `shaft-support` (fixed hardware named after the stock they fit) never become stock.
const STOCK_HEAD_NOUNS: &[&str] = &["shaft", "tube", "tubing", "hose", "rope", "cord", "cable", "wire", "rod", "bar", "extrusion", "angle", "channel", "strut", "pipe", "rail"];
/// Unit words a family name may end in (`Delrin-rod-inch`).
const FAMILY_UNIT_WORDS: &[&str] = &["inch", "in", "metric", "mm", "imperial"];

/// Lowercase words of `s` (split on anything but letters and digits).
pub(super) fn words(s: &str) -> Vec<String> {
    s.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

fn stock_head_noun(family: &str) -> Option<&'static str> {
    let ws = words(family);
    let head = ws.iter().rev().find(|w| !FAMILY_UNIT_WORDS.contains(&w.as_str()))?;
    STOCK_HEAD_NOUNS.iter().copied().find(|n| n == head)
}

/// The purchasable length (mm) of cut-to-length stock, most explicit statement first: the record's
/// `stock-length-mm` (any family, e.g. `WCP-0764` #25 chain sold in 10 ft boxes), a supplier's
/// `length-mm` or `mass-params.length` (linear families, or a record with a demonstration length),
/// then `geometry.length` for a family whose head noun is stock (`tube`, `rod`, `hose`, ...).
pub(super) fn parse_stock_length_mm(o: &Map<String, Value>, suppliers: &[&Map<String, Value>], family: Option<&str>) -> Option<f64> {
    let positive = |v: Option<&Value>| v.and_then(number).filter(|l| *l > 0.0);
    if let Some(l) = positive(o.get("stock-length-mm")) {
        return Some(l);
    }
    let has_demo_len = positive(o.get("demonstration-length")).is_some();
    let linear_family = family.is_some_and(|f| {
        let fl = f.to_ascii_lowercase();
        LINEAR_STOCK_FAMILIES.iter().any(|k| fl == *k || fl.contains(k))
    });
    if has_demo_len || linear_family {
        let from_supplier = suppliers.iter().find_map(|s| positive(s.get("length-mm")));
        let from_mass_params = positive(o.get("mass-params").and_then(Value::as_object).and_then(|mp| mp.get("length")));
        if let Some(l) = from_supplier.or(from_mass_params) {
            return Some(l);
        }
    }
    family.and_then(stock_head_noun)?;
    positive(o.get("geometry").and_then(Value::as_object).and_then(|g| g.get("length")))
}

/// How lengths of a stock SKU are cut from (or joined across) the lengths it is sold in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StockKind {
    /// Roller chain: broken to length and joined across boxes with connecting links, so only the
    /// total length matters.
    Joined,
    /// Tubing, hose, rope, cord, belt: cut with a blade or tube cutter (thin kerf), never spliced.
    Flexible,
    /// Bar, tube, shaft, extrusion: sawn (cold-saw kerf), never spliced.
    Rigid,
}

impl StockKind {
    /// Material lost per cut (mm).
    pub fn kerf_mm(self) -> f64 {
        match self {
            StockKind::Joined => 0.0,
            StockKind::Flexible => 0.5,
            StockKind::Rigid => 3.0,
        }
    }
}

/// Polymers whose tube is flexible tubing rather than rigid tube stock.
const FLEXIBLE_TUBE_MATERIALS: &[&str] = &["ptfe", "fep", "pfa", "silicone", "vmq", "polyurethane", "pu", "pvc", "vinyl", "rubber", "tpu", "tpe", "nylon", "pe", "ldpe", "tygon"];

impl CatalogRecord {
    /// How this stock is cut: chain is joined, polymer tubing / hose / rope is blade-cut, the rest is sawn.
    pub fn stock_kind(&self) -> StockKind {
        let fam = words(self.family.as_deref().unwrap_or(""));
        let name = words(self.name.as_deref().unwrap_or(""));
        if fam.iter().chain(&name).any(|w| w == "chain") {
            return StockKind::Joined;
        }
        let head = self.family.as_deref().and_then(stock_head_noun);
        if fam.last().is_some_and(|w| w == "belt")
            || matches!(head, Some("tubing" | "hose" | "rope" | "cord" | "cable" | "wire"))
            || name.iter().any(|w| matches!(w.as_str(), "tubing" | "hose" | "rope" | "cord"))
        {
            return StockKind::Flexible;
        }
        let tube = head == Some("tube") || name.iter().any(|w| w == "tube");
        let material = words(self.material.as_deref().unwrap_or(""));
        if tube && material.iter().chain(&name).any(|w| FLEXIBLE_TUBE_MATERIALS.contains(&w.as_str())) {
            return StockKind::Flexible;
        }
        StockKind::Rigid
    }

    /// Stock that may run round corners, so neither its envelope nor the line between its ends says
    /// how long it is. Carbon fibre and polycarbonate `tubing` is cut like hose but never bends.
    pub(crate) fn bends(&self) -> bool {
        let rigid_tubing = || {
            self.family.as_deref().and_then(stock_head_noun) == Some("tubing")
                && words(self.material.as_deref().unwrap_or("")).iter().chain(&words(self.name.as_deref().unwrap_or(""))).any(|w| matches!(w.as_str(), "carbon" | "polycarbonate"))
        };
        self.stock_kind() == StockKind::Flexible && !rigid_tubing()
    }

    /// The length of a drawn piece of round stock its envelope proves straight: two sides are the
    /// stock's own diameter, which leaves no room to bend, and the third is the length.
    pub(crate) fn straight_length_mm(&self, envelope_mm: [f64; 3]) -> Option<f64> {
        let od = self.section_od_mm?;
        let mut e = envelope_mm;
        e.sort_by(f64::total_cmp);
        let is_od = |side: f64| (side - od).abs() <= 0.05;
        match e.map(is_od) {
            [true, true, _] => Some(e[2]),
            [_, true, true] => Some(e[0]),
            _ => None,
        }
    }

    /// This stock for pieces whose length nobody states: which one to buy, but no price or mass,
    /// since both depend on the length.
    pub(crate) fn unknown_length(&self, quantity: usize) -> CatalogRecord {
        let mut rec = self.clone();
        rec.mass_g = None;
        let Some(best) = self.best_offer_for_qty(quantity) else { return rec };
        let by_length = best.length_price.is_some();
        // Without prices to rank by, keep the chosen offer first and only drop-ins behind it.
        let drop_ins = self.offers.iter().filter(|o| !std::ptr::eq(*o, best) && o.spec == best.spec);
        rec.offers = std::iter::once(best).chain(drop_ins).cloned().collect();
        for offer in &mut rec.offers {
            offer.price = None;
            offer.tiers.clear();
        }
        // An offer priced by the length already asks for it.
        if !by_length {
            rec.notes.push(
                "cut length unknown: a piece that bends is longer than its envelope and than the line between its ends. State it, (attr cut-length-mm N) on the body, for a price"
                    .to_owned(),
            );
        }
        rec
    }
}

/// Pack cut-to-length stock bars, minimizing bar count exactly for up to 20 cuts.
///
/// Each cut piece after the first in a bar reserves `kerf_mm` for saw kerf. A cut within 0.5 % over
/// `stock_len_mm` is a full bar (measured envelopes carry end chamfers and rounding); a longer cut
/// consumes `ceil(cut / stock_len_mm)` full bars.
pub fn pack_bar_stock_cuts(cuts_mm: &[f64], stock_len_mm: f64, kerf_mm: f64) -> usize {
    if cuts_mm.is_empty() || !(stock_len_mm > 0.0) {
        return 0;
    }
    let mut sorted: Vec<f64> = cuts_mm.iter().copied().filter(|c| c.is_finite() && *c > 0.0).map(|c| if c <= stock_len_mm * 1.005 { c.min(stock_len_mm) } else { c }).collect();
    let extra_bars: usize = sorted.iter().filter(|&&c| c > stock_len_mm).map(|c| (c / stock_len_mm).ceil() as usize).sum();
    sorted.retain(|&c| c <= stock_len_mm);
    (bar_loads(sorted, stock_len_mm, kerf_mm).len() + extra_bars).max(1)
}

/// Material needed on each physical bar, including cuts between pieces.
/// Call only after checking each piece fits without a splice.
pub(crate) fn bar_loads(mut sorted: Vec<f64>, stock_len_mm: f64, kerf_mm: f64) -> Vec<f64> {
    sorted.sort_by(|a, b| b.total_cmp(a));
    let mut bins: Vec<f64> = Vec::new();
    for &cut in &sorted {
        if let Some(used) = bins.iter_mut().find(|used| **used + kerf_mm + cut <= stock_len_mm + 1e-6) {
            *used += kerf_mm + cut;
        } else {
            bins.push(cut);
        }
    }
    // First fit is already optimal if the combined material cannot fit in one fewer bar.
    // Charge a kerf on each piece and credit one back on each bar.
    let capacity = stock_len_mm + 1e-6;
    let total = sorted.iter().sum::<f64>() + sorted.len() as f64 * kerf_mm;
    if sorted.len() > 20 || total > bins.len().saturating_sub(1) as f64 * (capacity + kerf_mm) {
        return bins;
    }

    // For each subset keep the fewest bars, breaking ties by the lightest open
    // bar. Either advantage survives appending another piece. Record the last
    // cut to reconstruct actual loads for offcut matching.
    let mut best = vec![(u8::MAX, f64::INFINITY, 0u8); 1 << sorted.len()];
    best[0] = (0, 0.0, 0);
    for mask in 1..best.len() {
        let mut remaining = mask;
        while remaining != 0 {
            let i = remaining.trailing_zeros() as usize;
            remaining &= remaining - 1;
            let (bars, used, _) = best[mask ^ (1 << i)];
            let next = used + kerf_mm + sorted[i];
            let candidate = if bars > 0 && next <= capacity { (bars, next, i as u8) } else { (bars + 1, sorted[i], i as u8) };
            if candidate < best[mask] {
                best[mask] = candidate;
            }
        }
    }
    let mut mask = best.len() - 1;
    if best[mask].0 as usize >= bins.len() {
        return bins;
    }
    bins.clear();
    while mask != 0 {
        let (bars, load, _) = best[mask];
        bins.push(load);
        while best[mask].0 == bars {
            mask ^= 1 << best[mask].2;
        }
    }
    bins
}

/// Lengths of stock that is joined across what it is sold in (roller chain): the total, rounded up.
pub fn joined_stock_count(cuts_mm: &[f64], stock_len_mm: f64) -> usize {
    if !(stock_len_mm > 0.0) {
        return 0;
    }
    let total: f64 = cuts_mm.iter().copied().filter(|c| c.is_finite() && *c > 0.0).sum();
    ((total / stock_len_mm) - 1e-9).ceil().max(1.0) as usize
}

/// One number param of the catalog file a part is drawn from, as the assembly uses it.
#[derive(Clone, Debug, PartialEq)]
pub struct SizeParam {
    pub name: String,
    /// The value the part is drawn at.
    pub value: f64,
    /// The file's own default, when the import (or command line) set the param to `value`.
    pub default: Option<f64>,
}

/// Params that size a part, so a SKU names one value of them.
const DIMENSIONAL_PARAMS: &[&str] = &["length", "diameter", "width", "height", "thickness", "od", "id", "bore", "pitch", "teeth", "size", "shaft-length"];
/// Size words that make a param dimensional as any word of its name: `shaft-length`, `bore-b`, `length-inch`.
const DIMENSION_WORDS: &[&str] = &["length", "diameter", "width", "height", "thickness", "od", "id", "bore"];
/// Params that pose, finish, or show a part without changing what is bought.
const NON_DIMENSIONAL_PARAMS: &[&str] = &["finish", "pull-length", "installed", "open", "angle", "explode", "shift", "bend-angle", "state", "t", "phase"];

fn is_dimensional(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if NON_DIMENSIONAL_PARAMS.contains(&n.as_str()) {
        return false;
    }
    DIMENSIONAL_PARAMS.contains(&n.as_str()) || (n.contains('-') && n.split('-').any(|word| DIMENSION_WORDS.contains(&word)))
}

fn same_size(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1.0)
}

/// A listed SKU length (`length-mm`, often an inch length in mm) is the length used.
fn same_length(listed: f64, used: f64) -> bool {
    (listed - used).abs() <= 0.02f64.max(1e-4 * used.abs())
}

/// `16`, `7.9`, `203.2`: a size without trailing zeros.
pub(crate) fn fmt_size(x: f64) -> String {
    let s = format!("{x:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The coupling catalog puts the two end diameters in one field, sometimes
/// with inch equivalents. Replace that entire field using the actual ends.
fn coupling_name(name: &str, params: &[SizeParam]) -> Option<String> {
    let (model, rest) = name.split_once(" coupling, ")?;
    let (bores, body) = rest.split_at(rest.find(',').unwrap_or(rest.len()));
    if !bores.starts_with(|c: char| c.is_ascii_digit()) || !bores.contains(" mm") || !bores.ends_with(" bores") {
        return None;
    }
    let bore = |key: &str| params.iter().find(|p| p.name == key).map(|p| p.value);
    let (a, b) = (bore("bore-a")?, bore("bore-b")?);
    Some(format!("{model} coupling, {a} mm to {b} mm bores{body}"))
}

impl CatalogRecord {
    /// This stock ordered by the step, when its best offer is priced by the length: one unit is one
    /// step, not one full length. Only offers selling that same step can price such an order.
    pub(crate) fn sold_by_step(&self) -> Option<(CatalogRecord, f64)> {
        let step_mm = self.best_offer()?.length_price.as_ref()?.step_mm;
        let mut rec = self.clone();
        for offer in &mut rec.offers {
            offer.tiers.clear();
            offer.price = offer.length_price.take().filter(|p| p.step_mm == step_mm).map(|p| p.price);
        }
        rec.mass_g = self.mass_g.zip(self.stock_length_mm).map(|(g, mm)| g * step_mm / mm);
        Some((rec, step_mm))
    }

    pub(crate) fn short_stock(&self, required: f64) -> Option<String> {
        let stock = self.stock_length_mm?;
        (required > stock + 1e-6).then(|| format!("short_stock: required {required} mm > stock {stock} mm. Source a longer piece."))
    }

    /// The order number of a configured cut of `mm`, from the record's part-number template, or
    /// why there is none: the supplier cuts only whole steps within its range, and a length is
    /// never rounded to fit.
    pub(crate) fn cut_order_number(&self, mm: f64) -> Option<Result<String, String>> {
        let template = self.cut_part_number.as_deref()?;
        if let Some((lo, hi)) = self.cut_range_mm
            && !(lo - 1e-6..=hi + 1e-6).contains(&mm)
        {
            return Some(Err(format!("{} mm is outside the configured cut range ({}-{} mm)", fmt_size(mm), fmt_size(lo), fmt_size(hi))));
        }
        if let Some(step) = self.cut_increment_mm
            && ((mm / step).round() * step - mm).abs() > 1e-6
        {
            return Some(Err(format!("{} mm is not a whole step of the supplier's {step} mm increments: give the cut a configurable length", fmt_size(mm))));
        }
        Some(Ok(template.replace(super::CUT_LENGTH_FIELD, &fmt_size(mm))))
    }

    /// A profile number identifies the section. A configured cut is ordered by its own number
    /// (see [`CatalogRecord::cut_order_number`]). Otherwise, unless a listed bar fits the entire
    /// piece, request a quote for this cut without ordering the unconfigured number.
    pub(crate) fn profile_piece(&self, mm: f64) -> Option<CatalogRecord> {
        let purchase_hold = self.short_stock(mm);
        if self.stock_length_mm.is_some() && purchase_hold.is_none() {
            return None;
        }
        let ordered = self.cut_order_number(mm);
        let mut offers = Vec::new();
        let mut mpn = None;
        if let [offer] = self.offers.as_slice()
            && offer.length_mm.is_none()
        {
            offers.push(match &ordered {
                Some(Ok(number)) => {
                    // The maker's own number for the series is its number for the cut too.
                    mpn = self.mpn.as_ref().filter(|m| offer.sku.as_ref() == Some(*m)).map(|_| number.clone());
                    Offer { vendor: offer.vendor.clone(), sku: Some(number.clone()), url: offer.url.clone(), length_mm: Some(mm), ended: offer.ended.clone(), ..Offer::default() }
                }
                _ => Offer { vendor: offer.vendor.clone(), url: offer.url.clone(), quote_only: true, ended: offer.ended.clone(), ..Offer::default() },
            });
        }
        let configured = offers.iter().any(|o| o.sku.is_some());
        let mut notes: Vec<_> = purchase_hold.iter().cloned().collect();
        match (&ordered, self.cut_increment_mm) {
            (Some(Ok(number)), step) => notes.push(match (self.cut_range_mm, step) {
                (Some((lo, hi)), Some(step)) => format!("cut to order as {number} ({}-{} mm in {step} mm increments)", fmt_size(lo), fmt_size(hi)),
                _ => format!("cut to order as {number}"),
            }),
            (Some(Err(why)), _) => notes.push(why.clone()),
            (None, Some(step)) => notes.push(format!("Confirm cut length with supplier ({step} mm increments)")),
            (None, None) => {}
        }
        if let Some(rate) = self.mass_g_per_m {
            notes.push(format!("nominal mass at {} g/m before end machining", fmt_size(rate)));
        }
        Some(CatalogRecord {
            name: Some(format!("{} [cut to {mm} mm]", self.display_name())),
            manufacturer: self.manufacturer.clone(),
            mpn,
            family: self.family.clone(),
            material: self.material.clone(),
            path: self.path.clone(),
            mass_g: self.mass_g_per_m.map(|rate| mm * rate / 1000.0),
            cots: true,
            purchase_hold,
            // The supplier delivers a configured cut to length.
            shop_prep: (!configured).then(|| format!("Source or cut each profile to {mm} mm in one piece")),
            offers,
            notes,
            ..CatalogRecord::default()
        })
    }

    /// The cable assembly that covers a routed run of `run_mm`: the offers of the shortest listed
    /// length that reaches it, each piece bought whole. A length whose tolerance is stated must reach
    /// at its shortest, or the next one up is bought. A route drawn at the length of its cable is longer
    /// than it needs to be: `lays_out` says whether it still reaches at a shorter one. A terminated cable is never cut or spliced, so a run longer than every listed length, or one no
    /// length is stated for, is held.
    /// A `routed` cable (one a router drew) whose run is unknown is held whatever it is sold in: its
    /// route exists, so a length bought blind may not reach it.
    /// `None` when the record buys as recorded (not routed, no run stated, at most one length
    /// listed), or is already held: a run never lifts a hold or replaces its reason.
    pub(crate) fn cable_piece(&self, run_mm: Option<f64>, routed: bool, mut lays_out: impl FnMut(f64) -> bool) -> Option<CatalogRecord> {
        if self.purchase_hold.is_some() {
            return None;
        }
        let lengths = self.cable_lengths_mm();
        let listed = || lengths.iter().map(|&l| fmt_size(l)).collect::<Vec<_>>().join(", ");
        let reason = match run_mm {
            None if routed => {
                return Some(self.held_cable(
                    "routed run not measured",
                    "routed run not measured: a fixed-length cable bought blind may not reach it. State the run, e.g. (attr cut-length-mm (nth (cut-lengths CABLE) 0)), to choose a length".to_owned(),
                ));
            }
            None if lengths.len() <= 1 => return None,
            None => format!("cable assembly sold in {} mm: state its routed run (attr cut-length-mm) to choose a length", listed()),
            Some(run) => match lengths.iter().copied().find(|&l| l >= run - 1e-6) {
                Some(nominal) => {
                    let least = |o: &Offer| o.length_mm.map(|l| (l, l - o.length_minus_mm.unwrap_or(0.0)));
                    let mut rec = self.clone();
                    rec.offers.retain(|o| least(o).is_some_and(|(l, least)| l >= run - 1e-6 && (least >= run - 1e-6 || lays_out(least))));
                    if let Some(&l) = rec.cable_lengths_mm().first() {
                        rec.offers.retain(|o| o.length_mm.is_some_and(|m| same_length(m, l)));
                        if lengths.len() > 1 {
                            rec.name = Some(format!("{} [length {} mm]", self.display_name(), fmt_size(l)));
                        }
                        return Some(rec);
                    }
                    let (l, short) = self.offers.iter().filter_map(least).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((nominal, nominal));
                    format!(
                        "routed run {} mm: by its length tolerance the {} mm cable assembly can arrive {} mm long, short of the run. Choose a longer one or shorten the route",
                        fmt_size(run),
                        fmt_size(l),
                        fmt_size(short)
                    )
                }
                None if lengths.is_empty() => format!("cable assembly states no length: cannot show it covers the {} mm routed run", fmt_size(run)),
                None => format!(
                    "routed run {} mm is longer than every listed cable assembly ({} mm). A terminated cable is never spliced: choose a longer one or shorten the route",
                    fmt_size(run),
                    listed()
                ),
            },
        };
        let run = run_mm.map_or_else(|| "run not stated".to_owned(), |r| format!("routed run {} mm", fmt_size(r)));
        Some(self.held_cable(&run, reason))
    }

    /// This cable assembly held because one body draws `wires` conductors of a routed bundle, more
    /// than one piece carries ([`CatalogRecord::cable_conductors`]): one piece would leave the rest
    /// unwired, and how many pieces the body stands for is the designer's to say.
    pub(crate) fn cable_overfilled(&self, wires: usize) -> Option<CatalogRecord> {
        let carried = self.cable_conductors.filter(|&n| wires > n && self.purchase_hold.is_none())?;
        let each = if carried == 1 { "is a single conductor".to_owned() } else { format!("carries {carried} conductors") };
        let reason = format!(
            "one body draws {wires} conductors of a routed bundle, but each piece {each}: draw a body per conductor, (nth (cable-shapes CABLE) i), to buy a piece for each, or name a cable of {wires} or more conductors"
        );
        Some(self.held_cable(&format!("{wires} conductors drawn as one"), reason))
    }

    /// This cable assembly held because the wire it is, `wire`, is proven too short: the length it would be ordered by does not reach.
    pub(crate) fn cable_too_short(&self, wire: &str, why: &str) -> CatalogRecord {
        self.held_cable(wire, format!("{wire} is too short: {why}"))
    }

    /// The length of `piece` ([`CatalogRecord::cable_piece`] of this record) where its order number is
    /// also another length's, or it has none: two such pieces are one purchase only at one length.
    pub(crate) fn shared_number_length(&self, piece: &CatalogRecord) -> Option<f64> {
        let bought = piece.best_offer().filter(|_| self.cable_assembly)?;
        let l = bought.length_mm?;
        self.offers.iter().any(|o| o.sku == bought.sku && o.vendor == bought.vendor && o.length_mm.is_some_and(|m| !same_length(m, l))).then_some(l)
    }

    /// The lengths a cable assembly is listed in, shortest first.
    fn cable_lengths_mm(&self) -> Vec<f64> {
        let mut lengths: Vec<f64> = self.offers.iter().filter_map(|o| o.length_mm).collect();
        lengths.sort_by(f64::total_cmp);
        lengths.dedup_by(|a, b| same_length(*a, *b));
        lengths
    }

    /// This cable assembly held for `reason`, with nothing to order: `what` says which one in its name.
    fn held_cable(&self, what: &str, reason: String) -> CatalogRecord {
        CatalogRecord {
            name: Some(format!("{} [{what}]", self.display_name())),
            manufacturer: self.manufacturer.clone(),
            family: self.family.clone(),
            path: self.path.clone(),
            cots: true,
            cable_assembly: true,
            notes: vec![reason.clone()],
            purchase_hold: Some(reason),
            ..CatalogRecord::default()
        }
    }

    /// Precision shaft members describe a finished configuration. A different cut is
    /// a demand for one continuous piece, never several copies of the example length.
    fn shaft_cut(&self, params: &[SizeParam]) -> Option<CatalogRecord> {
        let changed = |p: &SizeParam| p.default.is_some_and(|d| d != p.value);
        let length = params.iter().find(|p| p.name == "length")?;
        let diameter = params.iter().find(|p| p.name == "diameter" && changed(p));
        if !changed(length) && diameter.is_none() {
            return None;
        }
        let length = length.value;
        let mut name = format!("Precision shaft, cut to {length} mm");
        if let Some(p) = diameter {
            name.push_str(&format!(", {} mm diameter", p.value));
        } else if let Some(diameter) = &self.shaft_diameter {
            name.push_str(&format!(", {diameter}"));
        }
        if let Some(material) = &self.material {
            name.push_str(&format!(", {material}"));
        }
        Some(CatalogRecord {
            name: Some(name),
            family: self.family.clone(),
            material: self.material.clone(),
            cots: true,
            shop_prep: Some(format!("Source or cut each shaft to {length} mm in one piece")),
            ..CatalogRecord::default()
        })
    }

    /// This record as drawn at `params` (the number params of the catalog file it is imported from),
    /// or `None` when it buys exactly as recorded.
    ///
    /// Records listing one SKU per length (`suppliers[].length-mm`: dowel pins, timing belts) keep
    /// only the SKUs of the length used. A SKU-defining dimension set away from the file's default
    /// to a size with no listed SKU makes the part custom: its SKUs and MPN are stripped (so the
    /// wrong hardware is never ordered), its name says the size used, its recorded mass (of the
    /// default size) is dropped, and it never merges with the stock part. Cut-to-length stock is
    /// left alone: its length goes to the cut list. A size that comes in the box (`included-sizes-mm`)
    /// is the same purchase, said in a note, with the recorded mass kept only at the default. A cable
    /// assembly is never cut: at a length with no listed SKU it is held instead.
    pub fn sized(&self, params: &[SizeParam]) -> Option<CatalogRecord> {
        if self.family.as_deref() == Some("precision-shaft") {
            return self.shaft_cut(params);
        }
        // These configurations are ordered by the clear width between frames.
        // Even the example width must be stated. Tube and shaft lengths differ.
        if matches!(self.family.as_deref(), Some("conveyor-roller" | "conveyor-belt-idler"))
            && let Some(width) = params.iter().find(|p| p.name == "between-frame")
        {
            let mut rec = self.clone();
            rec.name = Some(format!("{} [between-frame {} mm]", self.display_name(), width.value));
            if width.default.is_some_and(|d| d != width.value) {
                rec.path = None;
                rec.offers.clear();
                rec.pack_qty = None;
                rec.mpn = None;
                rec.mass_g = None;
            }
            return Some(rec);
        }
        if self.stock_length_mm.is_some() || self.profile_cut {
            return None;
        }
        let length = params.iter().find(|p| p.name == "length");
        let used_len = length.map(|p| p.value).or(self.nominal_length_mm);
        let changed: Vec<&SizeParam> = params.iter().filter(|p| is_dimensional(&p.name) && p.default.is_some_and(|d| !same_size(d, p.value))).collect();
        let included = |p: &SizeParam| self.included_sizes_mm.get(&p.name).is_some_and(|sizes| sizes.iter().any(|&s| same_size(s, p.value)));
        let fitted: Vec<&SizeParam> = params.iter().filter(|p| included(p)).collect();
        if !fitted.is_empty() && changed.iter().all(|p| included(p)) {
            let mut rec = self.clone();
            rec.notes.extend(fitted.iter().map(|p| format!("{} {} mm: supplied with {}", p.name, fmt_size(p.value), self.ident())));
            rec.mass_g = self.mass_g.filter(|_| changed.is_empty());
            return Some(rec);
        }
        let length_changed = changed.iter().any(|p| p.name == "length");
        let other_changed = changed.iter().any(|p| p.name != "length");
        let lengths_listed = self.offers.iter().any(|o| o.length_mm.is_some());
        let for_length = |l: f64, unlisted_too: bool| -> Vec<Offer> { self.offers.iter().filter(|o| o.length_mm.map_or(unlisted_too, |m| same_length(m, l))).cloned().collect() };
        // One made to the length ordered.
        let to_length = self.or_equal.as_ref().filter(|n| n.contains(super::CUT_LENGTH_FIELD)).zip(used_len).map(|(n, l)| n.replace(super::CUT_LENGTH_FIELD, &fmt_size(l)));
        if changed.is_empty() && to_length.is_some() {
            return Some(CatalogRecord { or_equal: to_length, ..self.clone() });
        }
        if changed.is_empty() {
            let l = used_len.filter(|_| lengths_listed)?;
            let matching = for_length(l, true);
            if matching.len() == self.offers.len() {
                return None;
            }
            let mut rec = self.clone();
            if matching.is_empty() {
                rec.pack_qty = None;
                rec.notes.push(format!("suppliers list this part only in lengths other than the {} mm drawn: no SKU to order", fmt_size(l)));
            }
            rec.offers = matching;
            return Some(rec);
        }
        let mut rec = self.clone();
        rec.mass_g = None;
        // What fits one of another size is not said here, but for its length.
        rec.or_equal = to_length.or_else(|| self.or_equal.clone()).filter(|_| !other_changed);
        let original_name = self.name_without_length.clone().filter(|_| length_changed).unwrap_or_else(|| self.display_name());
        if changed.iter().all(|p| matches!(p.name.as_str(), "bore-a" | "bore-b")) {
            rec.lookup_name = coupling_name(&original_name, params);
        }
        // Bores its maker keeps are no custom ones: it is ordered by its series and both.
        let sold = |p: &SizeParam| self.stock_bores_mm.iter().any(|&b| same_size(b, p.value));
        let ends: Vec<&SizeParam> = params.iter().filter(|p| matches!(p.name.as_str(), "bore-a" | "bore-b")).collect();
        if let (Some(name), Some(mpn), [a, b]) = (&rec.lookup_name, &self.mpn, &ends[..])
            && sold(a)
            && sold(b)
        {
            rec.name = Some(name.clone());
            rec.mpn = Some(format!("{mpn}, bores {} and {} mm", fmt_size(a.value), fmt_size(b.value)));
            rec.offers.clear();
            rec.notes.push("both bores are among those its maker lists: say them with the series when you order".into());
            return Some(rec);
        }
        let display = rec.lookup_name.as_deref().unwrap_or(&original_name);
        let unit = |name: &str| if matches!(name, "teeth" | "size") { "" } else { " mm" };
        let change_text: Vec<String> =
            changed.iter().map(|p| format!("{} {}{u} -> {}{u}", p.name, fmt_size(p.default.unwrap_or(p.value)), fmt_size(p.value), u = unit(&p.name))).collect();
        let new_len = length.map(|p| p.value).filter(|_| length_changed);
        // A length the record lists a SKU for: order that SKU.
        if let Some(l) = new_len.filter(|_| !other_changed && lengths_listed) {
            let matching = for_length(l, false);
            if let Some(sku) = matching.iter().find_map(|o| o.sku.clone()) {
                rec.offers = matching;
                rec.name = Some(format!("{display} [length {} mm]", fmt_size(l)));
                rec.notes.push(format!("{}: ordered as {sku}, the record's SKU for that length", change_text.join("; ")));
                return Some(rec);
            }
        }
        // A terminated cable is never cut down: drawn at a length no SKU is listed for, it is held.
        if self.cable_assembly
            && !other_changed
            && let Some(l) = new_len
        {
            let lengths = self.cable_lengths_mm();
            let sold = if lengths.is_empty() { String::new() } else { format!(" (sold in {} mm)", lengths.iter().map(|&m| fmt_size(m)).collect::<Vec<_>>().join(", ")) };
            let reason =
                format!("cable assembly drawn {} mm long: no listed SKU of that length{sold}. A terminated cable is never cut to length: draw a listed length", fmt_size(l));
            return Some(self.held_cable(&format!("drawn {} mm", fmt_size(l)), reason));
        }
        let sku_named = self.offers.iter().any(|o| o.sku.is_some()) || self.mpn.is_some();
        if !sku_named {
            // A generic parametric record (no SKU or MPN names its default size): say the size used.
            if let Some(l) = new_len
                && !self.stock_lengths_mm.is_empty()
                && !self.stock_lengths_mm.iter().any(|&s| same_size(s, l))
            {
                let options = self.stock_lengths_mm.iter().map(|&s| fmt_size(s)).collect::<Vec<_>>().join(", ");
                rec.notes.push(format!("{} mm is not among the listed stock lengths ({options} mm). Confirm custom availability.", fmt_size(l)));
            }
            let sizes: Vec<String> = changed.iter().map(|p| format!("{} {}{}", p.name, fmt_size(p.value), unit(&p.name))).collect();
            // A generic rail may spell out its default length in the title. Keep unrelated dimensions.
            let default_length = length.filter(|_| length_changed).and_then(|p| p.default);
            let display = default_length.and_then(|d| display.strip_suffix(&format!(", {} mm long", fmt_size(d)))).unwrap_or(display);
            rec.name = Some(format!("{display} [{}]", sizes.join(", ")));
            return Some(rec);
        }
        let nominal_len = length.and_then(|p| p.default).or(self.nominal_length_mm);
        let original = nominal_len
            .filter(|_| lengths_listed)
            .and_then(|l| self.offers.iter().find(|o| o.length_mm.is_some_and(|m| same_length(m, l)) && o.sku.is_some()))
            .or_else(|| self.best_offer().filter(|o| o.sku.is_some()));
        let stripped = match (original.and_then(|o| o.sku.as_deref()), self.mpn.as_deref()) {
            (Some(sku), _) => format!("original vendor SKU {sku} stripped"),
            (None, Some(mpn)) => format!("original part number {mpn} dropped"),
            (None, None) => "no SKU kept".to_owned(),
        };
        let labels: Vec<String> = changed
            .iter()
            .map(|p| format!("custom {}: {}{u}, modified from {}{u}", p.name, fmt_size(p.value), fmt_size(p.default.unwrap_or(p.value)), u = unit(&p.name)))
            .collect();
        rec.name = Some(format!("{display} [{}]", labels.join("; ")));
        rec.path = None;
        rec.offers.clear();
        // (A pack is of the size its maker sells.)
        rec.pack_qty = None;
        rec.mpn = None;
        rec.cots = true;
        rec.notes.push(format!("Modified/custom-cut from {original_name}: parameter {}; {stripped} to prevent ordering wrong hardware", change_text.join(", parameter ")));
        // The shortest listed longer size to cut down, for a length-only change.
        let longer = new_len.filter(|_| !other_changed).and_then(|l| {
            self.offers.iter().filter(|o| o.sku.is_some() && o.length_mm.is_some_and(|m| m > l)).min_by(|a, b| a.length_mm.unwrap_or(0.0).total_cmp(&b.length_mm.unwrap_or(0.0)))
        });
        rec.shop_prep = Some(match (longer, new_len) {
            (Some(o), Some(l)) => format!(
                "Custom length {} mm: no listed SKU; buy {} {} ({} mm) and cut/grind to {} mm",
                fmt_size(l),
                o.vendor,
                o.sku.as_deref().unwrap_or_default(),
                fmt_size(o.length_mm.unwrap_or_default()),
                fmt_size(l)
            ),
            _ => format!("Custom size ({}): no catalog SKU matches; make or source to the modeled dimensions", change_text.join(", ")),
        });
        Some(rec)
    }
}
