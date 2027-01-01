//! Catalog record parsing: turns JSON records into buyable line items.
//!
//! Every SKU, URL, and price here is read from the record itself. The catalog was written by many
//! hands, so supplier offers carry a dozen price spellings (`price` as a number or an object,
//! `price-usd`, `each-usd`, `pack-price-usd`, `price-per-pack-usd`, `price-eur`, `price-observed`,
//! `price-observation` with tiers or verbatim listing text, and a record-level `price-observed`).
//! Each spelling is parsed for what it states and nothing more: a price whose currency or basis
//! (each vs pack) is not stated is left unpriced and explained in `notes`, never filled in.

pub use crate::parts_ui::canonical_vendor;
use crate::types::{AlternateSupplier, BuyCategory, BuyItem, ObservedPrice, PriceBasis};
pub use crate::types::{Costs, PriceTier, order_costs, order_costs_with_min_packs};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

mod need;
mod offer;
mod stock;
mod storefront;
#[cfg(test)]
mod tests;

pub(crate) use crate::types::stock::length_steps;
pub use need::{Need, NeedPart, Tool};
pub use offer::LengthPrice;
use offer::{count, length_minus_mm, material_text, number, pack_size, parse_offer, round_money, text};
pub use stock::{SizeParam, StockKind, joined_stock_count, pack_bar_stock_cuts};
pub(crate) use stock::{bar_loads, fmt_size};
use stock::{parse_stock_length_mm, words};
use storefront::direct_storefront_offer;
pub(crate) use storefront::{canonical_product_url, vendor_from_sku_prefix};

/// The placeholder for the cut length in a part-number template (`ordering.part-number`).
pub(crate) const CUT_LENGTH_FIELD: &str = "{length-mm}";

/// Vendor name for COTS items whose record names no supplier.
pub const UNMATCHED_VENDOR: &str = "Unmatched Vendor";

/// Record keys that mark a JSON document as a catalog part rather than arbitrary data
/// (mirrors the viewport's catalog product detection).
const CATALOG_SCHEMA_KEYS: &[&str] = &[
    "family",
    "sources",
    "geometry",
    "geometry-table",
    "mass-g",
    "units",
    "standard",
    "standards",
    "designation",
    "series",
    "dimensions",
    "frame-of-reference",
    "ratings",
    "source-fields",
];

/// One supplier offer parsed from a record's `suppliers` entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offer {
    /// Canonical vendor name (see [`canonical_vendor`]).
    pub vendor: String,
    pub sku: Option<String>,
    /// Direct product URL (from the record, or the McMaster-Carr part page built from its SKU).
    pub url: Option<String>,
    pub pack_qty: Option<usize>,
    /// Minimum order quantity in units (each-basis offers).
    pub min_qty: Option<usize>,
    /// Minimum order quantity in packs (pack-basis offers, e.g. `minimum-packs: 8`).
    pub min_packs: Option<usize>,
    pub price: Option<ObservedPrice>,
    /// The rate of an offer sold by the length and stating no other price. It costs an order only
    /// once the cuts are known ([`CatalogRecord::sold_by_step`]).
    pub length_price: Option<LengthPrice>,
    /// Each-basis quantity breaks, lowest tier first (empty when the record states none).
    pub tiers: Vec<PriceTier>,
    /// Why a stated number was not used as a price, or other ordering caveats.
    pub notes: Vec<String>,
    /// The supplier only quotes on request.
    pub quote_only: bool,
    /// The length this SKU is (`length-mm`): records listing one SKU per length (dowel pins, belts).
    pub length_mm: Option<f64>,
    /// How far under `length_mm` a finished cable can arrive (`length-tolerance-mm` beside the length,
    /// on the offer or its record). `None` when nobody says.
    pub length_minus_mm: Option<f64>,
    /// What the supplier states the part is made of: its `material`, `finish`, `property-class`
    /// and `grade`, normalized (`material=alloy-steel;finish=black-oxide`; empty when none is
    /// stated). Offers with different specs are different parts, never price competitors.
    pub spec: String,
    /// It is discontinued: who says so, and what to look for. See [`BuyItem::discontinued`].
    pub ended: Option<String>,
}

impl Offer {
    /// The offer carries a price whose order cost can be computed (each or pack basis).
    pub fn costable(&self) -> bool {
        self.price.as_ref().is_some_and(|p| match p.basis {
            PriceBasis::Each => p.unit_price.is_some(),
            PriceBasis::Pack => p.pack_price.is_some() || p.unit_price.is_some(),
            PriceBasis::PerLink | PriceBasis::PerLb => false,
        })
    }

    /// Exact `(normalized_currency, order_cost)` for ordering `quantity` pieces from this offer,
    /// respecting pack rounding, quantity-break tiers, `min_qty`, and `min_packs`.
    /// Returns `None` when unpriced, per-link/per-lb, pack-without-size, or outside bounded tiers.
    pub fn landed_cost_for_qty(&self, quantity: usize) -> Option<(String, f64)> {
        let p = self.price.as_ref()?;
        let cur = crate::types::normalize_currency(&p.currency);
        if cur.is_empty() {
            return None;
        }
        let c = order_costs_with_min_packs(p, &self.tiers, self.min_qty, self.min_packs, quantity.max(1));
        let ord = c.order.filter(|x| x.is_finite() && *x >= 0.0)?;
        Some((cur, round_money(ord)))
    }

    fn rank_for_qty(&self, quantity: usize) -> u8 {
        let landed = self.landed_cost_for_qty(quantity);
        let usd = landed.as_ref().is_some_and(|(cur, _)| cur == "USD");
        let mut r = 0;
        if usd {
            r += 8;
        } else if landed.is_some() {
            r += 4;
        } else if self.price.is_some() {
            r += 2;
        }
        if self.url.is_some() && self.sku.is_some() {
            r += 1;
        }
        r
    }

