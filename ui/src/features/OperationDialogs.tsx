import { useState } from "react";
import { ShieldAlert } from "lucide-react";
import { Modal } from "../components";
import { GlassButton } from "../components/GlassControls";
import { ProgressBar } from "../ProgressBar";
import { size } from "../gameIdentity";
import { locale, t } from "../i18n";
import type { Transfer } from "../transferProgress";
import type { DeploymentIssue, DeploymentOutcome, PreflightCheck, Preview, PreviewImpact } from "../types";
import { DeploymentIssuesPanel, PreflightCheckList } from "./PreflightChecks";
import { groupImpactEntries, locateRows, shortenedGroup, toggleImpactLocation, type ImpactLocation } from "./previewImpact";

function FileChanges({ rows }: { rows: Preview["rows"] }) {
  const actions: Record<string, string> = {
    add: "新增",
    replace: "替换",
    remove: "删除",
    keep: "保留",
  };
  const version = (file: Preview["rows"][number]["before"]) =>
    file?.version || (file?.sha256 ? file.sha256.slice(0, 12) : "—");
  return (
    <div className="table-wrap">
      <table>
        <thead>
          <tr>
            <th>{t("文件")}</th>
            <th>{t("操作")}</th>
            <th>{t("版本 / 指纹")}</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={row.rel}>
              <td className="path">
                {row.rel}
                {row.purpose && <small> · {t({ reuse: "复用游戏原件", optional: "选装运行库", required: "方案必需" }[row.purpose])}</small>}
                {(row.source || row.backup) && (
                  <details>
                    <summary>{t("路径与来源")}</summary>
                    {row.source && (
                      <small className="block">{t(row.source)}</small>
                    )}
                    {row.backup && (
                      <small className="block">
                        {t(
                          row.backup.create
                            ? "应用时备份原始文件"
                            : "已有原始备份",
                        )}{" "}
                        · {row.backup.version || t("无版本信息")}
                      </small>
                    )}
                  </details>
                )}
              </td>
              <td>
                <span className="file-action-badge" data-action={row.action}>
                  {t(actions[row.action] || row.action)}
                </span>
              </td>
              <td>
                <span title={row.before?.sha256} data-copyable={!!row.before}>{version(row.before)}</span> →{" "}
                <span title={row.after?.sha256} data-copyable={!!row.after}>{version(row.after)}</span>
                {(row.after?.size || row.before?.size) ? (
                  <small className="preview-row-size"> · {size(row.after?.size || row.before?.size || 0)}</small>
                ) : null}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

// The reviewed plan already explains every write in file terms; this block
// states what those writes change for the game: image input, the model, the
// frame generation provider and the runtime libraries, kept apart from files
// the plan only reuses. Confirmation re-checks the same summary.
const IMPACT_ROLES: Record<PreviewImpact["entries"][number]["role"], string> = {
  model: "神经渲染模型",
  "frame-generation": "补帧提供方",
  runtime: "运行库",
  loader: "加载器",
  motion: "运动矢量光流",
  input: "画面输入",
  plugin: "插件",
  config: "配置",
  shader: "着色器 / 资源",
  record: "管理器记录",
};
const IMPACT_ACTIONS: Record<PreviewImpact["entries"][number]["action"], string> = {
  write: "写入",
  restore: "还原",
  remove: "移除",
  reuse: "复用",
  keep: "保留",
};
const IMPACT_BADGES: Record<PreviewImpact["entries"][number]["action"], string> = {
  write: "add",
  restore: "replace",
  remove: "remove",
  reuse: "keep",
  keep: "keep",
};

// A summary group is one line; clicking it narrows the file table to that
// group, and clicking it again (or the clear button) restores the full table.
function ImpactSummary({ impact, changed, located, onLocate }: {
  impact: PreviewImpact;
  changed: Preview["rows"];
  located: ImpactLocation | null;
  onLocate: (group: ImpactLocation) => void;
}) {
  const groups = groupImpactEntries(impact.entries);
  const game = impact.counts.game;
  const gameWrites = game.write + game.restore + game.remove;
  // Reuse is only worth stating when the plan really writes nothing anywhere:
  // an unclassified write outside the game still belongs to this preview.
  const reuseOnly = gameWrites === 0 && impact.sharedChanges === 0 && impact.unclassified === 0 && game.reuse > 0;
  const separator = locale() === "en-US" ? ", " : "、";
  if (!groups.length && !reuseOnly && impact.sharedChanges === 0 && impact.unclassified === 0) return null;
  return (
    <>
      {impact.unclassified > 0 && (
        <div className="inline-actions preview-unclassified">
          <span>{t("其余 {0} 个变更文件未归入已识别的功能分类，无法判断其功能影响。", [impact.unclassified])}</span>
          <GlassButton size="sm" variant={located?.key === "unclassified" ? "tinted" : "clear"} aria-pressed={located?.key === "unclassified"} onClick={() => {
            const known = new Set(impact.entries.map(entry => entry.path));
            onLocate({ key: "unclassified", files: changed.map(row => row.rel).filter(rel => !known.has(rel)) });
          }}>{t("查看未归类文件")}</GlassButton>
        </div>
      )}
      {impact.sharedChanges > 0 && (
        <p className="muted">{t("跨游戏共享资源变更后，使用同一共享组件的其他游戏也会受影响。")}</p>
      )}
      {groups.length > 0 && (
        <div className="preview-summary" role="group" aria-label={t("功能影响")}>
          <strong>{t("功能影响")}</strong>
          {groups.map(group => {
            const { shown, hidden } = shortenedGroup(group);
            return <button
              key={group.key}
              type="button"
              aria-pressed={located?.key === group.key}
              title={`${t("定位到对应文件")}\n${group.items.join(separator)}`}
              onClick={() => onLocate(group)}
              className="preview-impact-filter"
            >
              <span className="file-action-badge" data-action={IMPACT_BADGES[group.action as keyof typeof IMPACT_BADGES]}>
                {t(IMPACT_ACTIONS[group.action as keyof typeof IMPACT_ACTIONS])}
              </span>{" "}
              {t(IMPACT_ROLES[group.role as keyof typeof IMPACT_ROLES])}
              {group.provider ? ` · ${group.provider}` : ""}
              {group.scope === "shared" && group.action !== "reuse" ? ` · ${t("跨游戏共享")}` : ""}
              {"："}{shown.join(separator)}
              {hidden > 0 && ` · ${t("另有 {0} 项", [hidden])}`}
            </button>;
          })}
        </div>
      )}
      {reuseOnly && <p className="muted">{t("本次不会写入新文件，只复用游戏已有组件。")}</p>}
    </>
  );
}

// Impact summary plus the file tables it locates. The plan still owns every
// write/reuse/cross-game line and the confirmation signature; this component
// only narrows what is shown.
export function PreviewFiles({ plan, changed, kept }: {
  plan: Preview; changed: Preview["rows"]; kept: Preview["rows"];
}) {
  const [located, setLocated] = useState<ImpactLocation | null>(null);
  const locate = (group: ImpactLocation) => setLocated(current => toggleImpactLocation(current, group));
  const changedShown = locateRows(changed, located), keptShown = locateRows(kept, located);
  const added = changed.filter(row => row.action === "add");
  const replaced = changed.filter(row => row.action === "replace");
  const removed = changed.filter(row => row.action === "remove");
  const writeBytes = changed
    .filter(row => row.action === "add" || row.action === "replace")
    .reduce((sum, row) => sum + (row.after?.size || 0), 0);
  const backupBytes = plan.backupBytes ?? changed
    .filter(row => row.action === "replace" && row.backup?.create)
    .reduce((sum, row) => sum + (row.before?.size || 0), 0);
  const previewChecks = (plan.checks || []).filter(check => check.id !== "vram-high-res-low-vram");
  const hasBlockingCheck = previewChecks.some(check => check.level === "block");
  const opti = plan.installRisk?.opti;
  return <div className="deployment-preview-files">
    {!!previewChecks.length && (
      <PreflightCheckList
        checks={previewChecks}
        title={t(hasBlockingCheck ? "前置环境检查未通过，已阻止本次应用。" : "环境与兼容性提示")}
      />
    )}
    {plan.conflicts.length > 0 && (
      <div className="error" role="alert">
        {t("版本锁定或文件冲突阻止了此次操作。")}
        <ul>
          {plan.conflicts.map((reason) => (
            <li key={reason} className="path">{t(reason)}</li>
          ))}
        </ul>
      </div>
    )}
    {plan.antiCheat && (
      <div className="warning-banner" role="note">
        <ShieldAlert size={16} aria-hidden="true" />
        <div>
          <strong>
            {plan.antiCheat.components.length
              ? t("检测到反作弊组件：{0}。", [
                  plan.antiCheat.components.join(locale() === "en-US" ? ", " : "、"),
                ])
              : t("此游戏有反作弊提示。")}
          </strong>{" "}
          {t("安装第三方 DLL 或叠加层前，请确认该游戏允许使用这些组件。")}
        </div>
      </div>
    )}
    {opti && (
      <section className="install-risk-details" aria-label={t("OptiScaler 安装条件")}>
        <strong>OptiScaler DLSS-NR · {opti.version}</strong>
        {opti.devices.map((device, index) => <p key={index}>{device}</p>)}
        {opti.warnings.map(warning => <p key={warning} className="warning-banner">{warning}</p>)}
        <details>
          <summary>{t("查看兼容性与安装说明")}</summary>
          {opti.notes.map(note => <p key={note}>{note}</p>)}
        </details>
      </section>
    )}
    {(plan.installRisk?.opti || (plan.installRisk && plan.antiCheat)) && !hasBlockingCheck && !plan.conflicts.length && (
      <p className="footnote">{t("下一步会弹出风险确认窗口。取消后不会写入游戏目录。")}</p>
    )}
    {changed.length > 0 && (
      <div className="preview-summary preview-counts">
        <strong>{t("共 {0} 项文件变更", [changed.length])}</strong>
        {replaced.length > 0 && (
          <button className="file-action-badge" data-action="replace" type="button"
            aria-pressed={located?.key === "replace"} data-tooltip={t("定位到对应文件")}
            onClick={() => locate({ key: "replace", files: replaced.map(row => row.rel) })}>
            {t("替换")} {replaced.length}
          </button>
        )}
        {removed.length > 0 && (
          <button className="file-action-badge" data-action="remove" type="button"
            aria-pressed={located?.key === "remove"} data-tooltip={t("定位到对应文件")}
            onClick={() => locate({ key: "remove", files: removed.map(row => row.rel) })}>
            {t("删除")} {removed.length}
          </button>
        )}
        {added.length > 0 && (
          <button className="file-action-badge" data-action="add" type="button"
            aria-pressed={located?.key === "add"} data-tooltip={t("定位到对应文件")}
            onClick={() => locate({ key: "add", files: added.map(row => row.rel) })}>
            {t("新增")} {added.length}
          </button>
        )}
        {(writeBytes > 0 || backupBytes > 0) && (
          <span className="preview-size-meta">
            {writeBytes > 0 ? t("预计写入 {0}", [size(writeBytes)]) : ""}
            {writeBytes > 0 && backupBytes > 0 ? " · " : ""}
            {backupBytes > 0 ? t("新增备份 {0}", [size(backupBytes)]) : ""}
          </span>
        )}
      </div>
    )}
    {plan.impact && <ImpactSummary impact={plan.impact} changed={changed} located={located} onLocate={locate} />}
    {located && (
      <div className="inline-actions">
        <span className="muted">{t("仅显示该组的 {0} 个文件。", [located.files.length])}</span>
        <GlassButton size="sm" onClick={() => setLocated(null)}>{t("显示全部文件")}</GlassButton>
      </div>
    )}
    {located ? (
      <>
        {changedShown.length > 0 && <FileChanges rows={changedShown} />}
        {keptShown.length > 0 && <FileChanges rows={keptShown} />}
        {!changedShown.length && !keptShown.length && <p className="muted">{t("没有找到该组对应的文件。")}</p>}
      </>
    ) : (
      <>
        {changed.length ? (
          <FileChanges rows={changed} />
        ) : (
          <p>{t("没有需要修改的文件。")}</p>
        )}
        {!!kept.length && (
          <details className="advanced">
            <summary>{t("保留的文件（{0}）", [kept.length])}</summary>
            <FileChanges rows={kept} />
          </details>
        )}
      </>
    )}
  </div>;
}

export function DeploymentFailureBody({
  outcome,
  issues,
  message,
  checks,
}: {
  outcome?: DeploymentOutcome;
  issues?: DeploymentIssue[];
  message?: string;
  checks?: PreflightCheck[];
}) {
  return (
    <div className="deployment-preview-files">
      <DeploymentIssuesPanel
        outcome={outcome}
        issues={issues}
        message={checks?.some(c => c.reason === message) ? undefined : message}
      />
      {!!checks?.length && (
        <PreflightCheckList checks={checks} title={t("前置环境检查结果")} />
      )}
    </div>
  );
}

const percentOf = (transfer: Transfer) =>
  transfer.total > 0 ? Math.max(0, Math.min(100, (transfer.loaded / transfer.total) * 100)) : 0;
const speedText = (bytes: number) => (bytes > 0 ? `${size(bytes)}/s` : "");
function remainingText(seconds: number) {
  if (!Number.isFinite(seconds) || seconds <= 0) return "";
  seconds = Math.max(1, Math.round(seconds));
  if (seconds < 60) return t("剩余约 {0} 秒", [seconds]);
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  return t("剩余约 {0} 分 {1} 秒", [minutes, rest]);
}

export function PreparationDialog({ progress, cancelling, cancelProgress, onRequestDiscard }: {
  progress: Transfer; cancelling: boolean; cancelProgress: () => void; onRequestDiscard: () => void;
}) {
  const percent = percentOf(progress);
  const downloading = progress.stage === "download";
  const stageLabel = progress.stage === "verify" ? t("校验文件")
    : progress.stage === "ready" ? t("已就绪")
      : downloading ? t("下载中") : t("准备中");
  const eta = downloading && progress.speed > 0 && progress.total > progress.loaded
    ? remainingText((progress.total - progress.loaded) / progress.speed)
    : "";
  return (
    <Modal
      title={t("准备组件")}
      requestOnly
      onClose={cancelProgress}
      closeDisabled={cancelling || progress.stage === "queued"}
      footer={
        <>
          <GlassButton size="sm" onClick={() => cancelProgress()} disabled={cancelling || progress.stage === "queued"}>
            {t(cancelling ? (downloading ? "正在暂停…" : "正在取消…") : (downloading ? "暂停下载" : "取消下载"))}
          </GlassButton>
          {downloading && progress.discardToken && <GlassButton size="sm" variant="danger" onClick={onRequestDiscard} disabled={cancelling}>{t("取消并清理")}</GlassButton>}
        </>
      }
    >
      <div className="transfer">
        <p className="transfer-head" role="status">
          <span className="transfer-name">
            {progress.count && progress.count > 1 && progress.index
              ? `${progress.index}/${progress.count} · `
              : ""}
            {t(progress.name)}
          </span>
          <span className="transfer-stage">{stageLabel}</span>
        </p>
        <ProgressBar
          max={100}
          value={downloading && progress.total > 0 ? percent : progress.stage === "ready" ? 100 : undefined}
          aria-label={t("下载进度")}
        />
        {!!progress.count && progress.count > 1 && !!progress.overallTotal && (
          <div className="transfer-overall">
            <small>{t("整体进度")}</small>
            <ProgressBar max={100} value={Math.min(100, (progress.overallLoaded || 0) / progress.overallTotal * 100)} aria-label={t("整体下载进度")} />
            <small>{size(progress.overallLoaded || 0)} / {size(progress.overallTotal)}</small>
          </div>
        )}
        <p className="transfer-meta">
          {downloading && progress.total > 0 && (
            <span>{size(progress.loaded)} / {size(progress.total)} · {percent.toFixed(0)}%</span>
          )}
          {downloading && progress.speed > 0 && <span>{speedText(progress.speed)}</span>}
          {downloading && !!progress.connections && <span>{t("{0} 连接", [progress.connections])}</span>}
          {progress.source && <span title={progress.sourceReason}>{progress.source}</span>}
          {eta && <span>{eta}</span>}
          {progress.note && <span>{progress.note}</span>}
        </p>
      </div>
    </Modal>
  );
}
