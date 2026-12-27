// Adapted from Liquid Glass UI's noting/isSame. Compare the actual Canvas2D commands
// without reading the bitmap back. Separate records allow nested page and label paints.
// A moving video, external image or other untracked source is always a cache miss.
const revisions = new WeakMap<object, object>()
export function pictureChanged(source: object) {
  // Keeping a revision token must not retain the source bitmap.
  revisions.set(source, {})
}

const LIMIT = 4096
type Recorder = {
  ctx: CanvasRenderingContext2D
  last: unknown[]
  index: number
  same: boolean
  fonts: boolean
}
let methods: object | undefined

function note(rec: Recorder, value: unknown) {
  if (rec.index >= LIMIT) {
    rec.same = false
    return
  }
  if (rec.last[rec.index] !== value) {
    rec.same = false
    rec.last[rec.index] = value
  }
  rec.index++
}

function argument(rec: Recorder, value: unknown) {
  if (typeof value !== 'object' || value === null) note(rec, value)
  else if (Array.isArray(value)) {
    note(rec, value.length)
    for (const item of value) argument(rec, item)
  } else if (value instanceof DOMMatrixReadOnly) {
    for (const n of [value.a, value.b, value.c, value.d, value.e, value.f]) note(rec, n)
  } else if (value instanceof CanvasGradient) {
    // Construction parameters and stops have been recorded on this same context.
    note(rec, CanvasGradient)
  } else note(rec, revisions.get(value) ?? NaN)
}

function forwardingMethods() {
  const proto = {}
  const props = Object.getOwnPropertyDescriptors(CanvasRenderingContext2D.prototype)
  for (const [name, { value, get, set }] of Object.entries<PropertyDescriptor>(props)) {
    if (name === 'constructor') continue
    if (typeof value === 'function') {
      Object.defineProperty(proto, name, { value(this: Recorder, ...args: unknown[]) {
        note(this, name)
        note(this, args.length)
        if (!this.fonts && (name === 'fillText' || name === 'strokeText')) {
          this.fonts = true
          note(this, document.documentElement.lang)
          document.fonts?.forEach(font => {
            note(this, font)
            note(this, font.status)
          })
        }
        for (const arg of args) argument(this, arg)
        return value.apply(this.ctx, args)
      } })
    } else if (get) {
      Object.defineProperty(proto, name, {
        get(this: Recorder) { return get.call(this.ctx) },
        set(this: Recorder, value: unknown) {
          note(this, name)
          argument(this, value)
          set?.call(this.ctx, value)
        },
      })
    }
  }
  return proto
}

export function colorStop(ctx: CanvasRenderingContext2D, fill: CanvasGradient, position: number, color: string) {
  if (methods && Object.getPrototypeOf(ctx) === methods) {
    const rec = ctx as unknown as Recorder
    note(rec, position)
    note(rec, color)
  }
  fill.addColorStop(position, color)
}

/** Compare a complete, cleared picture with the preceding one at the same size and transform. */
export function samePicture(ctx: CanvasRenderingContext2D, last: unknown[], draw: (pen: CanvasRenderingContext2D) => void) {
  const rec: Recorder = Object.create(methods ??= forwardingMethods())
  rec.ctx = ctx
  rec.last = last
  rec.index = 0
  rec.same = last.length > 0
  rec.fonts = false
  try {
    note(rec, ctx.canvas.width)
    note(rec, ctx.canvas.height)
    argument(rec, ctx.getTransform())
    draw(rec as unknown as CanvasRenderingContext2D)
    const same = rec.same && rec.index === last.length
    last.length = rec.index === LIMIT ? 0 : rec.index
    return same
  } catch (error) {
    last.length = 0
    throw error
  }
}