    // Keep currency and provenance when a future quantity may reach a tier, without
    // exposing a scalar rate that Buy could multiply at the current quantity.
    fn tier_metadata(&self, price: Option<&ObservedPrice>) -> Option<ObservedPrice> {
        if price.is_some() || self.tiers.is_empty() {
            return None;
        }
        Some(ObservedPrice { unit_price: None, ..self.price.clone()? })
    }

    fn alternate(&self, quantity: usize, interchangeable: bool) -> AlternateSupplier {
        let mut order_cost = None;
        let price = self.price.clone().and_then(|mut p| {
            let c = order_costs_with_min_packs(&p, &self.tiers, self.min_qty, self.min_packs, quantity.max(1));
            if p.basis == PriceBasis::Each && !self.tiers.is_empty() {
                p.unit_price = Some(c.tier_unit_price?);
            }
            order_cost = c.order.filter(|x| x.is_finite() && *x >= 0.0);
            Some(p)
        });
        AlternateSupplier {
            vendor: self.vendor.clone(),
            sku: self.sku.clone(),
            url: self.url.clone(),
            tier_metadata: self.tier_metadata(price.as_ref()),
            price,
            min_order_qty: self.min_qty.filter(|&m| m > 1),
            min_packs: self.min_packs.filter(|&m| m > 1),
            order_cost,
            price_tiers: self.tiers.clone(),
            interchangeable,
        }
    }
}

/// A catalog part record reduced to the fields a BOM needs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CatalogRecord {
    pub purchase_hold: Option<String>,
    pub name: Option<String>,
    /// Configured description for searches, without the history of the modification.
    pub lookup_name: Option<String>,
    pub manufacturer: Option<String>,
    pub mpn: Option<String>,
    pub family: Option<String>,
    pub standard: Option<String>,
    pub material: Option<String>,
    pub mass_g: Option<f64>,
    /// Purchasable stock bar/stick length in mm when this record represents cut-to-length linear stock
    /// (e.g. `WCP-0915` 914.4 mm 1/2 in hex shaft bar, tubes, extrusions).
    pub stock_length_mm: Option<f64>,
    /// Outside diameter of round stock (`geometry.od` or `geometry.diameter`).
    pub section_od_mm: Option<f64>,
    /// Length along local X of the catalog rail, including fixed cut-to-order rails.
    pub rail_length_mm: Option<f64>,
    /// A parametric profile whose placed body specifies the cut, even without an import override.
    pub profile_cut: bool,
    pub cut_increment_mm: Option<f64>,
    /// The cut lengths the supplier configures (`ordering.cut-length-mm.min` / `max`).
    pub cut_range_mm: Option<(f64, f64)>,
    /// How a profile cut's order number is formed, `{length-mm}` standing for the cut: the record's
    /// `ordering.part-number`, else MISUMI's configured-cut grammar (`HFS5-2020-393`).
    pub cut_part_number: Option<String>,
    /// A finished cable sold at fixed lengths with its ends fitted (`ordering.cable-assembly`):
    /// one piece covers one routed run, never cut from a reel. Each offer's `length-mm` is a length sold.
    pub cable_assembly: bool,
    /// The conductors one piece of a cable assembly carries, where its record says: an FFC's
    /// `cable.pins`, or one for a single pre-crimped lead (a `lead` record: one wire, its contacts).
    pub cable_conductors: Option<usize>,
    /// Nominal diameter and fit for a shaft cut (the modeled diameter can be the tolerance midpoint).
    pub shaft_diameter: Option<String>,
    /// The length the record's own name and mass describe (`default-length-mm`) for length-parametric parts.
    pub nominal_length_mm: Option<f64>,
    /// Description for a different length, without the example dimension in the catalog title.
    pub name_without_length: Option<String>,
    /// Discrete options, not a bar to cut or evidence of a supplier SKU.
    pub stock_lengths_mm: Vec<f64>,
    /// Linear mass of bulk stock (`chain.mass-g-per-m`), for the installed mass of cut lengths.
    pub mass_g_per_m: Option<f64>,
    /// Roller chain plate height (`geometry.plate-height`): a closed loop's pitch line runs this far
    /// inside its outer envelope.
    pub chain_plate_height_mm: Option<f64>,
    /// Roller chain pitch (`geometry.pitch` of a chain record): the length one link adds.
    pub chain_pitch_mm: Option<f64>,
    /// A cable chain of so many links, where the record is one, and, sold in lengths, how many of them they take.
    pub cable_chain: Option<(usize, Option<usize>)>,
    /// The length a cable chain is sold in, wherever its record says it.
    pub chain_sold_mm: Option<f64>,
    pub footprint: Option<String>,
    /// Explicitly flagged as a bought off-the-shelf part even without a vendor SKU/MPN (e.g. generic jumper kit).
    pub cots: bool,
    pub offers: Vec<Offer>,
    /// The bores a coupling is sold with at either end, by its maker's table (`stock-bores-mm`).
    pub stock_bores_mm: Vec<f64>,
    /// The sizes of a param that all come in the box under this one number (`included-sizes-mm`), as the sleeves of an
    /// encoder kit do. A record that only says which sizes are made says nothing here.
    pub included_sizes_mm: BTreeMap<String, Vec<f64>>,
    /// Units one SKU brings, stated on the record rather than an offer: the pieces in a pack, or the
    /// modules in a memory kit (whose model is one module). Placements order `ceil(n / pack)`.
    pub pack_qty: Option<usize>,
    /// Path of the record (`.json` or the `.ink` beside it), used for categorizing and ids.
    pub path: Option<String>,
    /// Ordering caveats the record's use adds (a length matched to its SKU, a stripped SKU).
    pub notes: Vec<String>,
    /// In-house work before the part fits (cut a custom length from a longer listed size).
    pub shop_prep: Option<String>,
    /// What it needs beside it that it does not come with.
    pub needs: Vec<Need>,
    /// The thing in another's `needs` that it is: `5 x 20 mm fuse`.
    pub serves: Option<String>,
    /// Of a generic part, one that fits it by its maker's sheet: `Harwin M20-1060300 or equal`. `{length-mm}` in it is the length drawn.
    /// A `choice` it leaves the buyer is said after it.
    pub or_equal: Option<String>,
    /// The number of the contact a ready-crimped lead has on its ends.
    pub own_contact: Option<String>,
    /// What comes with that one, by what it `serves` as: `SFU1204 ball nut`.
    pub includes: Option<String>,
    /// Existing cable/lead metadata read from the record (`mass-g`, `electrical.*`, `estimated.leads`, `source-fields.mass-g`).
    pub leads: ink::lang::materials::LeadsInfo,
}

