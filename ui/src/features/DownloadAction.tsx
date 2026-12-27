import { ProgressBar } from "../ProgressBar";
import { useContext, useSyncExternalStore, type ContextType } from "react";
import { Check, Download, ShieldCheck, X } from "lucide-react";
import { GlassButton } from "../components/GlassControls";
import { t } from "../i18n";
import { size } from "../gameIdentity";
import "./DownloadAction.css";

import { transferMeter, type DownloadKind } from "../transferProgress";
import { DownloadContext } from "./downloadContext";

export { DownloadContext };

function ActiveDownload({ context, className }: {
  context: NonNullable<ContextType<typeof DownloadContext>>; className?: string;
}) {
  const { transferProgress: store, cancelling, cancel, requestDiscard } = context;
  const row = useSyncExternalStore(store.subscribe, store.getSnapshot);
  if (!row || context.activeKey !== `${row.kind}:${row.id}`) return null;
  const { percent, multi, ready } = transferMeter(row);
  const transfer = row.stage === "download";
  const label = t(row.stage === "verify" || row.stage === "checking" ? "校验中" :
    transfer ? "下载中" : ready ? "已就绪" :
    row.stage === "queued" && row.kind !== "library" ? "等待中" : "准备中");
  const amount = percent == null ? "" : (multi ? t("总进度") + " " : "") + Math.floor(percent) + "%";
  const heading = !ready && amount && (transfer || row.stage === "ready") ? amount : label;
  const details = [
    !ready && heading !== amount && amount,
    transfer && row.speed > 0 && size(row.speed) + "/s",
    transfer && !!row.connections && t("{0} 连接", [row.connections]),
    transfer && row.source,
  ].filter(Boolean).join(" · ");
  return <div className="download-active" data-stage={row.stage === "ready" && !ready ? "prepare" : row.stage}>
    <span className="download-summary" title={[heading, details, row.sourceReason].filter(Boolean).join(" · ")}>
      <span>{ready && <Check className="action-confirmed" size={14} aria-hidden="true" />}{heading}</span>
      {details && <span>{details}</span>}
    </span>
    {!ready && <GlassButton size="sm" className={`h-7! px-3! text-xs! ${className || ""}`.trim()} disabled={cancelling || (row.stage === "queued" && row.kind !== "library") || row.stage === "checking"}
      onClick={cancel}>{t(cancelling ? (transfer ? "正在暂停…" : "正在取消…") : (transfer ? "暂停" : "取消"))}</GlassButton>}
    {transfer && row.discardToken && <GlassButton size="sm" variant="danger" className="download-discard h-7! w-7! px-0!" disabled={cancelling} data-tooltip={t("取消并清理")} aria-label={t("取消并清理")} onClick={() => requestDiscard(row)}><X size={12} aria-hidden="true" /></GlassButton>}
    <ProgressBar max={100} value={percent} aria-label={t("下载进度")} />
  </div>;
}

export function DownloadAction({ id, kind = "library", cached = false, label = "下载入库", bytes,
  disabled, blocked = false, onStart, upgrade, className }: {
  id: string; kind?: DownloadKind; cached?: boolean; label?: string; bytes?: number;
  disabled?: boolean; blocked?: boolean; onStart?: () => void; upgrade?: [string, string]; className?: string;
}) {
  const context = useContext(DownloadContext);
  const queueKey = `${kind}:${id}`;
  if (context?.activeKey === queueKey) return <ActiveDownload context={context} className={className} />;
  const caption = cached ? t("校验缓存") : upgrade ? t("更新 {0} → {1}", upgrade)
    : [t(label), bytes && size(bytes)].filter(Boolean).join(" ");
  if (context?.queueItems.some(item => item.key === queueKey))
    return <GlassButton size="sm" className={`h-7! px-3! text-xs! ${className || ""}`.trim()} icon={<X size={13} />} data-tooltip={t("移出队列")} onClick={() => context.removeQueued(queueKey)}>
      {t("排队中 · 取消")}
    </GlassButton>;
  const canQueue = !!context?.activeKey && !blocked;
  return <GlassButton size="sm" className={`download-start h-7! px-3! text-xs! ${className || ""}`.trim()}
    icon={cached ? <ShieldCheck size={13} /> : <Download size={13} />}
    disabled={blocked || (disabled && !canQueue)}
    onClick={onStart || (() => void context?.downloadRuntime(id, cached))}>
    {canQueue ? t("加入下载队列") : caption}
  </GlassButton>;
}
