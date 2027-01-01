// The live supplier data tscircuit's vendored code asks for, named by what it is instead of by a vendor's address.
// Ink's server owns those addresses (POST /api/v1/electronics/suppliers/*): nothing here asks a supplier.
// supplier-guard.ts catches the vendored requests in every tsci child; supplier-cloud.ts answers them.

export const SUPPLIERS = ["jlcpcb", "digikey", "mouser", "ti"] as const;
export type Supplier = (typeof SUPPLIERS)[number];

export type Lookup =
  | { lookup: "search"; supplier: Supplier; q: string; limit: number }
  | { lookup: "list"; supplier: Supplier; category: string; filters: Record<string, string> }
  /** The supplier's drawings of an LCSC number, and one of them whole. */
  | { lookup: "drawings"; part: string }
  | { lookup: "drawing"; id: string };

const SEARCHES = new Map<string, Supplier>([
  ["jlcsearch.tscircuit.com", "jlcpcb"], ["digikeysearch.tscircuit.com", "digikey"],
  ["mousersearch.tscircuit.com", "mouser"], ["tisearch.tscircuit.com", "ti"],
]);

/** Whether a request is for live supplier data. KiCad footprints, registry packages and 3D models are engineering files, not this. */
export const isSupplier = (u: URL) => SEARCHES.has(u.hostname) || (u.hostname === "easyeda.com" && u.pathname.startsWith("/api/"));

/** The lookup a vendored request makes, or null where Ink offers none like it. */
export function lookupOf(method: string, address: string, body: string): Lookup | null {
  let u: URL;
  try { u = new URL(address); } catch { return null; }
  const supplier = SEARCHES.get(u.hostname);
  if (supplier && method === "GET") {
    const params = Object.fromEntries(u.searchParams);
    if (u.pathname === "/api/search") return params.q ? { lookup: "search", supplier, q: params.q, limit: Number(params.limit ?? 10) } : null;
    const category = /^\/([a-z_]+)\/list$/.exec(u.pathname)?.[1];
    const { json: _, ...filters } = params;
    return category ? { lookup: "list", supplier, category, filters } : null;
  }
  if (u.hostname !== "easyeda.com") return null;
  if (method === "POST" && u.pathname === "/api/components/search") {
    const part = new URLSearchParams(body).get("wd")?.trim().toUpperCase();
    return part ? { lookup: "drawings", part } : null;
  }
  const id = /^\/api\/components\/([0-9a-f]{32})$/.exec(u.pathname)?.[1];
  return method === "GET" && id ? { lookup: "drawing", id } : null;
}

/** INK_OFFLINE, set to anything but a word for no. */
export const isOffline = (env: Record<string, string | undefined> = process.env) => !["", "0", "false", "off", "no"].includes(env.INK_OFFLINE?.trim().toLowerCase() ?? "");
