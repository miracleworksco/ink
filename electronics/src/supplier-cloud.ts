// Ink's client for live supplier data (JLCPCB, LCSC, DigiKey, Mouser, TI): every search and lookup goes to Ink's server
// under the user's Ink account, and only when a command asked for one. The key stays in this process: a tsci child, which
// runs a board's code, is given the address of a broker here that takes supplier-lookup.ts's few lookups and nothing else.
import { randomBytes } from "node:crypto";
import { isOffline, type Lookup, lookupOf, type Supplier } from "./supplier-lookup.ts";

type Env = Record<string, string | undefined>;
const DEFAULT_URL = "https://inkbuild.com/api/v1";
const OFF = new Set(["", "off", "false", "0", "none", "disabled"]);
const WITHOUT = "Checks, builds and exports without --parts-engine, and parts already imported, need no account.";
/** The most lookups one run makes, and at once. A board of 200 parts makes about 600. */
const MOST = 2000, AT_ONCE = 8;

/** Ink's answer that no other request in this run will change: no account, or no such service. */
export class SupplierAccess extends Error {}

export function refuseOffline(what: string, env: Env = process.env) {
  if (isOffline(env)) throw new Error(`INK_OFFLINE is set, so ${what} is off`);
}

/** Where to ask, and as whom; or an error saying what to set. */
export function cloudAccess(env: Env = process.env): { url: string; key: string } {
  if (isOffline(env)) throw new SupplierAccess(`INK_OFFLINE is set, so live supplier data is off. ${WITHOUT}`);
  // A managed workspace stays private even before its project grant is configured.
  if (["1", "true"].includes(env.INK_PRIVATE_WORKSPACE?.trim() ?? "") ||
      env.INK_PROJECT_SYNC_GRANT_FILE !== undefined || env.INK_PROJECT_SYNC_API_URL !== undefined) {
    throw new SupplierAccess(`This is a managed private workspace, so live supplier data is off. ${WITHOUT}`);
  }
  const set = (env.INK_CLOUD_API_URL ?? DEFAULT_URL).trim();
  if (OFF.has(set.toLowerCase())) throw new SupplierAccess(`INK_CLOUD_API_URL turns Ink's server off, so live supplier data is off. ${WITHOUT}`);
  let u: URL | undefined;
  try { u = new URL(set); } catch { /* said below */ }
  const safe = u && (u.protocol === "https:" || (u.protocol === "http:" && ["localhost", "127.0.0.1", "[::1]"].includes(u.hostname)));
  if (!u || !safe || u.username || u.password || u.search || u.hash) throw new SupplierAccess("INK_CLOUD_API_URL must be an https address, such as https://inkbuild.com/api/v1 (http only on this computer), with no user, query or fragment");
  const key = env.INK_CLOUD_API_KEY?.trim().replace(/^Bearer\s+/i, "") ?? "";
  if (!key) throw new SupplierAccess(`Live supplier data needs an Ink account: set INK_CLOUD_API_KEY to an API key made at https://inkbuild.com/account#keys. ${WITHOUT}`);
  if (!/^[\x21-\x7e]{1,8192}$/.test(key)) throw new SupplierAccess("INK_CLOUD_API_KEY is not an API key: it is one word of plain characters");
  return { url: `${u.origin}${u.pathname.replace(/\/+$/, "") || "/api/v1"}`, key };
}

/** An environment for a child or worker: no account key or grant, and tscircuit's suppliers at the addresses the guard knows. */
export function childEnv(env: Env = process.env): Env {
  return Object.fromEntries(Object.entries(env).filter(([k]) => !/^(INK_CLOUD_API_KEY|INK_PROJECT_SYNC_GRANT_FILE|INK_ELECTRONICS_SUPPLIERS|TSCIRCUIT_(JLCSEARCH|DIGIKEY|MOUSER)_BASE_URL)$/i.test(k)));
}