pub type Key = (String, String, [String; 2]);

pub(crate) fn or_equal(manufacturer: &str, mpn: &str) -> String {
    format!("{manufacturer} {mpn} or equal")
}

impl CatalogRecord {
    /// Parse a catalog record. `None` when the JSON does not describe a part (config, ratings, ...).
    pub fn parse(v: &Value, path: Option<&str>) -> Option<CatalogRecord> {
        let o = v.as_object()?;
        let name = text(o, "name");
        let mpn = text(o, "mpn");
        let manufacturer = text(o, "manufacturer");
        let suppliers: Vec<&Map<String, Value>> = o.get("suppliers").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_object).collect()).unwrap_or_default();
        let has_sku = suppliers.iter().any(|s| text(s, "number").is_some() || text(s, "sku").is_some());
        let cots = o.get("cots").and_then(Value::as_bool).unwrap_or(false);
        let bought = cots || mpn.is_some() || manufacturer.is_some() || has_sku;
        if !(bought || (name.is_some() && CATALOG_SCHEMA_KEYS.iter().any(|k| o.contains_key(*k)))) {
            return None;
        }
        let single_or_none = suppliers.len() <= 1;
        let is_kit_subpart = o.contains_key("kit");
        let record_price = o.get("price").filter(|_| single_or_none && !is_kit_subpart);
        let record_obs = o.get("price-observed").or_else(|| o.get("price_observed")).and_then(Value::as_object).filter(|_| single_or_none && !is_kit_subpart);
        let record_pob = o.get("price-observation").or_else(|| o.get("price_observation")).and_then(Value::as_object).filter(|_| single_or_none && !is_kit_subpart);
        let record_listing = o.get("listing").and_then(Value::as_object).filter(|_| single_or_none && !is_kit_subpart);
        // Cited MPN pages are references only. Never attach one seller's URL to another offer.
        let (page, record_listing) = match record_listing {
            Some(l) if l.contains_key("mpn") && l.contains_key("source") => (Some(l), None),
            _ => (None, record_listing),
        };
        let record_url = text(o, "url").filter(|_| single_or_none);
        // Dimensions and seller data sometimes state a pack even without a price. Leave
        // other offers, kit contents and reference pages out of this seller's order.
        let pack_qty = count(o.get("pieces-per-pack"))
            .or_else(|| count(o.get("memory").and_then(|m| m.get("modules"))))
            .or_else(|| {
                if !single_or_none || is_kit_subpart {
                    return None;
                }
                let section = |key: &str| o.get(key).and_then(Value::as_object);
                [
                    Some(o),
                    section("dimensions"),
                    section("geometry"),
                    section("mechanical"),
                    section("specifications"),
                    section("procurement"),
                    section("purchase"),
                    section("dimensions-as-published"),
                    section("dimensions-as-published").and_then(|d| d.get("listing")).and_then(Value::as_object),
                    section("supplier-data").and_then(|s| s.get("price-observation")).and_then(Value::as_object),
                    record_listing,
                    record_price.and_then(Value::as_object),
                    record_obs,
                    record_pob,
                ]
                .into_iter()
                .flatten()
                .find_map(pack_size)
            })
            .filter(|&n| n > 1);
        let record_ctx = offer::RecordPricing { price: record_price, obs: record_obs, pob: record_pob, listing: record_listing, url: record_url.as_deref(), pack_qty };
        let mut warnings = Vec::new();
        let mut disputed = Vec::new();
        let mut offers = Vec::new();
        // What to look for where no offer fits, and the offers left out where one does.
        let mut instead = None;
        let mut left_out = Vec::new();
        let ended = |s: &Map<String, Value>| {
            let seller = manufacturer.as_ref().zip(mpn.as_ref()).map(|(maker, number)| format!("another seller of {maker} {number}, or ")).unwrap_or_default();
            ink_catalog::discontinued(v, s).map(|why| format!("{why}. Look for {seller}a replacement that passes this design's checks."))
        };
        for s in &suppliers {
            if let Some(unfit) = ink_catalog::weaker_offer(v, s) {
                warnings.push(format!("{}.", unfit.why));
                left_out.push(format!("left out: {}", unfit.why));
                instead.get_or_insert(unfit.instead);
                disputed.push(parse_offer(s, &record_ctx));
            } else if let Some(warning) = ink_catalog::substitution_warning(v, s) {
                warnings.push(warning);
                disputed.push(parse_offer(s, &record_ctx));
            } else if ["supplier", "number", "sku"].iter().any(|k| text(s, k).is_some()) {
                offers.push(Offer { ended: ended(s), ..parse_offer(s, &record_ctx) });
            }
        }
        let purchase_hold = (offers.is_empty() && !warnings.is_empty()).then(|| {
            let part = manufacturer.as_ref().zip(mpn.as_ref()).map(|(maker, number)| format!("{maker} {number}"));
            let look = instead.or(part).map(|part| format!(" Look for {part}."));
            format!("{}{}", warnings.join(" "), look.unwrap_or_default())
        });
        // Keep a disputed listing and observed price as evidence only. Its SKU
        // must never become a vendor cart or a fallback live distributor query.
        if purchase_hold.is_some() {
            offers = disputed;
        }
        let listed = !offers.is_empty();
        // A cited item page can identify a seller without a distributor SKU. A
        // manufacturer reference alone is useful for lookup only. Neither implies a price.
        if offers.is_empty()
            && let Some(page) = page
            && let Some(part) = text(page, "mpn")
            && mpn.as_ref() == Some(&part)
            && let Some(source) = text(page, "source")
            && v["sources"].as_array().is_some_and(|ids| ids.iter().any(|id| id == &source))
            && let Some(url) = text(page, "url").filter(|url| url.starts_with("https://"))
        {
            let vendor = text(page, "supplier").map_or_else(|| UNMATCHED_VENDOR.to_owned(), |name| canonical_vendor(&name));
            offers.push(Offer { vendor, url: Some(url), ..Offer::default() });
        }
        if offers.is_empty()
            && let Some(direct) = direct_storefront_offer(o, manufacturer.as_deref(), mpn.as_deref(), name.as_deref(), path, &record_ctx)
        {
            offers.push(direct);
        }
        // Of one with no seller on record, only the record can say it.
        if !listed && let Some(why) = ended(&Map::new()) {
            if offers.is_empty() {
                offers.push(Offer { vendor: UNMATCHED_VENDOR.to_owned(), ..Offer::default() });
            }
            offers.iter_mut().for_each(|o| o.ended = Some(why.clone()));
        }
        let standard = text(o, "standard").or_else(|| o.get("standards").and_then(Value::as_array).and_then(|a| a.first()?.as_str().map(str::to_owned)));
        let family = text(o, "family");
        // Profile stock lengths are options, not necessarily the length sold by this SKU.
        // Fixed purchasing leaves have a model length instead of a free cut parameter.
        let ordering = &v["ordering"];
        let profile_cut = ordering["cut-length-mm"].is_object() && ordering["model-length-mm"].is_null();
        let cable_assembly = ordering["cable-assembly"].as_bool() == Some(true);
        if cable_assembly {
            // A record of one length states it once. A family lists it on each offer.
            let length = number(&v["length-mm"]).or_else(|| number(&v["geometry"]["length"])).filter(|l| *l > 0.0);
            let minus = [&v["length-tolerance-mm"], &v["cable"]["length-tolerance-mm"], &v["lead"]["length-tolerance-mm"]].into_iter().find_map(length_minus_mm);
            for offer in &mut offers {
                offer.length_mm = offer.length_mm.or(length);
                offer.length_minus_mm = offer.length_minus_mm.or(minus);
            }
        }
        let cut = &ordering["cut-length-mm"];
        let cut_range_mm = number(&cut["min"]).zip(number(&cut["max"])).filter(|(lo, hi)| *lo > 0.0 && lo <= hi);
        let cut_increment_mm = number(&cut["increment"]).filter(|n| *n > 0.0);
        let cut_part_number =
            ordering.as_object().and_then(|o| text(o, "part-number")).filter(|t| t.contains(CUT_LENGTH_FIELD)).or_else(|| match (offers.as_slice(), suppliers.as_slice()) {
                // MISUMI numbers a configured cut as its series then the length (`HFS5-2020-393`),
                // the numbers its own fixed-length listings carry. Only a row that says the length is
                // chosen when ordering, with a stated range and step, is a configurable series.
                ([offer], [row]) if profile_cut && offer.vendor == "MISUMI" && offer.length_mm.is_none() && cut_range_mm.is_some() && cut_increment_mm.is_some() => {
                    let configured = text(row, "configuration").is_some_and(|c| c.to_ascii_lowercase().contains("cut length selected when ordering"));
                    offer.sku.as_ref().filter(|_| configured).map(|series| format!("{series}-{CUT_LENGTH_FIELD}"))
                }
                _ => None,
            });
        let stock_length_mm = if cable_assembly {
            None
        } else if profile_cut {
            match offers.as_slice() {
                [offer] => offer.length_mm,
                _ => None,
            }
        } else {
            parse_stock_length_mm(o, &suppliers, family.as_deref())
        };
        let mut mass_g = o.get("mass-g").and_then(number).filter(|m| *m > 0.0);
        let mut mass_g_per_m = o.get("chain").and_then(|c| c.get("mass-g-per-m")).or_else(|| o.get("mass-g-per-m")).and_then(number).filter(|m| *m > 0.0);
        if profile_cut {
            // mass-g describes the example cut. Only the section rate applies to other lengths.
            mass_g_per_m = number(&v["section"]["mass-kg-per-m"]).filter(|m| *m > 0.0).map(|m| m * 1000.0).or(mass_g_per_m);
            mass_g = stock_length_mm.zip(mass_g_per_m).map(|(mm, rate)| mm * rate / 1000.0);
        }
        let mut material = o.get("material").and_then(material_text).or_else(|| suppliers.iter().find_map(|s| s.get("material").and_then(material_text)));
        let mut shaft_diameter = None;
        if family.as_deref() == Some("precision-shaft") {
            material = material.or_else(|| material_text(&v["purchase-configuration"]["material"]));
            if let Some(d) = number(&v["geometry"]["nominal-diameter"]) {
                shaft_diameter = Some(match v["tolerances"]["diameter"]["class"].as_str() {
                    Some(fit) => format!("{d} mm {fit}"),
                    None => format!("{d} mm diameter"),
                });
            }
        }
        let is_chain = words(family.as_deref().unwrap_or("")).iter().any(|w| w == "chain");
        let chain_pitch_mm = o.get("geometry").and_then(|g| g.get("pitch")).and_then(number).filter(|p| *p > 0.0 && is_chain);
        Some(CatalogRecord {
            name,
            lookup_name: None,
            manufacturer,
            mpn,
            family,
            standard,
            material,
            mass_g,
            stock_length_mm,
            section_od_mm: ["od", "diameter"].iter().find_map(|k| number(&v["geometry"][*k])).filter(|d| *d > 0.0),
            rail_length_mm: number(&v["geometry"]["length"]).filter(|l| *l > 0.0 && v["geometry-table"].as_str().is_some_and(|t| t.contains("#rails/"))),
            profile_cut,
            cut_increment_mm,
            cut_range_mm,
            cut_part_number,
            cable_assembly,
            cable_conductors: cable_assembly
                .then(|| number(&v["cable"]["pins"]).map(|n| n.round() as usize).filter(|&n| n > 0).or_else(|| v["lead"].is_object().then_some(1)))
                .flatten(),
            shaft_diameter,
            nominal_length_mm: o.get("default-length-mm").and_then(number).filter(|l| *l > 0.0),
            name_without_length: v["length-parameter"].as_object().and_then(|p| text(p, "name-without-length")),
            stock_lengths_mm: v["length-parameter"]["stock-lengths"].as_array().into_iter().flatten().filter_map(number).collect(),
            mass_g_per_m,
            chain_plate_height_mm: o.get("geometry").and_then(|g| g.get("plate-height")).and_then(number).filter(|h| *h > 0.0),
            chain_pitch_mm,
            cable_chain: None,
            chain_sold_mm: {
                let said = |v: &Value, k: &str| v.get(k).and_then(number).filter(|l| *l > 0.0);
                let by = |v: &Value| said(v, "length-mm").or_else(|| said(v, "stock-length-mm")).or_else(|| Some(said(v, "stock-length-ft")? * 304.8));
                let suppliers = o.get("suppliers").and_then(Value::as_array).into_iter().flatten().find_map(by);
                suppliers.or_else(|| by(&v["mechanical"])).or_else(|| said(&v["geometry"], "sold-length"))
            },
            footprint: text(o, "footprint").or_else(|| text(o, "package")),
            cots,
            offers,
            pack_qty,
            path: path.map(str::to_owned),
            notes: if purchase_hold.is_some() { purchase_hold.iter().cloned().collect() } else { left_out },
            purchase_hold,
            shop_prep: None,
            needs: Need::parse_all(v),
            serves: text(o, "serves"),
            stock_bores_mm: v["stock-bores-mm"].as_array().into_iter().flatten().filter_map(number).collect(),
            included_sizes_mm: v["included-sizes-mm"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(param, sizes)| (param.clone(), sizes.as_array().into_iter().flatten().filter_map(number).collect()))
                .collect(),
            own_contact: v["own-contact"].as_object().and_then(|o| text(o, "mpn")),
            includes: v["or-equal"].as_object().and_then(|o| text(o, "includes")),
            or_equal: v["or-equal"].as_object().and_then(|o| {
                let one = or_equal(&text(o, "manufacturer")?, &text(o, "mpn")?);
                Some(text(o, "choice").map_or(one.clone(), |choice| format!("{one} ({choice})")))
            }),
            leads: ink::lang::materials::leads_info(v),
        })
    }

    /// The record says it is `maker`'s: two makers can give two things one number.
    pub(crate) fn made_by(&self, maker: &str) -> bool {
        self.manufacturer.as_deref().is_some_and(|m| m.trim().eq_ignore_ascii_case(maker.trim()))
    }

    /// The record names something to buy from a maker or supplier (not only a standard size).
    pub fn is_bought(&self) -> bool {
        self.cots || self.mpn.is_some() || self.manufacturer.is_some() || self.offers.iter().any(|o| o.sku.is_some())
    }

    /// The offer to buy from for 1 unit (see [`CatalogRecord::best_offer_for_qty`]).
    pub fn best_offer(&self) -> Option<&Offer> {
        self.best_offer_for_qty(1)
    }

    /// Lowest verified parts cost (excluding shipping) to buy `quantity` units:
    /// 1. The part is what the record's leading offer says it is: the highest `rank_for_qty(1)`,
    ///    first in record order on ties. Only offers stating the same material, finish, property
    ///    class and grade ([`Offer::spec`]) compete, so a cheaper or better-tiered listing never
    ///    swaps black-oxide 12.9 for zinc 8.8, or Buna-N for EPDM, at any quantity.
    /// 2. Within one canonical vendor, keep that vendor's primary such offer (highest
    ///    `rank_for_qty`, breaking ties by record order).
    /// 3. Across distinct vendors, never mix currencies: if any vendor has a costable USD offer at
    ///    `quantity`, compare all costable USD offers by lowest exact pack-/tier-/MOQ-rounded
    ///    order line cost (in integer cents); otherwise if any vendor has a costable non-USD
    ///    offer, compare all costable offers in the first costable currency by lowest landed cost.
    /// 4. Exact price ties break deterministically: direct URL + SKU > SKU > record order.
    ///
    /// The offer that sets which part this record buys: its `spec` (material, finish, grade) is the
    /// only one any offer chosen for the record may have.
    fn lead_offer(&self) -> Option<&Offer> {
        self.offers.iter().enumerate().max_by(|(ia, a), (ib, b)| a.rank_for_qty(1).cmp(&b.rank_for_qty(1)).then(ib.cmp(ia))).map(|(_, o)| o)
    }

    pub fn best_offer_for_qty(&self, quantity: usize) -> Option<&Offer> {
        let lead = self.lead_offer()?;
        let qty = quantity.max(1);
        // Step 2: one primary offer per distinct canonical vendor (record order preserved).
        let mut per_vendor: Vec<(usize, &Offer, u8)> = Vec::new();
        // One that has ended is chosen only where no other sells the same thing: the line is then held, never another material.
        let same = || self.offers.iter().enumerate().filter(|(_, o)| o.spec == lead.spec);
        let sold = same().any(|(_, o)| o.ended.is_none());
        for (idx, offer) in same().filter(|(_, o)| !sold || o.ended.is_none()) {
            let rank = offer.rank_for_qty(qty);
            if let Some(slot) = per_vendor.iter_mut().find(|(_, existing, _)| existing.vendor.eq_ignore_ascii_case(&offer.vendor)) {
                if rank > slot.2 {
                    *slot = (idx, offer, rank);
                }
            } else {
                per_vendor.push((idx, offer, rank));
            }
        }

        // Step 3: cross-vendor selection within a single currency (USD preferred; never mix currencies).
        let costed: Vec<(usize, &Offer, String, u64)> = per_vendor
            .iter()
            .filter_map(|&(idx, offer, _)| {
                let (cur, cost) = offer.landed_cost_for_qty(qty)?;
                let cents = (round_money(cost) * 100.0).round() as u64;
                Some((idx, offer, cur, cents))
            })
            .collect();

        if !costed.is_empty() {
            let target_currency = if costed.iter().any(|(_, _, cur, _)| cur == "USD") { "USD" } else { costed[0].2.as_str() };
            return costed
                .iter()
                .filter(|(_, _, cur, _)| cur == target_currency)
                .min_by_key(|&&(idx, offer, _, cents)| (cents, !(offer.url.is_some() && offer.sku.is_some()), offer.sku.is_none(), idx))
                .map(|&(_, offer, _, _)| offer);
        }

        // No such offer is costable at `qty` — fall back to highest rank, preserving record order.
        per_vendor.into_iter().max_by(|(idx_a, _, rank_a), (idx_b, _, rank_b)| rank_a.cmp(rank_b).then_with(|| idx_b.cmp(idx_a))).map(|(_, offer, _)| offer)
    }

    pub fn vendor(&self) -> String {
        self.best_offer().map_or_else(|| UNMATCHED_VENDOR.to_owned(), |o| o.vendor.clone())
    }

    /// The part's display name: the record's name, else its MPN, else the file stem.
    pub fn display_name(&self) -> String {
        self.name.clone().or_else(|| self.mpn.clone()).or_else(|| self.stem()).unwrap_or_else(|| "unnamed catalog part".into())
    }

    fn stem(&self) -> Option<String> {
        let p = std::path::Path::new(self.path.as_deref()?);
        p.file_stem().and_then(|s| s.to_str()).map(str::to_owned)
    }

    /// Identity within a vendor: the supplier SKU, else MPN, else name.
    pub fn ident(&self) -> String {
        self.best_offer().and_then(|o| o.sku.clone()).or_else(|| self.mpn.clone()).unwrap_or_else(|| self.display_name())
    }

    /// Consolidation key: identical parts from one vendor become one line. One number of two makers is two products, and so
    /// is that of a maker and one that names none: `vendor, identity, maker and its number`.
    pub fn key(&self) -> Key {
        let by = |x: &Option<String>| x.as_deref().unwrap_or_default().trim().to_lowercase();
        (self.vendor(), self.ident(), [by(&self.manufacturer), by(&self.mpn)])
    }

    /// This cable chain as `links` of its links, `mm` long. One sold by the link is that many in a piece; one sold in
    /// lengths is as many as cover it, snapped together.
    pub fn chain_of_links(&self, links: usize, mm: f64) -> CatalogRecord {
        let long = format!("{links} links, {} mm", fmt_size(mm));
        let sold = self.chain_sold_mm.or(self.stock_length_mm);
        let lengths = sold.map(|l| (mm / l - 1e-9).ceil() as usize);
        let mut r = CatalogRecord { mass_g: None, stock_length_mm: None, cable_chain: Some((links, lengths)), ..self.clone() };
        match (sold, lengths) {
            (Some(sold), Some(n)) => r.notes.push(format!("chain of {long}: {n} × {} mm as sold, snapped together", fmt_size(sold))),
            _ => {
                r.lookup_name = Some(self.display_name());
                r.name = Some(format!("{}, {long}", self.display_name()));
            }
        }
        r
    }

    /// The directory under `parts/` the record lives in (`bearing`, `fastener`, ...).
    pub fn catalog_dir(&self) -> Option<String> {
        let p = self.path.as_deref()?.replace('\\', "/");
        let mut segs = p.split('/').collect::<Vec<_>>();
        segs.pop();
        let at = segs.iter().rposition(|s| *s == "parts")?;
        segs.get(at + 1).map(|s| s.to_string())
    }

    pub fn category(&self) -> BuyCategory {
        let hay = format!("{} {} {}", self.family.as_deref().unwrap_or(""), self.standard.as_deref().unwrap_or(""), self.name.as_deref().unwrap_or("")).to_ascii_lowercase();
        // "DIN rail" names both the rail and the devices that clip onto it, and each kind is
        // catalogued beside the other: rails, their brackets and retainers are mechanical;
        // the terminal blocks in a rail block family are electrical.
        match self.family.as_deref() {
            Some("din-rail-end-stop" | "din-rail-end-clamp" | "automationdirect_dinnector_rail" | "automationdirect_dinnector_accessories") => return BuyCategory::Hardware,
            Some("din-block") if hay.contains("terminal") => return BuyCategory::Electronics,
            _ => {}
        }
        if let Some(dir) = self.catalog_dir() {
            if dir == "wiring-hardware" {
                return if self.chain_pitch_mm.is_some() || hay.contains("chain") || hay.contains("carrier") { BuyCategory::Motion } else { BuyCategory::Hardware };
            }
            if matches!(dir.as_str(), "cable" | "power-wiring" | "thermal") && crate::types::is_non_wiring_hardware_text(&hay) {
                return BuyCategory::Hardware;
            }
            if dir == "caster"
                && (hay.contains("bumper") || hay.contains("bumpon") || hay.contains("foot") || hay.contains("feet"))
                && !hay.contains("caster")
                && !hay.contains("wheel")
            {
                return BuyCategory::Hardware;
            }
            if matches!(dir.as_str(), "gobilda" | "rev-ftc" | "vex" | "openbuilds" | "actobotics") {
                let by_text = category_of_text(&hay);
                return if by_text == BuyCategory::Mechanical { BuyCategory::Hardware } else { by_text };
            }
            if let Some(c) = category_of_dir(&dir) {
                return c;
            }
        }
        category_of_text(&hay)
    }
}

