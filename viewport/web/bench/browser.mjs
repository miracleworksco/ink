// A browser for WebGPU benchmarks and tests, gone however the script that
// started it ends: returned normally, threw, was interrupted, or was killed.
// From the web directory with Bun or Node:
//
//   import { launch } from './bench/browser.mjs';
//   const browser = await launch();     // headless, WebGPU on (Metal on macOS, Vulkan on Linux)
//   try {
//     // CDP at browser.wsEndpoint: puppeteer.connect({ browserWSEndpoint }), or by hand
//   } finally {
//     await browser.close();
//   }
//
// The browser is the one named by `executable` or INK_BROWSER, else Chrome for
// Testing CHROME_FOR_TESTING in INK_BROWSER_CACHE (~/.cache/ink/browsers; put
// there by `node bench/browser.mjs install`), else on Linux
// /usr/bin/chromium. Never the installed Google Chrome on its own: it updates
// itself between runs, and on macOS each launch clones the whole app into the
// temp folder (com.google.Chrome.code_sign_clone), a clone a killed Chrome
// never removes.
//
// It runs in its own process group with a fresh profile. close(), process
// exit (an uncaught error included) and SIGINT, SIGTERM and SIGHUP kill that
// group and remove the profile; a watchdog does the same within a second or
// two when the script dies without a word (SIGKILL, a lost terminal).

