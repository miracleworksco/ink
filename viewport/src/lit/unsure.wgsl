// After the last picture round: each pixel contributes its final marks once.
// Two 16-bit counts in one word. Each workgroup has at most 64 pixels.
var<workgroup> counts: atomic<u32>;

@compute @workgroup_size(8, 8)
fn tally_unsure(
  @builtin(global_invocation_id) id: vec3u,
  @builtin(local_invocation_index) lane: u32,
  @builtin(workgroup_id) group: vec3u,
  @builtin(num_workgroups) groups: vec3u,
) {
  if lane == 0u {
    atomicStore(&counts, 0u);
  }
  workgroupBarrier();
  if id.x < cam.width && id.y < cam.height {
    let i = id.y * cam.width + id.x;
    let flags = gbuf[i].flags;
    var unsure = u32((flags & UNSURE) != 0u);
    // An unfinished pixel can still hold a lamp answer from an older frame.
    if (lit.flags & SHADOW) != 0u && (flags & UNFINISHED) == 0u {
      let lamp = gbuf[i].sun & LAMP_MASK;
      unsure |= u32(lamp == 3u || lamp == 4u) << 16u;
    }
    if unsure != 0u {
      atomicAdd(&counts, unsure);
    }
  }
  workgroupBarrier();
  if lane == 0u {
    let at = LEFT_AT + group.y * groups.x + group.x;
    atomicStore(&left[at], atomicLoad(&counts));
  }
}
