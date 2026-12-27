// A snapshot can skip different hosts, pin different children or use a different
// clip on every draw. Share only the underlying measurements, never a painted
// image, a layer order or a decision about which children to draw.
function measurements() {
  const styles = new WeakMap<Element, CSSStyleDeclaration>()
  const boxes = new WeakMap<Element, DOMRect>()
  return {
    forget(el: Element) {
      boxes.delete(el)
      styles.delete(el)
    },
    style(el: Element) {
      let s = styles.get(el)
      if (!s) styles.set(el, (s = getComputedStyle(el)))
      return s
    },
    rect(el: Element) {
      let r = boxes.get(el)
      if (!r) boxes.set(el, (r = el.getBoundingClientRect()))
      return r
    },
  }
}

let enabled = false
let watch: MutationObserver | undefined
let batch: ReturnType<typeof measurements> | undefined

// No persistent document observer and no reuse across animation frames. A
// custom painter may change the DOM between two walks even within a frame.
export function withSnapshotFrame<T>(paint: () => T): T {
  if (enabled) return paint()
  enabled = true
  try {
    return paint()
  } finally {
    enabled = false
    watch?.disconnect()
    batch = undefined
  }
}

// An engine-owned absolute canvas can move by a pixel when its host rounds
// to a new origin. Drop that leaf only. Any other intervening write, including
// a host attribute, canvas resize or child-list change, invalidates everything.
export function movedSnapshotCanvas(canvas: HTMLCanvasElement) {
  if (!batch || !watch) return
  if (watch.takeRecords().some(r => r.target !== canvas || r.attributeName !== 'style')) batch = undefined
  else batch.forget(canvas)
}

export function snapshotMeasurements() {
  if (!enabled) return undefined
  if (!batch) {
    watch ??= new MutationObserver(() => { batch = undefined })
    watch.observe(document.documentElement, { subtree: true, attributes: true, childList: true, characterData: true })
    batch = measurements()
  } else if (watch?.takeRecords().length) batch = measurements()
  return batch
}
