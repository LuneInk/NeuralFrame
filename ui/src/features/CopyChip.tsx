import { useLayoutEffect, useRef, useState } from "react";
import { Check, CircleAlert, Copy } from "lucide-react";
import { getBridge } from "../bridge";
import { GlassButton } from "../components/GlassControls";
import { errorText } from "../gameIdentity";
import type { MessageFn } from "../types";
import { t } from "../i18n";
import "./CopyChip.css";

// Only the latest request for this path, record or digest owns the feedback.
function useCopyFeedback(source: unknown) {
  const [result, setResult] = useState<boolean>();
  const request = useRef(0);
  const timer = useRef<number | undefined>(undefined);
  useLayoutEffect(() => {
    setResult(undefined);
    return () => {
      request.current++;
      window.clearTimeout(timer.current);
    };
  }, [source]);

  async function copy(value: string | (() => string), onResult?: (ok: boolean, reason?: unknown) => void) {
    const id = ++request.current;
    let ok = false;
    let reason: unknown;
    window.clearTimeout(timer.current);
    setResult(undefined);
    try {
      ok = await getBridge().copyText(typeof value === "function" ? value() : value);
    } catch (error) {
      reason = error;
    }
    if (id !== request.current) return;
    setResult(ok);
    timer.current = window.setTimeout(() => setResult(undefined), 1500);
    onResult?.(ok, reason);
  }
  return { result, copy };
}

function CopyIcon({ result, size }: { result?: boolean; size: number }) {
  const Icon = result === undefined ? Copy : result ? Check : CircleAlert;
  return <Icon size={size} aria-hidden="true" className={result === true ? "action-confirmed" : result === false ? "action-failed" : undefined}/>;
}

export function CopyChip({ value, label, className = "component-copy-chip", onResult }: {
  value: string; label: string; className?: string; onResult?: (ok: boolean) => void;
}) {
  const { result, copy } = useCopyFeedback(value);
  const title = t(result === undefined ? label : result ? "已复制" : "复制失败");
  return <button type="button" className={className} aria-label={title} data-tooltip={title}
    data-copied={result || undefined} data-copy-failed={result === false || undefined}
    onClick={() => void copy(value, onResult)}>
    <CopyIcon result={result} size={12}/>
  </button>;
}

export function PathCopy({ value, label, message, glass = false }: {
  value: string; label: string; message: MessageFn; glass?: boolean;
}) {
  const { result, copy } = useCopyFeedback(value);
  const Button = glass ? GlassButton : "button";
  return (
    <Button type="button" className={glass ? "settings-copy-path h-7! w-7! px-0!" : "icon-button"}
      aria-label={t(label)} data-tooltip={t("复制路径")}
      onClick={() => void copy(value, (ok, error) => {
        message(error ? errorText(error) : t(ok ? "已复制路径" : "复制失败"), ok ? "ok" : "error");
      })}>
      <CopyIcon result={result} size={13}/>
    </Button>
  );
}

export function CopyTextButton({ source, getText, label, success, tooltip, disabled, message }: {
  source: unknown; getText: () => string; label: string; success: string;
  tooltip?: string; disabled?: boolean; message: MessageFn;
}) {
  const { result, copy } = useCopyFeedback(source);
  return (
    <GlassButton size="sm" disabled={disabled} data-tooltip={tooltip}
      icon={<CopyIcon result={result} size={15}/>}
      onClick={() => void copy(getText, (ok, error) => {
        message(error ? errorText(error) : ok ? success : t("复制失败"), ok ? "ok" : "error");
      })}>
      {label}
    </GlassButton>
  );
}
