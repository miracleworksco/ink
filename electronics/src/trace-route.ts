// Pure Circuit JSON pcb_trace.route normalization helpers.
//
// Upstream @tscircuit/core's reversePcbTraceRoute() (called when orienting an
// autorouted trace to start at its first source port) assigns every terminal
// wire vertex before a via or layer transition the width of the *opposite* end
// of that layer run instead of its incoming segment's width (constant-thickness
// mode). When the autorouter's power-trace expander necks a 0.6 mm power trace
// down to 0.30 mm near a 0.30 mm via to clear a neighboring trace, reversing
// the route stamps a stale 0.60 mm width onto that zero-length wire->via vertex
// — causing both phantom copper blobs and random 0.002-0.08 mm DRC failures
// across small component shifts ("placement roulette").
//
// In constant-thickness Circuit JSON routes, each "wire" point owns the width
// of its outgoing segment. A wire point that has NO non-zero outgoing segment
// on the same layer (final route vertex, followed by a wire on another layer,
// followed by a coincident via, or followed by a through_pad that is on another
// layer or coincident) only closes its incoming same-layer segment, so its
// width must match that incoming segment's terminal width rather than a stale
// pre-necking width.

export interface RoutePointLike {
  route_type?: string;
  x?: number;
  y?: number;
  layer?: string;
  width?: number;
  start_width?: number;
  end_width?: number;
  width_interpolation_mode?: string;
  start?: { x?: number; y?: number };
  start_layer?: string;
}

const COINCIDENT_EPS = 1e-9;

function finitePositive(v: unknown): v is number {
  return typeof v === "number" && Number.isFinite(v) && v > 0;
}

function coincidentXY(a: { x?: number; y?: number } | undefined, b: { x?: number; y?: number } | undefined): boolean {
  return (
    typeof a?.x === "number" &&
    typeof a?.y === "number" &&
    typeof b?.x === "number" &&
    typeof b?.y === "number" &&
    Number.isFinite(a.x) &&
    Number.isFinite(a.y) &&
    Number.isFinite(b.x) &&
    Number.isFinite(b.y) &&
    Math.hypot(a.x - b.x, a.y - b.y) <= COINCIDENT_EPS
  );
}

/** True when `cur` (a wire point) owns a real outgoing segment to `next` on `cur.layer`. */
function ownsOutgoingSegment(cur: RoutePointLike, next: RoutePointLike | undefined): boolean {
  if (!next) return false;
  if (next.route_type === "wire") return next.layer === cur.layer;
  if (next.route_type === "via") return !coincidentXY(cur, next);
  if (next.route_type === "through_pad") {
    const sameLayer = !next.start_layer || next.start_layer === cur.layer;
    return sameLayer && !coincidentXY(cur, next.start);
  }
  return false;
}

/**
 * Normalize terminal wire vertex widths on a Circuit JSON pcb_trace.route in place.
 * Interpolated traces (`routeThicknessMode === "interpolated"`) legitimately store
 * end widths on terminal vertices and are left untouched.
 * Returns the number of vertices updated (idempotent: a second call returns 0).
 */
export function normalizeTerminalWireWidths(route: RoutePointLike[], routeThicknessMode?: string): number {
  if (routeThicknessMode === "interpolated") return 0;
  if (!Array.isArray(route) || route.length < 2) return 0;
  let fixed = 0;
  for (let i = 1; i < route.length; i++) {
    const cur = route[i];
    if (cur?.route_type !== "wire") continue;
    if (ownsOutgoingSegment(cur, route[i + 1])) continue;

    // Walk back past any coincident zero-length wire vertices on the same layer
    // to find the actual incoming wire segment that terminates at `cur`.
    let j = i - 1;
    while (
      j > 0 &&
      route[j]?.route_type === "wire" &&
      route[j].layer === cur.layer &&
      route[j - 1]?.route_type === "wire" &&
      route[j - 1].layer === cur.layer &&
      coincidentXY(route[j], cur)
    ) {
      j--;
    }

    const prev = route[j];
    if (prev?.route_type !== "wire" || prev.layer !== cur.layer) continue;

    const incomingWidth = finitePositive(prev.end_width)
      ? prev.end_width
      : finitePositive(prev.width)
        ? prev.width
        : undefined;
    if (incomingWidth === undefined) continue;

    // Normalize `cur` AND every coincident duplicate terminal vertex in (j, i]
    // so zero-length wire->wire duplicates before a via cannot keep a stale blob.
    for (let k = j + 1; k <= i; k++) {
      const pt = route[k];
      if (pt?.route_type !== "wire" || pt.layer !== cur.layer) continue;
      let changed = false;
      if (!finitePositive(pt.width) || Math.abs(pt.width - incomingWidth) > 1e-12) {
        pt.width = incomingWidth;
        changed = true;
      }
      if (
        pt.start_width !== undefined ||
        pt.end_width !== undefined ||
        pt.width_interpolation_mode !== undefined
      ) {
        delete pt.start_width;
        delete pt.end_width;
        delete pt.width_interpolation_mode;
        changed = true;
      }
      if (changed) fixed++;
    }
  }
  return fixed;
}
