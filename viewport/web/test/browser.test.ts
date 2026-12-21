// bench/browser.mjs leaves no browser and no profile behind, however its driver ends. A stand-in
// browser (a shell that writes DevToolsActivePort and keeps a helper in its group) by default;
// also the real one where findBrowser() has one (Chrome for Testing installed, or INK_BROWSER).
import { afterAll, describe, expect, test } from 'bun:test';
import { spawn, spawnSync } from 'node:child_process';
import { chmodSync, existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { findBrowser, launch } from '../bench/browser.mjs';

const fakeDir = mkdtempSync(join(tmpdir(), 'ink-fake-browser-'));
afterAll(() => rmSync(fakeDir, { recursive: true, force: true }));
const fake = join(fakeDir, 'browser');
writeFileSync(
  fake,
  `#!/bin/sh
for a; do case $a in --user-data-dir=*) d=\${a#--user-data-dir=};; esac; done
mkdir -p "$d"
sleep 1000 &
printf '9\\n/devtools/browser/fake\\n' > "$d/DevToolsActivePort"
wait
`,
);
chmodSync(fake, 0o755);

let real: string | undefined;
try {
  real = findBrowser();
} catch {}

const node = spawnSync('node', ['--version']).status === 0 ? 'node' : undefined;
const runtimes = [process.execPath, ...(node ? [node] : [])];
const browsers = [fake, ...(real ? [real] : [])];

/** The processes in group `pgid`. */
const group = (pgid: number) =>
  spawnSync('ps', ['-A', '-o', 'pid=,pgid='], { encoding: 'utf8' })
    .stdout.trim()
    .split('\n')
    .map((l) => l.trim().split(/\s+/).map(Number))
    .filter(([, g]) => g === pgid);

async function gone(pgid: number, dir: string, ms: number) {
  for (const end = Date.now() + ms; Date.now() < end; await Bun.sleep(100)) if (group(pgid).length === 0 && !existsSync(dir)) return;
  throw new Error(`after ${ms} ms: ${group(pgid).length} processes left in the browser's group; profile ${existsSync(dir) ? 'left' : 'removed'}`);
}

async function drive(runtime: string, browser: string, how: string) {
  const driver = spawn(runtime, [join(import.meta.dir, 'browser-driver.mjs'), how], {
    env: { ...process.env, INK_BROWSER: browser },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let out = '';
  let err = '';
  driver.stderr.on('data', (d) => (err += d));
  const exited = new Promise<number | string | null>((r) => driver.once('exit', (code, sig) => r(sig ?? code)));
  const line = await new Promise<string>((resolve, reject) => {
    driver.stdout.on('data', (d) => {
      out += d;
      if (out.includes('\n')) resolve(out.split('\n')[0]);
    });
    driver.once('exit', () => reject(new Error(`driver ended before launching: ${err}`)));
  });
  const { pid, dir } = JSON.parse(line) as { pid: number; dir: string };
  expect(group(pid).length).toBeGreaterThan(0);
  expect(existsSync(dir)).toBe(true);
  return { driver, pid, dir, exited };
}

for (const browser of browsers) {
  describe(browser === fake ? 'a stand-in browser' : `the browser at ${browser}`, () => {
    test('close removes the group and profile and can be repeated', async () => {
      const b = await launch({ executable: browser, webgpu: false });
      await b.close();
      await b.close();
      await gone(b.pid, b.dir, 5000);
    }, 30_000);
    for (const runtime of runtimes) {
      const on = runtime === process.execPath ? 'bun' : 'node';
      for (const sig of ['SIGTERM', 'SIGINT', 'SIGHUP'] as const) {
        test(`is gone when the ${on} driver gets ${sig}`, async () => {
          const { driver, pid, dir, exited } = await drive(runtime, browser, 'wait');
          driver.kill(sig);
          expect(await exited).toBe(sig);
          await gone(pid, dir, 5000);
        }, 30_000);
      }
      for (const how of ['throw', 'exit']) {
        test(`is gone when the ${on} driver ends with ${how}`, async () => {
          const { pid, dir, exited } = await drive(runtime, browser, how);
          await exited;
          await gone(pid, dir, 5000);
        }, 30_000);
      }
      test(`is gone when the ${on} driver is killed outright (SIGKILL)`, async () => {
        const { driver, pid, dir, exited } = await drive(runtime, browser, 'wait');
        driver.kill('SIGKILL');
        await exited;
        await gone(pid, dir, 10_000);
      }, 30_000);
    }
  });
}
