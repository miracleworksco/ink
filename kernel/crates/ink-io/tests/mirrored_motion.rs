use ink_io::gltf::{GlbMesh, GlbNode, GlbScene, Shape, glb};
use ink_kernel::mesh::Mesh;
use serde_json::Value;

#[test]
fn reflected_only_instances_need_one_mesh_and_no_negative_scale() {
    let mesh = Mesh { verts: vec![[1., 0., 0.], [2., 0., 0.], [1., 1., 0.]], tris: vec![[0, 1, 2]] };
    let part = GlbMesh { name: "part", mesh: &mesh, colors: &[], normals: &[], looks: &[], paint: &[] };
    let node = |name, y| {
        let r = [[1., 0., 0.], [0., -1., 0.], [0., 0., 1.]];
        let motion = Some(vec![(r, [0., y, 0.]), (r, [1., y, 0.])]);
        GlbNode { name, shape: Shape::Mesh(0), place: None, motion, extras: String::new() }
    };
    let bytes = glb(&GlbScene { meshes: vec![part], nodes: vec![node("a", 0.), node("b", 2.)], times: vec![0., 1.], flip_times: vec![], extras: String::new() });
    let end = 20 + u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let json: Value = serde_json::from_slice(&bytes[20..end]).unwrap();
    assert_eq!(json["meshes"].as_array().unwrap().len(), 1);
    let pos = json["meshes"][0]["primitives"][0]["attributes"]["POSITION"].as_u64().unwrap() as usize;
    assert_eq!(json["accessors"][pos]["max"][0].as_f64(), Some(-1.));
    for i in [1, 2] {
        let node = &json["nodes"][i];
        assert_eq!(node["mesh"], 0);
        assert!(node["scale"].is_null());
        // A Y reflection is a local X reflection followed by a half turn about Z.
        assert_eq!(node["rotation"][2].as_f64().unwrap().abs(), 1.);
    }
}
