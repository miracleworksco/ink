// Between the eye's pass and the clear walls' over a set of rows: the groups
// the clear walls' pass is dispatched with (frame.rs `F_SHEETS_ARGS`), one
// for each tile of 8 x 8 pixels the eye's pass listed (eye.wgsl: counted at
// left[9]), 65535 a row, the most a dispatch takes in one dimension. A
// picture with no clear wall in sight starts no group at all.
@group(0) @binding(42) var<storage, read_write> left: array<atomic<u32>>;
@group(0) @binding(54) var<storage, read_write> fargs: array<u32>;

@compute @workgroup_size(1)
fn plan_sheets() {
  var n = atomicLoad(&left[9]);
  let cap = fargs[19];
  if cap > 0u {
    n = min(n, cap);
  }
  fargs[16] = min(n, 65535u);
  fargs[17] = (n + 65534u) / 65535u;
  fargs[18] = 1u;
}

// After a shade without paint (shade.wgsl `//Y:`): `shade_paint`'s groups
// (frame.rs `F_PAINT_ARGS`), one for each 32 of the painted pixels it left
// (counted at left[15]), 65535 a row.
@compute @workgroup_size(1)
fn plan_paint() {
  let groups = (atomicLoad(&left[15]) + 31u) / 32u;
  fargs[20] = min(groups, 65535u);
  fargs[21] = (groups + 65534u) / 65535u;
  fargs[22] = 1u;
}
