import { TextField } from "../TextFields";
import { NavHighlight } from "../components/NavHighlight";
import { PerformanceMonitor, type MonitorControls } from "./PerformanceMonitor";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import {
  ArrowRight,
  ChevronRight,
  Code2,
  Eye,
  Keyboard,
  Layers,
  Plus,
  RotateCcw,
  Trash2,
} from "lucide-react";
import { getBridge } from "../bridge";
import { useWindowReturn } from "../useWindowReturn";
import { onWindowVisibility, windowHidden } from "../windowVisibility";
import { Loading, Modal, navigateRadioGroup } from "../components";
import { Switch } from "../components/GlassFields";
import { GlassButton, GlassNavTrack } from "../components/GlassControls";
import { ActionMenu } from "./GraphicsActions";
import { errorText, gameContainingDirectory } from "../gameIdentity";
import { dateTime, t, useLanguage, tWithLiterals } from "../i18n";
import { keyFromEvent, keyLabel } from "../overlay-hotkey";
import type {
  MessageFn,
  OverlayPrefs,
  OverlayLibrary,
  OverlayBridgeState,
  OverlayEvidence,
  OverlayResult,
} from "../types";
import "./Overlay.css";

const THEMES = [
  { id: "blue", name: "蔚蓝", accent: "#56b4f5" },
  { id: "teal", name: "青碧", accent: "#4fd1c5" },
  { id: "purple", name: "紫晶", accent: "#a78bfa" },
];

function dotInk(hex: string) {
  if (!/^#[0-9a-f]{6}$/i.test(hex)) return "#0f1318";
  const r = parseInt(hex.slice(1, 3), 16);
  const g = parseInt(hex.slice(3, 5), 16);
  const b = parseInt(hex.slice(5, 7), 16);
  return 0.299 * r + 0.587 * g + 0.114 * b < 145 ? "#ffffff" : "#0f1318";
}

type Appearance = Pick<OverlayPrefs, "theme" | "custom">;
type AppearanceDraft = {
  theme?: string;
  customName?: string;
  customAccent?: string;
  customRemoved?: boolean;
};
type SaveScope = "appearance" | "hotkey" | "enabled" | "repair";

function sameAppearance(a: Appearance, b: Appearance) {
  return (
    a.theme === b.theme &&
    a.custom?.name === b.custom?.name &&
    a.custom?.accent === b.custom?.accent
  );
}

// Only edited fields override fresh settings from another window or a
// partial save. Never turn a saved theme into an unrequested replacement.
function resolveAppearance(prefs: OverlayPrefs | null, draft: AppearanceDraft): Appearance | null {
  if (!prefs) return null;
  if (draft.customRemoved) return {theme:draft.theme ?? "blue", custom:null};
  const theme = draft.theme ?? prefs.theme;
  const hasCustom = prefs.custom || theme === "custom" ||
    draft.customName !== undefined || draft.customAccent !== undefined;
  return {
    theme,
    custom:hasCustom ? {
      name:draft.customName ?? prefs.custom?.name ?? t("我的主题"),
      accent:draft.customAccent ?? prefs.custom?.accent ?? "#38bdf8",
    } : null,
  };
}

function pruneAppearanceDraft(draft: AppearanceDraft, saved: OverlayPrefs): AppearanceDraft {
  const next = {...draft};
  if (next.theme === saved.theme) delete next.theme;
  if (next.customRemoved && !saved.custom) delete next.customRemoved;
  if (next.customName === saved.custom?.name) delete next.customName;
  if (next.customAccent === saved.custom?.accent) delete next.customAccent;
  return next;
}

function Preview({
  theme,
  custom,
  hotkey,
}: {
  theme: string;
  custom: OverlayPrefs["custom"];
  hotkey: OverlayPrefs["hotkey"];
}) {
  const language = useLanguage();
  const frame = useRef<HTMLIFrameElement>(null);
  const configure = useCallback(
    () =>
      frame.current?.contentWindow?.postMessage(
        {
          type: "neuralframe-preview-config",
          theme,
          custom,
          hotkey: keyLabel(hotkey),
          language,
          motion: document.documentElement.dataset.motion,
          safeGraphics:
            document.documentElement.dataset.safeGraphics === "true",
        },
        "*",
      ),
    [theme, custom, hotkey.key, hotkey.mods, language],
  );
  useEffect(configure, [configure]);
  useEffect(() => {
    const observer = new MutationObserver(configure);
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-safe-graphics", "data-motion"],
    });
    return () => observer.disconnect();
  }, [configure]);
  return (
    <div className="overlay-preview-stage">
      <iframe
        sandbox="allow-scripts"
        ref={frame}
        src="./overlay-preview.html"
        onLoad={configure}
        title={t("交互式面板预览")}
      />
    </div>
  );
}

