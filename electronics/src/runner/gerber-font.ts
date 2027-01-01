// Loaded in the Gerber exporter as well as the checker and the viewer. The pinned stroke
// alphabet lacks %. Keep the slash and two rings in one normal advance.
import { lineAlphabet } from "@tscircuit/alphabet";

function ring(x: number, y: number) {
  const points = Array.from({ length: 8 }, (_, i) => {
    const angle = i * Math.PI / 4;
    return { x: x + 0.1 * Math.cos(angle), y: y + 0.1 * Math.sin(angle) };
  });
  return points.map(({ x: x1, y: y1 }, i) => {
    const next = points[(i + 1) % points.length];
    return { x1, y1, x2: next.x, y2: next.y };
  });
}

lineAlphabet["%"] ??= [{ x1: 0.06, y1: 0.04, x2: 0.54, y2: 0.74 }, ...ring(0.14, 0.62), ...ring(0.46, 0.16)];
export { lineAlphabet };
