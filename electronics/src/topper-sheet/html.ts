// The wiring sheet's page, `<name>-assembly.html`: the drawing, the strip of jumpers to
// pick, jumper-size focus, wire tooltips and the print rules. One visual system with Ink's
// other sheets and manuals (ink-ui.css, the same bytes in each).

import { readFileSync } from "node:fs";
import type { BreadboardSpec, TopperCheckResult, TopperSpec } from "../topper/types.ts";
import { formatMm, sheetTitle } from "./names.ts";
import { escXml, jumperKey, layoutSheet, n, shade, TP_DARK, TP_LIGHT, tpVars } from "./svg.ts";

const INK_UI_CSS = new URL("../assets/ink-ui.css", import.meta.url);

// Lucide icons (24 viewBox, 1.75 stroke), inlined.
const icon = (body: string, cls = "") =>
  `<svg${cls ? ` class="${cls}"` : ""} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${body}</svg>`;
const ICON_MOON = `<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>`;
const ICON_SUN = `<circle cx="12" cy="12" r="4"/><path d="M12 2v2"/><path d="M12 20v2"/><path d="m4.93 4.93 1.41 1.41"/><path d="m17.66 17.66 1.41 1.41"/><path d="M2 12h2"/><path d="M20 12h2"/><path d="m6.34 17.66-1.41 1.41"/><path d="m19.07 4.93-1.41 1.41"/>`;
const ICON_PRINTER = `<path d="M6 18H4a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-2"/><path d="M6 9V3a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v6"/><rect x="6" y="14" width="12" height="8" rx="1"/>`;
const ICON_CIRCLE_X = `<circle cx="12" cy="12" r="10"/><path d="m15 9-6 6"/><path d="m9 9 6 6"/>`;
const ICON_ALERT = `<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>`;

/** Layout for the wiring sheet. Colors, fonts, radii and shadows come from ink-ui.css tokens only. */
const SHEET_CSS = `
.sheet { margin: 0 auto; padding: 56px 48px 64px; }
.sheet-head { display: flex; align-items: center; justify-content: space-between; gap: 16px; margin-bottom: 22px; }
h1 { margin: 0; font: 600 20px/1.375 var(--font-sans); }
.head-actions { display: flex; gap: 2px; flex: none; }
#btnTheme .i-sun, #btnTheme[data-theme="dark"] .i-moon { display: none; }
#btnTheme[data-theme="dark"] .i-sun { display: block; }
.problems { margin: 0 0 20px; flex-direction: column; gap: 6px; }
.problems > div { display: flex; gap: 8px; align-items: flex-start; }
.problems svg { width: 14px; height: 14px; flex: none; margin-top: 1px; }
.problems .sev-error svg { color: var(--error); }
.problems .sev-warning svg { color: var(--warning); }
.diagram > svg { display: block; width: 100%; height: auto; }
.diagram .tp-body { filter: drop-shadow(0 1px 1px rgb(0 0 0 / 5%)) drop-shadow(0 4px 9px rgb(0 0 0 / 6%)); }
.diagram .tp-wire { transition: opacity var(--dur); }
.diagram.is-focus .tp-wire:not(.is-on) { opacity: 0.14; }
.strip { display: flex; flex-wrap: wrap; align-items: flex-start; justify-content: space-between; gap: 16px 12px; margin-top: 36px; --jpx: 2.25px; }
.jumper { appearance: none; border: 0; background: none; padding: 6px 8px 8px; margin: 0 -8px; border-radius: var(--radius); color: inherit; font: inherit; text-align: left; cursor: pointer; display: grid; grid-template-columns: auto 1fr; column-gap: 7px; align-items: baseline; transition: background var(--dur), opacity var(--dur); }
.jumper svg { grid-column: 1 / -1; display: block; width: calc(var(--mm) * var(--jpx)); height: auto; margin: 0 0 4px calc(-1.8 * var(--jpx)); overflow: visible; fill: none; stroke-linecap: round; }
.jumper svg path { vector-effect: non-scaling-stroke; }
.j-leg { stroke: var(--muted-foreground); stroke-width: 1.8px; }
.j-edge { stroke-width: 7.1px; } .j-body { stroke-width: 5.5px; } .j-hi { stroke-width: 1.3px; opacity: 0.75; }
.jumper:hover, .jumper.is-on { background: var(--accent); }
.jumper:focus-visible { outline: 2px solid var(--ring); outline-offset: 2px; }
.strip.is-focus .jumper:not(.is-on) { opacity: 0.4; }
.j-count { font: 600 22px/26px var(--font-sans); font-variant-numeric: tabular-nums; }
.j-count i { font-style: normal; font-weight: 500; font-size: 15px; color: var(--muted-foreground); margin-right: 1px; }
.j-len { font: 400 13px/16px var(--font-sans); color: var(--muted-foreground); font-variant-numeric: tabular-nums; white-space: nowrap; }
.tip { position: fixed; z-index: 10; left: 0; top: 0; padding: 5px 9px; border: 1px solid var(--border); border-radius: var(--radius-md); background: var(--popover); box-shadow: var(--shadow-lg); font: 500 12px/16px var(--font-sans); font-variant-numeric: tabular-nums; white-space: nowrap; pointer-events: none; }
.tip[hidden], .print-ref { display: none; }
@media (max-width: 639px) { .sheet { padding: 24px 12px 48px; } }
@media (prefers-reduced-motion: reduce) { * { transition: none !important; } }
@media screen {
  :root[data-theme="dark"] .ink-topper { ${tpVars({ ...TP_LIGHT, ...TP_DARK })} }
  :root[data-theme="light"] .ink-topper { ${tpVars(TP_LIGHT)} }
}
@page { size: landscape; margin: 10mm; }
@media print {
  .sheet { max-width: none; padding: 0; }
  .sheet-head { margin: 0 0 4mm; }
  .diagram { break-inside: avoid; }
  .diagram .tp-body { filter: none; }
  .diagram .tp-wire { opacity: 1 !important; }
  .strip { justify-content: flex-start; gap: 3mm 5mm; margin-top: 6mm; --jpx: 1mm; }
  .jumper { break-inside: avoid; background: none !important; opacity: 1 !important; }
  .j-leg { stroke-width: 0.6mm; } .j-edge { stroke-width: 1.7mm; } .j-body { stroke-width: 1.4mm; } .j-hi { stroke-width: 0.3mm; }
  .j-count { font-size: 12pt; line-height: 14pt; } .j-count i, .j-len { font-size: 8pt; }
  .print-ref { display: flex; align-items: center; gap: 3mm; margin-top: 6mm; font: 400 8pt/10pt var(--font-sans); color: black; }
  .print-ref i { width: 50mm; height: 2mm; border: solid black; border-width: 0 0.2mm 0.2mm; }
}
`;