export function Overlay({
  message,
  active = true,
  refreshToken = 0,
  onOpenGame,
  monitor,
}: {
  message: MessageFn;
  active?: boolean;
  refreshToken?: number;
  onOpenGame?: (dir: string) => void;
  monitor: MonitorControls;
}) {
  const [prefs, setPrefs] = useState<OverlayPrefs | null>(null);
  const [canRepairPrefs, setCanRepairPrefs] = useState(false);
  const [library, setLibrary] = useState<OverlayLibrary | null>(null);
  const [bridge, setBridge] = useState<OverlayBridgeState | null>(null);
  const [prefsError, setPrefsError] = useState(""),
    [libraryError, setLibraryError] = useState(""),
    [bridgeError, setBridgeError] = useState("");
  const [busy, setBusy] = useState(false);
  const locked = useRef(false),
    prefsRevision = useRef(0),
    libraryRevision = useRef(0);
  const [appearanceDraft, setAppearanceDraft] = useState<AppearanceDraft>({});
  const [windowVisible, setWindowVisible] = useState(!windowHidden());
  const [dialogError, setDialogError] = useState("");
  const [previewOpen, setPreviewOpen] = useState(false);
  const [hotkey, setHotkey] = useState<OverlayPrefs["hotkey"] | null>(null);
  const [keyError, setKeyError] = useState("");
  const [bgOverlays, setBgOverlays] = useState<OverlayEvidence | null>(null);
  const [bgLoading, setBgLoading] = useState(false);
  const [bgError, setBgError] = useState("");
  const bgGeneration = useRef(0);
  const hasBackgroundOverlayApi = typeof getBridge().checkBackgroundOverlays === "function";
  const currentAppearance = resolveAppearance(prefs, appearanceDraft);
  const appearanceDirty = !!(
    prefs &&
    currentAppearance &&
    !sameAppearance(currentAppearance, prefs)
  );
  const returnRevision = useWindowReturn(
    active,
    busy || !!hotkey || previewOpen,
  );
  const capture = useRef<HTMLButtonElement>(null);
  const refreshBridge = useRef<() => void>(() => {});
  const readPrefs = useCallback(async () => {
    const revision = ++prefsRevision.current;
    setPrefsError("");
    setCanRepairPrefs(false);
    try {
      const settings = await getBridge().overlayPreferences();
      if (revision !== prefsRevision.current) return;
      if (!settings.ok) {
        const damaged = settings.code === "INVALID_OVERLAY_PREFS";
        setCanRepairPrefs(damaged);
        throw Error(damaged ? t("叠加层设置文件已损坏。") : settings.error);
      }
      setPrefs(settings.value);
      setAppearanceDraft((current) =>
        pruneAppearanceDraft(current, settings.value),
      );
    } catch (e) {
      if (revision === prefsRevision.current) setPrefsError(errorText(e));
    }
  }, []);
  const readLibrary = useCallback(async () => {
    const revision = ++libraryRevision.current;
    setLibraryError("");
    try {
      const entries = await getBridge().overlays();
      if (revision !== libraryRevision.current) return;
      if (!entries.ok) throw Error(entries.error);
      setLibrary(entries.value);
    } catch (e) {
      if (revision === libraryRevision.current) setLibraryError(errorText(e));
    }
  }, []);
  useEffect(() => {
    if (!active || windowHidden()) return;
    void readPrefs();
    void readLibrary();
    return () => {
      ++prefsRevision.current;
      ++libraryRevision.current;
    };
  }, [active, refreshToken, returnRevision, readPrefs, readLibrary]);
  // The install preference says nothing about service or game connection health.
  // Poll only this lightweight status while the page and window are visible.
  useEffect(() => {
    if (!active) return;
    let disposed = false,
      revision = 0,
      timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      const request = ++revision;
      if (windowHidden() || disposed) return;
      try {
        const result = await getBridge().overlayBridge();
        if (disposed || request !== revision) return;
        if (!result.ok) throw Error(result.error);
        setBridge(result.value);
        setBridgeError("");
      } catch (e) {
        if (!disposed && request === revision) {
          setBridge(null);
          setBridgeError(errorText(e));
        }
      } finally {
        if (!disposed && request === revision) timer = setTimeout(poll, 5000);
      }
    };
    const refresh = () => {
      clearTimeout(timer);
      ++revision;
      if (!windowHidden()) void poll();
    };
    refreshBridge.current = refresh;
    const unsubscribeVisibility = onWindowVisibility(() => {
      setWindowVisible(!windowHidden());
      // Cancel immediately on hide. useWindowReturn coalesces visibility and
      // focus notifications and restarts polling once on return.
      if (windowHidden()) refresh();
    });
    setWindowVisible(!windowHidden());
    refresh();
    return () => {
      disposed = true;
      refreshBridge.current = () => {};
      ++revision;
      clearTimeout(timer);
      unsubscribeVisibility();
    };
  }, [active, refreshToken, returnRevision]);
  useEffect(() => {
    if (hotkey) capture.current?.focus();
  }, [Boolean(hotkey)]);
  useEffect(() => {
    if (!active && !busy) {
      setPreviewOpen(false);
      setHotkey(null);
    }
  }, [active, busy]);
  useEffect(() => {
    if (!active) {
      ++bgGeneration.current;
      setBgLoading(false);
    }
    return () => {
      ++bgGeneration.current;
    };
  }, [active]);

  // Manual user-triggered background overlay check only (never polled).
  const handleCheckBackgroundOverlays = async () => {
    const check = getBridge().checkBackgroundOverlays;
    if (typeof check !== "function") {
      setBgError(t("当前版本暂不支持后台叠加层检查。"));
      return;
    }
    const request = ++bgGeneration.current;
    setBgLoading(true);
    setBgError("");
    try {
      const result = await check();
      if (request !== bgGeneration.current) return;
      setBgOverlays(result);
    } catch (err) {
      if (request === bgGeneration.current) setBgError(errorText(err));
    } finally {
      if (request === bgGeneration.current) setBgLoading(false);
    }
  };

  const save = async (patch: Partial<OverlayPrefs>, scope: SaveScope) => {
    if (locked.current) return false;
    locked.current = true;
    setBusy(true);
    setDialogError("");
    try {
      const result = await getBridge().saveOverlayPreferences(patch);
      if (!result.ok) throw Error(result.error);
      ++prefsRevision.current;
      setPrefs(result.value);
      const applied = scope === "appearance" || scope === "repair";
      setAppearanceDraft(current => applied ? {} : pruneAppearanceDraft(current, result.value));
      setPrefsError("");
      setCanRepairPrefs(false);
      const saved = scope === "appearance" ? t("F8 面板外观已应用并保存。")
        : scope === "repair" ? t("已恢复 F8 面板默认设置。")
        : scope === "hotkey" ? t("面板快捷键已保存。") : t("后续安装选项已保存。");
      const remaining = !applied && resolveAppearance(result.value, appearanceDraft);
      const kept = remaining && !sameAppearance(remaining, result.value);
      message(kept ? saved + " " + t("外观草稿已保留。") : saved, "ok");
      return true;
    } catch (e) {
      const text = errorText(e);
      setDialogError(text);
      message(text, "error");
      return false;
    } finally {
      locked.current = false;
      setBusy(false);
    }
  };
  const action = async (
    fn: () => Promise<OverlayResult<unknown>>,
    success?: string,
  ) => {
    if (locked.current) return;
    locked.current = true;
    setBusy(true);
    try {
      const result = await fn();
      if (!result.ok) throw Error(result.error);
      // null is the native dialog's cancelled result, never an installation.
      if (result.value !== null && success) {
        message(t(success), "ok");
        await readLibrary();
        refreshBridge.current();
      }
    } catch (e) {
      message(errorText(e), "error");
    } finally {
      locked.current = false;
      setBusy(false);
    }
  };
  const themes = [
    ...THEMES,
    {
      id: "custom",
      name: "自定义",
      accent: currentAppearance?.custom?.accent || "#38bdf8",
    },
  ];
  const activeAccent =
    themes.find((item) => item.id === currentAppearance?.theme)?.accent ||
    "#56b4f5";
  const builtin = library?.overlays.find((entry) => entry.builtin);
  const customEntries =
    library?.overlays.filter((entry) => !entry.builtin) || [];
  const updateDraft = (updater: (current: AppearanceDraft) => AppearanceDraft) => {
    setAppearanceDraft((current) => {
      const next = updater(current);
      return prefs ? pruneAppearanceDraft(next, prefs) : next;
    });
  };
  const selectTheme = (theme: string) => {
    if (!prefs || busy) return;
    setDialogError("");
    // A hidden, invalid custom draft must not prevent applying a built-in theme.
    // Keep untouched fields synced with saved preferences while preserving valid edits.
    updateDraft((current) => {
      const next: AppearanceDraft = { ...current, theme };
      if (theme === "custom") {
        delete next.customRemoved;
      } else if (next.customName !== undefined && !next.customName.trim()) {
        // An invalid name also invalidates the paired accent change.
        delete next.customName;
        delete next.customAccent;
      }
      return next;
    });
  };
  const editCustom = (patch: Partial<NonNullable<OverlayPrefs["custom"]>>) => {
    if (!prefs || busy) return;
    updateDraft((current) => {
      const next: AppearanceDraft = { ...current, theme: "custom" };
      delete next.customRemoved;
      if ("name" in patch) next.customName = patch.name;
      if ("accent" in patch) next.customAccent = patch.accent;
      return next;
    });
  };
  const removeCustomTheme = () => {
    if (!prefs || busy) return;
    updateDraft(() => ({ theme: "blue", customRemoved: true }));
  };
  const applyAppearance = async () => {
    if (!currentAppearance || !appearanceDirty) return;
    await save(currentAppearance, "appearance");
  };
  const connection = !bridge
    ? t("状态未知")
    : !bridge.listening
      ? t("未连接")
      : bridge.connected
        ? t(bridge.game ? "已连接 · 有运行数据" : "已连接 · 等待数据")
        : t("等待游戏连接");
  return (
    <div className="page-scroll overlay-page">
      <div className="overlay-intro">
        <p>{t("管理 NeuralFrame 游戏内面板的外观、快捷键与插件安装。")}</p>
        <div className="overlay-intro-actions">
          <ActionMenu label="更多叠加层操作">
            <button
              disabled={busy}
              onClick={() => void action(() => getBridge().overlaySource())}
            >
              <Code2 size={14} />
              {t("开发者文件")}
            </button>
          </ActionMenu>
        </div>
      </div>
      <PerformanceMonitor {...monitor} active={active} refreshToken={refreshToken}/>

      <section
        id="overlay-appearance-preview"
        className="overlay-workbench"
        data-dirty={appearanceDirty || undefined}
        aria-label={t("面板外观")}
      >
        <header className="overlay-workbench-head">
          <div className="overlay-workbench-title">
            <Layers aria-hidden="true" size={18} />
            <h2>{t("F8 内置控制面板")}</h2>
            <small
              className="overlay-draft-badge"
              data-dirty={appearanceDirty || undefined}
            >
              {t(appearanceDirty ? "外观尚未应用" : "当前外观已保存")}
            </small>
          </div>
          <GlassButton
            size="sm"
            className="overlay-open-preview"
            icon={<Eye size={14} />}
            disabled={!prefs}
            onClick={() => setPreviewOpen(true)}
          >
            {t("交互预览")}
          </GlassButton>
        </header>
        <div className="overlay-status-band">
          <div className="overlay-health" role="group" aria-label={t("面板状态")}>
            <div
              data-state={
                bridge?.addon === false
                  ? "error"
                  : bridge?.addon
                    ? "ready"
                    : "neutral"
              }
            >
              <span>{t("插件文件")}</span>
              <strong>
                {t(!bridge ? "状态未知" : bridge.addon ? "文件齐全" : "文件缺失")}
              </strong>
            </div>
            <div
              data-state={
                bridge?.listening === false
                  ? "error"
                  : bridge?.listening
                    ? "ready"
                    : "neutral"
              }
            >
              <span>{t("本地服务")}</span>
              <strong>
                {t(!bridge ? "状态未知" : bridge.listening ? "运行中" : "未运行")}
              </strong>
            </div>
            <div
              data-state={
                bridge?.listening && bridge.connected ? "connected" : "neutral"
              }
            >
              <span>{t("游戏连接")}</span>
              <strong>{connection}</strong>
            </div>
          </div>
          <p className="overlay-connection-hint muted" role="status">
            {t(
              bridge?.connected && bridge.listening
                ? "请保持 NeuralFrame 运行，使用 {0} 打开已连接的内置面板。"
                : "游戏加载面板插件后才会建立连接；文件齐全或服务运行不代表已经安装到游戏。",
              [prefs ? keyLabel(prefs.hotkey) : "…"],
            )}
          </p>
          {bridgeError && (
            <p className="error" role="alert">
              {t(bridgeError)}{" "}
              <GlassButton size="sm" onClick={() => refreshBridge.current()}>{t("重试")}</GlassButton>
            </p>
          )}
          {bridge?.addon === false && (
            <p className="error">{t("缺少内置面板插件，游戏无法加载 F8 面板。")}</p>
          )}
          {bridge?.listening === false && (
            <p className="error">{t("叠加层服务未运行，请重启 NeuralFrame。")}</p>
          )}
          {prefsError && (
            <p className="error" role="alert">
              {t(prefsError)}{" "}
              <GlassButton size="sm" onClick={() => void readPrefs()}>{t("重试")}</GlassButton>
              {canRepairPrefs && <GlassButton size="sm" disabled={busy} onClick={() => void save({}, "repair")}>{t("恢复默认设置")}</GlassButton>}
            </p>
          )}
        </div>
        {!prefs ? (
          !prefsError && (
            <div className="overlay-workbench-loading">
              <Loading text={t("读取面板设置…")} />
            </div>
          )
        ) : (
          <div className="overlay-workbench-body">
            <div className="overlay-appearance-col">
              <span className="overlay-col-label">{t("主题配色")}</span>
              <div
                className="overlay-theme-options relative isolate rounded-full"
                data-glass-host=""
                role="radiogroup"
                aria-label={t("主题配色")}
                onKeyDown={navigateRadioGroup}
              >
                <GlassNavTrack value={currentAppearance?.theme || "blue"}>
                  {highlight => themes.map((theme, index) => {
                    const selected = currentAppearance?.theme === theme.id;
                    return (
                      <button
                        key={theme.id}
                        type="button"
                        role="radio"
                        disabled={busy}
                        aria-checked={selected}
                        tabIndex={selected ? 0 : -1}
                        onClick={() => selectTheme(theme.id)}
                        style={
                          {
                            "--theme-color": theme.accent,
                            "--dot-ink": dotInk(theme.accent),
                          } as CSSProperties
                        }
                      >
                        {highlight(index, selected) && (
                          <NavHighlight />
                        )}
                        <svg className="overlay-color-dot relative z-20" viewBox="0 0 16 16" aria-hidden="true">
                          <circle cx="8" cy="8" r="8" fill={theme.accent} />
                          {selected && (
                            <path
                              d="M4.6 8.2L6.9 10.5L11.5 5.6"
                              fill="none"
                              stroke={dotInk(theme.accent)}
                              strokeWidth="1.9"
                              strokeLinecap="round"
                              strokeLinejoin="round"
                            />
                          )}
                        </svg>
                        <span className="relative z-20">{t(theme.name)}</span>
                      </button>
                    );
                  })}
                </GlassNavTrack>
              </div>
              {currentAppearance?.theme === "custom" &&
                currentAppearance.custom && (
                  <div className="overlay-custom-fields">
                    <label>
                      {t("主题名称")}
                      <TextField
                        aria-label={t("主题名称")}
                        value={currentAppearance.custom.name}
                        maxLength={32}
                        disabled={busy}
                        onValueChange={(name) => editCustom({ name })}
                      />
                    </label>
                    <div className="overlay-color-field">
                      <label htmlFor="overlay-custom-accent">
                        {t("强调色")}
                      </label>
                      <div className="overlay-color-control">
                        <input
                          id="overlay-custom-accent"
                          type="color"
                          value={currentAppearance.custom.accent}
                          disabled={busy}
                          onChange={(e) =>
                            editCustom({ accent: e.target.value })
                          }
                        />
                        <code className="overlay-hex-code" aria-hidden="true">
                          {currentAppearance.custom.accent.toUpperCase()}
                        </code>
                      </div>
                    </div>
                    <GlassButton
                      size="sm"
                      variant="danger"
                      className="w-8! px-0!"
                      aria-label={t("删除自定义主题")}
                      data-tooltip={t("删除自定义主题")}
                      disabled={busy}
                      onClick={removeCustomTheme}
                    >
                      <Trash2 size={14} />
                    </GlassButton>
                  </div>
                )}
              <div className="overlay-appearance-footer">
                <p className="muted overlay-theme-hint">
                  {t(
                    "选择配色仅改变预览；应用后同步到已连接的 NeuralFrame 面板。",
                  )}
                </p>
                <div className="inline-actions overlay-appearance-actions">
                  <GlassButton
                    size="sm"
                    disabled={busy || !appearanceDirty}
                    onClick={() => {
                      setAppearanceDraft({});
                      setDialogError("");
                    }}
                  >
                    {t("撤销")}
                  </GlassButton>
                  <GlassButton
                    size="sm"
                    variant="tinted"
                    disabled={
                      busy ||
                      !appearanceDirty ||
                      (currentAppearance?.theme === "custom" &&
                        !currentAppearance.custom?.name.trim())
                    }
                    onClick={() => void applyAppearance()}
                  >
                    {t("应用外观")}
                  </GlassButton>
                </div>
              </div>
              {dialogError && !hotkey && (
                <p className="error" role="alert">
                  {t(dialogError)}
                </p>
              )}
            </div>
            <div className="overlay-control-col">
              <span className="overlay-col-label">{t("快捷键与安装")}</span>
              <div className="overlay-setting-line">
                <span>{t("面板快捷键")}</span>
                <GlassButton
                  size="sm"
                  className="overlay-hotkey-trigger"
                  icon={<Keyboard size={14} />}
                  disabled={busy}
                  onClick={() => {
                    setHotkey({ ...prefs.hotkey });
                    setKeyError("");
                    setDialogError("");
                  }}
                >
                  <kbd className="overlay-key-cap">
                    {keyLabel(prefs.hotkey)}
                  </kbd>
                </GlassButton>
              </div>
              <span className="check-label overlay-install-toggle">
                <Switch
                  aria-label={t("随支持的安装路线添加内置面板")}
                  checked={prefs.enabled}
                  disabled={busy}
                  onChange={(checked) => void save({ enabled: checked }, "enabled")}
                />
                {t("随支持的安装路线添加内置面板")}
              </span>
              <p className="muted overlay-setting-note">
                {t(
                  "此开关仅决定后续安装是否附带面板，不会卸载已有插件。快捷键与此开关单独保存。",
                )}
              </p>
            </div>
          </div>
        )}
        <dl className="overlay-compat">
          <div>
            <dt>{t("联动组件")}</dt>
            <dd>
              {t(
                "游戏内实时调节 RenoDX（DLSS 5 参数与画质风格）、Feeder（无原生 DLSS 的深度与运动矢量）以及 ReShade .fx 着色器。",
              )}
            </dd>
          </div>
          <div>
            <dt>{t("适用与运行")}</dt>
            <dd>
              {t(
                "支持 64 位 DX11 / DX12（原生 DLSS / Feeder + ReShade 路线），需保持 NeuralFrame 后台运行；鸣潮独立加载器与 Encore 面板由各自组件管理。",
              )}
            </dd>
          </div>
        </dl>
      </section>

      <section className="overlay-management" aria-label={t("面板插件与安装")}>
        <div className="overlay-management-heading">
          <div>
            <h2>{t("面板插件与安装")}</h2>
            <p className="muted">
              {t("安装到游戏需要已有支持插件的 ReShade，并匹配游戏位数。")}
            </p>
          </div>
          <GlassButton
            size="sm"
            icon={<Plus size={15} />}
            disabled={busy}
            onClick={() =>
              void action(
                () => getBridge().overlayAdd(),
                "自定义叠加层已添加到组件库。",
              )
            }
          >
            {t("导入面板插件…")}
          </GlassButton>
        </div>
        {libraryError && (
          <p className="error" role="alert">
            {t(libraryError)}{" "}
            <GlassButton size="sm" onClick={() => void readLibrary()}>{t("重试")}</GlassButton>
          </p>
        )}
        {!library ? (
          !libraryError && <Loading text={t("读取组件与版本记录…")} />
        ) : (
          <>
            <div className="overlay-entry overlay-builtin">
              <div>
                <strong>{t("内置 F8 面板插件")}</strong>
                <div className="overlay-entry-meta">
                  <span
                    className="overlay-meta-tag"
                    data-tone={builtin?.ready ? "ok" : "error"}
                  >
                    {t(builtin?.ready ? "本地可用" : "插件文件缺失")}
                  </span>
                  {builtin?.architecture && (
                    <span className="overlay-meta-tag">
                      {builtin.architecture}-bit
                    </span>
                  )}
                </div>
              </div>
              <GlassButton
                size="sm"
                disabled={busy || !builtin?.ready}
                onClick={() =>
                  void action(
                    () => getBridge().overlayInstall("builtin"),
                    "叠加层已安装到游戏目录。",
                  )
                }
              >
                {t("安装到游戏…")}
              </GlassButton>
            </div>
            <details
              key={`custom-${customEntries.length > 0 ? "some" : "none"}`}
              className="overlay-management-details"
              open={customEntries.length > 0 || undefined}
            >
              <summary>
                <ChevronRight size={14} aria-hidden="true" />
                {t("自定义面板插件")}
                <small>{customEntries.length}</small>
              </summary>
              {customEntries.length ? (
                customEntries.map((entry) => (
                  <article className="overlay-entry" key={entry.id}>
                    <div>
                      <strong>{entry.name}</strong>
                      <div className="overlay-entry-meta">
                        <span
                          className="overlay-meta-tag"
                          data-tone={entry.ready ? "ok" : "error"}
                        >
                          {t(entry.ready ? "本地可用" : "文件异常")}
                        </span>
                        <span className="overlay-meta-tag">
                          {entry.architecture}-bit
                        </span>
                      </div>
                      <p className="muted">
                        {t("外部原生插件不支持此处的主题预览。")}
                      </p>
                    </div>
                    <div className="inline-actions">
                      <GlassButton
                        size="sm"
                        disabled={busy || !entry.ready}
                        onClick={() =>
                          void action(
                            () => getBridge().overlayInstall(entry.id),
                            "叠加层已安装到游戏目录。",
                          )
                        }
                      >
                        {t("安装到游戏…")}
                      </GlassButton>
                      <GlassButton
                        size="sm"
                        variant="danger"
                        className="w-8! px-0!"
                        aria-label={tWithLiterals("从组件库移除 {0}", [entry.name])}
                        data-tooltip={t("从组件库移除")}
                        disabled={busy}
                        onClick={() =>
                          void action(
                            () => getBridge().overlayRemove(entry.id),
                            "已移除",
                          )
                        }
                      >
                        <Trash2 size={14} />
                      </GlassButton>
                    </div>
                  </article>
                ))
              ) : (
                <p className="muted overlay-empty-note">
                  {t(
                    "可导入 .addon64 或 .addon32 文件；只加入插件库，不会立即安装到游戏。",
                  )}
                </p>
              )}
            </details>
            <details
              key={`installs-${library.installations.length > 0 ? "some" : "none"}`}
              className="overlay-management-details overlay-installations"
              open={library.installations.length > 0 || undefined}
            >
              <summary>
                <ChevronRight size={14} aria-hidden="true" />
                {t("已有安装记录")}
                <small>{library.installations.length}</small>
              </summary>
              {library.installations.length ? (
                library.installations.map((entry) => {
                  const matchedGame = gameContainingDirectory(monitor.games, entry.directory);
                  return (
                    <article className="overlay-entry" key={entry.id}>
                      <div>
                        <strong>
                          {entry.overlayId === "builtin"
                            ? t("内置 F8 面板插件")
                            : entry.name}
                        </strong>
                        <p className="path" title={entry.directory}>
                          {entry.directory}
                        </p>
                        <small>{t("安装记录不代表游戏当前已加载面板。")}</small>
                      </div>
                      <div className="inline-actions">
                        {matchedGame && onOpenGame && (
                          <GlassButton
                            size="sm"
                            icon={<ArrowRight size={14} />}
                            onClick={() => onOpenGame(matchedGame.dir)}
                          >
                            {t("前往游戏配置")}
                          </GlassButton>
                        )}
                        <GlassButton
                          size="sm"
                          variant="danger"
                          disabled={busy}
                          onClick={() =>
                            void action(
                              () => getBridge().overlayUninstall(entry.id),
                              "已移除",
                            )
                          }
                        >
                          {t("仅移除叠加层")}
                        </GlassButton>
                      </div>
                    </article>
                  );
                })
              ) : (
                <p className="muted overlay-empty-note">
                  {t("暂无面板安装记录。")}
                </p>
              )}
            </details>
            {!!library.errors.length && (
              <div className="error" role="alert">
                {library.errors.map((text, i) => (
                  <p key={i}>{t(text)}</p>
                ))}
              </div>
            )}
          </>
        )}
      </section>
      {hasBackgroundOverlayApi && (
        <section className="overlay-management overlay-background-check" aria-label={t("后台第三方叠加层检查")}>
          <div className="overlay-management-heading">
            <div>
              <h2>{t("后台第三方叠加层检查")}</h2>
              <p className="muted">
                {t("仅在点击时执行一次只读进程名单检查，不自动轮询、不结束进程。后台存在某程序不代表其已注入游戏或造成冲突。")}
              </p>
            </div>
            <GlassButton
              size="sm"
              icon={<Layers size={14} />}
              loading={bgLoading}
              disabled={busy}
              onClick={() => void handleCheckBackgroundOverlays()}
            >
              {t(bgLoading ? "正在检查…" : "手动检查后台程序")}
            </GlassButton>
          </div>
          {bgError && (
            <p className="error overlay-background-error" role="alert">
              <span>{t(bgError)}</span>
            </p>
          )}
          {bgOverlays && (
            <div className="overlay-background-result" data-status={bgOverlays.status} role="status">
              <div className="overlay-background-head">
                <strong>
                  {bgOverlays.status === "unreadable"
                    ? t("未能读取后台进程列表")
                    : bgOverlays.status === "unknown"
                      ? t("后台叠加层状态未知")
                      : bgOverlays.background.length > 0
                        ? t("检测到 {0} 个后台叠加层相关程序", [bgOverlays.background.length])
                        : t("未检测到常见第三方叠加层后台程序")}
                </strong>
                {bgOverlays.checkedAt > 0 && (
                  <small className="overlay-checked-at">{dateTime(bgOverlays.checkedAt)}</small>
                )}
              </div>
              {bgOverlays.status === "unreadable" ? (
                <p>{t("当前权限受限或进程列表不可读；无法读取不代表没有第三方叠加层正在运行。")}</p>
              ) : bgOverlays.status === "unknown" ? (
                <p>{t("未能确认后台进程状态，请按需重试。")}</p>
              ) : bgOverlays.background.length > 0 ? (
                <>
                  <div className="overlay-background-pills">
                    {bgOverlays.background.map((name) => (
                      <span className="overlay-background-chip" key={name}>{name}</span>
                    ))}
                  </div>
                  <small className="overlay-background-guidance">
                    {t("仅表示这些程序当前在后台运行，不证明已注入游戏或引发冲突；如遇黑屏或闪退可作为排查线索。")}
                  </small>
                </>
              ) : (
                <p>{t("本次检查未在常见第三方叠加层名单中发现后台进程。")}</p>
              )}
            </div>
          )}
        </section>
      )}
      {active && previewOpen && prefs && currentAppearance && (
        <Modal
          title={t("外观预览")}
          className="overlay-preview-modal"
          dismissOnBackdrop
          closeDisabled={busy}
          onClose={() => {
            if (!busy) setPreviewOpen(false);
          }}
          footer={dismiss =>
            <>
              <span
                className="overlay-draft-badge overlay-preview-footer-status"
                data-dirty={appearanceDirty || undefined}
              >
                {t(appearanceDirty ? "外观尚未应用" : "当前外观已保存")}
              </span>
              <GlassButton
                size="sm"
                disabled={busy}
                onClick={dismiss}
              >
                {t("关闭预览")}
              </GlassButton>
              <GlassButton
                size="sm"
                variant="tinted"
                disabled={
                  busy ||
                  !appearanceDirty ||
                  (currentAppearance.theme === "custom" &&
                    !currentAppearance.custom?.name.trim())
                }
                onClick={() => void applyAppearance()}
              >
                {t("使用此主题")}
              </GlassButton>
            </>
          }
        >
          <div className="overlay-preview-modal-bar">
            <div
              className="overlay-preview-themes relative isolate rounded-full"
              data-glass-host=""
              role="radiogroup"
              aria-label={t("预览主题配色")}
              onKeyDown={navigateRadioGroup}
            >
              <GlassNavTrack value={currentAppearance.theme}>
                {highlight => themes.map((theme, index) => {
                  const selected = currentAppearance.theme === theme.id;
                  return (
                    <button
                      key={theme.id}
                      type="button"
                      role="radio"
                      disabled={busy}
                      aria-checked={selected}
                      tabIndex={selected ? 0 : -1}
                      onClick={() => selectTheme(theme.id)}
                      style={
                        {
                          "--theme-color": theme.accent,
                          "--dot-ink": dotInk(theme.accent),
                        } as CSSProperties
                      }
                    >
                      {highlight(index, selected) && (
                        <NavHighlight />
                      )}
                      <svg className="overlay-color-dot relative z-20" viewBox="0 0 16 16" aria-hidden="true">
                        <circle cx="8" cy="8" r="8" fill={theme.accent} />
                        {selected && (
                          <path
                            d="M4.6 8.2L6.9 10.5L11.5 5.6"
                            fill="none"
                            stroke={dotInk(theme.accent)}
                            strokeWidth="1.9"
                            strokeLinecap="round"
                            strokeLinejoin="round"
                          />
                        )}
                      </svg>
                      <span className="relative z-20">{t(theme.name)}</span>
                    </button>
                  );
                })}
              </GlassNavTrack>
              {currentAppearance.theme === "custom" &&
                currentAppearance.custom && (
                  <>
                    <label className="overlay-preview-color">
                      <input
                        type="color"
                        aria-label={t("强调色")}
                        value={currentAppearance.custom.accent}
                        disabled={busy}
                        onChange={(e) => editCustom({ accent: e.target.value })}
                      />
                    </label>
                    <TextField
                      className="overlay-preview-name w-[120px]"
                      aria-label={t("主题名称")}
                      placeholder={t("主题名称")}
                      maxLength={32}
                      value={currentAppearance.custom.name}
                      disabled={busy}
                      onValueChange={(name) => editCustom({ name })}
                    />
                  </>
                )}
            </div>
            <small className="overlay-preview-note">
              {t("修改仅在预览内生效")}
            </small>
          </div>
          <div
            className="overlay-preview-canvas"
            style={{ "--preview-accent": activeAccent } as CSSProperties}
          >
            {active && windowVisible && (
              <Preview
                theme={currentAppearance.theme}
                custom={currentAppearance.custom}
                hotkey={prefs.hotkey}
              />
            )}
          </div>
        </Modal>
      )}
      {active && hotkey && (
        <Modal
          title={t("更改面板快捷键")}
          closeDisabled={busy}
          onClose={() => {
            if (!busy) setHotkey(null);
          }}
          footer={dismiss =>
            <>
              <GlassButton
                size="sm"
                className="overlay-hotkey-reset"
                icon={<RotateCcw size={13} />}
                disabled={busy || (hotkey.key === 119 && hotkey.mods === 0)}
                onClick={() => {
                  setHotkey({ key: 119, mods: 0 });
                  setKeyError("");
                  capture.current?.focus();
                }}
              >
                {t("恢复默认 (F8)")}
              </GlassButton>
              <GlassButton size="sm" disabled={busy} onClick={dismiss}>
                {t("取消")}
              </GlassButton>
              <GlassButton
                size="sm"
                variant="tinted"
                disabled={busy || Boolean(keyError)}
                onClick={() =>
                  void save({ hotkey }, "hotkey").then((ok) => {
                    if (ok) setHotkey(null);
                  })
                }
              >
                {t("保存")}
              </GlassButton>
            </>
          }
        >
          <p>{t("点击下方区域并按下组合键，例如 F9 或 Ctrl + Shift + O。")}</p>
          <button
            ref={capture}
            className="overlay-key-capture"
            aria-label={t("录制面板快捷键")}
            disabled={busy}
            onKeyDown={(e) => {
              if (["Tab", "Escape"].includes(e.key)) return;
              e.preventDefault();
              e.stopPropagation();
              if (["Control", "Alt", "Shift"].includes(e.key)) return;
              const next = keyFromEvent(e);
              if (next) {
                setHotkey(next);
                setKeyError("");
              } else setKeyError(t("此按键保留或不受支持，请选择其他组合键。"));
            }}
          >
            <span className="overlay-capture-badge" aria-hidden="true">
              {t("按下任意组合键")}
            </span>
            <span className="overlay-capture-keys">
              {keyLabel(hotkey)
                .split(" + ")
                .map((part, idx) => (
                  <span className="overlay-capture-part" key={`${part}-${idx}`}>
                    {idx > 0 && (
                      <span className="overlay-capture-plus" aria-hidden="true">
                        +
                      </span>
                    )}
                    <kbd>{part}</kbd>
                  </span>
                ))}
            </span>
          </button>
          <p className="muted">
            {t(
              "支持字母、数字及 Ctrl / Alt / Shift 组合。F7 用于性能监控，Home、Escape 和 Windows 键保留。",
            )}
          </p>
          {(keyError || dialogError) && (
            <p className="error" role="alert">
              {t(keyError || dialogError)}
            </p>
          )}
        </Modal>
      )}
    </div>
  );
}
