//! Per-part view state (selection, colours, ghosting) mapped onto the viewport's instance ids.

use std::collections::HashMap;

use ink_viewport::{CameraPose, InstanceMode};

/// The camera turned the same way, aimed at the middle of the box and far enough to see all of it.
pub(super) fn framing(eye: CameraPose, lo: [f32; 3], hi: [f32; 3]) -> CameraPose {
    let target: [f64; 3] = std::array::from_fn(|k| 0.5 * (lo[k] as f64 + hi[k] as f64));
    let radius = (0..3).map(|k| (hi[k] - lo[k]) as f64).map(|d| d * d).sum::<f64>().sqrt().max(2.0) * 0.5;
    let half = (eye.fov.clamp(1.0, 170.0) * 0.5).to_radians();
    CameraPose { target, distance: radius / half.sin(), ..eye }
}

pub(super) fn selected_instance_ids(selected: &[String], parts: &[String], instances: &[u32]) -> Vec<u32> {
    parts.iter().zip(instances).filter_map(|(part, &inst)| selected.contains(part).then_some(inst)).collect()
}

/// A table indexed by instance id, `default` where no value lands.
fn by_instance<T: Copy>(instances: &[u32], default: T, values: impl IntoIterator<Item = (u32, T)>) -> Vec<T> {
    let Some(&max_inst) = instances.iter().max() else { return Vec::new() };
    let mut out = vec![default; max_inst as usize + 1];
    for (inst, v) in values {
        out[inst as usize] = v;
    }
    out
}

pub(super) fn build_instance_modes(modes: &[InstanceMode], instances: &[u32], default: InstanceMode) -> Vec<InstanceMode> {
    if modes.is_empty() {
        return Vec::new();
    }
    by_instance(instances, default, instances.iter().copied().zip(modes.iter().copied()))
}

pub(super) fn build_instance_colors(overrides: &[(String, [f32; 3])], parts: &[String], instances: &[u32]) -> Vec<Option<[f32; 3]>> {
    if overrides.is_empty() {
        return Vec::new();
    }
    let map: HashMap<&str, [f32; 3]> = overrides.iter().map(|(id, rgb)| (id.as_str(), *rgb)).collect();
    let hits: Vec<(u32, Option<[f32; 3]>)> = parts.iter().zip(instances).filter_map(|(part, &inst)| map.get(part.as_str()).map(|&rgb| (inst, Some(rgb)))).collect();
    if hits.is_empty() {
        return Vec::new();
    }
    by_instance(instances, None, hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing_looks_the_same_way_at_the_middle_of_the_box() {
        let eye = CameraPose { target: [0.0; 3], yaw: 30.0, pitch: 20.0, distance: 9.0, fov: 60.0 };
        let f = framing(eye, [0.0, 0.0, 0.0], [30.0, 40.0, 0.0]);
        assert_eq!((f.target, f.yaw, f.pitch, f.fov), ([15.0, 20.0, 0.0], 30.0, 20.0, 60.0));
        assert!((f.distance - 50.0).abs() < 1e-9, "{}", f.distance);
    }

    #[test]
    fn selected_instance_ids_maps_disambiguated_part_ids_to_viewport_instances() {
        let parts = vec!["root/xy/beam".into(), "root/xy/beam#2".into(), "root/xy/plate".into()];
        let instances = vec![10, 20, 30];
        let ids = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        assert_eq!(selected_instance_ids(&[], &parts, &instances), Vec::<u32>::new());
        assert_eq!(selected_instance_ids(&ids(&["root/xy/beam#2"]), &parts, &instances), vec![20]);
        assert_eq!(selected_instance_ids(&ids(&["root/xy/missing"]), &parts, &instances), Vec::<u32>::new());
        assert_eq!(selected_instance_ids(&ids(&["root/xy/plate", "root/xy/beam"]), &parts, &instances), vec![10, 30], "a product's bodies, in the model's order");
    }

    #[test]
    fn build_instance_colors_maps_disambiguated_ids_and_clears_when_empty() {
        let parts = vec!["root/xy/beam".into(), "root/xy/beam#2".into(), "root/xy/plate".into()];
        let instances = vec![1, 4, 2];
        assert!(build_instance_colors(&[], &parts, &instances).is_empty());
        assert!(build_instance_colors(&[("root/xy/missing".into(), [1.0, 0.0, 0.0])], &parts, &instances).is_empty());
        let colors = build_instance_colors(&[("root/xy/beam#2".into(), [0.9, 0.2, 0.1]), ("root/xy/plate".into(), [0.1, 0.8, 0.3])], &parts, &instances);
        assert_eq!(colors, vec![None, None, Some([0.1, 0.8, 0.3]), None, Some([0.9, 0.2, 0.1])]);
    }

    #[test]
    fn build_instance_modes_maps_by_viewport_instance_id() {
        let modes = [InstanceMode::Solid, InstanceMode::Ghost, InstanceMode::Hidden];
        let instances = [3, 0, 2];
        assert!(build_instance_modes(&[], &instances, InstanceMode::Ghost).is_empty());
        assert!(build_instance_modes(&modes, &[], InstanceMode::Ghost).is_empty());
        assert_eq!(build_instance_modes(&modes, &instances, InstanceMode::Ghost), vec![InstanceMode::Ghost, InstanceMode::Ghost, InstanceMode::Hidden, InstanceMode::Solid],);
    }
}
