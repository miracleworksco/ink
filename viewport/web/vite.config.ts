import { defineConfig } from 'vite';
import path from 'node:path';

export default defineConfig({
  server: {
    fs: {
      // Allow importing shared WGSL shaders directly from ../src/
      allow: [path.resolve(__dirname, '..')],
    },
  },
  build: {
    target: 'es2022',
  },
});
