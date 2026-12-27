import reno, { type RenoSettings } from "../../../src/shared/renodx-mfg.js";
import type { GraphicsRouteStatus, Library } from "../types.ts";

export const renoEngines = { dlssg:"NVIDIA DLSS-G", xmx:"XeMFG DLSS-G", cuda:"XeMFG CUDA" };

// Both the readout and the editor merge disk state with drafts. Keep status
// metadata (paths, detection flags, versions) out of IPC and portable presets.
export function renoSettings(values: Partial<GraphicsRouteStatus>): RenoSettings {
  const changes = Object.fromEntries(Object.keys(reno.defaults).flatMap(name => {
    const value = values[name as keyof RenoSettings];
    return value == null ? [] : [[name, value]];
  }));
  return { ...reno.defaults, ...reno.parse(changes) };
}

export function renoPackages(library?:Library) {
  return library?.packages.filter(pkg => pkg.component === reno.route &&
    pkg.present && pkg.compatibility?.gameSelectable) || [];
}

export function renoMultiplier(g:RenoSettings, tr:(source:string, values?:unknown[])=>string) {
  if (g.renoEngine === "dlssg" && g.dynamic)
    return g.dynamicMax ? tr("动态 · 最高 {0}×", [g.dynamicMax]) : tr("动态倍率");
  const multiplier = g.renoEngine === "cuda" ? g.xeMultiplier : g.multiplier;
  return multiplier ? multiplier+"×" : tr("跟随游戏");
}

export const renoInputs = {
  native: "原生 DLSS-G",
  streamline: "游戏自带 Streamline",
  dlss: "游戏自带 DLSS",
  scene: "场景输入（实验性）",
};
