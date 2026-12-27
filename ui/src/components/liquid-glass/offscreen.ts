// Independent deadlines keep a busy foreground page from pinning another page's textures.
// One timer per fixed grace period. Different periods use independent queues so a
// closing panel cannot be held up by an older offscreen page.
export const OFFSCREEN_MS = 20_000
export const CLOSED_PANEL_MS = 2_000

export function offscreenQueue<T>(release: (view: T) => void, beforeRelease?: () => void, delayMs = OFFSCREEN_MS) {
  const until = new Map<T, number>()
  let timer = 0

  function collect() {
    timer = 0
    const now = performance.now()
    let started = false
    for (const [view, deadline] of until) {
      // All entries have the same grace period, so insertion order is deadline order.
      if (deadline > now) {
        timer = window.setTimeout(collect, Math.ceil(deadline - now))
        break
      }
      if (!started) beforeRelease?.()
      started = true
      until.delete(view)
      release(view)
    }
  }

  function clear() {
    clearTimeout(timer)
    timer = 0
    until.clear()
  }

  return {
    hide(view: T) {
      if (until.has(view)) return
      until.set(view, performance.now() + delayMs)
      if (!timer) timer = window.setTimeout(collect, delayMs)
    },
    show(view: T) {
      if (until.delete(view) && !until.size) clear()
    },
    clear,
  }
}