import { spawn, spawnSync } from 'node:child_process';
import { closeSync, existsSync, mkdtempSync, openSync, readFileSync, rmSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const CHROME_FOR_TESTING = '159.0.8154.59';
const BROWSERS_CLI = '@puppeteer/browsers@3.3.3';

export const cacheDir = () => process.env.INK_BROWSER_CACHE || join(homedir(), '.cache', 'ink', 'browsers');

const testing = {
  'darwin-arm64': ['mac_arm', 'chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing'],
  'darwin-x64': ['mac', 'chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing'],
  'linux-x64': ['linux', 'chrome-linux64/chrome'],
}[`${process.platform}-${process.arch}`];

/** The browser to launch: `executable`, else INK_BROWSER, else Chrome for Testing, else (Linux) Chromium. */
export function findBrowser(executable = process.env.INK_BROWSER) {
  if (executable) {
    if (!existsSync(executable)) throw new Error(`no browser at ${executable}`);
    return executable;
  }
  const candidates = testing ? [join(cacheDir(), 'chrome', `${testing[0]}-${CHROME_FOR_TESTING}`, testing[1])] : [];
  if (process.platform === 'linux') candidates.push('/usr/bin/chromium', '/usr/bin/chromium-browser');
  const found = candidates.find((c) => existsSync(c));
  if (found) return found;
  throw new Error(
    `no browser for benchmarks or tests: install Chrome for Testing ${CHROME_FOR_TESTING} with ` +
      `\`node ${fileURLToPath(import.meta.url)} install\`, or name one in INK_BROWSER. ` +
      `The installed Google Chrome is not used unless named: it updates itself, and on macOS leaves a copy of itself in the temp folder at every launch.`,
  );
}

/** Puts Chrome for Testing CHROME_FOR_TESTING in the cache; returns its path. */
export function install() {
  const r = spawnSync('npx', ['-y', BROWSERS_CLI, 'install', `chrome@${CHROME_FOR_TESTING}`, '--path', cacheDir()], { stdio: 'inherit' });
  if (r.status !== 0) throw new Error(`installing Chrome for Testing failed (${r.error?.message ?? `exit ${r.status}`})`);
  return findBrowser('');
}

/** WebGPU on the machine's GPU: Metal on macOS, Vulkan on a Linux GPU workstation. */
export const webgpuArgs = () => [
  '--enable-unsafe-webgpu',
  '--enable-webgpu-developer-features',
  '--ignore-gpu-blocklist',
  ...(process.platform === 'linux' ? ['--enable-features=Vulkan', '--use-angle=vulkan'] : []),
];

// Each browser this process started and not yet closed: pid -> sync cleanup.
const live = new Map();
let hooked = false;

function hook() {
  if (hooked) return;
  hooked = true;
  process.on('exit', () => {
    for (const end of [...live.values()]) end();
  });
  for (const sig of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
    const on = () => {
      for (const end of [...live.values()]) end();
      process.off(sig, on);
      // Ours was the only handler: end as the signal would have without it.
      if (process.listenerCount(sig) === 0) process.kill(process.pid, sig);
    };
    process.on(sig, on);
  }
}

const alive = (pid) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch (e) {
    return e.code === 'EPERM';
  }
};
const killGroup = (pid, sig) => {
  try {
    process.kill(-pid, sig);
  } catch {}
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Waits for the script (pid $1) or the browser (group $2) to go; if the script went first, kills
// the group and removes the folder ($3). Its own session, so a lost terminal's SIGHUP misses it.
const WATCHDOG = `
while kill -0 "$1" 2>/dev/null && kill -0 "$2" 2>/dev/null; do sleep 1; done
kill -0 "$1" 2>/dev/null && exit 0
kill -TERM -"$2" 2>/dev/null; sleep 2; kill -KILL -"$2" 2>/dev/null
rm -rf "$3"
`;

/**
 * Launches a browser (findBrowser(executable)) with a fresh profile and remote debugging on a free
 * port. Returns { wsEndpoint, port, pid, dir, executable, close }; close() is idempotent.
 */
export async function launch({ executable, args = [], headless = true, webgpu = true, timeoutMs = 30_000 } = {}) {
  const exe = findBrowser(executable);
  const dir = mkdtempSync(join(tmpdir(), 'ink-browser-'));
  const profile = join(dir, 'profile');
  const log = openSync(join(dir, 'browser.log'), 'w');
  const flags = [
    `--user-data-dir=${profile}`,
    '--remote-debugging-port=0',
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-background-networking',
    '--disable-component-update',
    '--disable-sync',
    '--password-store=basic',
    '--use-mock-keychain',
    ...(headless ? ['--headless=new'] : []),
    // Chromium will not start as root with its sandbox (a CI container).
    ...(process.platform === 'linux' && process.getuid?.() === 0 ? ['--no-sandbox'] : []),
    ...(webgpu ? webgpuArgs() : []),
    ...args,
    'about:blank',
  ];
  let child;
  try {
    // detached: its own process group (and session), so the group is it and its helpers alone.
    child = spawn(exe, flags, { detached: true, stdio: ['ignore', log, log] });
  } finally {
    closeSync(log);
  }
  const pid = child.pid;
  let exited = false;
  const gone = new Promise((r) => child.once('exit', () => r((exited = true))));
  child.once('error', () => {});
  child.unref();
  if (!pid) {
    rmSync(dir, { recursive: true, force: true });
    throw new Error(`could not start ${exe}`);
  }
  const watchdog = spawn('/bin/sh', ['-c', WATCHDOG, 'ink-browser-watchdog', String(process.pid), String(pid), dir], { detached: true, stdio: 'ignore' });
  watchdog.unref();

  let closed = false;
  const endNow = () => {
    if (closed) return;
    closed = true;
    live.delete(pid);
    killGroup(pid, 'SIGKILL');
    if (watchdog.pid) killGroup(watchdog.pid, 'SIGKILL');
    rmSync(dir, { recursive: true, force: true });
  };
  hook();
  live.set(pid, endNow);

  const close = async () => {
    if (closed) return;
    killGroup(pid, 'SIGTERM');
    if (!exited) {
      let timer;
      await Promise.race([gone, new Promise((resolve) => { timer = setTimeout(resolve, 3000); })]);
      clearTimeout(timer);
    }
    for (let i = 0; i < 20 && alive(-pid); i++) await sleep(50); // helpers after the main process
    endNow();
  };

  // Chrome writes the port it took (and the browser target's path) to DevToolsActivePort.
  const portFile = join(profile, 'DevToolsActivePort');
  for (const end = Date.now() + timeoutMs; ; ) {
    if (existsSync(portFile)) {
      const [port, path] = readFileSync(portFile, 'utf8').split('\n');
      if (port && path) return { wsEndpoint: `ws://127.0.0.1:${port}${path}`, port: Number(port), pid, dir, executable: exe, close };
    }
    if (exited || Date.now() > end) {
      let out = '';
      try {
        out = readFileSync(join(dir, 'browser.log'), 'utf8').slice(-2000);
      } catch {}
      await close();
      throw new Error(`${exe} ${exited ? 'exited' : `did not open its debugging port in ${timeoutMs} ms`}:\n${out}`);
    }
    await sleep(50);
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1] && process.argv[2] === 'install') {
  console.log(install());
}
