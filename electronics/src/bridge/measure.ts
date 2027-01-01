// GLB bounding-box extraction, component height measurement, and board height budgets.

import { copperStackup } from "../erc/thermal.ts";
import { r6, uniqueName } from "../geom.ts";
import { glbScene, transform } from "../glb-scene.ts";
import { IPC_LEAD_GUIDANCE, packageHeightEstimate, packageNote } from "../packages.ts";
import { boardOf, byType, ESTIMATED_HEIGHT_MM, ident, num, OVERHANG_MM, type Box, type CircuitJson, type El, type HeightSource, type MeasureOptions, type Part } from "./types.ts";

interface SceneBox { min: number[]; max: number[]; origin: number[] }

/** Per pcb_component_id: the scene-space bounding box of its GLB node, and the node's origin. */
function glbComponentBoxes(glb: Uint8Array): Map<string, SceneBox> {
  const { g, forEachComponentNode } = glbScene(glb);
  const out = new Map<string, SceneBox>();
  forEachComponentNode((id, n, m) => {
    const box = out.get(id) ?? { min: [Infinity, Infinity, Infinity], max: [-Infinity, -Infinity, -Infinity], origin: [m[12], m[13], m[14]] };
    if (n.mesh !== undefined) {
      for (const p of g.meshes[n.mesh].primitives) {
        const a = g.accessors[p.attributes.POSITION];
        if (!a?.min || !a?.max) continue;
        for (let c = 0; c < 8; c++) {
          const w = transform(m, c & 1 ? a.max[0] : a.min[0], c & 2 ? a.max[1] : a.min[1], c & 4 ? a.max[2] : a.min[2]);
          for (let k = 0; k < 3; k++) {
            box.min[k] = Math.min(box.min[k], w[k]);
            box.max[k] = Math.max(box.max[k], w[k]);
          }
        }
      }
    }
    out.set(id, box);
  });
  return out;
}

const MODEL_KEYS = ["model_obj_url", "model_step_url", "model_glb_url", "model_gltf_url", "model_stl_url", "model_3mf_url", "model_wrl_url"];

