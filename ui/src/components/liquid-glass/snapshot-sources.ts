// Only canvases owned by the glass renderers (WebGL output) and immutable
// backdrops that have already been read successfully may skip a pixel probe.
// This is not inferred from CSS classes or data attributes.
export const readableCanvases = new WeakSet<HTMLCanvasElement>()

// Avoid treating file: URLs, redirects, blob: URLs and opaque origins as
// interchangeable. Decoded, embedded raster data has no external references.
export const embeddedRaster = (src: string) =>
  /^data:image\/(?:png|gif|jpeg|webp|avif|bmp|x-icon)(?:;|,)/i.test(src)

export const backdropChanged = 'neuralframe-backdrop-changed'
