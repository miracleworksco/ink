// A benchmark driver for browser.test.ts: launches a browser, says {pid, dir}, then ends as
// argv[2] says: 'wait' (until killed), 'throw' (an uncaught error), 'exit' (process.exit(0)).
import { launch } from '../bench/browser.mjs';

const b = await launch({ webgpu: false });
console.log(JSON.stringify({ pid: b.pid, dir: b.dir }));
const how = process.argv[2];
if (how === 'throw') setTimeout(() => { throw new Error('the benchmark broke'); }, 100);
else if (how === 'exit') setTimeout(() => process.exit(0), 100);
else setInterval(() => {}, 1000);
