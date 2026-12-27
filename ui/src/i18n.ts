import { useSyncExternalStore } from "react";
import { readStorage, writeStorage } from "./storage.ts";

export type Language = "zh" | "en";

type PatternEntry = {
  source: string;
  target: string;
  prefix: string;
  suffix: string;
  pattern?: RegExp;
  order?: string[];
};

let catalog: Record<string, string> | null = null;
let reverse: Map<string, string> | null = null;
const patterns: Record<Language, PatternEntry[]> = { zh: [], en: [] };
let prefixes: [string, string][] | null = null;
let catalogVersion = 0;
let catalogLoading: Promise<void> | null = null;

let current: Language = readStorage("neuralframe.language") === "en" ? "en" : "zh";
const listeners = new Set<() => void>();

const escape = (value: string) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

function notifyListeners() {
  for (const listener of listeners) listener();
}

export function installCatalog(entries: Record<string, string>) {
  if (catalog) return;
  catalog = entries;
  reverse = new Map();
  const ambiguous = new Set<string>();
  for (const [zh, en] of Object.entries(catalog)) {
    if (reverse.has(en)) ambiguous.add(en);
    else reverse.set(en, zh);
    if (!/\{\d+\}/.test(zh)) continue;
    for (const lang of ["en", "zh"] as const) {
      const [source, target] = lang === "en" ? [zh, en] : [en, zh];
      patterns[lang].push({
        source, target,
        prefix: source.slice(0, source.indexOf("{")),
        suffix: source.slice(source.lastIndexOf("}") + 1),
      });
    }
  }
  // Never let JSON key order decide which unrelated Chinese label is meant.
  for (const english of ambiguous) reverse.delete(english);
  patterns.zh = patterns.zh.filter(entry => !ambiguous.has(entry.source));
  prefixes = Object.entries(catalog).filter(
    ([zh, en]) => zh.endsWith("：") && en.endsWith(": "),
  );
  catalogVersion++;
}

// Node consumers use the synchronous translation API immediately. The
// browser must not pull the dictionary into the main entry's static imports.
if (typeof window === "undefined") {
  type NodeModule = { createRequire(url: string): (path: string) => Record<string, string> };
  const runtime = globalThis as { process?: { getBuiltinModule(id: "node:module"): NodeModule } };
  const mod = runtime.process?.getBuiltinModule?.("node:module");
  if (mod) installCatalog(mod.createRequire(import.meta.url)("./locales/en.json"));
}

export function needsLanguageLoad(language: string = current): boolean {
  return language === "en" && catalog === null;
}

export function loadEnglishCatalog(): Promise<void> {
  if (catalog !== null) return Promise.resolve();
  catalogLoading ||= import("./locales/en.json").then(
    (module) => {
      installCatalog(module.default as Record<string, string>);
      catalogLoading = null;
      if (current === "en") notifyListeners();
    },
    (error) => {
      catalogLoading = null;
      throw error;
    },
  );
  return catalogLoading;
}

export function ensureLanguageReady(language: string = current): Promise<void> {
  return language === "en" ? loadEnglishCatalog() : Promise.resolve();
}

export function locale() {
  return current === "en" ? "en-US" : "zh-CN";
}

function interpolate(text: string, values: unknown[]): string {
  if (!values.length) return text;
  return text.replace(/\{(\d+)\}/g, (token, i) =>
    i in values
      ? typeof values[i] === "string"
        ? t(values[i] as string)
        : String(values[i] ?? "")
      : token,
  );
}

export function t(
  source: string | null | undefined,
  values: unknown[] = [],
): string {
  if (!source) return "";
  if (!catalog) return interpolate(source, values);
  // Most Chinese UI strings are already exact catalog keys. Avoid walking every
  // dynamic backend-message pattern on each render; retain that fallback for
  // interpolated messages which are not exact keys.
  if (current === "zh" && !values.length && Object.hasOwn(catalog, source))
    return source;
  let result =
    current === "en"
      ? Object.hasOwn(catalog, source) ? catalog[source] : source
      : reverse!.get(source) || source;
  if (!values.length && result === source) {
    if (current === "en" && !/\p{Script=Han}/u.test(source)) return source;
    for (const entry of patterns[current]) {
      if (!source.startsWith(entry.prefix) || !source.endsWith(entry.suffix)) continue;
      entry.pattern ??= new RegExp("^" + entry.source.split(/(\{\d+\})/).map(part =>
        /^\{\d+\}$/.test(part) ? "([\\s\\S]*?)" : escape(part)).join("") + "$");
      const match = source.match(entry.pattern);
      if (!match) continue;
      const order = entry.order ??= [...entry.source.matchAll(/\{(\d+)\}/g)].map(m => m[1]);
      return entry.target.replace(/\{(\d+)\}/g, (_, i) => {
        const value = match[order.indexOf(i) + 1] || "";
        return value === source ? value : t(value);
      });
    }
    for (const [zh, en] of prefixes!) {
      const from = current === "en" ? zh : en;
      if (source.startsWith(from))
        return (current === "en" ? en : zh) + source.slice(from.length);
    }
  }
  return interpolate(result, values);
}

// User-defined names can look like translated status messages. Translate
// the template once, leaving names (including "$&" and "{0}") untouched.
export function tWithLiterals(source: string, values: readonly (string | number)[]) {
  return t(source).replace(/\{(\d+)\}/g, (token, i) => i in values ? String(values[i]) : token);
}

// Reuse formatters across rows, including local calendar dates in the catalog.
const dateFormats = new Map<string, Intl.DateTimeFormat>();
export function dateTime(value: string | number | Date, hideTime = false) {
  const date = new Date(value);
  if (Number.isNaN(date.valueOf())) return "—";
  // An editorial date has no local time. Keep the same calendar day in every time zone.
  const dateOnly = typeof value === "string" && /^\d{4}-\d{2}-\d{2}$/.test(value);
  const key = locale() + (dateOnly ? "-date" : hideTime ? "-local-date" : "-time");
  let format = dateFormats.get(key);
  if (!format) {
    format = new Intl.DateTimeFormat(locale(), {
      dateStyle: "medium",
      ...(dateOnly ? { timeZone: "UTC" } : hideTime ? {} : { timeStyle: "medium" }),
    });
    dateFormats.set(key, format);
  }
  return format.format(date);
}

export function setLanguage(value: string, persist = true) {
  const next: Language = value === "en" ? "en" : "zh";
  const changed = next !== current;
  current = next;
  if (persist) writeStorage("neuralframe.language", current);
  if (typeof document !== "undefined") document.documentElement.lang = locale();
  const updateTray = () => {
    if (persist && typeof window !== "undefined")
      void window.lab
        ?.setTrayLabels?.({ show: t("打开 NeuralFrame"), quit: t("退出") })
        .catch(() => {});
  };
  if (next === "en" && catalog === null) {
    void loadEnglishCatalog().then(updateTray).catch(() => {});
  } else {
    updateTray();
  }
  if (changed) notifyListeners();
}

const subscribeLanguage = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
const getLanguageSnapshot = () => `${current}:${current === "en" ? catalogVersion : 0}`;

export function useLanguage(): Language {
  useSyncExternalStore(subscribeLanguage, getLanguageSnapshot);
  return current;
}
