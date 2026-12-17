use ink_io::gltf::{GlbNode, GlbScene, Shape, glb, motion_times};
use serde_json::Value;

#[test]
fn brief_lift_in_binary_animation() {
    for peak in [37.5, 37.5625, 37.625] {
        let frames = (0..=1200).map(|k| k as f64 / 8.).collect();
        let times = motion_times(frames, &[peak - 0.06, peak, peak + 0.06]);
        let motion = times
            .iter()
            .map(|&t| {
                let r = (1. - (t - peak).abs() / 0.06).max(0.);
                ([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], [10. + t, 20., 3. * r * r * (3. - 2. * r)])
            })
            .collect();
        let node = GlbNode { name: "pen", shape: Shape::Empty, place: None, motion: Some(motion), extras: String::new() };
        let bytes = glb(&GlbScene { meshes: vec![], nodes: vec![node], times, flip_times: vec![], extras: String::new() });
        let end = 20 + u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let json: Value = serde_json::from_slice(&bytes[20..end]).unwrap();
        let sampler = &json["animations"][0]["samplers"][0];
        let track = |key: &str| {
            let accessor = &json["accessors"][sampler[key].as_u64().unwrap() as usize];
            let view = &json["bufferViews"][accessor["bufferView"].as_u64().unwrap() as usize];
            let start = end + 8 + view["byteOffset"].as_u64().unwrap() as usize;
            let size = view["byteLength"].as_u64().unwrap() as usize;
            bytes[start..start + size].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<_>>()
        };
        let (t, xyz) = (track("input"), track("output"));
        assert!(t.windows(2).all(|p| p[0] < p[1]));
        assert!(t.len() <= 1234);
        assert_eq!(xyz.len(), 3 * t.len());
        let k = t.iter().position(|&t| t == peak as f32).unwrap();
        assert_eq!(xyz[3 * k + 2], 3.);
        eprintln!("GLB peak {peak}: {} mm in {} frames", xyz[3 * k + 2], t.len());
    }
}

#[test]
fn motion_keys_preserve_endpoints_and_refine_partial_windows() {
    let times = motion_times(vec![0., 0.125, 0.25], &[0.06, 0.249999999]);
    assert_eq!(times.last(), Some(&0.25));
    assert!(times.contains(&0.03));
    assert!(times.windows(2).all(|t| (t[0] as f32) < t[1] as f32));
}
