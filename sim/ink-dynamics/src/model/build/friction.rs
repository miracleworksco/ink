//! Whose friction an effort leaves out: of the joints that turn or slide as its own coordinates move, and of the cable chains that bend.

use super::super::{Model, Rubs};
use super::AlongCache;
use ink_lang::Value;

pub(super) fn rubs(doc: &ink_lang::Doc, items: &[ink_lang::Item], joints: &[(String, ink_lang::Joint)], env: &AlongCache, model: &Model) -> Vec<Rubs> {
    let all = 0..env.eps.len();
    let paths: Vec<String> = joints.iter().map(|j| j.0.clone()).collect();
    let (mut fed, _) = super::wires::fed(doc, joints, &super::paths::carried(items, &paths).0, env, model);
    let mut with = |own: Vec<usize>| -> Vec<usize> {
        let roots: Vec<usize> = own.into_iter().map(|k| fed.find(k)).collect();
        all.clone().filter(|&k| roots.contains(&fed.find(k))).collect()
    };
    // A motor its maker rates is rated at its shaft, past its own bearings.
    let rated = |path: &str| model.actuators.iter().any(|a| a.path == path) && items.iter().any(|it| it.label == path && it.attrs.iter().any(|(k, _)| k == "ratings"));
    let mut out: Vec<Rubs> = Vec::new();
    for (path, j) in joints {
        let coords = env.along_of(doc, j.drive);
        if !coords.is_empty() && !rated(path) {
            out.push(Rubs { what: path.clone(), coords: with(coords) });
        }
    }
    for it in items {
        let link = it.attrs.iter().any(|(k, v)| matches!(v, Value::Data(d) if k == "drive" && d.value()["member"] == "cable-chain"));
        let (true, Some((chain, _)), Some((_, at))) = (link, it.label.rsplit_once('/'), &it.instance) else { continue };
        let coords = env.along_all(doc, &at.t);
        let what = format!("the cable chain {chain}");
        match out.last_mut().filter(|r| r.what == what) {
            Some(r) => {
                let more = with(coords);
                r.coords.extend(more);
            }
            None => out.push(Rubs { what, coords: with(coords) }),
        }
    }
    out.retain(|r| !r.coords.is_empty());
    out
}
