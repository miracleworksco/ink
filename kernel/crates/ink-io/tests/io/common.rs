use ink_core::V3;

fn attr<'a>(tag: &'a str, name: &str) -> &'a str {
    let from = tag.find(&format!("{name}=\"")).unwrap_or_else(|| panic!("no {name} in {tag}")) + name.len() + 2;
    &tag[from..from + tag[from..].find('"').unwrap()]
}

fn tags<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    xml.split(&format!("<{name} ")).skip(1).map(|t| &t[..t.find("/>").unwrap()]).collect()
}

/// A 3MF's model: its vertices, and each triangle's vertices and corner colours.
pub fn three_mf(bytes: &[u8]) -> (Vec<V3>, Vec<[u32; 3]>, Vec<[String; 3]>) {
    let u = |at: usize, n: usize| bytes[at..at + n].iter().rev().fold(0usize, |v, &b| v << 8 | b as usize);
    let mut at = 0;
    let model = loop {
        assert_eq!(u(at, 4), 0x0403_4b50, "a zip entry at {at}");
        let (packed, name) = (u(at + 18, 4), u(at + 26, 2));
        let data = at + 30 + name + u(at + 28, 2);
        if &bytes[at + 30..at + 30 + name] == b"3D/3dmodel.model" {
            break String::from_utf8(miniz_oxide::inflate::decompress_to_vec(&bytes[data..data + packed]).unwrap()).unwrap();
        }
        at = data + packed;
    };
    let verts = tags(&model, "vertex").iter().map(|t| ["x", "y", "z"].map(|k| attr(t, k).parse().unwrap())).collect();
    let colors: Vec<&str> = tags(&model, "m:color").iter().map(|t| attr(t, "color")).collect();
    let tris: Vec<&str> = tags(&model, "triangle");
    let corners = tris.iter().map(|t| ["v1", "v2", "v3"].map(|k| attr(t, k).parse().unwrap())).collect();
    let paints = tris.iter().map(|t| ["p1", "p2", "p3"].map(|k| colors[attr(t, k).parse::<usize>().unwrap()].to_string())).collect();
    (verts, corners, paints)
}
