import { startTransition, useEffect, useRef, useState } from "react";
import { getBridge } from "../bridge";
import { errorText } from "../gameIdentity";
import { t } from "../i18n";
import type { Runtime } from "../types";
import { onWindowVisibility, windowHidden } from "../windowVisibility";
import type { RuntimeContext } from "./runtimeReadings";

export type ReadingProps = {
  runtime: Runtime | null;
  runtimeContext: RuntimeContext;
  returnRevision: number;
  onRuntime: (value: Runtime) => void;
};

// One reader per visible panel. The editor owns the latest successful value
// and coalesces window-return events. The interval only schedules later reads.
export function useRuntimeProbe({dir, active, target, revision, launch, autoDelay, onRuntime, afterApply, deferInitial = false}: {
  dir: string;
  active: boolean;
  target?: string;
  revision: number;
  launch?: number;
  autoDelay?: number;
  onRuntime: ReadingProps["onRuntime"];
  afterApply?: number;
  deferInitial?: boolean;
}) {
  const [phase, setPhase] = useState<"idle" | "reading" | "settled">("idle");
  const [error, setError] = useState("");
  const probe = useRef<() => void>(() => {});
  useEffect(() => {
    if (!active) return;
    let alive = true, pending = false;
    const read = async (background = false) => {
      if (pending || windowHidden()) return;
      pending = true;
      setPhase("reading");
      try {
        const value = await getBridge().componentRuntime(dir);
        if (alive && !windowHidden()) {
          if (!value.ok) throw Error(value.message || t("检测失败"));
          // Keep readiness and its sample in the same commit. A verification
          // jump uses the ready flag to choose its module or fallback target.
          const publish = () => {
            onRuntime(value);
            setError("");
            setPhase("settled");
          };
          if (background) startTransition(publish);
          else publish();
          return;
        }
      } catch (cause) {
        if (alive && !windowHidden()) setError(errorText(cause));
      } finally {
        pending = false;
      }
      if (alive) setPhase("settled");
    };
    probe.current = () => { void read(); };
    setError("");
    // The editor reads both runtime and inventory just after applying.
    if (!afterApply) void read(deferInitial);
    return () => { alive = false; probe.current = () => {}; setPhase("idle"); };
  }, [active, dir, target, revision, launch, onRuntime, afterApply, deferInitial]);
  useEffect(() => {
    if (!active || !autoDelay) return;
    let timer: number | undefined;
    const schedule = () => {
      window.clearInterval(timer);
      if (!windowHidden()) timer = window.setInterval(() => probe.current(), autoDelay);
    };
    schedule();
    const stop = onWindowVisibility(schedule);
    return () => { stop(); window.clearInterval(timer); };
  }, [active, autoDelay, revision]);
  return {busy:phase === "reading", settled:phase === "settled", error, refresh: () => probe.current()};
}
