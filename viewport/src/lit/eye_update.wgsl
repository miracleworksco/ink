// Copy the CPU's split doubles as bits, even for subnormal residuals.
// GpuInst is 44 words. Only the w lanes of m0..2 and s0..2 move.
@group(0) @binding(0) var<storage, read> origins: array<array<vec2u, 3>>;
@group(0) @binding(1) var<storage, read_write> instances: array<array<u32, 44>>;

@compute @workgroup_size(64)
fn update_eye(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    if i >= arrayLength(&origins) { return; }
    instances[i][3] = origins[i][0].x;
    instances[i][7] = origins[i][1].x;
    instances[i][11] = origins[i][2].x;
    instances[i][27] = origins[i][0].y;
    instances[i][31] = origins[i][1].y;
    instances[i][35] = origins[i][2].y;
}