/** A question to Ink's server. Over the account's rate, it waits as long as the server says and asks again. */
async function ask(access: { url: string; key: string }, path: string, body: object): Promise<any> {
  for (let attempt = 0; ; attempt++) {
    let r: Response;
    try {
      // Never followed: a redirect would take the key along.
      r = await fetch(`${access.url}/electronics/suppliers/${path}`, { method: "POST", redirect: "manual", signal: AbortSignal.timeout(75_000), headers: { authorization: `Bearer ${access.key}`, "content-type": "application/json" }, body: JSON.stringify(body) });
    } catch (e) {
      throw new Error(`Ink's server did not answer (${(e as Error).message})`);
    }
    if (r.status === 429 && attempt < 3) {
      await r.body?.cancel();
      await Bun.sleep(1000 * Math.min(60, Math.max(1, Number(r.headers.get("retry-after")) || 5)));
      continue;
    }
    const answer: any = await r.json().catch(() => undefined);
    if (r.ok && answer && typeof answer === "object") return answer;
    if (r.status === 401 || r.status === 403) throw new SupplierAccess("Ink's server did not accept INK_CLOUD_API_KEY. Make a new API key at https://inkbuild.com/account#keys");
    if (r.status === 404) throw new SupplierAccess(`${access.url} offers no supplier lookups. Check INK_CLOUD_API_URL`);
    throw new Error(typeof answer?.error === "string" ? answer.error : `Ink's server answered HTTP ${r.status}`);
  }
}

export interface SupplierSearch { found: Partial<Record<Supplier, Record<string, any>[]>>; sourceErrors: { source: string; message: string }[]; retriedAs?: string }

/** A search of the suppliers named, as their own records. */
export async function searchSuppliers(o: { query: string; sources: Supplier[]; limit: number }): Promise<SupplierSearch> {
  const a = await ask(cloudAccess(), "search", o);
  if (!a.found || !Array.isArray(a.sourceErrors)) throw new Error("Ink's server gave an answer this version does not know");
  return a;
}

/** Runs a tsci child that may make lookups: `env` is what to add to its environment, `failure` why the last one failed. */
export async function withSuppliers<T>(run: (o: { env: Record<string, string>; failure: () => string | undefined }) => Promise<T>): Promise<T> {
  const access = cloudAccess();
  const path = `/${randomBytes(24).toString("hex")}`;
  const answers = new Map<string, Promise<string>>(), waiting: (() => void)[] = [];
  let refused: SupplierAccess | undefined, failure: string | undefined, asking = 0;
  const look = async (l: Lookup) => {
    while (asking >= AT_ONCE) await new Promise<void>((go) => waiting.push(go));
    asking++;
    try {
      if (refused) throw refused;
      return JSON.stringify((await ask(access, "lookup", l)).answer);
    } finally {
      asking--;
      waiting.shift()?.();
    }
  };
  const server = Bun.serve({
    hostname: "127.0.0.1", port: 0, idleTimeout: 255, maxRequestBodySize: 1 << 16,
    async fetch(req) {
      if (req.method !== "POST" || new URL(req.url).pathname !== path) return new Response("not found", { status: 404 });
      // An error is words, never JSON: tscircuit reads any JSON as an answer, whatever its status.
      try {
        const { method, url, body } = await req.json() as Record<string, unknown>;
        const l = lookupOf(String(method), String(url), String(body));
        if (!l) return new Response("Ink offers no such supplier lookup", { status: 400 });
        const key = JSON.stringify(l);
        if (!answers.has(key) && answers.size >= MOST) return new Response(`more than ${MOST} supplier lookups in one run`, { status: 429 });
        if (!answers.has(key)) answers.set(key, look(l));
        return new Response(await answers.get(key)!, { headers: { "content-type": "application/json" } });
      } catch (e) {
        if (e instanceof SupplierAccess) refused = e;
        failure = (e as Error).message;
        return new Response(failure, { status: 502 });
      }
    },
  });
  try {
    // The broker is on this computer, whatever proxy the web is behind.
    const direct = [process.env.NO_PROXY ?? process.env.no_proxy, "127.0.0.1"].filter(Boolean).join(",");
    const result = await run({ env: { INK_ELECTRONICS_SUPPLIERS: `http://127.0.0.1:${server.port}${path}`, NO_PROXY: direct, no_proxy: direct }, failure: () => failure });
    if (refused) throw refused;
    return result;
  } finally {
    server.stop(true);
  }
}
