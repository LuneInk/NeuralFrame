import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import * as gameIdentity from "../ui/src/gameIdentity.ts";
import * as domain from "../ui/src/domain.ts";
import { ensureLanguageReady, needsLanguageLoad, setLanguage, t } from "../ui/src/i18n.ts";

const root = path.resolve(import.meta.dirname, "..");

function resolveLocalImport(fromFile, specifier) {
  let base;
  if (specifier.startsWith("@/")) base = path.resolve(root, "ui/src", specifier.slice(2));
  else if (specifier.startsWith(".")) base = path.resolve(path.dirname(fromFile), specifier);
  else return null;
  for (const candidate of [
    base,
    `${base}.ts`,
    `${base}.tsx`,
    `${base}.js`,
    `${base}.mjs`,
    `${base}.json`,
    path.join(base, "index.ts"),
    path.join(base, "index.tsx"),
    path.join(base, "index.js"),
  ]) {
    if (fs.existsSync(candidate) && fs.statSync(candidate).isFile()) return candidate;
  }
  return null;
}

function collectStaticGraph(entryFile) {
  const visited = new Set();
  const stack = [entryFile];
  while (stack.length) {
    const file = stack.pop();
    if (visited.has(file)) continue;
    visited.add(file);
    if (!/\.(?:[cm]?js|tsx?)$/.test(file)) continue;
    const source = fs.readFileSync(file, "utf8")
      .replace(/\/\*[\s\S]*?\*\//g, "")
      .replace(/(^|[^:])\/\/.*$/gm, "$1");
    for (const match of source.matchAll(/\b(?:import|export)\s+(?!type\b)(?:[\s\S]*?\s+from\s+)?["']([^"']+)["']/g)) {
      const target = resolveLocalImport(file, match[1]);
      if (target && !visited.has(target)) stack.push(target);
    }
  }
  return new Set([...visited].map((file) => path.relative(root, file).replace(/\\/g, "/")));
}

test("first-screen static graph excludes non-home modals, operation dialogs, heavy domain routes, and English catalog", () => {
  const reachable = collectStaticGraph(path.join(root, "ui/src/main.tsx"));
  const forbiddenInEntry = [
    "ui/src/locales/en.json",
    "ui/src/domain.ts",
    "src/shared/install-routes.js",
    "src/core/preset-contract.js",
    "src/core/preset-builds.js",
    "ui/src/presetStorage.ts",
    "ui/src/downloadSources.ts",
    "ui/src/features/BatchScan.tsx",
    "ui/src/features/BatchScan.css",
    "ui/src/features/ManagedUpdatesModal.tsx",
    "ui/src/features/OperationDialogs.tsx",
    "ui/src/features/PreflightChecks.tsx",
    "ui/src/features/PreflightChecks.css",
    "ui/src/features/DownloadAction.tsx",
    "ui/src/features/DownloadAction.css",
    "ui/src/features/previewImpact.ts",
    "ui/src/features/componentVerification.ts",
    "ui/src/Select.tsx",
    "ui/src/components/GlassFields.tsx",
    "ui/src/components/liquid-glass/index.ts",
    "ui/src/components/liquid-glass/glass-action-button.tsx",
    "ui/src/components/liquid-glass/glass-button-group.tsx",
    "ui/src/components/liquid-glass/glass-popup.tsx",
    "ui/src/components/liquid-glass/glass-dropdown-menu.tsx",
  ];
  for (const rel of forbiddenInEntry) {
    assert.equal(reachable.has(rel), false, `expected ${rel} to stay out of ui/src/main.tsx static graph`);
  }
  assert.equal(reachable.has("ui/src/gameIdentity.ts"), true);
  assert.equal(reachable.has("ui/src/features/downloadContext.ts"), true);
});

test("gameIdentity helpers stay identical to domain re-exports", () => {
  assert.equal(domain.launcherLabel, gameIdentity.launcherLabel);
  assert.equal(domain.displayGameName, gameIdentity.displayGameName);
  assert.equal(domain.gamePathKey, gameIdentity.gamePathKey);
  assert.equal(domain.sameExecutable, gameIdentity.sameExecutable);
  assert.equal(domain.gameContainingDirectory, gameIdentity.gameContainingDirectory);
  assert.equal(domain.frameRouteLabels, gameIdentity.frameRouteLabels);
  assert.equal(domain.gameRouteLabels, gameIdentity.gameRouteLabels);
  assert.equal(domain.errorText, gameIdentity.errorText);
  assert.equal(domain.size, gameIdentity.size);
  assert.equal(gameIdentity.errorText(new Error("Error invoking remote method 'x': Error: boom")), "boom");
  assert.equal(gameIdentity.size(1536), "1.5 KB");
});

test("i18n lazy loader API works seamlessly alongside synchronous Node hydration", async () => {
  try {
    assert.equal(needsLanguageLoad("zh"), false);
    assert.equal(needsLanguageLoad("en"), false);
    await ensureLanguageReady("zh");
    await ensureLanguageReady("en");
    setLanguage("en", false);
    assert.equal(t("首页"), "Home");
    setLanguage("zh", false);
    assert.equal(t("首页"), "首页");
  } finally {
    setLanguage("zh", false);
  }
});
