use std::collections::HashSet;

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

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CatalogPart {
    pub mpn: Option<String>,
    pub manufacturer: Option<String>,
    pub name: Option<String>,
    pub supplier: Option<String>,
}

impl CatalogPart {
    pub fn of_record(v: &serde_json::Value) -> Option<CatalogPart> {
        let o = v.as_object()?;
        let text = |k: &str| o.get(k).and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let mpn = text("mpn");
        let manufacturer = text("manufacturer");
        let name = text("name");
        let supplier = if mpn.is_some() {
            None
        } else {
            o.get("suppliers").and_then(|s| s.as_array()).and_then(|arr| {
                arr.iter().find_map(|s| {
                    let number = s.get("number").or_else(|| s.get("sku"))?.as_str()?.trim();
                    let who = s.get("supplier").and_then(|w| w.as_str()).map(str::trim).filter(|w| !w.is_empty());
                    (!number.is_empty()).then(|| who.map_or_else(|| number.to_owned(), |w| format!("{w} {number}")))
                })
            })
        };
        let p = CatalogPart { mpn, manufacturer, name, supplier };
        (p.is_bought() || (p.name.is_some() && CATALOG_SCHEMA_KEYS.iter().any(|k| o.contains_key(*k)))).then_some(p)
    }

    fn is_bought(&self) -> bool {
        self.mpn.is_some() || self.manufacturer.is_some() || self.supplier.is_some()
    }

    /// The part a placed body is: its own `spec`, else its body's record, else its file's.
    pub fn of_body(doc: &ink::lang::Doc, body: Option<&ink::lang::Body>, attrs: &[(String, ink::lang::Value)]) -> Option<CatalogPart> {
        if let Some((_, ink::lang::Value::Data(d))) = attrs.iter().find(|(k, _)| k == "spec")
            && let Some(p) = Self::of_record(d.value())
        {
            return Some(p);
        }
        Self::of_record(doc.body_record(body?)?)
    }

    pub fn part_number(&self) -> Option<&str> {
        self.mpn.as_deref().or(self.supplier.as_deref())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Product {
    pub id: String,
    pub placed: Option<String>,
    pub catalog: CatalogPart,
    pub undrawn: Vec<String>,
    /// `placed::Batch::uneven`: how many products its pieces are of is not certain.
    pub uneven: bool,
}

fn bought(v: &serde_json::Value) -> Option<CatalogPart> {
    CatalogPart::of_record(v).filter(CatalogPart::is_bought)
}

fn own_spec(b: &ink::lang::Body) -> Option<CatalogPart> {
    b.attrs.iter().find_map(|(k, v)| match v {
        ink::lang::Value::Data(d) if k == "spec" => bought(d.value()),
        _ => None,
    })
}

use super::placed;
pub(super) use placed::mounts as on_of;

struct DisplayRecords<'a> {
    doc: &'a ink::lang::Doc,
    owners: std::collections::HashMap<CatalogPart, u32>,
}

impl<'a> DisplayRecords<'a> {
    fn new(doc: &'a ink::lang::Doc) -> Self {
        let mut owners = std::collections::HashMap::new();
        let mut seen = HashSet::new();
        for body in &doc.bodies {
            let scope = body.scope();
            if seen.insert(scope.file)
                && let Some(record) = doc.record_of(scope).and_then(bought)
            {
                owners.entry(record).or_insert(scope.file);
            }
        }
        Self { doc, owners }
    }
}

impl placed::Records for DisplayRecords<'_> {
    type Record = CatalogPart;
    type Other = ();

    fn spec(body: &ink::lang::Body) -> Option<CatalogPart> {
        own_spec(body)
    }

    fn same(a: &CatalogPart, b: &CatalogPart) -> bool {
        a == b
    }

    fn assembly(&mut self, a: &ink::lang::Assembly, spec: Option<CatalogPart>) -> Option<CatalogPart> {
        // A cable chain a drive made is one of its link's product.
        let scope = a.chain.as_ref().and_then(|_| self.doc.body(&a.instances.first()?.child)).map_or(a.scope(), ink::lang::Body::scope);
        spec.or_else(|| self.doc.record_of(scope).and_then(bought))
    }

