import { t, tWithLiterals } from "./i18n";
import { useStableEvent } from "./useStableEvent";
import { lazy, Suspense, useCallback, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { ReactNode } from "react";
import { Modal } from "./components";
import { GlassButton } from "./components/GlassControls";
import { DownloadContext } from "./features/downloadContext";
import { createTransferProgress, type Transfer, type DownloadKind, type QueueItem } from "./transferProgress";
import { getBridge } from "./bridge";
import { errorText, size } from "./gameIdentity";
import type { DownloadCancelOptions, NoticeTone, Result } from "./types";

let operationDialogsModule: Promise<typeof import("./features/OperationDialogs")> | undefined;
const loadOperationDialogs = () =>
  (operationDialogsModule ||= import("./features/OperationDialogs").catch((error) => {
    operationDialogsModule = undefined;
    throw error;
  }));

const LazyPreparationDialog = lazy(async () => ({
  default: (await loadOperationDialogs()).PreparationDialog,
}));

type Prompt = {
  id: number;
  title: string;
  body: ReactNode;
  confirm: string;
  alternative?: { label: string; select: () => void };
  blocked?: boolean;
  dismissOnly?: boolean;
  resolve: (v: boolean) => void;
};

export function useOperation(
  onMessage: (s: string, tone?: NoticeTone) => void,
  onInventoryChanged?: () => void,
) {
  const running = useRef(false);
  const transferSession = useRef(0);
  const transferTail = useRef<Promise<boolean>>(Promise.resolve(true));
  const queued = useRef(new Map<string, QueueItem>());
  const [queueItems, setQueueItems] = useState<QueueItem[]>([]);
  const nextPromptId = useRef(0);
  const cancelMode = useRef<"pause" | "discard" | "cancel">("cancel");
  const rate = useRef({ key: "", at: 0, bytes: 0, speed: 0 });
  const lastPaint = useRef(0);
  const [busy, setBusy] = useState(false),
    [prompts, setPrompts] = useState<Prompt[]>([]),
    [cancelling, setCancelling] = useState(false);
  const [transferProgress] = useState(createTransferProgress);
  // A single monotonic sample per asset keeps the speed honest when ranges
  // arrive in parallel and the reported byte count jumps.
  const absorb = (next: Omit<Transfer, "speed">) => {
    const key = `${next.discardToken ?? ""}|${next.name}|${next.stage}|${next.index ?? 0}|${next.total > 0}|${(next.overallTotal ?? 0) > 0}`;
    const now = performance.now();
    const seen = rate.current;
    if (seen.key !== key) rate.current = { key, at: now, bytes: next.loaded, speed: 0 };
    else if (next.stage === "download" && now - lastPaint.current < 120 && (next.total <= 0 || next.loaded < next.total)) return;
    else if (now - seen.at >= 500) {
      const speed = ((next.loaded - seen.bytes) * 1000) / (now - seen.at);
      const weight = 1 - Math.exp(-(now - seen.at) / 850);
      const smoothed = seen.speed > 0 && speed > 0 ? seen.speed + (speed - seen.speed) * weight : speed;
      rate.current = { key, at: now, bytes: next.loaded, speed: Math.max(0, smoothed) };
    }
    lastPaint.current = now;
    transferProgress.publish({ ...next, speed: rate.current.speed });
  };
  const ask = (
    title: string,
    body: ReactNode,
    confirm = t("继续"),
    blocked = false,
    alternative?: Prompt["alternative"],
    dismissOnly = false,
  ) => new Promise<boolean>(resolve => {
    const next = { id: ++nextPromptId.current, title, body, confirm, blocked, alternative, dismissOnly, resolve };
    setPrompts(queue => [...queue, next]);
  });
  const prompt = prompts[0];
  const finish = (ok: boolean) => {
    if (!prompt) return;
    setPrompts(queue => queue.filter(item => item !== prompt));
    prompt.resolve(ok);
  };
  const sourceOptions = async () => (await import("./downloadSources.ts")).readDownloadSources();
  // Storage reset has its own preview, progress and result. Share the same
  // lock with installs without adding a generic completion toast.
  const runExclusive = useCallback(async (work: () => Promise<void>) => {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    try { await work(); }
    finally { running.current = false; setBusy(false); }
  }, []);
  async function run(operation: (token?: string) => Promise<Result & {
    completionNotice?: { text: string; tone: NoticeTone };
  }>) {
    if (running.current) return false;
    running.current = true;
    setBusy(true);
    try {
      const prepare = async (dependencies: string[]) => {
        const sessionId = ++transferSession.current;
        rate.current = { key: "", at: 0, bytes: 0, speed: 0 };
        setCancelling(false);
        void loadOperationDialogs().catch(() => {});
        absorb({ sessionId, kind: "prepare", name: t("组件"), stage: "queued", loaded: 0, total: 0, note: t("检查本地缓存…") });
        const dispose = getBridge().onComponentProgress((p) =>
          absorb({
            sessionId,
            discardToken: p.discardToken,
            kind: "prepare",
            name: p.name || t("组件"),
            stage: p.stage || "prepare",
            loaded: p.loaded || 0,
            total: p.total || 0,
            index: p.index,
            count: p.count,
            overallLoaded: p.overallLoaded,
            overallTotal: p.overallTotal,
            source: p.source,
            sourceReason: p.sourceReason,
            connections: p.connections,
            note: p.stage === "verify" ? t("正在校验下载内容，请稍候。")
              : p.stage === "ready" ? t("已就绪，正在写入缓存…") : undefined,
          }),
        );
        try {
          const prepared = await getBridge().componentPrepare(
            dependencies,
            await sourceOptions(),
          );
          if (prepared.cancelled) return false;
          if (!prepared.ok)
            throw Error(prepared.message || t("组件准备未完成"));
          return true;
        } finally {
          dispose();
          transferProgress.publish(null);
          setCancelling(false);
        }
      };
      let result = await operation();
      for (let i = 0; result.dependencies?.length && i < 3; i++) {
        if (!(await ask(t("准备配套组件"), <>
          <p>{result.downloads?.length === 0
            ? t("将使用本地缓存或内置文件准备组件。")
            : t("优先复用本地缓存，只下载缺少的配套组件。")}</p>
          <ul>{result.downloads?.map(p => <li key={p.name}>{t(p.name)} · {size(p.size)}</li>)}</ul>
        </>, result.downloads?.length ? t("下载组件") : t("准备缓存")))) return false;
        if (!(await prepare(result.dependencies))) return false;
        result = await operation();
      }
      let attemptedOptional = false;
      while (result.preview || result.recoveryBlocked) {
        if (result.recoveryBlocked) {
          const reason = result.code === "errGameRunning" || result.code === "errRecoveryProcess"
            ? t("请先退出游戏及其辅助程序，再重新检查。")
            : result.message && result.message !== result.code
              ? t(result.message)
              : result.code === "errBackupInvalid"
                ? t("备份清单或恢复记录不完整，无法安全还原。")
                : t("未能验证恢复清单、备份文件或外部登记的归属。");
          if (!(await ask(t("恢复未完成"), <>
            <p role="alert">{reason}</p>
            <p>{t("请保留游戏目录中的 _DLSS5_Backup。重新检查会生成新的预览，确认后才会恢复文件。")}</p>
          </>, t("重新检查")))) return false;
          // A failed confirmation has consumed its token. Never replay it.
          result = await operation();
          continue;
        }
        const plan = result.preview;
        if (!plan) break;
        const { PreviewFiles } = await loadOperationDialogs();
        const offerLumenite = plan.optionalDependencies?.includes("lumenite");
        let prepareOptional = false;
        const changed = plan.rows.filter((row) => row.action !== "keep");
        const kept = plan.rows.filter((row) => row.action === "keep");
        const hasBlockingCheck = Boolean(plan.checks?.some(check => check.level === "block"));
        const previewBlocked = plan.conflicts.length > 0 || hasBlockingCheck;
        if (
          !(await ask(
            t("应用前变更预览"),
            <>
              <p className="path">{plan.dir}</p>
              {plan.notices?.map(note => <p key={note}>{t(note)}</p>)}
              {plan.kind === "restore" && plan.lock && <p>{t("恢复原始文件将同时解除此游戏的版本锁定。")}</p>}
              {!!plan.clearedSelections && <p>{t("恢复后，此游戏的 {0} 项自定义组件版本选择将清除。", [plan.clearedSelections])}</p>}
              {offerLumenite && <p>{t("此预览使用内置 vort_Motion 光流，可离线应用。")}</p>}
              <PreviewFiles plan={plan} changed={changed} kept={kept} />
              {plan.externalSteps?.map((s, i) => (
                <p className="path" key={i}>
                  {s.file} {s.args.join(" ")}
                </p>
              ))}
              {!previewBlocked &&
                !!(changed.length || plan.externalSteps?.length) && (
                  <p>{t("应用后请重新启动游戏，以加载修改后的组件。")}</p>
                )}
            </>,
            t("确认应用"),
            previewBlocked,
            offerLumenite && !attemptedOptional ? { label: t("准备 LumeniteFX 并重新预览"), select: () => { prepareOptional = true; } } : undefined,
          ))
        ) {
          if (!prepareOptional) return false;
          attemptedOptional = true;
          try {
            if (!(await prepare(["lumenite"]))) return false;
          } catch (error) {
            onMessage(errorText(error), "info");
          }
          result = await operation();
          continue;
        }
        result = await operation(plan.token);
        if (!result.recoveryBlocked) break;
      }
      if (result.cancelled) return false;
      if (!result.ok && (result.issues?.length || result.outcome || result.checks?.length)) {
        if (result.outcome === "changedAfterCommit" || result.outcome === "recoveryPending") onInventoryChanged?.();
        const { DeploymentFailureBody } = await loadOperationDialogs();
        const failureTitle = result.outcome === "changedAfterCommit"
          ? t("写入后复查发现文件变化")
          : result.outcome === "recoveryPending"
            ? t("操作未完成，需要手动恢复")
            : result.outcome === "rolledBack"
              ? t("写入核验未通过，已回滚")
              : result.outcome === "notStarted" && result.issues?.some(issue => issue.kind === "notWritable")
                ? t("无法写入目标位置")
                : t("前置检查或部署未通过");
        await ask(
          failureTitle,
          <DeploymentFailureBody
            outcome={result.outcome}
            issues={result.issues}
            message={result.message}
            checks={result.checks}
          />,
          t("关闭"),
          false,
          undefined,
          true,
        );
        // The modal has already explained the failure. Don't repeat it in a
        // toast that could obscure the next preview or recovery prompt.
        return false;
      }
      if (!result.ok && result.code === "errBackendRecovery")
        throw Error(t("检测到未完成的文件操作，请先在游戏页恢复原始文件。"));
      if (!result.ok)
        throw Error(result.message || result.code || t("操作未完成"));
      const completion = result.mfgResult?.skipped
        ? t("神经渲染配置已处理，当前游戏的 API 或位数不支持多帧生成。")
        : t("操作完成。");
      if (result.recordWarning) onMessage(result.recordWarning, "info");
      else if (result.completionNotice) onMessage(result.completionNotice.text, result.completionNotice.tone);
      else if (result.package && result.componentName && result.compatibility) {
        const label = t(result.componentName) + " " + (result.componentVersion || result.package.version);
        const { libraryDownloadNotice } = await import("./features/componentVerification");
        const notice = libraryDownloadNotice(result.package.component, result.compatibility);
        const args = notice.includeReason ? [label, t(result.compatibility.reason)] : [label];
        onMessage(t(notice.template, args), notice.tone);
      }
      else onMessage(completion, "ok");
      onInventoryChanged?.();
      return true;
    } catch (e) {
      onMessage(errorText(e), "error");
      return false;
    } finally {
      running.current = false;
      setBusy(false);
    }
  }
  const executeTransfer = (kind: DownloadKind, id: string, cached: boolean) => run(async () => {
    const bridge = getBridge();
    const sessionId = ++transferSession.current;
    cancelMode.current = "cancel";
    rate.current = { key: "", at: 0, bytes: 0, speed: 0 };
    setCancelling(false);
    const subscribe = kind === "library" ? bridge.onLibraryProgress : bridge.onComponentProgress;
    const dispose = subscribe(p => {
      absorb({
        sessionId,
        kind,
        id,
        discardToken: p.discardToken,
        name: p.name || id,
        stage: p.stage || "download",
        loaded: p.loaded || 0,
        total: p.total || 0,
        source: p.source,
        sourceReason: p.sourceReason,
        connections: p.connections,
        index: p.index,
        count: p.count,
        overallLoaded: p.overallLoaded,
        overallTotal: p.overallTotal,
        note: p.stage === "verify" ? t("正在校验下载内容，请稍候。") : undefined,
      });
    });
    absorb({ sessionId, kind, id, name: id, stage: cached ? "checking" : "queued", loaded: 0, total: 0 });
    try {
      const options = await sourceOptions();
      const result = kind === "library" ? await bridge.libraryDownload(id, options) : await bridge.componentPrepare(["runtime:" + id], options);
      if (result.cancelled) {
        const mode = cancelMode.current as "pause" | "discard" | "cancel";
        onMessage(t(result.discarded ? "已取消下载并清理临时分段。" : mode === "pause" ? "已暂停下载，已保留可续传数据。" : "已取消下载。"), "info");
      }
      return result;
    } finally {
      dispose();
      transferProgress.publish(null);
      setCancelling(false);
    }
  });
  const runTransfer = (kind: DownloadKind, id: string, cached: boolean) => {
    const key = `${kind}:${id}`;
    if (queued.current.has(key)) return Promise.resolve(true);
    const item = { key, id };
    queued.current.set(key, item);
    setQueueItems([...queued.current.values()]);
    const execute = async () => {
      if (queued.current.get(key) !== item) return false;
      queued.current.delete(key);
      setQueueItems([...queued.current.values()]);
      return executeTransfer(kind, id, cached);
    };
    const result = transferTail.current.then(execute, execute);
    transferTail.current = result.catch(() => false);
    return result;
  };
  const downloadVersion = (id: string, cached = false) => runTransfer("library", id, cached);
  const downloadRuntime = (id: string, cached: boolean) => runTransfer("runtime", id, cached);
  const cancelProgress = async (discardToken?: string): Promise<Result> => {
    const progress = transferProgress.getSnapshot();
    if (!progress || cancelling || (progress.stage === "queued" && progress.kind !== "library") ||
      (discardToken !== undefined && (progress.stage !== "download" || progress.discardToken !== discardToken))) {
      return { ok: false, code: "transferChanged" };
    }
    const options: DownloadCancelOptions = discardToken !== undefined ? { discard: true, discardToken } : { discard: false };
    cancelMode.current = options.discard ? "discard" : progress.stage === "download" ? "pause" : "cancel";
    setCancelling(true);
    let result: Result;
    try {
      const bridge = getBridge();
      result = await (progress.kind === "library" ? bridge.libraryCancel(options) : bridge.componentCancelPrepare(options));
    } catch (error) {
      result = { ok: false, message: errorText(error) };
    }
    if (!result.ok) {
      if (transferProgress.getSnapshot()?.sessionId === progress.sessionId) {
        cancelMode.current = "cancel";
        setCancelling(false);
      }
      if (!options.discard && result.message) onMessage(result.message, "error");
    }
    return result;
  };
  const dialog = prompt && (
    <Modal
      key={prompt.id}
      title={prompt.title}
      onClose={() => finish(false)}
      footer={dismiss =>
        prompt.dismissOnly ? (
          <GlassButton size="sm" variant="tinted" onClick={dismiss}>
            {prompt.confirm}
          </GlassButton>
        ) : (
          <>
            <GlassButton size="sm" onClick={dismiss}>{t("取消")}</GlassButton>
            {prompt.alternative && <GlassButton size="sm" onClick={() => { prompt.alternative?.select(); finish(false); }}>{prompt.alternative.label}</GlassButton>}
            <GlassButton
              size="sm"
              variant="tinted"
              disabled={prompt.blocked}
              onClick={() => finish(true)}
            >
              {prompt.confirm}
            </GlassButton>
          </>
        )
      }
    >
      {prompt.body}
    </Modal>
  );
  const removeQueued = (key: string) => {
    const item = queued.current.get(key);
    if (!item) return;
    queued.current.delete(key);
    setQueueItems([...queued.current.values()]);
    onMessage(t("已移出队列：{0}", [item.id]), "info");
  };
  const stableCancel = useStableEvent(cancelProgress);
  const stableRuntime = useStableEvent(downloadRuntime);
  const stableRemove = useStableEvent(removeQueued);
  const feedback = useMemo(() => ({
    transferProgress, cancelling, queueItems,
    cancelProgress: stableCancel, downloadRuntime: stableRuntime, removeQueued: stableRemove,
  }), [transferProgress, cancelling, queueItems, stableCancel, stableRuntime, stableRemove]);
  return {
    run: useStableEvent(run),
    runExclusive,
    ask: useStableEvent(ask),
    busy,
    dialog,
    downloadVersion: useStableEvent(downloadVersion),
    feedback,
  };
}

type DiscardConfirmation = {
  token: string;
  name: string;
  feedback?: string;
};

export function TransferFeedback({ feedback, children }: {
  feedback: ReturnType<typeof useOperation>["feedback"]; children: ReactNode;
}) {
  const { transferProgress, cancelling, cancelProgress, downloadRuntime, removeQueued, queueItems } = feedback;
  const target = useSyncExternalStore(transferProgress.subscribe, transferProgress.getTarget);
  const progress = typeof target === "string" ? null : target;
  const [discardConfirm, setDiscardConfirm] = useState<DiscardConfirmation | null>(null);
  const requestDiscard = useCallback((target: Transfer) => {
    if (!target.discardToken) return;
    const name = target.name && target.name !== t("组件") ? t(target.name) : target.id || t("组件");
    setDiscardConfirm({ token: target.discardToken, name });
  }, []);
  const confirmDiscard = async () => {
    if (!discardConfirm) return;
    const result = await cancelProgress(discardConfirm.token);
    setDiscardConfirm(current => {
      if (current !== discardConfirm) return current;
      if (result.ok) return null;
      return { ...current, feedback: result.code === "transferChanged" ? t("当前任务已变化，未执行清理。") : result.message || t("操作未完成") };
    });
  };
  const activeKey = typeof target === "string" ? target : null;
  const context = useMemo(() => ({
    transferProgress, activeKey, cancelling, downloadRuntime, removeQueued, queueItems,
    cancel: () => void cancelProgress(), requestDiscard,
  }), [transferProgress, activeKey, cancelling, downloadRuntime, removeQueued, queueItems, cancelProgress, requestDiscard]);
  return <DownloadContext.Provider value={context}>
    {children}
    {progress?.kind === "prepare" && (
      <Suspense fallback={null}>
        <LazyPreparationDialog
          progress={progress}
          cancelling={cancelling}
          cancelProgress={cancelProgress}
          onRequestDiscard={() => requestDiscard(progress)}
        />
      </Suspense>
    )}
    {discardConfirm && <Modal title={t("取消并清理下载")} onClose={() => setDiscardConfirm(null)} footer={dismiss => discardConfirm.feedback
      ? <GlassButton key="dismiss" size="sm" autoFocus onClick={dismiss}>{t("关闭")}</GlassButton> : <>
      <GlassButton size="sm" onClick={dismiss}>{t("保留下载")}</GlassButton>
      <GlassButton size="sm" variant="danger" disabled={cancelling} onClick={() => void confirmDiscard()}>{t("确认取消并清理")}</GlassButton>
    </>}>
      {discardConfirm.feedback ? <p role="status">{discardConfirm.feedback}</p> : <>
      <p>{tWithLiterals("将停止 {0}，删除本次下载的临时分段；已入库组件和其他任务不受影响。", [discardConfirm.name])}</p>
      <p className="muted">{t("普通暂停会保留可续传数据；只有确认清理才会删除临时分段。")}</p>
      </>}
    </Modal>}
  </DownloadContext.Provider>;
}