/** Theme (shared across Ink's sheets), then jumper-size focus and the wire tooltip. */
const THEME_BOOT = `<script>(function(){try{var q=new URLSearchParams(location.search).get("theme"),
s=localStorage.getItem("ink:theme"),t=q==="dark"||q==="light"?q:s;
if(t==="dark"||t==="light")document.documentElement.dataset.theme=t}catch(e){}})();</script>`;
const THEME_TOGGLE = `(function(){
  var root=document.documentElement, btn=document.getElementById('btnTheme');
  var mq=window.matchMedia('(prefers-color-scheme: dark)');
  function current(){ return root.dataset.theme || (mq.matches ? 'dark' : 'light'); }
  function sync(){ var t=current(); if(btn){ btn.dataset.theme=t;
    btn.setAttribute('aria-label', t==='dark' ? 'Switch to light theme' : 'Switch to dark theme'); }
    document.dispatchEvent(new CustomEvent('ink-theme',{detail:t})); }
  if(btn) btn.addEventListener('click',function(){ var n=current()==='dark'?'light':'dark';
    root.dataset.theme=n; try{localStorage.setItem('ink:theme',n)}catch(e){} sync(); });
  mq.addEventListener('change',sync); sync();
})();`;
const JUMPER_FOCUS = `(function(){
  var dg=document.getElementById('diagram'), strip=document.getElementById('strip'), tip=document.getElementById('tip');
  var pr=document.getElementById('btnPrint'); if(pr) pr.addEventListener('click',function(){ window.print(); });
  if(!dg||!strip) return;
  // Point at a jumper size, or at a wire, and the board shows only where that size goes. A click keeps it.
  var pinned=null, all=document.querySelectorAll('[data-jumper]');
  function show(j){ dg.classList.toggle('is-focus',!!j); strip.classList.toggle('is-focus',!!j);
    all.forEach(function(el){ var on=el.getAttribute('data-jumper')===j; el.classList.toggle('is-on',on);
      if(el.tagName==='BUTTON') el.setAttribute('aria-pressed', String(on && pinned===j)); }); }
  all.forEach(function(el){ var j=el.getAttribute('data-jumper');
    el.addEventListener('mouseenter',function(){ show(j); });
    el.addEventListener('mouseleave',function(){ show(pinned); });
    el.addEventListener('focus',function(){ show(j); });
    el.addEventListener('blur',function(){ show(pinned); });
    el.addEventListener('click',function(e){ e.stopPropagation(); pinned=pinned===j?null:j; show(pinned); }); });
  document.addEventListener('click',function(){ pinned=null; show(null); });
  document.addEventListener('keydown',function(e){ if(e.key==='Escape'){ pinned=null; show(null); } });
  // Each wire says what it is in plain words, at the pointer.
  dg.querySelectorAll('.tp-wire').forEach(function(w){ var t=w.querySelector('title'); if(!t) return;
    var s=t.textContent; t.remove(); w.setAttribute('aria-label',s);
    function at(e){ var x=Math.min(e.clientX+14, window.innerWidth-tip.offsetWidth-8);
      tip.style.transform='translate('+Math.max(8,x)+'px,'+(e.clientY+16)+'px)'; }
    w.addEventListener('mouseenter',function(e){ tip.textContent=s; tip.hidden=false; at(e); });
    w.addEventListener('mousemove',at);
    w.addEventListener('mouseleave',function(){ tip.hidden=true; }); });
})();`;

