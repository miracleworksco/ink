use super::bounds::{Found, bounds_cells, extent_now, material_parts};
use super::clearance::{best, clearance_now, min_distance_now};
use super::empty::{Empty, Kept, empty_now, lattice, reach, seams, shares_of};
use super::proof::WORK;
use super::ray::segment_box;
use super::*;
use crate::octree::{Cell, Local, try_root_for};
use crate::search;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_point, span_mid};
use ink_core::graph::{BinOp, Graph, NodeId, UnOp, Var};
use ink_core::interval::I;
use ink_core::tape::{BOTH, Tape};
use std::sync::Arc;

/// g, cut to z0 <= z <= z1 when `solid`.
fn extrude(b: &mut crate::test_fields::B, g: NodeId, (z0, z1): (f64, f64), solid: bool) -> NodeId {
    match solid {
        true => {
            let z = b.v(Var::Z);
            let s = b.slab(z, 0.5 * (z0 + z1), 0.5 * (z1 - z0));
            b.bin(BinOp::Emax, g, s)
        }
        false => g,
    }
}

mod clearances;
mod emptiness;
mod extents;
mod probe;
