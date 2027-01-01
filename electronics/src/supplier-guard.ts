// Preloaded first in every tsci child (runner/tsci.ts). A live supplier request made by tscircuit's own code goes to the
// parent process, which holds the Ink account's key and asks Ink's server; with no lookup asked for, it is refused and
// says how to ask. With INK_OFFLINE nothing leaves this computer. This keeps the vendored code from calling suppliers by
// itself; it is no sandbox for a board's code.
import { isOffline, isSupplier } from "./supplier-lookup.ts";

const broker = process.env.INK_ELECTRONICS_SUPPLIERS;
delete process.env.INK_ELECTRONICS_SUPPLIERS;
const offline = isOffline();
const real = globalThis.fetch;

const guarded = async (input: string | URL | Request, init?: RequestInit): Promise<Response> => {
  let url: URL | undefined;
  try { url = new URL(input instanceof Request ? input.url : String(input)); } catch { /* not an address: fetch says so */ }
  if (url && /^https?:$/.test(url.protocol)) {
    if (offline && !["127.0.0.1", "localhost", "[::1]"].includes(url.hostname)) throw new Error(`INK_OFFLINE is set, so ${url.host} was not asked`);
    if (isSupplier(url)) {
      if (!broker) throw new Error("live supplier lookups are off: run with --parts-engine to make them through your Ink account (INK_CLOUD_API_KEY), or import the part once with ink pcb import");
      const asked = new Request(input, init);
      return real(broker, { method: "POST", signal: init?.signal ?? undefined, body: JSON.stringify({ method: asked.method, url: url.href, body: asked.method === "GET" ? "" : await asked.text() }) });
    }
  }
  return real(input, init);
};
globalThis.fetch = Object.assign(guarded, { preconnect: real.preconnect });
