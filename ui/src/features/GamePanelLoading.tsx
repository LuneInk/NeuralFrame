import { useEffect, useState, type ReactNode } from "react";
import { Loading } from "../components";

// A quick cache miss should not flash placeholder rows between games. The
// container exposes busy state immediately and unmount cancels the timer.
export function GamePanelLoading({ text, footer }: { text: string; footer?: ReactNode }) {
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    const timer = window.setTimeout(() => setVisible(true), 120);
    return () => window.clearTimeout(timer);
  }, []);
  return visible ? (
    <>
      <Loading text={text} skeleton="table" delay={0} />
      {footer}
    </>
  ) : null;
}
