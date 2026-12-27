import type { MotionPreference, MotionQuality } from "./motionPreferences.ts";

export interface MotionEnvironment {
  memoryGB?: number;
  logicalCores?: number;
  onBattery?: boolean;
}

export interface TierInput extends MotionEnvironment {
  /** Undefined before first interaction, empty for a masked adapter, null when unavailable. */
  renderer?: string | null;
  safeGraphics?: boolean;
  accessibility?: boolean;
  constrained?: boolean;
  preference: MotionPreference;
}

// Use the adapter behind the lens itself. Device inventories on hybrid systems
// can contain a faster, idle GPU as well as a fallback software renderer.
export function rendererLabel(raw: string) {
  return raw.slice(0, 512).trim()
    .replace(/^ANGLE\s*\([^,]*,\s*/i, "")
    .replace(/\s*(?:\(0x[\da-f]+\)|\bDirect3D\d*|\bD3D\d+|\bvs_\d|,\s*(?:OpenGL|Vulkan|Metal)).*$/i, "")
    .replace(/\s*\((?:R|TM)\)/gi, "").replace(/\s+/g, " ").trim().slice(0, 96);
}

const software = /swiftshader|microsoft basic (?:render|display)|\bwarp\b|llvmpipe|softpipe|software (?:rasterizer|renderer)|lavapipe/i;
const legacy = /\bHD (?:graphics )?(?:[23456]\d{3}|[45]\d{2}|6[0123]\d)\b|\bGTX [79]\d{2}/i;
const modern = /\bRTX (?:[2345]0\d{2}|A\d{4})(?!\d)|\bRX (?:6[6-9]\d{2}|[79]\d{3})(?!\d)|\bRadeon (?:Graphics )?(?:[67]80|8[89]0)M\b|\bIntel Arc\b/i;

export function performanceTier(input: TierInput) {
  const { preference, memoryGB, logicalCores, renderer, onBattery, constrained } = input;
  const label = renderer ? rendererLabel(renderer) : "";
  const lowResources = logicalCores != null && logicalCores > 0 && logicalCores <= 4 ||
    memoryGB != null && memoryGB > 0 && Math.round(memoryGB) <= 8;
  const headroom = (logicalCores ?? 0) >= 8 && Math.round(memoryGB ?? 0) >= 16;
  const reason = input.safeGraphics ? "safe"
    : input.accessibility ? "system"
    : renderer === null ? "unavailable"
    : renderer && software.test(renderer) ? "software"
    : preference !== "auto" ? "manual"
    : lowResources ? "resources"
    : legacy.test(label) ? "legacy"
    : onBattery ? "battery"
    : renderer === undefined ? "pending"
    : headroom && modern.test(label) ? "fast"
    : "standard";
  let base: MotionQuality;
  if (reason === "manual" && preference !== "auto") base = preference;
  else if (reason === "fast") base = "full";
  else if (reason === "battery" || reason === "pending" || reason === "standard") base = "balanced";
  else base = "reduced";
  const limited = Boolean(constrained && base !== "reduced");
  const quality: MotionQuality = !limited ? base : base === "full" ? "balanced" : "reduced";
  return { quality, base, limited, reason, label };
}

/** Combine resolved motion quality with runtime pause states (blur, hidden window, active game). */
export function effectiveMotionQuality(quality: MotionQuality, paused: boolean): MotionQuality {
  return paused ? "reduced" : quality;
}
