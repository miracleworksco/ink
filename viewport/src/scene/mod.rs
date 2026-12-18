mod blob;
mod body;
mod build;
mod ops;
mod pack;
mod patch;
#[cfg(test)]
mod tests;
mod tlas;

pub use body::build_body;
pub use ops::{build_ops_reg64, rewrite_ops_blob_reg64};

use bytemuck::{Pod, Zeroable};
use std::collections::HashMap;

pub const NODE: u32 = 0x8000_0000;
pub const COMPACT: u32 = 0x4000_0000;
pub const KIND_PLANE: u32 = 0;
pub const KIND_QUADRIC: u32 = 1;
pub const KIND_ROOT: u32 = 2;
pub const KIND_FOLD: u32 = 3;
pub const REFUSED: u32 = 512;
pub const COMPILED: u32 = 0x8000_0000;
pub const TLAS_DEPTH: usize = 19;
pub const MOST_PLACED: usize = 1 << (TLAS_DEPTH - 1);

#[repr(C)]
#[derive(Pod, Zeroable, Clone, Copy, Debug)]
pub struct Body {
    pub start: u32,
    pub count: u32,
    pub full: u32,
    pub lo: [f32; 3],
    pub hi: [f32; 3],
}
#[repr(C)]
#[derive(Pod, Zeroable, Clone, Copy, Debug)]
pub struct Instance {
    pub body: u32,
    pub xf: [f32; 12],
}
#[repr(C)]
#[derive(Pod, Zeroable, Clone, Copy, Debug)]
pub struct Cell {
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    pub program: u32,
    pub lipschitz: f32,
}
#[repr(C)]
#[derive(Pod, Zeroable, Clone, Copy, Debug)]
pub struct Program {
    pub offset: i32,
    pub count: i32,
    pub slots: i32,
    pub root: i32,
    pub qoffset: i32,
    pub qcount: i32,
    pub closed: i32,
}
#[repr(C)]
#[derive(Pod, Zeroable, Clone, Copy, Debug)]
pub struct Quad {
    pub c: [f64; 10],
}
#[repr(C)]
#[derive(Pod, Zeroable, Clone, Copy, Debug)]
pub struct Atom {
    pub p: i32,
    pub q: i32,
    pub k: f64,
}

#[derive(Default)]
pub struct Dump {
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    pub cell: f32,
    pub compiled: HashMap<u32, (u32, u32)>,
    pub bodies: Vec<Body>,
    pub instances: Vec<Instance>,
    pub cells: Vec<Cell>,
    pub programs: Vec<Program>,
    pub quads: Vec<Quad>,
    pub atoms: Vec<Atom>,
    pub atom_idx: Vec<u32>,
    pub ops: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Anchor {
    Block(u32),
}

pub struct Built {
    pub tree: Vec<u32>,
    pub progs: Vec<[u32; 4]>,
    pub aidx: Vec<u32>,
    pub surf: Vec<f32>,
    pub(super) surf_f64: Vec<f64>,
    pub root: u32,
    pub depth: u32,
    pub la: u32,
    pub anchor: [f32; 3],
    pub n: [u32; 3],
    pub unit: [f64; 3],
    pub lo: [f64; 3],
    pub pad: f32,
    pub boxes: usize,
    pub marched: usize,
    pub refused: usize,
}

#[repr(C)]
#[derive(Pod, Zeroable, Clone, Copy)]
pub struct GpuInst {
    pub m: [[f32; 4]; 3],
    pub n: [f32; 4],
    pub root: u32,
    pub depth: u32,
    pub la: u32,
    pub body: u32,
    pub anchor: [f32; 4],
    pub s: [[f32; 4]; 3],
    pub lo: [f32; 4],
    pub unit: [f32; 4],
}

#[repr(C)]
#[derive(Pod, Zeroable, Clone, Copy)]
pub struct TNode {
    pub lo: [f32; 3],
    pub a: u32,
    pub hi: [f32; 3],
    pub b: u32,
}

#[derive(Clone)]
pub struct Scene {
    gpu_dir: Option<std::path::PathBuf>,
    reg64: Option<(usize, Vec<u8>)>,
    pub tree: Vec<u32>,
    pub meta: Vec<u32>,
    pub meta_aidx: u32,
    pub meta_ops: u32,
    pub marched: usize,
    pub fitted_refused: Vec<(usize, u32)>,
    pub cell: f32,
    pub surf: Vec<f32>,
    pub inst: Vec<GpuInst>,
    pub to_body: Vec<([f64; 12], [f64; 3], [f64; 3])>,
    pub xf: Vec<[f32; 12]>,
    pub tlas: Vec<TNode>,
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    pub boxes: usize,
    pub refused: usize,
    pub placing: Vec<Placing>,
    pub inst_body: Vec<u32>,
    pub shown: Vec<u32>,
    pub moving: Option<std::sync::Arc<crate::shapes::Moving>>,
    pub moment_at: u32,
    pub grids_at: u32,
    pub fence_at: u32,
    pub interp: Result<(), String>,
    pub interp_text: crate::interp::Text,
    pub moment: Vec<u32>,
    pub time: f64,
    pub notes: Vec<String>,
    /// The ops blobs (`254`: lists of steps) `patch` appended after `surf`, as byte offsets from
    /// `meta_ops * 4` (bundle.rs `patch_ops_offsets`: the ops table names only those before).
    pub patch_ops: Vec<u32>,
}

/// The geometry words `Scene::patch` appended: where they start in the scene's words (bundle.rs
/// `[meta | tree | surf]`, all of them before kept as they were), and the ops blobs among them
/// (`Scene::patch_ops`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GeoPatch {
    pub at: u32,
    pub words: Vec<u32>,
    pub ops: Vec<u32>,
}

