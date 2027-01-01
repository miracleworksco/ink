//! Bambu jobs number only the tools in use, starting at zero.

use crate::{Result, SlicerError};

/// Rewrite each component to its job tool and return the original tray for
/// each tool. Preserve region order, component order, and blend percentages.
pub fn assign_palette_tools(recipes: &mut [Vec<(usize, u8)>]) -> Result<Vec<usize>> {
    let mut trays: Vec<_> = recipes.iter().flatten().map(|&(slot, _)| slot).collect();
    trays.sort_unstable();
    trays.dedup();
    if trays.is_empty() || trays.iter().any(|&slot| slot >= 5) {
        return Err(SlicerError::InvalidConfig(
            "expected Palette spool indices in 0..=4".into(),
        ));
    }
    for (slot, _) in recipes.iter_mut().flatten() {
        *slot = trays.binary_search(slot).expect("collected every slot");
    }
    Ok(trays)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_recipes_preserve_physical_spools_and_blend_order() {
        let mut recipes = vec![vec![(2, 70), (1, 30)], vec![(1, 100)], vec![(4, 100)]];
        let original = recipes.clone();
        let trays = assign_palette_tools(&mut recipes).unwrap();
        assert_eq!(trays, [1, 2, 4]);
        assert_eq!(recipes[0], [(1, 70), (0, 30)]);
        for (slot, _) in recipes.iter_mut().flatten() {
            *slot = trays[*slot];
        }
        assert_eq!(recipes, original);
        assert!(assign_palette_tools(&mut [vec![(5, 100)]]).is_err());
    }
}
