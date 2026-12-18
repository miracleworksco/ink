//! How masses, densities, materials, frames and catalog parts are said.

use super::CatalogPart;

fn format_density_number(d: f64) -> String {
    if d == 0.0 {
        return "0".to_owned();
    }
    let sci = format!("{d:.11e}");
    let Some((mantissa, exp_str)) = sci.split_once('e') else {
        return sci;
    };
    let trimmed = mantissa.trim_end_matches('0').trim_end_matches('.');
    let Ok(exp) = exp_str.parse::<i32>() else {
        return sci;
    };
    if (-3..9).contains(&exp) {
        let digits: String = trimmed.chars().filter(|&c| c != '.').collect();
        if exp < 0 {
            let zeros = (-exp - 1) as usize;
            format!("0.{}{digits}", "0".repeat(zeros))
        } else {
            let int_digits = (exp + 1) as usize;
            if int_digits >= digits.len() { format!("{digits}{}", "0".repeat(int_digits - digits.len())) } else { format!("{}.{}", &digits[..int_digits], &digits[int_digits..]) }
        }
    } else {
        format!("{trimmed}e{exp}")
    }
}

pub fn format_mass(g: f64) -> Option<String> {
    if !g.is_finite() || g < 0.0 {
        return None;
    }
    let three = |v: f64, unit: &str| match v {
        v if v >= 99.95 => format!("{v:.0} {unit}"),
        v if v >= 9.995 => format!("{v:.1} {unit}"),
        v if v >= 0.9995 => format!("{v:.2} {unit}"),
        v => format!("{v:.3} {unit}"),
    };
    Some(match g {
        0.0 => "0 g".into(),
        g if g < 0.01 => "< 0.01 g".into(),
        g if g < 0.09995 => format!("{g:.4} g"),
        g if g < 999.5 => three(g, "g"),
        g => three(g / 1000.0, "kg"),
    })
}

pub fn format_density_meta(density_kg_m3: Option<f64>) -> Option<String> {
    density_kg_m3.filter(|d| d.is_finite() && *d >= 0.0).map(|d| format!("{} kg/m³", format_density_number(d)))
}

pub fn format_material_meta(material: Option<&str>, density_kg_m3: Option<f64>) -> Option<String> {
    let mat = material.map(str::trim).filter(|s| !s.is_empty());
    let dens = format_density_meta(density_kg_m3);
    match (mat, dens) {
        (Some(m), Some(d)) => Some(format!("{m} · {d}")),
        (Some(m), None) => Some(m.to_owned()),
        (None, Some(d)) => Some(d),
        (None, None) => None,
    }
}

pub(crate) fn same_density(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) if x.is_finite() && y.is_finite() && x >= 0.0 && y >= 0.0 => format_density_number(x) == format_density_number(y),
        _ => false,
    }
}

pub fn summarize_frames(frames: &[String], most: usize) -> String {
    let mut runs: Vec<(&str, Vec<(&str, u64)>)> = Vec::new();
    for f in frames {
        let stem = f.trim_end_matches(|c: char| c.is_ascii_digit());
        let suffix = &f[stem.len()..];
        let parsed = (!suffix.is_empty() && !stem.is_empty()).then(|| suffix.parse::<u64>().ok().map(|n| (suffix, n))).flatten();
        let (key, item) = match parsed {
            Some(it) => (stem, Some(it)),
            None => (f.as_str(), None),
        };
        match runs.iter_mut().find(|(k, ns)| *k == key && item.is_some() && !ns.is_empty()) {
            Some((_, ns)) => ns.extend(item),
            None => runs.push((key, item.into_iter().collect())),
        }
    }
    let said: Vec<String> = runs
        .iter()
        .map(|(k, ns)| match ns.as_slice() {
            [] => k.to_string(),
            ns if ns.len() < 3 => ns.iter().map(|(raw, _)| format!("{k}{raw}")).collect::<Vec<_>>().join(", "),
            ns => {
                let mut sorted: Vec<(&str, u64)> = ns.to_vec();
                sorted.sort_unstable_by_key(|&(_, n)| n);
                let distinct = sorted.windows(2).all(|w| w[0].1 != w[1].1);
                let (lo_raw, lo) = sorted[0];
                let (hi_raw, hi) = *sorted.last().unwrap();
                let contiguous = distinct && hi.checked_sub(lo).and_then(|d| d.checked_add(1)) == Some(ns.len() as u64);
                let any_leading_zero = sorted.iter().any(|(raw, _)| raw.len() > 1 && raw.starts_with('0'));
                let same_width = !any_leading_zero || sorted.iter().all(|(raw, _)| raw.len() == lo_raw.len());
                if contiguous && same_width { format!("{k}{lo_raw}…{hi_raw}") } else { format!("{k}* ×{}", ns.len()) }
            }
        })
        .collect();
    if said.len() > most.max(1) { format!("{}, +{} more", said[..most.max(1)].join(", "), said.len() - most.max(1)) } else { said.join(", ") }
}

pub fn catalog_label(c: &CatalogPart) -> Option<String> {
    match (c.part_number(), c.manufacturer.as_deref().filter(|_| c.mpn.is_some())) {
        (Some(n), Some(m)) => Some(format!("{n} · {m}")),
        (Some(n), None) => Some(n.to_owned()),
        (None, _) => None,
    }
}
