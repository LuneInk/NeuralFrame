import { useEffectEvent, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { motionEnabled } from "./motion";

// Follow the actual CSS lifetime, including interruptions and zero-duration modes.
export function useExitTransition(panel: RefObject<Element | null>, closing: boolean,
  property: string, dismiss: () => void) {
  // A progress tick can replace the parent's callback while the panel is
  // closing. Read the latest callback without resampling layout on every tick.
  const onDismiss = useEffectEvent(dismiss);
  useLayoutEffect(() => {
    if (!closing) return;
    const transition = panel.current?.getAnimations().find(animation =>
      animation instanceof CSSTransition && animation.transitionProperty === property);
    if (!transition) {
      onDismiss();
      return;
    }
    let active = true;
    const finish = () => { if (active) onDismiss(); };
    // A change to reduced motion or safe graphics cancels the running transition.
    transition.finished.then(finish, finish);
    return () => { active = false; };
  }, [closing, panel, property]);
}

// Keep the outgoing body for the height transition, but remove its controls
// from the tab order at once. Reopening invalidates the previous completion.
export function usePanelToggle(onChange: (open: boolean) => void, chevron?: RefObject<SVGSVGElement | null>) {
  const ref = useRef<HTMLDivElement>(null);
  const [closing, setClosing] = useState(false);
  // Chromium can suspend a descendant's transition.finished as soon as
  // ::details-content becomes hidden. Its summary arrow stays visible.
  useExitTransition(chevron || ref, closing, chevron ? "transform" : "opacity", () => setClosing(false));
  function toggle(open: boolean) {
    setClosing(!open && motionEnabled());
    onChange(open);
  }
  return { closing, toggle, body: { ref, inert: closing, "data-collapsing": closing || undefined } };
}
