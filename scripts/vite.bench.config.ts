// Production build of the browser harness (mocked backend) for perf benchmarks.
//   npx vite build --mode browser -c scripts/vite.bench.config.ts
//   npx vite preview -c scripts/vite.bench.config.ts --port 4173
import { defineConfig, mergeConfig } from "vite";
import path from "node:path";
import base from "../vite.config.ts";

const root = path.resolve(import.meta.dirname, "..");

export default defineConfig((env) =>
  mergeConfig(base(env), {
    root,
    build: {
      outDir: path.join(root, "dist-bench"),
      emptyOutDir: true,
      rollupOptions: { input: path.join(root, "index.browser.html") },
    },
    preview: { port: 4173, strictPort: true },
  }),
);