/** The model a cad_component draws, and which kind it is. */
function modelOf(c: El | undefined): { model?: string; source: HeightSource } {
  const url: string | undefined = MODEL_KEYS.map((k) => c?.[k]).find((v) => typeof v === "string" && v)
    ?? c?.model_asset?.url;
  if (url) return { model: url.replace(/[?#].*$/, ""), source: /^https?:\/\//i.test(url) ? "imported-model" : "local-model" };
  // Even an unreadable model rules out bare copper. Placement and orientation alone do not.
  if (c?.model_jscad != null) return { model: "inline JSCAD", source: "local-model" };
  if (c?.model_asset) return { model: c.model_asset.project_relative_path || "CAD asset", source: "local-model" };
  if (c?.footprinter_string) return { model: `footprinter:${c.footprinter_string}`, source: "generic-footprinter" };
  return { source: "estimated" };
}

/** Every placed component with its occupied envelope in ink coordinates. */
export function measureParts(
  cj: CircuitJson,
  glb: Uint8Array | null,
  modelProblems = new Map<string, string>(),
  leads = new Map<string, number>(),
  opts: MeasureOptions = {},
): Part[] {
  const t = boardOf(cj).thickness;
  const src = new Map(byType(cj, "source_component").map((s) => [s.source_component_id, s]));
  const cad = new Map(byType(cj, "cad_component").map((c) => [c.pcb_component_id, c]));
  const { outerFoil } = copperStackup(cj, opts.copperWeightOz);
  const pads = new Map(byType(cj, "pcb_smtpad").map(p => [p.pcb_component_id, p.layer]));
  const plated = new Map<string, number>();
  for (const h of byType(cj, "pcb_plated_hole")) if (h.pcb_component_id) plated.set(h.pcb_component_id, (plated.get(h.pcb_component_id) ?? 0) + 1);
  let scene = new Map<string, SceneBox>();
  let glbProblem = glb ? "" : "no GLB could be exported";
  if (glb) {
    try { scene = glbComponentBoxes(glb); } catch (e) { glbProblem = `GLB unreadable: ${(e as Error).message}`; }
  }
  const idents = new Set<string>();
  const manualVias = new Set(byType(cj, "source_manually_placed_via").map((v) => v.source_manually_placed_via_id));
  const pcbComponents = byType(cj, "pcb_component").filter((pc) => !(
    typeof pc.source_component_id === "string"
    && !src.has(pc.source_component_id)
    && (manualVias.has(pc.source_component_id) || pc.source_component_id.startsWith("source_manually_placed_via"))
  ));
  const nameCounts = new Map<string, number>();
  for (const pc of pcbComponents) {
    const n: string = (src.get(pc.source_component_id) ?? {}).name ?? pc.pcb_component_id;
    nameCounts.set(n, (nameCounts.get(n) ?? 0) + 1);
  }
  const parts: Part[] = [];
  for (const pc of pcbComponents) {
    const s = src.get(pc.source_component_id) ?? {};
    const c = cad.get(pc.pcb_component_id);
    const layer: "top" | "bottom" = pc.layer === "bottom" ? "bottom" : "top";
    const origin = pc.footprint_origin ?? pc.center;
    const name: string = s.name ?? pc.pcb_component_id;
    const fx0 = pc.center.x - pc.width / 2, fx1 = pc.center.x + pc.width / 2;
    const fy0 = pc.center.y - pc.height / 2, fy1 = pc.center.y + pc.height / 2;
    let x0 = fx0, x1 = fx1, y0 = fy0, y1 = fy1;
    /** The envelope so far in plan, from z0 to z1, rounded. */
    const boxTo = (z0: number, z1: number): Box => ({ x0: r6(x0), x1: r6(x1), y0: r6(y0), y1: r6(y1), z0: r6(z0), z1: r6(z1) });
    const footprint: string | undefined = c?.footprinter_string ?? (typeof s.footprint === "string" ? s.footprint : undefined);
    const pkg = packageHeightEstimate({ footprint, ftype: s.ftype });
    const guess = pkg?.heightMm ?? ESTIMATED_HEIGHT_MM;
    const assumed = pkg ? packageNote(pkg) : `assumed ${ESTIMATED_HEIGHT_MM} mm`;
    let zTop = layer === "top" ? t + guess : 0;
    let zBot = layer === "top" ? t : -guess;
    const { model, source } = modelOf(c);
    let heightSource: HeightSource = "estimated";
    let note = "", unread = "", undrawn = false;
    const sb = scene.get(pc.pcb_component_id);
    const extent = sb ? [0, 1, 2].map((k) => sb.max[k] - sb.min[k]) : [0, 0, 0];
    const what = model ?? "unknown";
    if (pkg?.misdrawn && source === "generic-footprinter") {
      unread = `tscircuit's generic model (${what}) is another, lower body`;
    } else if (sb && extent.every((e) => e > 1e-6)) {
      const got = { x: -sb.origin[0], y: sb.origin[2], z: sb.origin[1] };
      const want = c?.position ?? { x: origin.x, y: origin.y, z: layer === "top" ? t / 2 : -t / 2 };
      if (Math.hypot(got.x - want.x, got.y - want.y, got.z - want.z) > 0.01) {
        unread = `GLB node at (${num(got.x)}, ${num(got.y)}, ${num(got.z)}) is not where the cad_component puts it (${num(want.x)}, ${num(want.y)}, ${num(want.z)}; z from the board mid-plane), so its model is not trusted`;
      } else {
        heightSource = source === "estimated" ? "generic-footprinter" : source;
        note = `measured from ${what} (tscircuit GLB)`;
        x0 = Math.min(x0, -sb.max[0]); x1 = Math.max(x1, -sb.min[0]);
        y0 = Math.min(y0, sb.min[2]); y1 = Math.max(y1, sb.max[2]);
        zTop = sb.max[1] + t / 2;
        zBot = sb.min[1] + t / 2;
      }
    } else if (modelProblems.has(pc.pcb_component_id)) {
      unread = modelProblems.get(pc.pcb_component_id)!;
    } else if (sb) {
      unread = `its 3D model (${what}) loaded empty`;
    } else if (glbProblem) {
      unread = glbProblem;
    } else {
      unread = "no 3D model";
    }
    if (unread) note = `${unread}; ${assumed}`;
    // tscircuit draws no model for some footprints: none was lost, but none says how far the body reaches.
    if (unread && (!model || (source === "generic-footprinter" && scene.size))) { unread = ""; undrawn = true; }
    const body = s.ink_height_mm;
    const partLead = s.ink_lead_protrusion_mm;
    if (body !== undefined && !(Number.isFinite(body) && body > 0)) throw new Error(`${name}: ink_height_mm must be a positive number`);
    if (partLead !== undefined && !(Number.isFinite(partLead) && partLead >= 0)) throw new Error(`${name}: ink_lead_protrusion_mm must be a nonnegative number`);
    const doNotPlace = s.do_not_place === true || pc.do_not_place === true;
    const sp = s.supplier_part_numbers && typeof s.supplier_part_numbers === "object" ? Object.values(s.supplier_part_numbers).flat().map(String) : [];
    const declared = body ?? c?.size?.z * (c?.model_unit_to_mm_scale_factor ?? 1);
    if (!doNotPlace && heightSource === "estimated" && Number.isFinite(declared) && declared > 0) {
      heightSource = "declared";
      note = `${body !== undefined ? "ink_height_mm" : "cad_component.size.z"} = ${num(declared)} mm, as declared (not measured)`;
      zTop = layer === "top" ? t + declared : 0;
      zBot = layer === "top" ? t : -declared;
    } else if (!doNotPlace && heightSource === "estimated" && s.ftype === "simple_test_point"
      && s.footprint_variant === "pad" && pc.pcb_component_id && pads.get(pc.pcb_component_id) === layer
      && !s.ink_custom_footprint && (!s.footprint || /^smtpad_/.test(s.footprint))
      && !plated.has(pc.pcb_component_id) && !s.hole_diameter && !s.manufacturer_part_number && !sp.length
      && !modelProblems.has(pc.pcb_component_id)
      && (source === "estimated" || (source === "generic-footprinter" && c?.footprinter_string.startsWith("smtpad_")))) {
      // Only the pad variant declares bare copper. A post can also have a single SMT land.
      const foil = outerFoil(layer);
      unread = "";
      undrawn = false;
      heightSource = "declared";
      note = `bare test pad, ${num(foil)} mm nominal outer copper`;
      zTop = layer === "top" ? t + foil : 0;
      zBot = layer === "top" ? t : -foil;
    }
    const explicitExternal = (nameCounts.get(name) ?? 0) === 1 && Boolean(opts.externalModels?.has(name));
    if (explicitExternal || (doNotPlace && heightSource === "estimated")) {
      heightSource = explicitExternal ? "external" : "declared";
      unread = "";
      undrawn = false;
      zTop = layer === "top" ? t : 0;
      zBot = layer === "top" ? t : 0;
      x0 = fx0; x1 = fx1; y0 = fy0; y1 = fy1;
      note = explicitExternal
        ? "external 3D model (placeholder omitted; attach catalog model at comp-<name>)"
        : "do_not_place (unpopulated footprint; 0 mm)";
    }
    const reach = layer === "top" ? Math.max(0, -zBot) : Math.max(0, zTop - t);
    const contractLead = nameCounts.get(name) === 1 ? leads.get(name) : undefined;
    const lead = contractLead ?? (doNotPlace ? undefined : partLead);
    let leadsDeclared: Part["leadsDeclared"];
    if (lead !== undefined) {
      const modelBox = boxTo(zBot, zTop);
      let addedBox: Box | undefined;
      if (lead > reach + 1e-9) {
        if (layer === "top") {
          addedBox = boxTo(-lead, zBot);
          zBot = -lead;
        } else {
          addedBox = boxTo(zTop, t + lead);
          zTop = t + lead;
        }
      }
      const stands = reach > lead ? `; its ${heightSource === "estimated" ? "estimate" : "model"} already reaches ${num(reach)} mm, which stands` : "";
      const origin = contractLead !== undefined ? "board-contract.json (leadProtrusion; not measured)" : "the part (ink_lead_protrusion_mm; not measured)";
      leadsDeclared = { protrusion: lead, note: `leads ${num(lead)} mm past the far face, declared in ${origin}${stands}`, modelBox, ...(addedBox ? { addedBox } : {}) };
    }
    const height = layer === "top" ? Math.max(0, zTop - t) : Math.max(0, -zBot);
    const protrusion = layer === "top" ? Math.max(0, -zBot) : Math.max(0, zTop - t);
    const nPlated = plated.get(pc.pcb_component_id) ?? 0;
    const leadsUnmodeled = heightSource !== "estimated" && !doNotPlace && nPlated && protrusion === 0 && !leadsDeclared
      ? `${nPlated} plated through-hole(s), but the envelope ends ${num(layer === "top" ? zBot : t - zTop)} mm from the far face: lead length past the board is not modelled; ${IPC_LEAD_GUIDANCE}`
      : undefined;
    const id = uniqueName(ident(name), (s) => idents.has(s), "-");
    idents.add(id);
    parts.push({
      name, id: pc.pcb_component_id, ...(pc.source_component_id ? { sourceId: pc.source_component_id } : {}), ident: id, ftype: s.ftype ?? "unknown", layer,
      x: origin.x, y: origin.y, rotation: ((pc.rotation ?? 0) % 360 + 360) % 360,
      height: r6(height), protrusion: r6(protrusion), heightSource, heightNote: note,
      ...(unread ? { modelUnread: unread } : {}),
      ...(undrawn ? { mayOverhang: nPlated ? OVERHANG_MM.through : OVERHANG_MM.surface } : {}),
      ...(model && heightSource !== "estimated" && heightSource !== "declared" && heightSource !== "external" ? { model } : {}),
      ...(footprint ? { footprint } : {}),
      ...(s.manufacturer_part_number ? { mpn: String(s.manufacturer_part_number) } : {}),
      ...(sp.length ? { supplierPartNumbers: sp } : {}),
      ...(typeof s.color === "string" ? { color: s.color } : {}),
      ...(leadsUnmodeled ? { leadsUnmodeled } : {}),
      ...(leadsDeclared ? { leadsDeclared } : {}),
      ...(doNotPlace ? { doNotPlace: true } : {}),
      box: boxTo(zBot, zTop),
    });
  }
  return parts;
}

/** How far the tallest part reaches above the top face and below the bottom face (mm), leads included. */
export function heightBudget(parts: Part[]) {
  let top = 0, bottom = 0;
  for (const p of parts) {
    if (p.layer === "top") { top = Math.max(top, p.height); bottom = Math.max(bottom, p.protrusion); }
    else { bottom = Math.max(bottom, p.height); top = Math.max(top, p.protrusion); }
  }
  return { tallestTop: r6(top), tallestBottom: r6(bottom) };
}
