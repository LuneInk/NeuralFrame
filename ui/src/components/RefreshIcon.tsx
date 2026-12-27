import { useEffect, useState } from "react";
import { Check, RefreshCw } from "lucide-react";

// Use the caller's completion time so revisiting a page cannot extend feedback.
export function RefreshIcon({ completedAt, size = 16 }: { completedAt: number; size?: number }) {
  const [shown, setShown] = useState(0);
  useEffect(() => {
    if (!completedAt) return;
    const remaining = 1250 - (performance.now() - completedAt);
    if (remaining <= 0) return;
    setShown(completedAt);
    const timer = window.setTimeout(() => setShown(0), remaining);
    return () => window.clearTimeout(timer);
  }, [completedAt]);
  return completedAt && shown === completedAt
    ? <Check size={size} aria-hidden="true" className="action-confirmed"/>
    : <RefreshCw size={size} aria-hidden="true"/>;
}
