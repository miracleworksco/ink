// How far a wheel, trackpad or pinch event asks to zoom, in notches of a wheel (each a fifth nearer), or to pan.

/** What a mouse wheel's notch is told as, in pixels and in lines, and a page of scrolling in notches. */
const NOTCH_PX = 100;
const NOTCH_LINES = 3;
const PAGE_NOTCHES = 4;
/** The most one event may ask: a freewheel's or a stalled page's pent-up scroll is no leap through the model. */
const MOST_NOTCHES = 4;
const MOST_PINCH_NOTCHES = 1.5;

const clamp = (n: number, most: number) => (Number.isFinite(n) ? Math.max(-most, Math.min(most, n)) : 0);

/** The notches that magnify the picture by e^`growth`, as fingers pinching the model itself would. */
export function pinchNotches(growth: number): number {
  return clamp(growth / -Math.log(1 - 0.2), MOST_PINCH_NOTCHES);
}

/** A wheel event's notches, in positive. A browser tells a trackpad's pinch as Ctrl and 100 ln(its scale) pixels. */
export function wheelNotches(e: Pick<WheelEvent, 'deltaY' | 'deltaMode' | 'ctrlKey'>): number {
  if (e.deltaMode === 1) return clamp(-e.deltaY / NOTCH_LINES, MOST_NOTCHES);
  if (e.deltaMode === 2) return clamp(-e.deltaY * PAGE_NOTCHES, MOST_NOTCHES);
  return e.ctrlKey ? pinchNotches(-e.deltaY / 100) : clamp(-e.deltaY / NOTCH_PX, MOST_NOTCHES);
}

/** A wheel event as a drag of the picture, in CSS pixels: scrolled as a page is, across and down. */
export function wheelPan(e: Pick<WheelEvent, 'deltaX' | 'deltaY' | 'deltaMode'>): [number, number] {
  const px = e.deltaMode === 1 ? NOTCH_PX / NOTCH_LINES : e.deltaMode === 2 ? NOTCH_PX * PAGE_NOTCHES : 1;
  const most = MOST_NOTCHES * NOTCH_PX;
  return [clamp(-e.deltaX * px, most), clamp(-e.deltaY * px, most)];
}
