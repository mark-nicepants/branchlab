import { defineConfig } from "vite";
import react, { reactCompilerPreset } from "@vitejs/plugin-react";
import babel from "@rolldown/plugin-babel";
import tailwindcss from "@tailwindcss/vite";
import path from "node:path";

const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(({ mode }) => ({
  // React Compiler via the Babel route (plugin-react's oxc `compiler` option
  // is still marked experimental). Additive: existing memo/useMemo stay; the
  // react-hooks lint rules flag anything that makes the compiler bail out.
  plugins: [
    react(),
    babel({ presets: [reactCompilerPreset()] }),
    tailwindcss(),
  ],

  resolve: {
    alias: [
      { find: "@", replacement: path.resolve(import.meta.dirname, "./src") },
      // In browser debug mode, swap the Tauri IPC API and events for their
      // mock implementations. The regexes match every relative import form
      // used across the tree (./lib/api, ../lib/api, …, and ./api from inside
      // src/lib itself) and
      // nothing else (anchored, so lib/api.mock is untouched).
      ...(mode === "browser"
        ? [
            {
              find: /^((\.\.\/)*(\.\/)?lib\/api|\.\/api)$/,
              replacement: path.resolve(
                import.meta.dirname,
                "./src/lib/api.mock.ts",
              ),
            },
            {
              find: /^((\.\.\/)*(\.\/)?lib\/events|\.\/events)$/,
              replacement: path.resolve(
                import.meta.dirname,
                "./src/lib/events.mock.ts",
              ),
            },
          ]
        : []),
    ],
  },

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    // Bind IPv4 explicitly. With `false`, Node >=17 resolves `localhost` to
    // `::1` and Vite listens IPv6-only, but macOS WKWebView loads devUrl over
    // IPv4 (127.0.0.1) first -> connection refused -> blank/hanging window.
    host: host || "127.0.0.1",
    // Mirror the WebView/browser console into the terminal so `dev:browser`
    // (and `tauri dev`) surface runtime errors without opening devtools.
    forwardConsole: true,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
}));
