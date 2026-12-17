//! Adapter for catalog packages predating --fields. Newer packages own projection and errors.
use serde_json::{Value as J, json};

pub fn info(argv: &[String], compact: bool, stop: &(dyn Fn() -> bool + Sync)) -> (String, bool) {
    let Some(first) = argv.iter().position(|v| v == "--").map(|i| i + 2) else { return crate::printed(argv, stop) };
    // In older catalogs a malformed path turns the entire lookup into a keyword search.
    let mut errors = Vec::new();
    let mut batch = argv[..first].to_vec();
    for path in &argv[first..] {
        if path.starts_with("parts/") && path.ends_with(".ink") {
            batch.push(path.clone());
        } else {
            errors.push(json!({"path":path,"code":"part_not_found","message":"Expected an import path from search."}));
        }
    }
    if batch.len() == first {
        return (json!({"ok":true,"parts":[],"errors":errors}).to_string(), true);
    }
    let (text, ok) = crate::printed(&batch, stop);
    let Ok(mut answer) = serde_json::from_str::<J>(&text) else { return (text, ok) };
    if !ok {
        // The old package fails a whole batch on a missing path. Only retry a failed batch.
        let mut parts = vec![];
        for path in &batch[first..] {
            if stop() {
                return (text, false);
            }
            let mut single = argv[..first].to_vec();
            single.push(path.clone());
            let (row, found) = crate::printed(&single, stop);
            let Ok(mut row) = serde_json::from_str::<J>(&row) else { return (text, false) };
            if found && let Some(rows) = row["parts"].as_array_mut() {
                parts.append(rows);
            } else {
                errors.push(json!({"path":path,"code":"part_not_found","message":row["error"]["message"],"suggestion":row["error"]["hint"]}));
            }
        }
        answer = json!({"ok":true,"parts":parts});
    }
    if compact && let Some(parts) = answer["parts"].as_array_mut() {
        project(parts);
    }
    answer["errors"] = J::Array(errors);
    (answer.to_string(), true)
}

fn project(parts: &mut [J]) {
    for row in parts.iter_mut().filter_map(J::as_object_mut) {
        if let Some(suppliers) = row.get_mut("suppliers").and_then(J::as_array_mut) {
            for supplier in suppliers.iter_mut().filter_map(J::as_object_mut) {
                supplier.remove("sources");
            }
        }
        row.retain(|k, _| matches!(k.as_str(), "import" | "name" | "params" | "frame-of-reference" | "bodies" | "assemblies" | "fields" | "trust" | "suppliers" | "rated"));
        if let Some(trust) = row.get_mut("trust").and_then(J::as_object_mut) {
            trust.retain(|k, _| k == "score");
        }
    }
}

#[test]
fn compact_info_keeps_model_defaults_and_supplier_overrides() {
    let params = json!({"length":100,"tap-start":0,"tap-end":0});
    let mut parts = [json!({"params":params,"suppliers":[{"params":{"length":200},"sources":["page"]}],"sources":["page"]})];
    project(&mut parts);
    assert_eq!(parts[0], json!({"params":params,"suppliers":[{"params":{"length":200}}]}));
}
