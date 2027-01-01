import { Point, Polygon, Segment, type PolygonEdge } from "@flatten-js/core";

// A pair of facing straight edges defines a web only over their common
// projection. Edges that are not parallel, as round a cut-out's curve, define one
// where a corner comes nearest an edge across from it, both ways along its outline.
// A narrow void, or two ends meeting at a corner, is not copper.
// Use the polygon's edge index so large planes with many cutouts stay cheap.
export function pourNeck(poly: Polygon, limit: number) {
  let best = limit, at: Point | undefined;
  for (const edge of poly.edges as unknown as Set<PolygonEdge>) {
    const a = edge.shape;
    if (!(a instanceof Segment)) continue;
    const ux = (a.end.x - a.start.x) / a.length, uy = (a.end.y - a.start.y) / a.length;
    const along = (p: Point) => ux * (p.x - a.start.x) + uy * (p.y - a.start.y);
    const across = (p: Point) => ux * (p.y - a.start.y) - uy * (p.x - a.start.x);
    for (const other of poly.edges.search(a.box.extend(best)) as unknown as PolygonEdge[]) {
      const b = other.shape;
      if (!(b instanceof Segment) || edge === other || edge.next === other || edge.prev === other) continue;
      const d = across(b.start), width = Math.abs(d);
      if (width < 1e-9 || width >= best || Math.abs(across(b.end) - d) > 1e-9) continue;
      const s = along(b.start), t = along(b.end);
      const lo = Math.max(0, Math.min(s, t)), hi = Math.min(a.length, Math.max(s, t));
      if (hi - lo < 1e-9) continue;
      const mid = (lo + hi) / 2;
      const p = new Point(a.start.x + ux * mid, a.start.y + uy * mid);
      const cross = new Segment(p, p.translate(-uy * d, ux * d));
      const center = cross.middle();
      if (poly.contains(center) && cross.intersect(poly).length === 2) {
        best = width;
        at = center;
      }
    }
  }
  for (const edge of poly.edges as unknown as Set<PolygonEdge>) {
    const v = edge.start, before = (edge.prev as PolygonEdge).start, after = edge.end;
    for (const other of poly.edges.search(v.box.extend(best)) as unknown as PolygonEdge[]) {
      const b = other.shape;
      if (!(b instanceof Segment) || other === edge || other === edge.prev) continue;
      const [width, cross] = v.distanceTo(b), away = (p: Point) => p.distanceTo(b)[0] >= width - 1e-9;
      if (width < 1e-9 || width >= best || !away(before) || !away(after)) continue;
      const near = cross.start.equalTo(v) ? cross.end : cross.start;
      // The nearest place on that edge may be its end: the outline must leave from there no nearer than it is.
      if ([other.prev, other.next].some((n) => near.distanceTo((n as PolygonEdge).shape as Segment)[0] < 1e-9 && v.distanceTo((n as PolygonEdge).shape as Segment)[0] < width - 1e-9)) continue;
      const center = cross.middle();
      // Each end may be a corner, where two edges meet: all that counts is that nothing crosses it between them.
      if (poly.contains(center) && cross.intersect(poly).every((p) => p.distanceTo(cross.start)[0] < 1e-9 || p.distanceTo(cross.end)[0] < 1e-9)) {
        best = width;
        at = center;
      }
    }
  }
  return at && { width: best, at };
}
