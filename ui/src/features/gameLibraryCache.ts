import type { Library } from "../types";
import { gamePathKey } from "../gameIdentity";

const MAX_CACHED_LIBRARIES = 16;
const cachedGameLibraries = new Map<string, Library>();

export function readCachedGameLibrary(dir: string): Library | undefined {
  const key = gamePathKey(dir);
  const hit = cachedGameLibraries.get(key);
  if (!hit) return undefined;
  cachedGameLibraries.delete(key);
  cachedGameLibraries.set(key, hit);
  return hit;
}

export function writeCachedGameLibrary(dir: string, library: Library) {
  const key = gamePathKey(dir);
  cachedGameLibraries.delete(key);
  cachedGameLibraries.set(key, library);
  if (cachedGameLibraries.size > MAX_CACHED_LIBRARIES) {
    cachedGameLibraries.delete(cachedGameLibraries.keys().next().value!);
  }
}

export function clearCachedGameLibrary(dir: string) {
  cachedGameLibraries.delete(gamePathKey(dir));
}
