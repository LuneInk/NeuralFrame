import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
const native = process.env.NEURALFRAME_NATIVE_UI === "1";
const { version } = JSON.parse(
  readFileSync(new URL("./package.json", import.meta.url), "utf8"),
);
export default defineConfig({
  root: "ui",
  base: "./",
  plugins: [react(), native && {
    name: "neuralframe-webview2",
    apply: "build",
    transformIndexHtml(html,ctx) {
      // Only the desktop and the companion panel use IPC. Keep Electron and
      // the static design preview on their original restrictive policies.
      if (!/\/(?:index|overlay-panel)\.html$/.test(ctx.path)) return html;
      if (!html.includes("connect-src 'none'")) throw Error("Unexpected desktop content security policy");
      return html.replace("connect-src 'none'", "connect-src ipc: http://ipc.localhost")
        .replace("img-src 'self' file:", "img-src 'self' nf-art: http://nf-art.localhost");
    },
  }, {
    name: "electron-dev-entry-refresh",
    apply: "serve",
    configureServer(server) {
      server.middlewares.use((req, _res, next) => {
        const entry = req.url?.split("?")[0];
        if (!["/assets/main.js", "/assets/overlaySurface.js", "/overlay-preview.html"].includes(entry)) return next();
        const bundle = server.environments.client.bundledDev;
        if (!bundle?.hasBuildOutput || !bundle.devEngine?.ensureLatestBuildOutput) return next();
        // Electron loads its main HTML from file:// for local artwork. On a
        // refresh or first iframe visit, serve the current Rolldown output
        // without Vite's interim page and its reload of every open window.
        bundle.devEngine.ensureLatestBuildOutput().then(() => next(), next);
      });
    },
  }],
  define: { __APP_VERSION__: JSON.stringify(version) },
  server: { host: "127.0.0.1", port: 5173, strictPort: true },
  build: {
    outDir: native ? "../src-tauri/ui-dist" : "../src/ui-dist",
    emptyOutDir: true,
    rollupOptions: {
      input: {
        main: fileURLToPath(new URL("./ui/index.html", import.meta.url)),
        overlaySurface: fileURLToPath(new URL("./ui/overlay-panel.html", import.meta.url)),
        overlayPreview: fileURLToPath(
          new URL("./ui/overlay-preview.html", import.meta.url),
        ),
      },
    },
  },
});
