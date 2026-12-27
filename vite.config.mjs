import { build, defineConfig } from "vite";
import { createHash } from "node:crypto";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
const { version } = JSON.parse(
  readFileSync(new URL("./package.json", import.meta.url), "utf8"),
);
// A standalone preview should not carry a second copy of the desktop
// dictionary. Retain all message templates and the sample panel's labels.
function previewCatalog(root) {
  const overlay = join(root, "src/overlay");
  const sources = [
    join(root, "src/overlay-preview.ts"),
    ...readdirSync(overlay).filter(name => /\.[jt]s$/.test(name)).map(name => join(overlay, name)),
    join(root, "../src/shared/overlay-zh.js"),
  ].map(file => readFileSync(file, "utf8")).join("\n");
  const entries = JSON.parse(readFileSync(join(root, "src/locales/en.json"), "utf8"));
  return JSON.stringify(Object.fromEntries(Object.entries(entries).filter(([key, translation]) =>
    /\{\d+\}|：$/.test(key) || sources.includes(key) || sources.includes(translation))));
}

// Sandboxed file:// frames cannot fetch sibling files. Build the sample
// panel as a closed document. Only this exact script may execute in the frame.
// The HTTP development server keeps its usual module graph and hot reload.
function sandboxedPreview() {
  return {
    name: "sandboxed-overlay-preview",
    apply: "build",
    config(config) {
      delete config.build.rollupOptions.input.overlayPreview;
    },
    async generateBundle() {
      const root = fileURLToPath(new URL("./ui/", import.meta.url));
      const template = readFileSync(new URL("./ui/overlay-preview.html", import.meta.url), "utf8");
      const result = await build({
        configFile: false, root, logLevel: "error",
        define: { "process.env.NODE_ENV": JSON.stringify("production") },
        plugins: [{
          name: "overlay-preview-catalog",
          enforce: "pre",
          load(id) {
            if (id.replaceAll("\\", "/").endsWith("/src/locales/en.json")) return previewCatalog(root);
          },
        }],
        build: {
          write: false, cssCodeSplit: false,
          lib: { entry: fileURLToPath(new URL("./ui/src/overlay-preview.ts", import.meta.url)),
            name: "OverlayPreview", formats: ["iife"] },
          rollupOptions: { output: { codeSplitting: false } },
        },
      });
      const { output } = Array.isArray(result) ? result[0] : result;
      const script = output.find(item => item.type === "chunk" && item.isEntry)?.code;
      const style = output.find(item => item.fileName.endsWith(".css"))?.source;
      if (!script || !style) throw Error("Missing self-contained preview assets");
      const code = script.replace(/<\/script/gi, "<\\/script").replace(/\r\n?/g, "\n");
      const digest = createHash("sha256").update(code).digest("base64");
      const html = template.replace("script-src 'self'", `script-src 'sha256-${digest}'`)
        .replace("</head>", () => `<style>${style}</style></head>`)
        .replace(/<script type="module" src="\/src\/overlay-preview\.ts"><\/script>/, () => `<script>${code}</script>`);
      this.emitFile({ type: "asset", fileName: "overlay-preview.html", source: html });
    },
  };
}

export default defineConfig({
  root: "ui",
  base: "./",
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./ui/src", import.meta.url)),
    },
  },
  plugins: [tailwindcss(), react(), sandboxedPreview(), {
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
    outDir: "../src/ui-dist",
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
