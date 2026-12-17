//! The D3Q27 lattice: 27 velocities, every c in {-1, 0, 1}^3, the rest one
//! first, then opposite pairs (2k - 1, 2k): the axes, the face diagonals,
//! the corners.
//!
//! Why 27 and not 19: D3Q27 holds every moment c_x^a c_y^b c_z^c with no
//! exponent past 2, a product of three one-dimensional lattices, so its
//! central moments (about the flow's velocity) are as many as its raw ones
//! and the collision can relax them in the moving fluid's own frame
//! (`shader::collide`). D3Q19 lacks the moments that takes: a uniform
//! stream near tau 1/2 is linearly unstable on it under every collision
//! tried (ink's projected one, recursive regularization, central moments;
//! growth 2e-4 to 6e-3 per step at lattice speed 0.05), and its turbulence is not rotationally
//! invariant (White and Chong 2011; Kang and Hassan 2013). On D3Q27 the
//! cumulant collision is linearly stable at nu 1e-6 for any stream
//! direction up to lattice speed 0.1 (von Neumann analysis).

pub const Q: usize = 27;

pub const C: [[i32; 3]; Q] = [
    [0, 0, 0],
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
    [1, 1, 0],
    [-1, -1, 0],
    [1, -1, 0],
    [-1, 1, 0],
    [1, 0, 1],
    [-1, 0, -1],
    [1, 0, -1],
    [-1, 0, 1],
    [0, 1, 1],
    [0, -1, -1],
    [0, 1, -1],
    [0, -1, 1],
    [1, 1, 1],
    [-1, -1, -1],
    [1, 1, -1],
    [-1, -1, 1],
    [1, -1, 1],
    [-1, 1, -1],
    [-1, 1, 1],
    [1, -1, -1],
];

/// The one-dimensional weight of a component: 2/3 at 0, 1/6 at +-1.
pub fn w1(c: i32) -> f64 {
    if c == 0 { 2.0 / 3.0 } else { 1.0 / 6.0 }
}

/// The weights, the product of their components' (8/27 at rest, 2/27 along
/// the axes, 1/54 on the face diagonals, 1/216 at the corners).
pub fn w(i: usize) -> f64 {
    C[i].iter().map(|&c| w1(c)).product()
}

/// The direction opposite `i`.
pub fn opp(i: usize) -> usize {
    match i {
        0 => 0,
        _ if i % 2 == 1 => i + 1,
        _ => i - 1,
    }
}

/// The direction with velocity `c`.
pub fn dir(c: [i32; 3]) -> usize {
    C.iter().position(|d| *d == c).expect("a D3Q27 velocity")
}

/// The one-dimensional factor of the equilibrium for component c at
/// velocity u (c_s^2 = 1/3): 2/3 - u^2 at 0, (1/3 + u^2 +- u) / 2 at +-1.
pub fn phi(c: i32, u: f64) -> f64 {
    match c {
        0 => 2.0 / 3.0 - u * u,
        _ => 0.5 * (1.0 / 3.0 + u * u + c as f64 * u),
    }
}

/// Populations at equilibrium for density 1 + `drho` and velocity `u`
/// (lattice units), shifted by the rest weights: f_i - w_i, as stored
/// (keeping fp32 precision for the small deviations from rest). The
/// product form rho phi(c_x, u_x) phi(c_y, u_y) phi(c_z, u_z): the
/// Maxwellian's in every one of the lattice's 27 moments (the collision's
/// after relaxing every cumulant past the second, at rest in the stress).
pub fn equilibrium(drho: f64, u: [f64; 3]) -> [f64; Q] {
    std::array::from_fn(|i| {
        let e: f64 = (0..3).map(|a| phi(C[i][a], u[a])).product();
        (1.0 + drho) * (e - w(i)) + drho * w(i)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lattice_is_symmetric_and_isotropic() {
        for i in 0..Q {
            assert_eq!(C[opp(i)], C[i].map(|c| -c));
            assert_eq!(opp(opp(i)), i);
            assert_eq!(dir(C[i]), i);
        }
        let s: f64 = (0..Q).map(w).sum();
        assert!((s - 1.0).abs() < 1e-15);
        // second moment: sum w c_a c_b = delta_ab / 3; fourth: sum w c_x^2 c_y^2 = 1/9
        for a in 0..3 {
            for b in 0..3 {
                let m: f64 = C.iter().enumerate().map(|(i, c)| w(i) * (c[a] * c[b]) as f64).sum();
                assert!((m - if a == b { 1.0 / 3.0 } else { 0.0 }).abs() < 1e-15);
            }
        }
        let m4: f64 = C.iter().enumerate().map(|(i, c)| w(i) * (c[0] * c[0] * c[1] * c[1]) as f64).sum();
        assert!((m4 - 1.0 / 9.0).abs() < 1e-15);
    }

    /// The equilibrium has the Maxwellian's moments, all 27 (exponents up
    /// to 2 per axis), conserves density and momentum, and is exactly the
    /// rest weights at rest.
    #[test]
    fn the_equilibrium_is_the_maxwellians_in_every_moment() {
        let (drho, u) = (0.02, [0.1, -0.04, 0.03]);
        let f = equilibrium(drho, u);
        for e in (0..27).map(|k| [k % 3, (k / 3) % 3, k / 9]) {
            let m: f64 = (0..Q).map(|i| (f[i] + w(i)) * (0..3).map(|a| C[i][a].pow(e[a])).product::<i32>() as f64).sum();
            let max: f64 = (1.0 + drho) * (0..3).map(|a| [1.0, u[a], 1.0 / 3.0 + u[a] * u[a]][e[a] as usize]).product::<f64>();
            assert!((m - max).abs() < 1e-14, "moment {e:?}: {m} against {max}");
        }
        assert!(equilibrium(0.0, [0.0; 3]).iter().all(|v| v.abs() < 1e-17));
    }
}
