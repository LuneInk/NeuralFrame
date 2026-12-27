export type MotionQuality = "full" | "balanced" | "reduced";
export type MotionPreference = MotionQuality | "auto";
export type BackdropStyle = "cover" | "aurora" | "solid";
export const backdropKey = "neuralframe.backdropStyle";
export const motionKey = "neuralframe.motionQuality";

export function motionQuality(value: string | null | undefined): MotionQuality {
  return value === "full" || value === "reduced" ? value : "balanced";
}

export function motionPreference(value: string | null): MotionPreference {
  return value === null || value === "auto" ? "auto" : motionQuality(value);
}

export function backdropStyle(value: string | null): BackdropStyle {
  return value === "aurora" || value === "solid" ? value : "cover";
}

function read(key: string) {
  try { return localStorage.getItem(key); }
  catch { return null; }
}

export const readMotionPreference = () => motionPreference(read(motionKey));
export const readBackdropStyle = () => backdropStyle(read(backdropKey));