fn category_of_dir(dir: &str) -> Option<BuyCategory> {
    use BuyCategory::*;
    Some(match dir {
        "fastener" | "fastener-imperial" | "rivet" | "insert" | "circlip" | "pin" => Fastener,
        "bearing" | "bearing-unit" | "linear-bearing" | "linear-rail" | "leadscrew" | "gear" | "gear-metric" | "pulley" | "gt2" | "chain" | "coupling" | "bushing" | "motor"
        | "bldc" | "nema" | "servo" | "gearmotor" | "geared-stepper" | "dc-motor" | "actuator" | "frc-motor" | "frc-gearbox" | "frc-drive" | "wheel" | "caster" | "clutch"
        | "universal-joint" | "guide-roller" | "slip-ring" | "tubular-motor" | "propeller" | "linkage" | "cable-carrier" | "conveyor" | "solenoid" | "pump" | "spring" => Motion,
        "sensor" | "camera" | "lens" | "optomech" => Sensor,
        "electronics" | "board" | "connector" | "bench-hardware" | "esc" | "motor-driver" | "psu" | "battery" | "display" | "sbc" | "flight-controller" | "radio"
        | "power-wiring" | "cable" | "switch" | "din-device" | "hmi" | "mains" | "vehicle-electrical" | "solar" | "keyboard" | "thermal" | "pc-cooling" => Electronics,
        "hardware" | "bracket" | "mount" | "mounting-tape" | "extrusion" | "extrusion-hardware" | "frc-structure" | "strut" | "stock" | "enclosure" | "rigging" | "fixture"
        | "seal" | "oring" | "openbuilds" | "actobotics" | "gobilda" | "rev-ftc" | "vex" | "pipe-fitting" | "tube-fitting" | "plumbing" | "construction" | "architectural"
        | "pneumatic" | "check-valve" | "valve" | "tubing" => Hardware,
        _ => return None,
    })
}

