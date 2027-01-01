//! What building N units at once saves over N single builds.

use std::collections::BTreeMap;

use crate::{BatchScalingSummary, BuyItem, CurrencyBatchSavings, normalize_currency, round_money};

/// Exact 1-unit vs N-unit batch comparison, fed one (1-unit, N-unit) line pair at a time by both
/// `ink bom --units` and a rescaled `bom.json`, so the two agree on what a batch saves.
pub struct BatchScalingAcc {
    units: usize,
    single_usd: f64,
    batch_usd: f64,
    pack_and_moq_savings_usd: f64,
    price_break_savings_usd: f64,
    stock_nesting_savings_usd: f64,
    packs_saved: usize,
    bars_saved: usize,
    excluded_tier_overflow_names: Vec<String>,
    excluded_tier_overflow_quantities: BTreeMap<String, usize>,
    non_usd_single: BTreeMap<String, f64>,
    non_usd_batch: BTreeMap<String, f64>,
    excluded_currency_change_names: Vec<String>,
}

impl BatchScalingAcc {
    pub fn new(units: usize) -> Self {
        Self {
            units,
            single_usd: 0.0,
            batch_usd: 0.0,
            pack_and_moq_savings_usd: 0.0,
            price_break_savings_usd: 0.0,
            stock_nesting_savings_usd: 0.0,
            packs_saved: 0,
            bars_saved: 0,
            excluded_tier_overflow_names: Vec::new(),
            excluded_tier_overflow_quantities: BTreeMap::new(),
            non_usd_single: BTreeMap::new(),
            non_usd_batch: BTreeMap::new(),
            excluded_currency_change_names: Vec::new(),
        }
    }

    pub fn record_pair(&mut self, single: &BuyItem, batch: &BuyItem, stock_linear: Option<(&BuyItem, usize)>) {
        if single.order_hold().is_some() || batch.order_hold().is_some() {
            return;
        }
        if let Some((_, bars_saved)) = stock_linear {
            self.bars_saved += bars_saved;
        }
        let sp = single.packs_to_order.or_else(|| single.effective_pack_qty().map(|pq| single.quantity.div_ceil(pq).max(1)));
        let bp = batch.packs_to_order.or_else(|| batch.effective_pack_qty().map(|pq| batch.quantity.div_ceil(pq).max(1)));
        if let (Some(sp), Some(bp)) = (sp, bp) {
            self.packs_saved += sp.saturating_mul(self.units).saturating_sub(bp);
        }
        if single.order_cost.is_some() && batch.order_cost.is_none() {
            if !self.excluded_tier_overflow_names.contains(&batch.name) {
                self.excluded_tier_overflow_names.push(batch.name.clone());
            }
            let exact_qty = if batch.effective_pack_qty().is_some() { batch.quantity } else { batch.order_quantity().max(batch.quantity) };
            self.excluded_tier_overflow_quantities.entry(batch.name.clone()).and_modify(|q| *q = q.saturating_add(exact_qty)).or_insert(exact_qty);
            return;
        }
        let (Some(single_price), Some(batch_price), Some(sc), Some(bc)) = (&single.price, &batch.price, single.order_cost, batch.order_cost) else {
            return;
        };
        let single_cur = normalize_currency(&single_price.currency);
        let cur = normalize_currency(&batch_price.currency);
        if cur.is_empty() || single_cur.is_empty() {
            return;
        }
        if single_cur != cur {
            if !self.excluded_currency_change_names.contains(&batch.name) {
                self.excluded_currency_change_names.push(batch.name.clone());
            }
            return;
        }
        if cur == "USD" {
            self.single_usd += sc;
            self.batch_usd += bc;
            let linear = round_money(sc * self.units as f64);
            let total_saved = round_money(linear - bc);
            if total_saved > 0.0 {
                if let Some((linear_bars_item, bars_saved)) = stock_linear
                    && bars_saved > 0
                    && let Some(lbc) = linear_bars_item.order_cost
                {
                    let nesting = round_money((lbc - bc).max(0.0));
                    let rest = round_money((total_saved - nesting).max(0.0));
                    self.stock_nesting_savings_usd += nesting;
                    if batch.effective_pack_qty().is_some() || single.min_order_qty.is_some() {
                        self.pack_and_moq_savings_usd += rest;
                    } else {
                        self.price_break_savings_usd += rest;
                    }
                } else if batch.effective_pack_qty().is_some() || single.min_order_qty.is_some() {
                    self.pack_and_moq_savings_usd += total_saved;
                } else {
                    self.price_break_savings_usd += total_saved;
                }
            }
        } else {
            *self.non_usd_single.entry(cur.clone()).or_default() += sc;
            *self.non_usd_batch.entry(cur).or_default() += bc;
        }
    }