    fn piece(&mut self, it: &ink::lang::Item) -> Result<placed::Piece<CatalogPart>, ()> {
        let body = it.instance.as_ref().and_then(|(n, _)| self.doc.body(n)).ok_or(())?;
        let file = body.scope().file;
        let record = self.doc.record_of(body.scope()).and_then(bought);
        if record.is_none()
            && let Some(spec) = own_spec(body)
            && let Some(owner) = self.owners.get(&spec)
        {
            return Ok(placed::Piece { family: format!("scope:{owner}"), def: placed::definition(body), wrapper: true, record: Some(spec) });
        }
        Ok(placed::Piece { family: format!("scope:{file}"), def: placed::definition(body), wrapper: false, record })
    }
}

/// How the viewer groups a design's items into bought products, from the records the design
/// loaded: `placed::place` with no resolver beyond them. `target`: the assembly opened, if any.
pub fn display_placed(doc: &ink::lang::Doc, items: &[ink::lang::Item], target: Option<&str>) -> placed::Placed<CatalogPart, ()> {
    placed::place(doc, items, target, &mut DisplayRecords::new(doc))
}

/// The product each item belongs to, as the viewer labels it (`Opened::products`); `None`
/// for the design's own pieces. `target`: the assembly opened, if any.
pub fn products(doc: &ink::lang::Doc, items: &[ink::lang::Item], target: Option<&str>) -> Vec<Option<Product>> {
    let mut placed = display_placed(doc, items, target);
    let mut ids = Ids::new(items);
    let mut out = vec![None; items.len()];
    let mut whole = std::collections::HashMap::new();
    // Allocate assembly IDs first, in encounter order, before synthetic piece IDs.
    placed.batches.sort_by_key(|b| (!matches!(b.origin, placed::Origin::Assembly), b.order[0]));
    for batch in placed.batches {
        let uneven = batch.uneven();
        for unit in batch.units {
            let (id, placed) = match &batch.origin {
                placed::Origin::Assembly => (ids.fresh(unit.path.clone()), Some(unit.path)),
                placed::Origin::Body if placed.standalone[unit.members[0]] => continue,
                placed::Origin::Body => (unit.path, None),
                placed::Origin::Parts { parent } => {
                    // Alone, a body the catalog also places by itself is labelled through BodyInfo.
                    if let [k] = unit.members[..]
                        && placed.standalone[k]
                    {
                        continue;
                    }
                    let id = if unit.members.len() == 1 {
                        items[unit.members[0]].label.clone()
                    } else {
                        let parent = if parent.is_empty() && unit.members.iter().all(|&i| placed::parent_of(&items[i].label) == placed::parent_of(&unit.path)) {
                            placed::parent_of(&unit.path)
                        } else {
                            parent
                        };
                        let names = unit.members.iter().map(|&k| escape(placed::relative(parent, &items[k].label))).collect::<Vec<_>>().join(" ");
                        ids.fresh(if parent.is_empty() { format!("product:({names})") } else { format!("product:{parent}/({names})") })
                    };
                    (id, None)
                }
            };
            let product = Product { id, placed, catalog: unit.record, undrawn: Vec::new(), uneven };
            for k in unit.members {
                out[k] = Some(product.clone());
            }
            if let Some(path) = &product.placed {
                whole.insert(path.clone(), product);
            }
        }
    }
    // What is not bought by itself is still a body of the product placed whole with it, as a filter's grille.
    for (k, ()) in placed.unresolved {
        let above = std::iter::successors(Some(placed::parent_of(&items[k].label)), |p| Some(placed::parent_of(p)));
        out[k] = above.take_while(|p| !p.is_empty()).find_map(|p| whole.get(p)).cloned();
    }
    out
}

fn escape(name: &str) -> String {
    let mut s = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(c, '(' | ')' | ' ' | '\\') {
            s.push('\\');
        }
        s.push(c);
    }
    s
}

struct Ids {
    used: HashSet<String>,
}

impl Ids {
    fn new(items: &[ink::lang::Item]) -> Ids {
        let mut used = HashSet::new();
        let mut twice = HashSet::new();
        for it in items {
            if !used.insert(it.label.clone()) {
                twice.insert(it.label.clone());
            }
        }
        for l in twice {
            used.extend((2..=items.len() + 1).map(|n| format!("{l}#{n}")));
        }
        Ids { used }
    }

