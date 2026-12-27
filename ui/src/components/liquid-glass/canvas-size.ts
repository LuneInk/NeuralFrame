// Assigning even the current width or height clears the bitmap and resets 2D state.
// A view can keep its last frame while its scratch canvas has been retired.
export function sizeCanvas(canvas: HTMLCanvasElement, width: number, height: number) {
  if (canvas.width !== width) canvas.width = width
  if (canvas.height !== height) canvas.height = height
}

// Set the size before asking the browser for a context. Unmeasured surfaces have
// no pixels yet. Probes and the control renderer request their own initial size.
export function createGlassCanvas(width = 0, height = 0) {
  const canvas = document.createElement('canvas')
  sizeCanvas(canvas, width, height)
  return canvas
}