    pub fn finish(self) -> BatchScalingSummary {
        let single_usd = round_money(self.single_usd);
        let linear_usd = round_money(single_usd * self.units as f64);
        let batch_usd = round_money(self.batch_usd);
        let total_savings = round_money((linear_usd - batch_usd).max(0.0));
        // Keep the savings breakdown sum <= total_savings even when sub-cent `Each` rounding
        // shifts one unrelated line by $0.01 between N=1 and N=units (e.g. 4x vs 40x $0.1527).
        let mut pack_sav = round_money(self.pack_and_moq_savings_usd);
        let mut tier_sav = round_money(self.price_break_savings_usd);
        let mut nest_sav = round_money(self.stock_nesting_savings_usd);
        let excess = round_money(pack_sav + tier_sav + nest_sav - total_savings);
        if excess > 0.0 {
            if pack_sav >= tier_sav && pack_sav >= nest_sav {
                pack_sav = round_money((pack_sav - excess).max(0.0));
            } else if tier_sav >= nest_sav {
                tier_sav = round_money((tier_sav - excess).max(0.0));
            } else {
                nest_sav = round_money((nest_sav - excess).max(0.0));
            }
        }
        let mut non_usd = BTreeMap::new();
        for (cur, s_amt) in self.non_usd_single {
            let s_amt = round_money(s_amt);
            let l_amt = round_money(s_amt * self.units as f64);
            let b_amt = round_money(self.non_usd_batch.get(&cur).copied().unwrap_or(0.0));
            let saved = round_money((l_amt - b_amt).max(0.0));
            non_usd.insert(
                cur,
                CurrencyBatchSavings {
                    single_unit_order_cost: s_amt,
                    linear_order_cost: l_amt,
                    batch_order_cost: b_amt,
                    per_unit_order_cost: round_money(b_amt / self.units as f64),
                    total_savings: saved,
                    savings_pct: BatchScalingSummary::compute_pct(l_amt, saved),
                },
            );
        }
        let excluded_tier_overflow_lines = self.excluded_tier_overflow_names.len();
        BatchScalingSummary {
            units: self.units,
            single_unit_cots_order_cost_usd: single_usd,
            linear_cots_order_cost_usd: linear_usd,
            batch_cots_order_cost_usd: batch_usd,
            per_unit_cots_order_cost_usd: round_money(batch_usd / self.units as f64),
            total_cots_savings_usd: total_savings,
            cots_savings_pct: BatchScalingSummary::compute_pct(linear_usd, total_savings),
            pack_and_moq_savings_usd: pack_sav,
            price_break_savings_usd: tier_sav,
            stock_nesting_savings_usd: nest_sav,
            packs_saved: self.packs_saved,
            bars_saved: self.bars_saved,
            excluded_tier_overflow_lines,
            excluded_tier_overflow_names: self.excluded_tier_overflow_names,
            excluded_tier_overflow_quantities: self.excluded_tier_overflow_quantities,
            non_usd,
            excluded_currency_change_names: self.excluded_currency_change_names,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BomReport, ObservedPrice, PriceBasis, VendorGroup, scale_bom_report};

    #[test]
    fn batch_scaling_acc_tracks_tier_overflow_and_keeps_savings_breakdown_consistent() {
        let mut acc = BatchScalingAcc::new(10);
        // Sub-cent each-priced line: 4 * 0.1527 = 0.61, 40 * 0.1527 = 6.11 (-$0.01 rounding delta).
        let each_single = BuyItem {
            name: "PEM CLS-M3-1".into(),
            quantity: 4,
            price: Some(ObservedPrice {
                currency: "USD".into(),
                basis: PriceBasis::Each,
                unit_price: Some(0.1527),
                pack_price: None,
                pack_qty: None,
                observed_at: None,
                note: None,
            }),
            order_cost: Some(0.61),
            ..Default::default()
        };
        let each_batch = BuyItem { quantity: 40, order_cost: Some(6.11), ..each_single.clone() };
        acc.record_pair(&each_single, &each_batch, None);

        // Pack-priced line: $10.00/100-pack -> saves $90.00 across 10 units.
        let pack_single = BuyItem {
            name: "M3x8 SHCS".into(),
            quantity: 4,
            pack_qty: Some(100),
            packs_to_order: Some(1),
            price: Some(ObservedPrice {
                currency: "USD".into(),
                basis: PriceBasis::Pack,
                unit_price: Some(0.10),
                pack_price: Some(10.00),
                pack_qty: Some(100),
                observed_at: None,
                note: None,
            }),
            order_cost: Some(10.00),
            ..Default::default()
        };
        let pack_batch = BuyItem { quantity: 40, ..pack_single.clone() };
        acc.record_pair(&pack_single, &pack_batch, None);

        // Tier-overflow line: priced at N=1 (2.59 EUR), unpriced at N=10 (max qty 9).
        let tier_single = BuyItem {
            name: "Motedis IW-GT2-6-20T-5B-WB".into(),
            quantity: 1,
            price: Some(ObservedPrice { currency: "EUR".into(), basis: PriceBasis::Each, unit_price: Some(2.59), pack_price: None, pack_qty: None, observed_at: None, note: None }),
            order_cost: Some(2.59),
            ..Default::default()
        };
        let tier_batch = BuyItem { name: "Motedis IW-GT2-6-20T-5B-WB".into(), quantity: 10, price: None, order_cost: None, ..Default::default() };
        acc.record_pair(&tier_single, &tier_batch, None);

        let summary = acc.finish();
        assert_eq!(summary.total_cots_savings_usd, 89.99);
        assert!(
            summary.pack_and_moq_savings_usd + summary.price_break_savings_usd + summary.stock_nesting_savings_usd <= summary.total_cots_savings_usd,
            "breakdown must never exceed total savings: {summary:#?}"
        );
        assert_eq!(summary.excluded_tier_overflow_lines, 1);
        assert_eq!(summary.excluded_tier_overflow_names, vec!["Motedis IW-GT2-6-20T-5B-WB".to_owned()]);
    }

    #[test]
    fn saved_stock_cut_instructions_are_per_build() {
        let bar = BuyItem {
            quantity: 1,
            shop_prep: Some("Cut to length: 1 piece (340 = 340.0 mm) from 1 × 380.0 mm bar".into()),
            notes: Some("1 cut piece(s)".into()),
            ..Default::default()
        };
        let report = BomReport { buy_by_vendor: vec![VendorGroup { items: vec![bar], ..Default::default() }], ..Default::default() };
        let scaled = scale_bom_report(&report, 10).unwrap();
        let item = &scaled.buy_by_vendor[0].items[0];
        assert_eq!(item.quantity, 10);
        assert!(item.shop_prep.as_deref().unwrap().starts_with("For each of 10 builds: Cut to length: 1 piece"));
        assert_eq!(item.notes.as_deref(), Some("1 cut piece(s) per build"));
    }

    #[test]
    fn rescaled_json_leaves_held_lines_out_of_the_batch_comparison_like_ink_bom_units() {
        // A held line (unverified substitute) is not something to order, so neither path may
        // count its cost or "savings". The `.ink` path always skipped it; the JSON rescale did not.
        let line = |name: &str, hold: Option<&str>| BuyItem {
            name: name.into(),
            quantity: 4,
            pack_qty: Some(100),
            packs_to_order: Some(1),
            price: Some(ObservedPrice {
                currency: "USD".into(),
                basis: PriceBasis::Pack,
                unit_price: Some(0.10),
                pack_price: Some(10.0),
                pack_qty: Some(100),
                observed_at: None,
                note: None,
            }),
            order_cost: Some(10.0),
            purchase_hold: hold.map(Into::into),
            ..Default::default()
        };
        let report = BomReport {
            batch_units: 1,
            buy_by_vendor: vec![VendorGroup { items: vec![line("M3x8 SHCS", None), line("rated bearing", Some("unverified substitute"))], ..Default::default() }],
            ..Default::default()
        };
        let bs = scale_bom_report(&report, 10).unwrap().summary.batch_scaling.unwrap();
        assert_eq!(bs.single_unit_cots_order_cost_usd, 10.0, "the held line's $10 must stay out: {bs:#?}");
        assert_eq!((bs.batch_cots_order_cost_usd, bs.total_cots_savings_usd, bs.pack_and_moq_savings_usd, bs.packs_saved), (10.0, 90.0, 90.0, 9), "{bs:#?}");
    }

    #[test]
    fn rescaled_json_does_not_call_a_cost_it_cannot_recompute_a_quantity_break_ceiling() {
        // A saved line priced at 1 unit with nothing to recompute from (a hand-set cost with no
        // observed price) carries no tier data, so it must not be reported as exceeding one.
        let quoted = BuyItem { name: "negotiated gearbox".into(), quantity: 2, order_cost: Some(120.0), ..Default::default() };
        let report = BomReport { batch_units: 1, buy_by_vendor: vec![VendorGroup { items: vec![quoted], ..Default::default() }], ..Default::default() };
        let scaled = scale_bom_report(&report, 10).unwrap();
        let bs = scaled.summary.batch_scaling.as_ref().unwrap();
        assert_eq!((bs.excluded_tier_overflow_lines, bs.excluded_tier_overflow_names.len()), (0, 0), "{bs:#?}");
        let readiness = scaled.summary.sourcing_readiness.as_ref().unwrap();
        assert_eq!(readiness.needs_attention.tier_overflow_lines, 0);
        assert!(readiness.needs_attention.items.iter().all(|i| i.issue != "tier_overflow"), "{readiness:#?}");
        let line = &scaled.buy_by_vendor[0].items[0];
        assert_eq!((line.quantity, line.order_cost), (20, None));
        assert!(line.notes.as_deref().is_some_and(|n| n.contains("does not recompute for 10 units")), "{line:#?}");
    }

    #[test]
    fn rescaling_to_an_absurd_unit_count_is_refused_not_overflowed() {
        let line = |name: &str| BuyItem { name: name.into(), quantity: 3, ..Default::default() };
        let report = BomReport { batch_units: 1, buy_by_vendor: vec![VendorGroup { items: vec![line("a"), line("b")], ..Default::default() }], ..Default::default() };
        let err = scale_bom_report(&report, usize::MAX).unwrap_err();
        assert!(err.contains("at most 1000000"), "{err}");
        assert_eq!(scale_bom_report(&report, 1_000_000).unwrap().summary.cots_total_qty, 6_000_000);
    }

    #[test]
    fn scale_bom_report_switches_to_cheaper_same_currency_cross_vendor_pack_at_batch_qty() {
        let item = BuyItem {
            id: "digikey:q8149-nd".into(),
            name: "Qualtek 08149 guard".into(),
            vendor: "DigiKey".into(),
            has_vendor: true,
            sku: Some("Q8149-ND".into()),
            quantity: 2,
            price: Some(ObservedPrice { currency: "USD".into(), basis: PriceBasis::Each, unit_price: Some(1.80), pack_price: None, pack_qty: None, observed_at: None, note: None }),
            extended_cost: Some(3.60),
            order_cost: Some(3.60),
            purchase_url: Some("https://www.digikey.com/p/Q8149-ND".into()),
            alternate_suppliers: vec![
                crate::AlternateSupplier {
                    vendor: "Mouser".into(),
                    sku: Some("562-08149-PK25".into()),
                    url: Some("https://www.mouser.com/p/562-08149".into()),
                    price: Some(ObservedPrice {
                        currency: "USD".into(),
                        basis: PriceBasis::Pack,
                        unit_price: Some(0.88),
                        pack_price: Some(22.00),
                        pack_qty: Some(25),
                        observed_at: None,
                        note: None,
                    }),
                    min_order_qty: None,
                    min_packs: None,
                    order_cost: Some(22.00),
                    price_tiers: Vec::new(),
                    tier_metadata: None,
                    interchangeable: true,
                },
                crate::AlternateSupplier {
                    vendor: "EuroDist".into(),
                    sku: Some("EU-1".into()),
                    url: None,
                    price: Some(ObservedPrice {
                        currency: "EUR".into(),
                        basis: PriceBasis::Each,
                        unit_price: Some(0.10),
                        pack_price: None,
                        pack_qty: None,
                        observed_at: None,
                        note: None,
                    }),
                    min_order_qty: None,
                    min_packs: None,
                    order_cost: Some(0.20),
                    price_tiers: Vec::new(),
                    tier_metadata: None,
                    interchangeable: true,
                },
            ],
            ..Default::default()
        };
        let report = BomReport {
            schema_version: "1.0.0".into(),
            batch_units: 1,
            buy_by_vendor: vec![VendorGroup { vendor: "DigiKey".into(), matched_vendor: true, line_count: 1, total_quantity: 2, items: vec![item], ..Default::default() }],
            ..Default::default()
        };
        let scaled = scale_bom_report(&report, 10).unwrap();
        assert_eq!(scaled.buy_by_vendor.len(), 1);
        assert_eq!(scaled.buy_by_vendor[0].vendor, "Mouser");
        let line = &scaled.buy_by_vendor[0].items[0];
        assert_eq!((line.vendor.as_str(), line.sku.as_deref(), line.quantity, line.packs_to_order, line.order_cost), ("Mouser", Some("562-08149-PK25"), 20, Some(1), Some(22.00)));
        // EuroDist (EUR) was NEVER mixed into USD comparison, and DigiKey was preserved as backup!
        assert!(line.alternate_suppliers.iter().any(|a| a.vendor == "DigiKey" && a.order_cost == Some(36.00)));
        assert!(line.alternate_suppliers.iter().any(|a| a.vendor == "EuroDist" && a.order_cost == Some(2.00)));
        let bs = scaled.summary.batch_scaling.as_ref().unwrap();
        assert_eq!((bs.linear_cots_order_cost_usd, bs.batch_cots_order_cost_usd, bs.total_cots_savings_usd), (36.00, 22.00, 14.00));
    }

    #[test]
    fn scale_bom_report_keeps_the_line_when_a_cheaper_alternate_is_not_stated_interchangeable() {
        // A saved bom.json lists McMaster black-oxide as the buy and a cheaper zinc SKU from
        // another vendor as an alternate. Re-scaling must not turn the order into the zinc part.
        let pack = |price: f64| ObservedPrice {
            currency: "USD".into(),
            basis: PriceBasis::Pack,
            unit_price: None,
            pack_price: Some(price),
            pack_qty: Some(100),
            observed_at: None,
            note: None,
        };
        let item = BuyItem {
            id: "mcmaster-carr:91290a232".into(),
            name: "ISO 4762 M5x16 SHCS".into(),
            vendor: "McMaster-Carr".into(),
            has_vendor: true,
            sku: Some("91290A232".into()),
            quantity: 20,
            pack_qty: Some(100),
            packs_to_order: Some(1),
            price: Some(pack(17.27)),
            order_cost: Some(17.27),
            alternate_suppliers: vec![crate::AlternateSupplier {
                vendor: "Bolt Depot".into(),
                sku: Some("BD-ZN-M5".into()),
                url: Some("https://www.boltdepot.com/m5-zn".into()),
                price: Some(pack(6.10)),
                order_cost: Some(6.10),
                ..Default::default()
            }],
            ..Default::default()
        };
        let report = BomReport {
            schema_version: "1.0.0".into(),
            batch_units: 1,
            buy_by_vendor: vec![VendorGroup { vendor: "McMaster-Carr".into(), matched_vendor: true, line_count: 1, total_quantity: 20, items: vec![item], ..Default::default() }],
            ..Default::default()
        };
        let scaled = scale_bom_report(&report, 10).unwrap();
        let line = &scaled.buy_by_vendor[0].items[0];
        assert_eq!((line.vendor.as_str(), line.sku.as_deref(), line.packs_to_order, line.order_cost), ("McMaster-Carr", Some("91290A232"), Some(2), Some(34.54)));
        assert_eq!(line.alternate_suppliers[0].order_cost, Some(12.20));
    }
}
