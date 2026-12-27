import type { Game } from "./types";

export function launcherLabel(launcher: string) {
  return launcher === "Added by hand" ? "手动添加" : launcher === "NetEase Games" ? "网易游戏" :
    launcher === "Standalone" ? "独立客户端" : launcher;
}

const han = /\p{Script=Han}/u;
export function displayGameName(game: Game, language: string) {
  if (language !== "zh-CN" || han.test(game.name)) return game.name;
  const aliases = game.searchAliases?.length ? game.searchAliases : game.launcher !== "Steam" && game.cached?.searchAliases;
  if (!aliases || !aliases.length) return game.name;
  // Retain the user's own label even when the binary provides search terms.
  if (game.launcher === "Added by hand") {
    const compact = (s: string) => s.normalize("NFKC").toLowerCase().replace(/[\s:_-]/g, "");
    if (!aliases.some(title => compact(title) === compact(game.name))) return game.name;
  }
  return aliases.find(title => han.test(title)) || game.name;
}

export function gamePathKey(path: string, ownerPath = path) {
  const posix = ownerPath.startsWith("/") && !ownerPath.startsWith("//");
  const normalized = posix ? path : path.replace(/\\/g, "/").toLowerCase();
  return normalized.replace(/\/+$/, "") || (normalized.startsWith("/") ? "/" : "");
}

export function sameExecutable(a?: string | null, b?: string | null, ownerPath?: string) {
  return !!a && !!b && gamePathKey(a, ownerPath) === gamePathKey(b, ownerPath);
}

export function gameContainingDirectory(games: Game[], directory: string) {
  if (!directory) return;
  const target = gamePathKey(directory);
  let owner: Game | undefined;
  let longest = 0;
  for (const game of games) {
    if (!game.dir) continue;
    const root = gamePathKey(game.dir);
    if (root.length > longest && (target === root || target.startsWith(root === "/" ? "/" : root + "/"))) {
      owner = game;
      longest = root.length;
    }
  }
  return owner;
}

export const frameRouteLabels = {
  xemfg: "XeMFG 独立帧生成",
  "xemfg-optiscaler": "XeMFG · OptiScaler 插件",
  optifg: "OptiFG · FSR 帧生成",
  "mfg-scene-feed": "MFG 场景输入（实验性）",
  "mfg-renodx-standalone": "RenoDX MFG Unlock · 独立版",
} as const;

export const gameRouteLabels: Record<string, string> = {
  native: "原生 DLSS（RenoDX）",
  feeder: "Feeder + ReShade",
  renodx: "RenoDX DLSS Tool",
  optiscaler: "OptiScaler DLSS-NR",
  encore: "Encore 新增帧生成（实验性）",
  anr: "ANR FG B20",
  "anr-addon": "ANR FG B20 · OptiScaler Add-on",
  sm86: "Dlssg_for_sm86",
  "sm86-delta": "Dlssg_for_sm86 · 三角洲 / 迈尔斯",
  "wuwa-proxy": "鸣潮兼容路线（version.dll）",
  streamline: "旧版通用预设",
  ...frameRouteLabels,
};

export const errorText = (error: unknown) =>
  (error instanceof Error ? error.message : String(error)).replace(/^Error invoking remote method '[^']+': (?:Error: )?/, "");

export function size(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1048576) return `${Number((bytes / 1024).toFixed(1))} KB`;
  return `${(bytes / 1048576).toFixed(1)} MB`;
}
