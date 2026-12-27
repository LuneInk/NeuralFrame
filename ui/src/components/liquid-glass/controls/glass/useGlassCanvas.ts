'use client'

import { useCallback, useEffect, useRef, useState } from 'react'

import type { GlassViewHandle, GlassViewSpec, GlassViewStats } from './runtime'

/**
 * Registers a canvas with the shared glass renderer. The spec is read fresh every
 * frame, so callers keep animation state in refs and simply return a new spec.
 *
 * `failed`: the glass cannot be drawn (no WebGL2, or its context was lost and has not come
 * back). The control then hides its canvas and shows a plain CSS look in its place.
 */
export function useGlassCanvas(spec: GlassViewSpec) {
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const specRef = useRef(spec)
  specRef.current = spec
  const handle = useRef<GlassViewHandle | null>(null)
  // The native control and CSS thumb remain usable during a cold shader link.
  const [failed, setFailed] = useState(true)

  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas) return
    let disposed = false
    // The renderer loads lazily: it is the control's own chunk, fetched when one is on the page.
    import('./runtime')
      .then(async ({ getGlassRuntime }) => {
        if (disposed) return
        const runtime = await getGlassRuntime()
        // Do not register after cleanup. Registration and ownership transfer are
        // synchronous so an old effect cannot dispose a replacement's bitmap.
        if (disposed) return
        handle.current = runtime.createView(canvas, () => specRef.current, (gone) => !disposed && setFailed(gone))
      })
      .catch((error) => {
        console.warn('Liquid glass renderer unavailable', error)
        if (!disposed) setFailed(true)
      })
    return () => {
      disposed = true
      handle.current?.dispose()
      handle.current = null
    }
  }, [])

  // Recheck the inputs. The renderer skips unchanged layers and uniform blocks.
  useEffect(() => {
    handle.current?.invalidate()
  })

  const invalidate = useCallback(() => handle.current?.invalidate(), [])
  /** Running totals of GPU passes for this canvas (zero until the renderer is up). */
  const stats = useCallback((): GlassViewStats => handle.current?.stats() ?? { renders: 0, ms: 0 }, [])
  return { canvasRef, invalidate, stats, failed }
}