    fn fresh(&mut self, want: String) -> String {
        let mut id = want.clone();
        let mut n = 2;
        while self.used.contains(&id) {
            id = format!("{want}#{n}");
            n += 1;
        }
        self.used.insert(id.clone());
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_record_says_its_number_maker_and_name() {
        let r = json!({"name": "MR105ZZ deep-groove ball bearing", "manufacturer": "Kitanihon Seiki / EZO", "mpn": "MR105ZZ", "family": "deep-groove-bearing", "geometry": {"bore-diameter": 5}});
        let p = CatalogPart::of_record(&r).unwrap();
        assert_eq!((p.mpn.as_deref(), p.manufacturer.as_deref(), p.supplier.as_deref()), (Some("MR105ZZ"), Some("Kitanihon Seiki / EZO"), None));
        assert_eq!(p.part_number(), Some("MR105ZZ"));
        let mc = json!({
            "name": "McMaster-Carr 2415T21 ball transfer unit",
            "suppliers": [{"supplier": "NoNum"}, {"supplier": "McMaster-Carr", "number": "2415T21"}, {"supplier": "X", "number": "9"}]
        });
        let p = CatalogPart::of_record(&mc).unwrap();
        assert_eq!((p.mpn.as_deref(), p.supplier.as_deref(), p.part_number()), (None, Some("McMaster-Carr 2415T21"), Some("McMaster-Carr 2415T21")));
        let iso = CatalogPart::of_record(&json!({"name": "ISO 4762 M3×8 socket head cap screw", "family": "iso4762", "mass-g": 0.9})).unwrap();
        assert_eq!((iso.name.as_deref(), iso.part_number()), (Some("ISO 4762 M3×8 socket head cap screw"), None));
    }

    #[test]
    fn data_that_names_no_part_is_none() {
        for v in [
            json!([1, 2]),
            json!("MR105ZZ"),
            json!({}),
            json!({"name": "my config"}),
            json!({"name": "robot settings", "speed": 5}),
            json!({"geometry": {"mpn": "X"}}),
            json!({"mpn": 42, "name": "  "}),
            json!({"suppliers": [{"supplier": "McMaster-Carr"}]}),
        ] {
            assert_eq!(CatalogPart::of_record(&v), None, "{v}");
        }
    }
}

/// A product's pieces in two places, two screws, two boards and a body of the design's own
/// (tests/ink/products/purchase.ink): as the BOM, the viewer groups them before it labels any.
#[test]
fn purchase_fixture_occurrences() {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/products/purchase.ink");
    let mut doc = ink::load_file(&file).unwrap();
    let items = doc.default_items().unwrap();
    let placed = display_placed(&doc, &items, Some("root"));
    let labels = |ks: &[usize]| ks.iter().map(|&k| items[k].label.as_str()).collect::<Vec<_>>();
    let mut units: Vec<_> = placed.batches.iter().flat_map(|b| &b.units).map(|u| labels(&u.members)).collect();
    units.sort();
    assert_eq!(units, [vec!["root/base/motor-case", "root/tilt/motor-rotor"], vec!["root/bolt-a"], vec!["root/bolt-b"]]);
    assert_eq!(labels(&placed.boards), ["root/left", "root/right"]);
    let mut unresolved: Vec<_> = placed.unresolved.iter().map(|(k, ())| items[*k].label.as_str()).collect();
    unresolved.sort();
    assert_eq!(unresolved, ["root/left", "root/right", "root/unknown"], "the boards and the design's own: no record");
}

/// Opening a transmission's cover alone (tests/ink/products/BOX-1.ink) shows the cover: not the
/// whole transmission its file's root assembly buys.
#[test]
fn selecting_a_cover_does_not_place_the_default_transmission() {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/products/BOX-1.ink");
    let mut doc = ink::load_file(&file).unwrap();
    let (items, what) = super::items_for(&mut doc, Some("cover")).unwrap();
    assert_eq!(what, "body cover");
    let placed = display_placed(&doc, &items, None);
    assert_eq!(placed.batches.len(), 1);
    assert!(!matches!(placed.batches[0].origin, placed::Origin::Assembly));
    assert_eq!(placed.batches[0].units[0].path, "cover");
}
