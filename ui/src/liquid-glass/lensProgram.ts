import { windowHidden } from "../windowVisibility.ts";

export const rendererReady = "neuralframe-glass-ready";

export const rendererDetected = "neuralframe-glass-renderer";

// Both engines request the same low-power adapter. Share their existing
// contexts with the quality controller, including when access is denied.
export function inspectRenderer(gl: WebGL2RenderingContext | null) {
  let detail: string | null = gl ? "" : null;
  if (gl) {
    try {
      const extension = gl.getExtension("WEBGL_debug_renderer_info");
      if (extension) detail = String(gl.getParameter(extension.UNMASKED_RENDERER_WEBGL) || "");
    } catch { /* Privacy settings can hide the model. */ }
  }
  document.dispatchEvent(new CustomEvent(rendererDetected, { detail }));
  return document.documentElement.dataset.motion !== "reduced";
}

// Keep the static material and native input active on first use. In particular,
// neither context creation nor a cold shader link belongs in a pointer event.
export function lazyRenderer<T>(create: () => Promise<T | null>) {
  let instance: T | null | undefined;
  const available = () => typeof window !== "undefined" && !windowHidden() &&
    document.documentElement.dataset.safeGraphics === "false" &&
    !document.documentElement.matches("[data-background], [data-game-running], [data-motion=reduced]");
  function get() {
    if (!available()) return null;
    if (instance === undefined) {
      // null while pending or unavailable, undefined only before the first try.
      instance = null;
      window.setTimeout(async () => {
        if (!available()) {
          instance = undefined;
          return;
        }
        try { instance = await create(); }
        catch { instance = null; }
        if (instance) document.dispatchEvent(new Event(rendererReady));
        // Detecting an older adapter may have selected reduced. An explicit
        // request to run on it later should still be able to build the lens.
        else if (document.documentElement.dataset.motion === "reduced") instance = undefined;
        // A throwing driver or a failed shader link is just as unusable
        // as a browser refusing to create the context in the first place.
        else inspectRenderer(null);
      }, 0);
    }
    return instance;
  }
  return { get, disable: () => { instance = null; } };
}

export async function linkLensProgram(gl: WebGL2RenderingContext, vertex: string, fragment: string,
  attributes: readonly string[] = []) {
  const program = gl.createProgram();
  if (!program) return null;
  const shaders: WebGLShader[] = [];
  let linked = false;
  try {
    for (const [kind, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]] as const) {
      const shader = gl.createShader(kind);
      if (!shader) return null;
      shaders.push(shader);
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      gl.attachShader(program, shader);
    }
    attributes.forEach((name, index) => gl.bindAttribLocation(program, index, name));
    gl.linkProgram(program);
    // Submit the programs for this mount together, then enable completion
    // queries. On ANGLE/D3D11 this order also lets a fresh Electron process
    // reuse the programs from the disk cache. Never wait for LINK_STATUS
    // on the input thread while the extension reports a pending link.
    await Promise.resolve();
    if (gl.isContextLost()) return null;
    const parallel = gl.getExtension("KHR_parallel_shader_compile");
    if (parallel) {
      // LINK_STATUS blocks until the driver finishes. Check only the nonblocking
      // completion flag first, without starting a permanent animation loop.
      gl.flush();
      let delay = 8;
      const started = performance.now();
      while (!gl.getProgramParameter(program, parallel.COMPLETION_STATUS_KHR)) {
        const elapsed = performance.now() - started;
        if (gl.isContextLost() || elapsed >= 60_000) return null;
        await new Promise(resolve => setTimeout(resolve, delay));
        // A cold driver can take tens of seconds at low CPU clocks. Keep the
        // CSS fallback interactive and back off to two checks per second.
        delay = Math.min(elapsed >= 5_000 ? 500 : 48, delay * 2);
      }
    }
    if (gl.isContextLost()) return null;
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      console.warn("[liquid-glass] shader link failed", gl.getProgramInfoLog(program));
      return null;
    }
    linked = true;
    return program;
  } finally {
    for (const shader of shaders) {
      if (linked) gl.detachShader(program, shader);
      gl.deleteShader(shader);
    }
    if (!linked) gl.deleteProgram(program);
  }
}