fn category_of_text(hay: &str) -> BuyCategory {
    use BuyCategory::*;
    let any = |ws: &[&str]| ws.iter().any(|w| hay.contains(w));
    if any(&["screw", "bolt", "nut", "washer", "rivet", "standoff", "insert", "circlip", "retaining ring", "iso4762", "iso7380", "iso 4762", "din 912", "iso4032", "dowel"]) {
        Fastener
    } else if crate::types::is_wiring_text(hay) {
        Electronics
    } else if any(&["encoder", "sensor", "camera", "imu", "limit switch", "lidar", "thermistor"]) {
        Sensor
    } else if any(&["bearing", "motor", "gear", "pulley", "belt", "sprocket", "chain", "coupling", "bushing", "servo", "leadscrew", "rail", "wheel", "actuator", "shaft collar"]) {
        Motion
    } else if any(&["finger guard", "fan guard", "wire guard", "wire grille", "wire grill"]) {
        Hardware
    } else if any(&[
        "connector",
        "ethercon",
        "ethernet",
        "rj45",
        "powercon",
        "speakon",
        "xlr",
        "feedthrough",
        "receptacle",
        "header",
        "resistor",
        "capacitor",
        "led",
        "pcb",
        "jack",
        "switch",
        "cable",
        "regulator",
        "microcontroller",
        "driver",
        "battery",
        "development board",
        "dev board",
        "mcu",
        "esp32",
        "xiao",
        "arduino",
        "pico",
        "breadboard",
        "jumper",
        "wiring",
        "hookup wire",
        "axial fan",
        "cooling fan",
        "pwm fan",
        "blower",
        "heatsink",
        "power supply",
    ]) || hay.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "fan")
    {
        Electronics
    } else if any(&["bracket", "extrusion", "plate", "spacer", "hinge", "mount", "channel", "tube", "tubing", "angle", "pneumatic", "check valve", "fitting"]) {
        Hardware
    } else {
        Mechanical
    }
}

