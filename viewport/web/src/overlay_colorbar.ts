// Minimal scientific colorbar DOM element for the WebGPU viewport.
// Mounted ONLY when a visible scalar overlay is active; zero cards, zero blur, zero permanent HUD.

import { colormapCssGradient, effectiveCenter, niceTicks, type ScalarFieldOverlay } from './overlay';

export class ColorbarHud {
  private root: HTMLDivElement | null = null;
  private host: HTMLElement | null;

  constructor(canvas: HTMLCanvasElement) {
    this.host = canvas.parentElement;
  }

  update(active: { title: string; scalar: ScalarFieldOverlay } | null, dark: boolean): void {
    if (!active || !this.host || typeof document === 'undefined') {
      this.remove();
      return;
    }
    if (!this.root) {
      const el = document.createElement('div');
      el.className = 'ink-sim-colorbar';
      el.setAttribute('aria-label', 'Simulation scalar colorbar');
      Object.assign(el.style, {
        position: 'absolute',
        right: '20px',
        bottom: '20px',
        pointerEvents: 'none',
        userSelect: 'none',
        display: 'flex',
        flexDirection: 'column',
        alignItems: 'flex-end',
        gap: '10px',
        fontFamily: 'ui-monospace, SFMono-Regular, "JetBrains Mono", Menlo, monospace',
        fontSize: '11px',
        lineHeight: '1',
        fontVariantNumeric: 'tabular-nums',
      });
      if (getComputedStyle(this.host).position === 'static') {
        this.host.style.position = 'relative';
      }
      this.host.appendChild(el);
      this.root = el;
    }

    const { title, scalar } = active;
    const heading = scalar.units.trim() ? `${title.trim()} (${scalar.units.trim()})` : title.trim();
    const ink = dark ? '#E8ECF2' : '#1A1D22';
    const shadow = dark ? '0 1px 2px rgba(0,0,0,0.65)' : '0 1px 2px rgba(255,255,255,0.75)';
    const border = dark ? 'rgba(255,255,255,0.16)' : 'rgba(20,24,30,0.16)';
    const center = effectiveCenter(scalar);
    const ticks = niceTicks(scalar.min, scalar.max, scalar.colormap, center, 5);

    this.root.style.color = ink;
    this.root.style.textShadow = shadow;
    this.root.replaceChildren();

    if (heading) {
      const headEl = document.createElement('div');
      headEl.textContent = heading;
      headEl.style.fontWeight = '500';
      headEl.style.letterSpacing = '0.01em';
      this.root.appendChild(headEl);
    }

    const body = document.createElement('div');
    Object.assign(body.style, {
      display: 'flex',
      alignItems: 'stretch',
      gap: '6px',
      height: '160px',
    });

    const ticksCol = document.createElement('div');
    Object.assign(ticksCol.style, {
      position: 'relative',
      height: '160px',
      minWidth: '36px',
    });
    for (const tick of ticks) {
      const lbl = document.createElement('span');
      lbl.textContent = tick.label;
      Object.assign(lbl.style, {
        position: 'absolute',
        right: '0',
        top: `${(1 - tick.t) * 100}%`,
        transform: 'translateY(-50%)',
        whiteSpace: 'nowrap',
      });
      ticksCol.appendChild(lbl);
    }

    const ramp = document.createElement('div');
    Object.assign(ramp.style, {
      width: '10px',
      height: '160px',
      background: colormapCssGradient(scalar.colormap),
      backgroundRepeat: 'no-repeat',
      boxShadow: `inset 0 0 0 1px ${border}`,
    });

    body.appendChild(ticksCol);
    body.appendChild(ramp);
    this.root.appendChild(body);
  }

  remove(): void {
    this.root?.remove();
    this.root = null;
  }
}
