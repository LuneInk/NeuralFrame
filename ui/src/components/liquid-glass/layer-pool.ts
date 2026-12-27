// Scratch space only. Never resize a lens, a live GL texture or the backing
// store requested by a painter to fit this budget. A larger pair is transient.
export function layerPool<T extends { canvas: HTMLCanvasElement }>(
  make: (w: number, h: number) => T,
  maxSizes = 12,
  maxPixels = 4 * 1024 * 1024,
) {
  type Pair = { back: T; front: T | null; pixels: number }
  const pairs = new Map<string, Pair>()
  let pixels = 0
  const evict = (key: string) => {
    const pair = pairs.get(key)!
    for (const layer of [pair.back, pair.front]) if (layer) layer.canvas.width = layer.canvas.height = 0
    pairs.delete(key)
    pixels -= pair.pixels
  }
  return {
    get(w: number, h: number, fw: number, fh: number) {
      const key = `${w}x${h}|${fw}x${fh}`
      const hit = pairs.get(key)
      if (hit) {
        pairs.delete(key)
        pairs.set(key, hit)
        return hit
      }
      const size = w * h + fw * fh
      const cache = size <= maxPixels && maxSizes > 0
      if (cache) {
        for (const oldest of pairs.keys()) {
          if (pairs.size < maxSizes && pixels + size <= maxPixels) break
          evict(oldest)
        }
      }
      const pair = { back: make(w, h), front: fw ? make(fw, fh) : null, pixels: size }
      if (cache) {
        pairs.set(key, pair)
        pixels += size
      }
      return pair
    },
    clear() {
      for (const k of pairs.keys()) evict(k)
    },
    stats() {
      return { pairs: pairs.size, pixels }
    },
  }
}
