use super::*;
use crate::Face;

/// A population array's accesses go to its place in its set's
/// buffers, its index whole; other names are left.
#[test]
fn populations_are_read_where_they_lie() {
    let k = Packing { n: 10, per: 5 };
    let src = "f3 = a3[ix(xm, y, z)] + a12[id] * fa3[id]; b0[id] = a7[i[a1[id]]];";
    assert_eq!(
        pack(&pack(src, "a", k), "b", k),
        "f3 = a_0[u.offs[0].w + (ix(xm, y, z))] + a_2[u.offs[0].z + (id)] * fa3[id]; b_0[id] = a_1[u.offs[0].z + (i[a_0[u.offs[0].y + (id)]])];"
    );
}

/// Every code the geometry gives a box link has its case in the step:
/// a code with none would leave the pulled (wrapped) population.
#[test]
fn every_box_code_is_handled() {
    let faces = [[Face::Moving([0.0; 3]), Face::Wall], [Face::Slip; 2], [Face::Moving([0.0, 0.0, 0.0]), Face::Periodic]];
    let g = Grid {
        forced: false,
        codes: Link::box_codes(faces),
        moving: [false; 6],
        rec_chunk: 16,
        chunks: 2,
        sources: false,
        gain: false,
        held: false,
        layer: false,
        wall_moving: false,
        classes: vec![Class::ALL],
        sets: Packing { n: 64, per: 5 },
    };
    let src = step(&g, Part::Records).src;
    for l in Link::box_codes(faces) {
        assert!(src.contains(&format!("q == {}", lit(l.code() as f64))), "no case for {l:?}");
    }
    assert!(Link::box_codes(faces).contains(&Link::Face(0)) && Link::box_codes(faces).contains(&Link::Face(4)));
}

/// What a port's link adds to what left is the equilibrium's
/// difference between the link's two directions, to its last digit.
#[test]
fn a_port_link_returns_the_equilibriums_difference() {
    let u = [0.07, -0.03, 0.05];
    let f = crate::d3q27::equilibrium(0.0, u);
    for j in 1..Q {
        let p = reflected(j);
        let got: f64 = p.0.iter().map(|(e, c)| c * (0..3).map(|a| u[a].powi(e[a] as i32)).product::<f64>()).sum();
        let want = f[j] - f[opp(j)];
        assert!((got - want).abs() < 1e-15, "direction {j}: {got} against {want}");
        let p = equilibrium_poly(j);
        let got: f64 = p.0.iter().map(|(e, c)| c * (0..3).map(|a| u[a].powi(e[a] as i32)).product::<f64>()).sum();
        assert!((got - f[j]).abs() < 1e-15, "equilibrium {j}: {got} against {}", f[j]);
    }
}