/// Lowercase ASCII words joined by `-` (`McMaster-Carr` -> `mcmaster-carr`): line ids and cart files.
pub(crate) fn slug(s: &str) -> String {
    s.split(|ch: char| !ch.is_ascii_alphanumeric()).filter(|part| !part.is_empty()).map(str::to_ascii_lowercase).collect::<Vec<_>>().join("-")
}

/// A consolidated buy line for `quantity` of the record's part, selecting the lowest-cost verified
/// offer at `quantity` across competing vendors in the same currency.
pub fn buy_item(rec: &CatalogRecord, quantity: usize, source: &str, instance_paths: Vec<String>) -> BuyItem {
    buy_item_with_offer(rec, rec.best_offer_for_qty(quantity), quantity, source, instance_paths)
}

/// A partial stock match keeps the selected offer and its original price terms.
pub(crate) fn allocate(stock: &mut crate::bench::Stock, item: &mut BuyItem, record: &CatalogRecord) {
    stock.allocate(item, |line, qty| buy_item_for_vendor_sku(record, &line.vendor, line.sku.as_deref(), qty, &line.source, line.instance_paths.clone()));
}

/// Re-price a buy line at `quantity` pinned to an already-selected `(vendor, sku)` offer (used
/// when pricing a partial bench-subtraction remainder inside an existing vendor group). Only an
/// offer of the line's own spec stands in: a vendor's first unnumbered offer may be another
/// material or finish (zinc for stainless), a different part at a different price.
pub(crate) fn buy_item_for_vendor_sku(rec: &CatalogRecord, vendor: &str, sku: Option<&str>, quantity: usize, source: &str, instance_paths: Vec<String>) -> BuyItem {
    let spec = rec.lead_offer().map(|o| o.spec.as_str());
    let same = || rec.offers.iter().filter(move |o| Some(o.spec.as_str()) == spec && o.vendor.eq_ignore_ascii_case(vendor));
    let pinned = same().find(|o| o.sku.as_deref() == sku).or_else(|| same().next()).or_else(|| rec.best_offer_for_qty(quantity));
    buy_item_with_offer(rec, pinned, quantity, source, instance_paths)
}

