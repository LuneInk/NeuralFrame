// The lens renderer and the controls renderer must agree on *effective* motion.
// The host can pause without changing the user's preference. Standalone users
// keep the original full lighting and the OS accessibility override.
export type GlassCursorMode = 'full' | 'near' | 'off'
let mode: GlassCursorMode = 'full'
const listeners = new Set<() => void>()

export function setGlassCursorMode(next: GlassCursorMode) {
  if (next === mode) return
  mode = next
  for (const change of listeners) change()
}

export function createGlassCursor(wake: () => void, controls = false) {
  const reduced = window.matchMedia('(prefers-reduced-motion: reduce)')
  // Do not read MediaQueryList.matches per frame. Blink can consume a pending
  // accessibility change as part of an intervening style flush.
  let system = reduced.matches
  let effective: GlassCursorMode = system ? 'off' : mode
  const pointer = {
    x: 0, y: 0, active: false, moved: false, mix: 0,
    get still() { return effective === 'off' },
    get near() { return effective === 'near' },
    light(dx: number, dy: number, hx: number, hy: number) {
      if (effective !== 'near') return pointer.mix
      const distance = Math.max(0, Math.abs(dx) - hx, Math.abs(dy) - hy)
      return pointer.mix * Math.max(0, 1 - distance / 48)
    },
    advance(dt: number) {
      const target = pointer.active && !pointer.still ? 1 : 0
      const before = pointer.mix
      pointer.mix = pointer.still ? 0 : before + (target - before) * Math.min(1, dt * 6)
      if (Math.abs(pointer.mix - target) < 0.002) pointer.mix = target
      const relight = pointer.moved || pointer.mix !== before
      pointer.moved = false
      return { relight, running: pointer.mix !== target }
    },
    dispose() {
      listeners.delete(changed)
      reduced.removeEventListener('change', update)
      window.removeEventListener('pointermove', move)
      document.documentElement.removeEventListener('pointerleave', leave)
      if (controls) window.removeEventListener('scroll', invalidate, true)
    },
  }
  const changed = () => {
    const next = system ? 'off' : mode
    if (next === effective) return
    effective = next
    // One last frame removes the previous glint. On resume use the last real
    // coordinates even if the cursor has not moved since the transition.
    pointer.moved = true
    wake()
  }
  const update = (e: MediaQueryListEvent) => { system = e.matches; changed() }
  const invalidate = () => {
    if (pointer.still) return
    pointer.moved = true
    wake()
  }
  const move = (e: PointerEvent) => {
    if (!controls && e.pointerType !== 'mouse') return
    pointer.x = e.clientX
    pointer.y = e.clientY
    pointer.active = true
    // A drag still needs to sample the control's input refs with no cursor light.
    if (pointer.still && controls && e.buttons) wake()
    else invalidate()
  }
  const leave = () => { pointer.active = false; invalidate() }
  listeners.add(changed)
  reduced.addEventListener('change', update)
  window.addEventListener('pointermove', move, { passive: true })
  document.documentElement.addEventListener('pointerleave', leave)
  if (controls) window.addEventListener('scroll', invalidate, { passive: true, capture: true })
  return pointer
}
