type Mat = number[]; // column-major 4x4

function nodeMatrix(n: Record<string, any>): Mat {
  if (Array.isArray(n.matrix)) return n.matrix;
  const [tx, ty, tz] = n.translation ?? [0, 0, 0];
  const [qx, qy, qz, qw] = n.rotation ?? [0, 0, 0, 1];
  const [sx, sy, sz] = n.scale ?? [1, 1, 1];
  return [
    (1 - 2 * (qy * qy + qz * qz)) * sx, 2 * (qx * qy + qz * qw) * sx, 2 * (qx * qz - qy * qw) * sx, 0,
    2 * (qx * qy - qz * qw) * sy, (1 - 2 * (qx * qx + qz * qz)) * sy, 2 * (qy * qz + qx * qw) * sy, 0,
    2 * (qx * qz + qy * qw) * sz, 2 * (qy * qz - qx * qw) * sz, (1 - 2 * (qx * qx + qy * qy)) * sz, 0,
    tx, ty, tz, 1,
  ];
}

function mul(a: Mat, b: Mat): Mat {
  const o = new Array(16).fill(0);
  for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) for (let k = 0; k < 4; k++) o[c * 4 + r] += a[k * 4 + r] * b[c * 4 + k];
  return o;
}

/** Point (x, y, z) through column-major 4x4 m. */
export const transform = (m: Mat, x: number, y: number, z: number): [number, number, number] => [
  m[0] * x + m[4] * y + m[8] * z + m[12],
  m[1] * x + m[5] * y + m[9] * z + m[13],
  m[2] * x + m[6] * y + m[10] * z + m[14],
];

export function glbScene(glb: Uint8Array) {
  const dv = new DataView(glb.buffer, glb.byteOffset, glb.byteLength);
  if (dv.getUint32(0, true) !== 0x46546c67) throw new Error("not a GLB file");
  const jsonLen = dv.getUint32(12, true);
  const g = JSON.parse(new TextDecoder().decode(glb.subarray(20, 20 + jsonLen)));
  const binStart = 20 + jsonLen;
  const bin = binStart + 8 <= glb.byteLength ? glb.subarray(binStart + 8, binStart + 8 + dv.getUint32(binStart, true)) : new Uint8Array();

  // A component's first node sets its origin even when only its descendants carry meshes.
  function forEachComponentNode(visit: (id: string, n: { mesh?: number }, world: Mat) => void) {
    const walk = (i: number, parent: Mat, owner: string | null) => {
      const n = g.nodes[i];
      const m = mul(parent, nodeMatrix(n));
      const id: string | null = n.extras?.tscircuit?.pcb_component_id ?? owner;
      if (id) visit(id, n, m);
      for (const c of n.children ?? []) walk(c, m, id);
    };
    const roots: number[] = g.scenes?.[g.scene ?? 0]?.nodes ?? g.nodes.map((_: unknown, i: number) => i);
    for (const r of roots) walk(r, [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1], null);
  }
  return { g, bin, forEachComponentNode };
}
