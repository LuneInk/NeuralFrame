import { createContext, memo, useContext, useLayoutEffect, useRef } from "react";
import { animateMotion, motionEnabled } from "../motion";

// GlassSwap remounts the whole label when one of its primitive props
// changes. Pass live counts through the button so only the digits update.
export const ButtonCount = createContext(0);

export function CountLabel({ badge, decorative }: { badge?: boolean; decorative?: boolean }) {
  const count = useContext(ButtonCount);
  if (!badge) return <MotionCount value={count}/>;
  return count > 0
    ? <span className="managed-count" aria-hidden={decorative}><MotionCount value={count}/></span>
    : null;
}

// One short roll per change, even for 0 → 1000. Only the current value is
// text, so copying a count or reading it with a screen reader stays instant.
export const MotionCount = memo(function MotionCount({ value }: { value: number }) {
  const digits = useRef<HTMLSpanElement>(null);
  const previous = useRef(value);
  useLayoutEffect(() => {
    const from = previous.current;
    previous.current = value;
    const el = digits.current;
    if (!el || from === value || !motionEnabled() || el.closest("[hidden], [inert], [data-scrolling]")) return;
    const up = value > from;
    el.dataset.previous = String(from);
    el.style.setProperty("--count-from", up ? "-100%" : "100%");
    const animation = animateMotion(el, [
      { transform: up ? "translateY(100%)" : "translateY(-100%)" },
      { transform: "none" },
    ], { duration: 185 });
    const clear = () => {
      delete el.dataset.previous;
      el.style.removeProperty("--count-from");
    };
    if (!animation) return clear();
    let active = true;
    const finish = () => {
      if (!active) return;
      active = false;
      clear();
    };
    void animation.finished.then(finish, finish);
    return () => {
      if (!active) return;
      animation.finish();
      finish();
    };
  }, [value]);
  return <span className="motion-count"><span ref={digits}>{value}</span></span>;
});