#[derive(Clone, Copy)]
pub struct Placing {
    pub n: [f32; 4],
    pub anchor: [f32; 4],
    pub lo: [f64; 3],
    pub unit: [f64; 3],
    pub root: u32,
    pub depth: u32,
    pub la: u32,
    pub empty: bool,
    /// On the original body, its formula or paint depends on time.
    pub deforming: bool,
    pub bounds: ([f32; 3], [f32; 3]),
    /// Its boxes (`Built::boxes`).
    pub boxes: usize,
}

pub(crate) fn far_cut(lo: [f64; 3], hi: [f64; 3], s: f64) -> Option<Vec<usize>> {
    let ulp: [f64; 3] = std::array::from_fn(|k| {
        let far = lo[k].abs().max(hi[k].abs()) as f32;
        (far.next_up() - far) as f64
    });
    let mut w: [f64; 3] = std::array::from_fn(|k| hi[k] - lo[k]);
    let mut cuts = [0u32; 3];
    let mut capped = [false; 3];
    let mut plan = Vec::new();
    for _ in 0..64 {
        let hi_w = |a: usize| if cuts[a] == 0 { w[a] } else { w[a] + ulp[a] };
        let lo_w = |a: usize| {
            if cuts[a] == 0 { w[a] } else { (w[a] - ulp[a]).max(0.0) }
        };
        let Some(axis) = (0..3).filter(|&a| !capped[a] && hi_w(a) > s).max_by(|&a, &b| w[a].total_cmp(&w[b]).then(b.cmp(&a))) else {
            return capped.iter().any(|&c| c).then_some(plan);
        };
        if lo_w(axis) <= s || lo_w(axis) * 0.5 < 4.0 * ulp[axis] {
            capped[axis] = true;
            continue;
        }
        plan.push(axis);
        w[axis] *= 0.5;
        cuts[axis] += 1;
    }
    capped.iter().any(|&c| c).then_some(plan)
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Fast;
#[derive(Default)]
pub(crate) struct FastHasher(pub(super) u64);
impl std::hash::BuildHasher for Fast {
    type Hasher = FastHasher;
    fn build_hasher(&self) -> FastHasher {
        FastHasher(0)
    }
}
impl std::hash::Hasher for FastHasher {
    fn finish(&self) -> u64 {
        let h = self.0 ^ self.0 >> 33;
        let h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^ h >> 33
    }
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for w in words {
            self.write_u64(u64::from_le_bytes(*w));
        }
        for &b in rest {
            self.write_u64(b as u64);
        }
    }
    fn write_u64(&mut self, w: u64) {
        self.0 = (self.0.rotate_left(5) ^ w).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn write_u32(&mut self, w: u32) {
        self.write_u64(w as u64)
    }
    fn write_u8(&mut self, w: u8) {
        self.write_u64(w as u64)
    }
    fn write_usize(&mut self, w: usize) {
        self.write_u64(w as u64)
    }
}