/** One kit jumper drawn to scale (viewBox in mm), so every length in the strip compares honestly. */
function jumperSvg(lengthMm: number, hex: string, legMm: number, wireMm: number): string {
  const pad = 1.8;
  const r = Math.min(1.4, lengthMm / 2);
  const y = pad, x0 = pad, x1 = pad + lengthMm;
  const w = lengthMm + 2 * pad, h = pad + legMm + wireMm / 2;
  const top = `M${n(x0)} ${n(y + r)}Q${n(x0)} ${n(y)} ${n(x0 + r)} ${n(y)}L${n(x1 - r)} ${n(y)}Q${n(x1)} ${n(y)} ${n(x1)} ${n(y + r)}`;
  return (
    `<svg viewBox="0 0 ${n(w)} ${n(h)}" style="--mm:${n(w)}" aria-hidden="true">` +
    `<path class="j-leg" d="M${n(x0)} ${n(y + r)}V${n(y + legMm)}M${n(x1)} ${n(y + r)}V${n(y + legMm)}"/>` +
    `<path class="j-edge" d="${top}" stroke="${shade(hex, -0.34)}"/>` +
    `<path class="j-body" d="${top}" stroke="${escXml(hex)}"/>` +
    `<path class="j-hi" d="M${n(x0 + r)} ${n(y - wireMm * 0.2)}L${n(x1 - r)} ${n(y - wireMm * 0.2)}" stroke="${shade(hex, 0.55)}"/>` +
    `</svg>`
  );
}

export function generateAssemblyHtml(spec: TopperSpec, check: TopperCheckResult, board: BreadboardSpec): string {
  const sheet = layoutSheet(spec, check, board, true);
  const title = sheetTitle(check);
  // On screen the drawing fills the page up to 9.5 px per mm; on paper it is exactly its size in mm.
  const maxPx = Math.round(sheet.width * 9.5);
  const inset = `${((sheet.marginX / sheet.width) * 100).toFixed(3)}%`;

  const cut = check.kit.kind === "continuous";
  const strip = [...check.kit_summary]
    .sort((a, b) => a.length_mm - b.length_mm)
    .map(
      (k) => `<button type="button" class="jumper" data-jumper="${jumperKey(k.length_mm, k.color)}" aria-pressed="false" aria-label="${k.count} ${escXml(k.color)} ${formatMm(k.length_mm, cut)} jumper${k.count === 1 ? "" : "s"}">
${jumperSvg(k.length_mm, k.hex, check.kit.leg_length_mm, check.kit.wire_diameter_mm)}
<span class="j-count"><i>×</i>${k.count}</span><span class="j-len">${formatMm(k.length_mm, cut)}</span>
</button>`,
    )
    .join("\n");

  // Only a failed check speaks up; a passing one is the normal state and says nothing.
  const problems =
    !check.passed && check.problems.length
      ? `<div class="problems ink-alert" data-variant="error" role="alert">
${check.problems.map((p) => `<div class="sev-${p.severity}">${icon(p.severity === "error" ? ICON_CIRCLE_X : ICON_ALERT)}<span>${escXml(p.message)}</span></div>`).join("\n")}
</div>`
      : "";

  return `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width, initial-scale=1"/>
<meta name="color-scheme" content="light dark"/>
<title>${escXml(title)} — wiring sheet</title>
${THEME_BOOT}
<style>
${readFileSync(INK_UI_CSS, "utf8")}${SHEET_CSS}.sheet { max-width: ${maxPx + 96}px; }
.sheet-head, .problems, .strip, .print-ref { margin-left: ${inset}; margin-right: ${inset}; }
@media print {
  .sheet-head, .problems, .strip, .print-ref { margin-left: ${n(sheet.marginX)}mm; margin-right: 0; }
  .diagram > svg { width: ${n(sheet.width)}mm; height: ${n(sheet.height)}mm; }
}
</style>
</head>
<body>
<main class="sheet">
<header class="sheet-head">
  <h1>${escXml(title)}</h1>
  <div class="head-actions no-print">
    <button class="ink-btn" data-variant="ghost" data-size="icon" id="btnTheme" aria-label="Switch to dark theme">${icon(ICON_MOON, "i-moon")}${icon(ICON_SUN, "i-sun")}</button>
    <button class="ink-btn" data-variant="ghost" data-size="icon" id="btnPrint" aria-label="Print">${icon(ICON_PRINTER)}</button>
  </div>
</header>
${problems}
<section class="diagram" id="diagram" aria-label="Wiring diagram">
${sheet.svg}</section>
<section class="strip" id="strip" aria-label="Jumpers to pick">
${strip}
</section>
<p class="print-ref"><i></i>50 mm. Print at 100% scale and the drawing matches the topper hole for hole.</p>
<div class="tip" id="tip" role="tooltip" hidden></div>
</main>
<script>
${THEME_TOGGLE}
${JUMPER_FOCUS}
</script>
</body>
</html>
`;
}
