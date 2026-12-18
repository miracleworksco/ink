// Vite's `import code from './x.wgsl?raw'` under `bun test`: the file's text.
import { plugin } from 'bun';

plugin({
  name: 'raw',
  setup(build) {
    build.onLoad({ filter: /\.wgsl$/ }, async (args) => ({ contents: `export default ${JSON.stringify(await Bun.file(args.path).text())};`, loader: 'js' }));
    build.onResolve({ filter: /\?raw$/ }, (args) => ({ path: Bun.resolveSync(args.path.slice(0, -4), args.importer.replace(/[^/]*$/, '')) }));
  },
});