fn buy_item_with_offer(rec: &CatalogRecord, offer: Option<&Offer>, quantity: usize, source: &str, instance_paths: Vec<String>) -> BuyItem {
    let vendor = if rec.purchase_hold.is_some() { UNMATCHED_VENDOR.to_owned() } else { offer.map_or_else(|| UNMATCHED_VENDOR.to_owned(), |o| o.vendor.clone()) };
    let has_vendor = rec.purchase_hold.is_none() && offer.is_some_and(|o| o.vendor != UNMATCHED_VENDOR);
    let mut notes: Vec<String> = rec.notes.clone();
    let ended: Vec<&Offer> =
        rec.offers.iter().filter(|e| e.ended.is_some() && offer.is_some_and(|o| !std::ptr::eq(o, *e) && o.spec == e.spec && o.length_mm == e.length_mm)).collect();
    if offer.is_some_and(|o| o.ended.is_none()) {
        notes.extend(ended.iter().filter_map(|e| Some(format!("left out: {}", e.ended.as_ref()?.split(". Look for ").next()?))));
    }
    notes.extend(offer.map(|o| o.notes.clone()).unwrap_or_default());
    let mut price = offer.and_then(|o| o.price.clone());
    let pack_qty = offer.and_then(|o| o.pack_qty).or(rec.pack_qty).filter(|&n| n > 1);
    let min_qty = offer.and_then(|o| o.min_qty).filter(|&m| m > 1);
    let min_packs = offer.and_then(|o| o.min_packs).filter(|&m| m > 1);
    let packs_from_pack = pack_qty.map(|n| quantity.max(min_qty.unwrap_or(0)).div_ceil(n).max(min_packs.unwrap_or(1)).max(1));
    let min_order_qty = if packs_from_pack.is_none() { min_qty.filter(|&m| m > quantity) } else { None };
    let (extended_cost, order_cost, packs_to_order) = match (&mut price, offer) {
        (Some(p), Some(o)) => {
            let c = order_costs_with_min_packs(p, &o.tiers, o.min_qty, o.min_packs, quantity);
            if let Some(unit) = c.tier_unit_price {
                p.unit_price = Some(unit);
            }
            if let Some(t) = c.tier_note {
                notes.push(t);
            }
            match p.basis {
                PriceBasis::PerLink => notes.push("priced per chain link: cost needs the link count".into()),
                PriceBasis::PerLb => notes.push("priced per pound: cost needs the order weight".into()),
                PriceBasis::Pack if p.pack_qty.is_none() => notes.push("pack size not stated: order cost unknown".into()),
                _ => {}
            }
            (c.extended, c.order, c.packs_to_order.or(packs_from_pack))
        }
        _ => (None, None, packs_from_pack),
    };
    if price.is_none()
        && let Some(rate) = offer.and_then(|o| o.length_price.as_ref()).filter(|_| rec.purchase_hold.is_none())
    {
        notes.push(format!("priced at {}: cost needs the cut length, (attr cut-length-mm N) on the body", rate.stated));
    }
    // Buy can reconstruct a total from a unit price. Do not forward a rate
    // when this order falls outside the supplier's published quantities.
    if order_cost.is_none() && price.as_ref().is_some_and(|p| p.basis == PriceBasis::Each) {
        price = None;
    }
    // An unnumbered quote points to the supplier's reference, not a configured product.
    let url = offer.and_then(|o| o.url.clone());
    let (purchase_url, lookup_url) = match offer {
        // A held variant can reference an unsuitable part in its name. Never turn it into a shopping link.
        _ if rec.purchase_hold.is_some() && (rec.stock_length_mm.is_some() || url.is_none()) => (None, None),
        _ if url.is_none() => (None, rec.lookup_url()),
        Some(o) if !has_vendor || (o.quote_only && o.sku.is_none() && rec.mpn.is_none()) => (None, url),
        _ => (url, None),
    };
    let alternate_suppliers: Vec<AlternateSupplier> = rec
        .offers
        .iter()
        .filter(|o| rec.purchase_hold.is_none() && o.ended.is_none() && !offer.is_some_and(|b| std::ptr::eq(*o, b)))
        .map(|o| o.alternate(quantity, offer.is_some_and(|b| b.spec == o.spec)))
        .collect();
    let ident = offer.and_then(|o| o.sku.clone()).or_else(|| rec.mpn.clone()).unwrap_or_else(|| rec.display_name());
    let id = format!("{}:{}", slug(&vendor), slug(&ident));
    let mut item = BuyItem {
        catalog_path: None,
        trust: None,
        catalog_match: None,
        id,
        name: rec.display_name(),
        category: rec.category(),
        family: rec.family.clone(),
        manufacturer: rec.manufacturer.clone(),
        mpn: rec.mpn.clone(),
        or_equal: rec.or_equal.clone().filter(|_| rec.mpn.is_none() && offer.is_none_or(|o| o.sku.is_none())),
        vendor,
        has_vendor,
        sku: offer.and_then(|o| o.sku.clone()),
        quantity,
        packs_to_order,
        min_order_qty,
        pack_qty,
        tier_metadata: offer.and_then(|o| o.tier_metadata(price.as_ref())),
        offer_index: offer.and_then(|selected| rec.offers.iter().position(|o| std::ptr::eq(o, selected))).unwrap_or(0),
        price,
        price_tiers: offer.map(|o| o.tiers.clone()).unwrap_or_default(),
        extended_cost,
        order_cost,
        purchase_url,
        lookup_url,
        footprint: rec.footprint.clone(),
        designators: Vec::new(),
        unit_mass_g: rec.mass_g,
        mass_estimate: None,
        total_mass_g: rec.mass_g.map(|m| {
            let r = (m * quantity as f64 * 1e6).round() / 1e6;
            if r == 0.0 { 0.0 } else { r }
        }),
        instance_paths,
        alternate_suppliers,
        source: source.to_owned(),
        source_ref_in_definition: crate::types::uses_source_ref(source),
        notes: (!notes.is_empty()).then(|| notes.join("; ")),
        design_notes: Vec::new(),
        shop_prep: rec.shop_prep.clone(),
        cuts_mm: Vec::new(),
        purchase_hold: rec.purchase_hold.clone(),
        discontinued: offer.and_then(|o| o.ended.clone()),
        ended_numbers: ended.iter().filter_map(|e| e.sku.clone()).collect(),
        stock_requirement: None,
        on_bench: None,
        image_url: None,
        status: None,
    };
    if item.purchase_hold.is_none() {
        item.purchase_hold = item.pack_size_problem();
    }
    item
}
