// sRGB transfer tables for small, static backdrops. Bound luminance after
// saturation and compositing, since a fixed-alpha tint cannot constrain both
// black and white art. A small margin absorbs the final 8-bit rounding.
const linear = Float32Array.from({ length: 256 }, (_, i) => {
  const v = i / 255;
  return v <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4;
});
const srgb = Uint8ClampedArray.from({ length: 4097 }, (_, i) => {
  const v = i / 4096;
  return 255 * (v <= .0031308 ? v * 12.92 : 1.055 * v ** (1 / 2.4) - .055);
});

export function toneBackdrop(pixels: Uint8ClampedArray, light: boolean) {
  const min = light ? .687 : .0215;
  const max = light ? .853 : .077;
  for (let i = 0; i < pixels.length; i += 4) {
    const r = linear[pixels[i]], g = linear[pixels[i + 1]], b = linear[pixels[i + 2]];
    const l = .2126 * r + .7152 * g + .0722 * b;
    if (l >= min && l <= max) continue;
    // Mix toward white or black in *linear* RGB, retaining hue.
    const lift = l < min ? (min - l) / (1 - l) : 0;
    const gain = l > max ? max / l : 1 - lift;
    pixels[i] = srgb[Math.round(4096 * (lift + gain * r))];
    pixels[i + 1] = srgb[Math.round(4096 * (lift + gain * g))];
    pixels[i + 2] = srgb[Math.round(4096 * (lift + gain * b))];
  }
}
