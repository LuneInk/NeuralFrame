import { NavHighlight } from "./components/NavHighlight";
import { Backdrop } from "./Backdrop";
import { GlassSurfaceProvider } from "@/components/liquid-glass/glass-surface";
import { GlassNavTrack } from "./components/GlassControls";
import { GlassToaster, GlassToast, GlassToastTitle, GlassToastAction, createToaster } from "@/components/liquid-glass/glass-toast";
import { setGlassTempo } from "@/components/liquid-glass/engine";
import { useStableEvent } from "./useStableEvent";
import { useJobLogStore } from "./useJobLog";
import { applyMotionQuality, installBackgroundMotion, transitionTheme, updateMotionEnvironment } from "./motion";
import { readStorage, removeStorage, writeStorage } from "./storage.ts";
import { backdropKey, motionKey, readBackdropStyle, readMotionPreference } from "./motionPreferences";
import { ensureLanguageReady, t, useLanguage, setLanguage, tWithLiterals } from "./i18n";
import { createContext, lazy, memo, Suspense, useContext, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ComponentType, type ReactNode } from "react";
import {
  Home,
  Gamepad2,
  Package,
  Layers,
  History as HistoryIcon,
  Settings as SettingsIcon,
  Minus,
  Square,
  X,
  Puzzle,
  FolderOpen,
} from "lucide-react";
import { getBridge } from "./bridge";
import { Loading, useTopModal } from "./components";
import { retryMissingArtwork } from "./useArtwork";
import { createCardScans, GameCard, showGameMenu, type CardAction, type GameMenuHandler } from "./GameCard";
import { HomeDashboard } from "./features/Home";
import { errorText, gamePathKey } from "./gameIdentity";
import { nextSidebarTabIndex } from "./sidebarNav";
import { TransferFeedback, useOperation } from "./useOperation";
import type { SettingsCategory } from "./features/Utilities";
import type { Draft, Game, NoticeAction, NoticeTone, UpdateInfo } from "./types";
import type { Run } from "./features/Games";
import mark from "../../assets/neuralframe/mark-ui.png";
function preloadablePage<P extends object>(load: () => Promise<{ default: ComponentType<P> }>) {
  let ready: ComponentType<P> | undefined;
  let pending: ReturnType<typeof load> | undefined;
  const preload = () => pending ||= load().then(module => {
    ready = module.default;
    return module;
  }, error => { pending = undefined; throw error; });
  const LazyPage = lazy(preload);
  function Page(props: P) {
    // A preloaded screen can render on the first click without a Suspense fallback.
    // Keep the chosen component stable after mount so navigation preserves edits.
    const [Screen] = useState<ComponentType<P>>(() => ready || LazyPage);
    return <Screen {...props} />;
  }
  return Object.assign(Page, { preload });
}
const Games = preloadablePage(async () => ({ default: (await import("./features/Games")).Games }));
const Library = preloadablePage(async () => ({ default: (await import("./features/Library")).Library }));
const Addons = preloadablePage(async () => ({ default: (await import("./features/Addons")).Addons }));
const Settings = preloadablePage(async () => ({ default: (await import("./features/Utilities")).Settings }));
const History = preloadablePage(async () => ({ default: (await import("./features/History")).History }));
const Overlay = preloadablePage(async () => ({ default: (await import("./features/Overlay")).Overlay }));
const BatchScan = preloadablePage(async () => ({ default: (await import("./features/BatchScan")).BatchScan }));
const ManagedUpdatesModal = preloadablePage(async () => ({ default: (await import("./features/ManagedUpdatesModal")).ManagedUpdatesModal }));
const navPreloaders: Record<string, { preload: () => Promise<unknown> }> = {
  games: Games,
  library: Library,
  addons: Addons,
  history: History,
  overlay: Overlay,
  settings: Settings,
};
const nav = [
  { id: "home", label: "首页", icon: Home },
  { id: "games", label: "游戏", icon: Gamepad2 },
  { id: "library", label: "组件", title: "组件库", icon: Package },
  { id: "addons", label: "附加组件", icon: Puzzle },
  { id: "overlay", label: "叠加层", icon: Layers },
  { id: "history", label: "历史", title: "操作历史", icon: HistoryIcon },
];
const settingsPage = { id: "settings", label: "设置", icon: SettingsIcon };
type NoticePayload = { tone: NoticeTone; actions?: NoticeAction[] };
const appToaster = createToaster<ReactNode>();
// Feature pages still report a bare string; only an explicit tone overrides
// this, so a failure never reads like a success.
const noticeTone = (text: string): NoticeTone =>
  /失败|无法|不能|不支持|冲突|错误|异常|取消|未完成|缺少|无效|拒绝|超时|不匹配|未找到|中断|\b(fail|failed|error|invalid|unable|cannot|unsupported|conflict|missing|denied|timeout|mismatch|not found|interrupted|cancelled|canceled)\b/i.test(text)
    ? "error"
    : /完成|成功|已应用|已还原|已保存|已就绪|已恢复|已复制|已隐藏|已导出|已移除|\b(saved|copied|applied|restored|ready|completed|succeeded|exported|removed|hidden)\b/i.test(text)
      ? "ok"
      : "info";
const noticeDuration = (tone: NoticeTone) => (tone === "error" ? 9000 : tone === "ok" ? 4000 : 5200);
const pages: { id: string; label: string; title?: string; icon: typeof Home }[] = [
  ...nav,
  settingsPage,
];
const NavigationContext = createContext({
  page: "home", backwards: false, visited: new Set(["home"]),
});
type RenderPage = (active: boolean) => ReactNode;

// A page keeps its state when hidden. On navigation only the departing and
// entering pages get a new active flag. Each page renderer changes only when
// the data used by that page changes. Language is a separate subscription.
const PageSlot = memo(function PageSlot({ id, label, active, render }: {
  id: string; label: string; active: boolean; render: RenderPage;
}) {
  useLanguage();
  return (
    <section className="page-slot" hidden={!active} aria-label={t("{0}页面", [label])}>
      <Suspense fallback={<Loading skeleton={id === "settings" || id === "overlay" || id === "addons" ? "cards" : id === "games" || id === "home" ? "rows" : "table"} />}>
        {render(active)}
      </Suspense>
    </section>
  );
});

function NavigationLayout({ children, renderPage, hasGames, homeDragOver, setHomeDragOver }: {
  children: (page: string, backwards: boolean, panels: ReactNode) => ReactNode;
  renderPage: Record<string, RenderPage>;
  hasGames: boolean;
  homeDragOver: boolean;
  setHomeDragOver: (over: boolean) => void;
}) {
  const { page, backwards, visited } = useContext(NavigationContext);
  useEffect(() => {
    if (!homeDragOver) return;
    if (page !== "home" || !hasGames) {
      setHomeDragOver(false);
      return;
    }
    const clear = () => setHomeDragOver(false);
    window.addEventListener("drop", clear);
    window.addEventListener("dragend", clear);
    window.addEventListener("blur", clear);
    return () => {
      window.removeEventListener("drop", clear);
      window.removeEventListener("dragend", clear);
      window.removeEventListener("blur", clear);
    };
  }, [homeDragOver, page, hasGames, setHomeDragOver]);
  useEffect(() => {
    if (page !== "games") return;
    const idle = window.requestIdleCallback(() => {
      void BatchScan.preload().catch(() => {});
      void ManagedUpdatesModal.preload().catch(() => {});
    }, { timeout: 1000 });
    return () => window.cancelIdleCallback(idle);
  }, [page]);
  useLayoutEffect(() => {
    // Visited pages stay mounted. Switching pages without an outside pointer
    // press must close the SDK control too, or it reopens with a stale anchor.
    const open = '.page-slot[hidden] button:is([data-slot="select-trigger"], [data-slot="menu-trigger"])[aria-expanded="true"]';
    document.querySelectorAll<HTMLButtonElement>(open).forEach(trigger => trigger.click());
  }, [page]);
  const panels = pages.filter(({ id }) => visited.has(id)).map(({ id, label }) => (
    <PageSlot key={id} id={id} label={label} active={page === id} render={renderPage[id]} />
  ));
  return children(page, backwards, panels);
}

const AppToaster = memo(function AppToaster({ page }: { page: string }) {
  useLanguage();
  const topModal = useTopModal();
  return (
    <GlassToaster
      toaster={appToaster}
      side={page === "settings" ? "bottom" : "top"}
      align="end"
      maxVisible={3}
      offset={16}
      gather={false}
      container={topModal ?? undefined}
      labels={{ less: t("收起"), clear: t("清空") }}
      className={page === "settings" ? "" : "nf-glass-toaster-top"}
    >
      {(item) => {
        const payload = item.data as NoticePayload | undefined;
        const multiActions = Boolean(payload?.actions && (payload.actions.length > 1 || payload.actions.some((a) => a.detail)));
        return (
          <GlassToast>
            <div className="flex min-w-0 flex-1 flex-col gap-1.5 py-0.5">
              <GlassToastTitle
                className="whitespace-pre-line break-words text-[13.5px] font-medium"
                data-copyable={payload?.tone === "error" || undefined}
              >
                {typeof item.title === "string" ? t(item.title) : item.title}
              </GlassToastTitle>
              {multiActions && payload?.actions && (
                <div className="flex flex-wrap gap-1.5 pt-0.5">
                  {payload.actions.map((act, index) => (
                    <button
                      key={index}
                      type="button"
                      data-glass-pick=""
                      className="inline-flex min-h-7 cursor-pointer flex-col items-start justify-center rounded-xl bg-current/10 px-2.5 py-1 text-left text-[12px] leading-snug font-semibold transition-[background-color,scale] duration-150 hover:bg-current/15 active:scale-[0.97]"
                      onClick={() => {
                        appToaster.dismiss(item.id);
                        act.onClick();
                      }}
                    >
                      <span>{act.label}</span>
                      {act.detail && <small className="text-[11px] font-normal opacity-75">{act.detail}</small>}
                    </button>
                  ))}
                </div>
              )}
            </div>
            {!multiActions && item.action && <GlassToastAction />}
          </GlassToast>
        );
      }}
    </GlassToaster>
  );
});

export default function App() {
  const [navigation, setNavigation] = useState(() => ({
    page: "home", backwards: false, visited: new Set(["home"]),
  }));
  const navigate = useCallback((id: string) => {
    setNavigation(current => current.page === id ? current : {
      page: id,
      backwards: pages.findIndex(item => item.id === id) < pages.findIndex(item => item.id === current.page),
      visited: current.visited.has(id) ? current.visited : new Set([...current.visited, id]),
    });
  }, []);
  return (
    <NavigationContext.Provider value={navigation}>
      <AppContent navigate={navigate} />
    </NavigationContext.Provider>
  );
}

const AppContent = memo(function AppContent({ navigate }: { navigate: (id: string) => void }) {
  useLanguage();
  useEffect(() => {
    const online = () => retryMissingArtwork(true);
    window.addEventListener("online", online);
    return () => window.removeEventListener("online", online);
  }, []);
  const [refreshToken, setRefreshToken] = useState(0),
    [games, setGames] = useState<Game[]>([]),
    [selected, setSelected] = useState(""),
    [monitorTarget, setMonitorTarget] = useState<{dir:string;path:string} | null>(null),
    [loading, setLoading] = useState(true),
    [homeDragOver, setHomeDragOver] = useState(false),
    [draftReset, setDraftReset] = useState<{ seq: number; dir?: string }>({ seq: 0 }),
    [maximized, setMaximized] = useState(false),
    [launchRelease, setLaunchRelease] = useState<UpdateInfo>(),
    [runningVersion, setRunningVersion] = useState(__APP_VERSION__),
    [settingsView, setSettingsView] = useState<{category: SettingsCategory; releaseOpen: boolean}>({category: "appearance", releaseOpen: false}),
    [cardBusy, setCardBusy] = useState(""),
    [motion, setMotion] = useState(readMotionPreference),
    [backdrop, setBackdrop] = useState(readBackdropStyle),
    [fontScale,setFontScale] = useState(()=>Math.max(12,Math.min(18,Number(readStorage("neuralframe.fontScale"))||14))),
    [batchOpen,setBatchOpen] = useState(false),
    [managedUpdatesOpen,setManagedUpdatesOpen] = useState(false),
    [managedUpdateCount,setManagedUpdateCount] = useState<number | null>(null),
    [settingsRevision, setSettingsRevision] = useState(0),
    [libraryRevision, setLibraryRevision] = useState(0),
    [groupGames, setGroupGames] = useState(false),
    [libraryViewRevision, setLibraryViewRevision] = useState(0),
    [theme, setTheme] = useState(() =>
      readStorage("neuralframe.theme") === "dark" ? "dark" : "light",
    ),
    [drafts, setDrafts] = useState<Record<string, Partial<Draft>>>({});
  const gameLog = useJobLogStore();
  const themeRequest = useRef(0);
  const savedTheme = useRef({ request: 0, value: theme });
  const revisionClock = useRef(0);
  const [cardScans] = useState(createCardScans);
  const gamesRef = useRef(games);
  gamesRef.current = games;
  const activeGames = useMemo(() => games.filter((g) => !g.hidden), [games]);
  const setNotice = useCallback((text: string, tone?: NoticeTone, actions?: NoticeAction[]) => {
    if (!text) {
      appToaster.dismiss();
      return;
    }
    const resolved = tone || noticeTone(text);
    const duration = actions?.length ? 12000 : noticeDuration(resolved);
    const singleSimple = actions?.length === 1 && !actions[0].detail ? actions[0] : undefined;
    const opts = {
      id: `${resolved}:${text}`,
      duration,
      action: singleSimple
        ? { label: singleSimple.label, onAction: () => { singleSimple.onClick(); } }
        : undefined,
      data: { tone: resolved, actions } satisfies NoticePayload,
    };
    if (resolved === "ok") appToaster.success(text, opts);
    else if (resolved === "error") appToaster.error(text, opts);
    else appToaster.info(text, opts);
  }, []);
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.key.toLowerCase() !== "f") return;
      const modalLayer = document.querySelector('dialog[open], [aria-modal="true"]');
      const scope = modalLayer || document.querySelector(".page-slot:not([hidden])");
      const input = scope?.querySelector<HTMLInputElement>(".library-search input");
      if (!input || input.disabled) return;
      event.preventDefault();
      input.focus();
      input.select();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
  const refreshData = () => setRefreshToken(++revisionClock.current);
  const operation = useOperation(setNotice, refreshData);

  const libraryRequest = useRef(0);
  const setGameDraft = (dir: string, next?: Partial<Draft>) => setDrafts(previous => {
    const updated = { ...previous };
    if (next && Object.keys(next).length) updated[dir] = next;
    else delete updated[dir];
    return updated;
  });
  const [scanning,setScanning] = useState(false);
  const [scanCompletedAt, setScanCompletedAt] = useState(0);
  const load = async (preferredDir?: string, manualScan = false) => {
    const request = ++libraryRequest.current;
    setScanCompletedAt(0);
    setLoading(true);
    setScanning(false);
    try {
      const g = await getBridge().library();
      if (request !== libraryRequest.current) return;
      const movedGames = g.filter((item) => Boolean(item.movedFrom));
      if (movedGames.length > 0) {
        const { movePresets } = await import("./presetStorage");
        if (request !== libraryRequest.current) return;
        const completed = [];
        for (const item of movedGames) {
          if (!item.movedFrom) continue;
          try {
            movePresets(localStorage, item.movedFrom, item.dir);
            completed.push(item.dir);
          } catch (error) { setNotice(errorText(error), "error"); }
        }
        if (completed.length) void getBridge().acknowledgePresetMoves?.(completed).catch(() => {});
      }
      setGames(g);
      setRefreshToken(++revisionClock.current);
      // Artwork requests belong to visible Artwork instances, independently of
      // the library scan. Offscreen games must not delay the selected game's art.
      const pending = g.filter(game => !game.hidden && (!game.cached || game.cached.titlePending));
      if (pending.length) {
        setScanning(true);
        void (async () => {
          let complete = true;
          for (let start = 0; start < pending.length;) {
            if (request !== libraryRequest.current) return;
            // Show the first result immediately, then update the grid and its disk cache in batches.
            const dirs = pending.slice(start, start + (start === 0 ? 1 : 16)).map(game => game.dir);
            start += dirs.length;
            try {
              const rows = await getBridge().scanCards(dirs);
              if (request !== libraryRequest.current) return;
              if (rows.length !== dirs.length || rows.some(row => !row || row.ok === false)) complete = false;
              const scanned = new Map(dirs.map((dir,i) => [dir,rows[i]]));
              setGames(current => current.map(item => scanned.has(item.dir) ? {...item,cached:scanned.get(item.dir)} : item));
            } catch (e) {
              complete = false;
              if (request === libraryRequest.current) setNotice(errorText(e), "error");
            }
          }
          if (request === libraryRequest.current) {
            setScanning(false);
            if (manualScan && complete) setScanCompletedAt(performance.now());
          }
        })();
      } else if (manualScan) setScanCompletedAt(performance.now());
      const preferred = preferredDir && gamePathKey(preferredDir);
      const picked = preferred && g.find(game => gamePathKey(game.dir) === preferred);
      const firstActive = g.find(game => !game.hidden)?.dir || g[0]?.dir || "";
      setSelected(previous => picked ? picked.dir : g.some(game => game.dir === previous && !game.hidden) ? previous : firstActive);
    } catch (e) {
      if (request === libraryRequest.current) setNotice(errorText(e), "error");
    } finally {
      if (request === libraryRequest.current) setLoading(false);
    }
  };
  const commitTheme = (value: string, request: number, animate: boolean) => {
    if (request < savedTheme.current.request) return;
    savedTheme.current = { request, value };
    if (request !== themeRequest.current) return;
    const root = document.documentElement;
    if (root.dataset.theme !== value) {
      if (animate) transitionTheme(() => {
        if (request === themeRequest.current) root.dataset.theme = value;
      });
      else root.dataset.theme = value;
    }
    writeStorage("neuralframe.theme", value);
  };
  const readPreferences = async () => {
    const request = ++themeRequest.current;
    const boot = await getBridge().boot();
    if (boot.version) setRunningVersion(boot.version);
    if (typeof boot.maximized === "boolean") setMaximized(boot.maximized);
    document.documentElement.dataset.safeGraphics = String(boot.safeGraphics === true);
    updateMotionEnvironment(boot.motionEnvironment);
    const nextLang = boot.lang || "zh";
    await ensureLanguageReady(nextLang).catch(() => {});
    setLanguage(nextLang);
    if (boot.theme === "dark" || boot.theme === "light") {
      if (request === themeRequest.current) setTheme(boot.theme);
      commitTheme(boot.theme, request, false);
    }
    setGroupGames(boot.groupGamesByStore !== false);
  };
  useLayoutEffect(() => applyMotionQuality(motion), [motion]);
  useLayoutEffect(() => {
    document.documentElement.dataset.backdrop = backdrop;
  }, [backdrop]);
  useLayoutEffect(() => { setGlassTempo("quick"); }, []);
  useEffect(installBackgroundMotion, []);
  useEffect(() => {
    void load();
    void readPreferences().catch((e) => setNotice(errorText(e), "error"));
    const offPower = getBridge().onMotionPower?.(onBattery => updateMotionEnvironment({ onBattery }));
    const offMaximized = getBridge().onWindowMaximized?.(setMaximized);
    const offUpdates = getBridge().onUpdateState?.(setLaunchRelease);
    let mounted = true;
    void getBridge().checkUpdate?.().then(result => {
      if (mounted) setLaunchRelease(result);
    }).catch(() => { /* The library is usable offline. */ });
    return () => { mounted = false; offPower?.(); offMaximized?.(); offUpdates?.(); };
  }, []);
  useLayoutEffect(() => {
    document.documentElement.dataset.theme = savedTheme.current.value;
  }, []);
  useEffect(()=>{
    document.documentElement.style.setProperty("--user-font-size",`${fontScale}px`);
    writeStorage("neuralframe.fontScale",String(fontScale));
  },[fontScale]);
  const add = async (open = false) => {
    try {
      const picked = await getBridge().addGame();
      if (picked) {
        await load(typeof picked === "string" ? picked : picked.dir);
        if (open) navigate("games");
      }
    } catch (e) {
      setNotice(errorText(e), "error");
    }
  };
  const dropGame = async (dir: string) => {
    try {
      const picked = await getBridge().addGameByPath(dir);
      if (!picked) throw Error(t("请选择游戏文件夹。"));
      await load(picked);
      navigate("games");
    } catch (e) { setNotice(errorText(e), "error"); }
  };
  const addFolder = async () => {
    try { if (await getBridge().addFolder()) { await load(); setLibraryRevision(v => v+1); } }
    catch (e) { setNotice(errorText(e), "error"); }
  };
  const changeTheme = async (value: string) => {
    const request = ++themeRequest.current;
    // The next key press must see this selection even before the first cross-fade starts.
    setTheme(value);
    try {
      await getBridge().setTheme(value);
    } catch (e) {
      if (request !== themeRequest.current) return;
      const previous = savedTheme.current.value;
      setTheme(previous);
      commitTheme(previous, request, false);
      setNotice(errorText(e), "error");
      return;
    }
    commitTheme(value, request, true);
  };
  const windowAction = (action: string) => {
    void getBridge()
      .window(action)
      .then((res) => {
        if (res && typeof res === "object" && typeof res.maximized === "boolean") {
          setMaximized(res.maximized);
        }
      })
      .catch((e) => setNotice(errorText(e), "error"));
  };
  const toggleGameFavorite = async (dir: string) => {
    try {
      const res = await getBridge().toggleFavorite(dir);
      if (!res.ok) throw Error(res.message || t("保存失败"));
      setGames((current) =>
        current.map((item) => (item.dir === dir ? { ...item, favorite: Boolean(res.favorite) } : item)),
      );
      setNotice(t(res.favorite ? "已收藏并置顶" : "已取消收藏"), "ok");
    } catch (e) {
      setNotice(errorText(e), "error");
    }
  };
  const select = (dir: string) => {
    setSelected(dir);
    navigate("games");
  };
  const scanCard = async (dir: string) => {
    const request = cardScans.start(dir);
    try {
      const cached = await getBridge().scan(dir);
      // A scan after applying or restoring settings takes precedence over an earlier manual scan.
      if (request.current())
        setGames(current => current.map(game => game.dir === dir ? { ...game, cached } : game));
    } catch (e) {
      if (request.current()) setNotice(errorText(e), "error");
    } finally {
      request.finish();
    }
  };
  const runForGame: Run = async action => {
    const dir = selected;
    const done = await operation.run(action);
    if (done && dir) void scanCard(dir);
    return done;
  };
  const unhideGame = async (game: Game, selectAfter = false) => {
    if (cardBusy || operation.busy) return;
    setCardBusy(game.dir);
    try {
      await getBridge().unhide(game.dir);
      const nextGames = gamesRef.current.map((g) =>
        g.dir === game.dir ? { ...g, hidden: false } : g,
      );
      gamesRef.current = nextGames;
      setGames(nextGames);
      setSelected((current) => {
        if (selectAfter) return game.dir;
        if (current !== game.dir) return current;
        const nextHidden = nextGames.find((g) => g.hidden);
        return nextHidden ? nextHidden.dir : game.dir;
      });
      setLibraryRevision((v) => v + 1);
      setNotice(tWithLiterals("已恢复显示“{0}”。", [game.name]), "ok");
      if (!game.cached || game.cached.titlePending) void scanCard(game.dir);
    } catch (e) {
      setNotice(errorText(e), "error");
    } finally {
      setCardBusy("");
    }
  };
  const cardAction = async (game: Game, action: CardAction) => {
    if (action === "details") return select(game.dir);
    if (action === "open" || action === "copy") {
      try {
        if (action === "copy") {
          const ok = await getBridge().copyText(game.dir);
          setNotice(t(ok ? "已复制路径" : "复制失败"), ok ? "ok" : "error");
        }
        else { const error = await getBridge().open(game.dir); if (error) throw Error(String(error)); }
      } catch(e) { setNotice(errorText(e), "error"); }
      return;
    }
    if (action === "unhide") {
      await unhideGame(game);
      return;
    }
    if (cardBusy || operation.busy) return;
    if (action === "scan") {
      if (!cardScans.has(game.dir)) await scanCard(game.dir);
      return;
    }
    setCardBusy(game.dir);
    try {
      if (action === "poster") {
        const url = await getBridge().setPoster(game.dir);
        if (url)
          setGames((current) =>
            current.map((g) =>
              g.dir === game.dir
                ? { ...g, poster: { url, custom: true, tall: true } }
                : g,
            ),
          );
      } else if (action === "restore") {
        if (await operation.run(token => getBridge().restoreGame(game.dir, token))) {
          setDrafts(previous => { const next = {...previous}; delete next[game.dir]; return next; });
          setDraftReset(previous => ({ seq: previous.seq + 1, dir: game.dir }));
          await scanCard(game.dir);
        }
      } else if (
        await operation.ask(
          t("隐藏游戏"),
          t("将“{0}”从游戏库中隐藏？不会删除游戏文件，可在游戏筛选的「已隐藏」中恢复。", [
            game.name,
          ]),
          t("隐藏"),
        )
      ) {
        await getBridge().hide(game.dir);
        const nextGames = gamesRef.current.map((g) =>
          g.dir === game.dir ? { ...g, hidden: true } : g,
        );
        gamesRef.current = nextGames;
        setGames(nextGames);
        setSelected((current) =>
          current === game.dir ? (nextGames.find((g) => !g.hidden)?.dir || "") : current,
        );
        setLibraryRevision((v) => v + 1);
        setNotice(
          tWithLiterals("已隐藏“{0}”，可在游戏筛选的「已隐藏」中恢复。", [game.name]),
          "ok",
          [{ label: t("撤销"), onClick: () => { void unhideGame(game, true); } }],
        );
      }
    } catch (e) {
      setNotice(errorText(e), "error");
    } finally {
      setCardBusy("");
    }
  };
  const menuOpen = useRef(false);
  const openMenu:GameMenuHandler = (game,position) => {
    if (menuOpen.current) return;
    menuOpen.current = true;
    void showGameMenu(game,position,!!cardBusy || operation.busy,cardAction,setNotice)
      .finally(() => { menuOpen.current = false; });
  };
  const openHomeGame = (dir?: string) => {
    setLibraryViewRevision(value => value + 1);
    if (dir) setSelected(dir);
    navigate("games");
  };

  // Stable actions read the latest committed state without invalidating rows.
  const openGameMenu = useStableEvent(openMenu);
  const chooseGame = useStableEvent(select);
  const chooseHomeGame = useStableEvent(openHomeGame);
  const onUnhide = useStableEvent((game: Game) => { void unhideGame(game); });
  const onFavorite = useStableEvent(toggleGameFavorite);
  const onCardAction = useStableEvent(cardAction);
  const onGameRun = useStableEvent(runForGame);
  const onDraft = useStableEvent(setGameDraft);
  const onAdd = useStableEvent(add);
  const onAddFolder = useStableEvent(addFolder);
  const onDropGame = useStableEvent(dropGame);
  const onLoad = useStableEvent(load);
  const onReadPreferences = useStableEvent(readPreferences);
  const onTheme = useStableEvent(changeTheme);
  const { ask, busy, run, runExclusive, downloadVersion } = operation;
  const renderFavorite = useCallback((game: Game, title: string) => (
    <GameCard key={game.key} game={game} title={title} openMenu={openGameMenu}
      busy={Boolean(cardBusy) || busy} scans={cardScans} onSelect={chooseHomeGame} onAction={onCardAction} />
  ), [openGameMenu, cardBusy, busy, cardScans, chooseHomeGame, onCardAction]);
  const renderGames = useCallback<RenderPage>(active => (
    loading && !games.length ? (
                    <Loading text={t("读取游戏库…")} skeleton="rows" />
                  ) : (
                    <Games
                      gameLog={gameLog}
                      key={settingsRevision}
                      onBrowseEngines={() => navigate("library")}
                      games={games}
                      browserRevision={libraryViewRevision}
                      grouped={groupGames}
                      openMenu={openGameMenu}
                      selected={selected}
                      onSelect={setSelected}
                      drafts={drafts}
                      setDraft={onDraft}
                      draftReset={draftReset}
                      run={onGameRun}
                      busy={busy}
                      message={setNotice}
                      ask={ask}
                      onToggleFavorite={onFavorite}
                      onUnhide={onUnhide}
                      active={active}
                      refreshToken={refreshToken}
                      libraryActions={{
                        busy: busy,
                        loading,
                        managedUpdateCount,
                        onAddGame: () => void onAdd(),
                        onAddFolder: () => void onAddFolder(),
                        onBatchScan: () => setBatchOpen(true),
                        onManagedUpdates: () => setManagedUpdatesOpen(true),
                      }}
                    />
                  )
  ), [loading, games, gameLog, settingsRevision, navigate, libraryViewRevision, groupGames, openGameMenu,
      selected, drafts, onDraft, draftReset, onGameRun, busy, setNotice, ask, onFavorite, onUnhide,
      refreshToken, managedUpdateCount, onAdd, onAddFolder]);
  const renderHome = useCallback<RenderPage>(active => (
    <>
      <div className="page-scroll home-page">
        <HomeDashboard games={activeGames} active={active} refreshToken={refreshToken} loading={loading}
          scanning={scanning} scanCompletedAt={scanCompletedAt}
          onScan={() => { retryMissingArtwork(); void onLoad(undefined, true); }}
          disabled={loading || busy} browse={() => void onAdd(true)} drop={onDropGame}
          select={chooseHomeGame} viewAll={() => chooseHomeGame()} message={setNotice}
          renderFavorite={renderFavorite}/>
      </div>
      {homeDragOver && activeGames.length > 0 && (
        <div className="home-drop-overlay" aria-hidden="true">
          <div className="home-drop-overlay-card">
            <FolderOpen size={22} />
            <span>
              <strong>{t("将游戏文件夹拖到这里")}</strong>
              <small>{t("选择已安装游戏的目录，只读取并添加。")}</small>
            </span>
          </div>
        </div>
      )}
    </>
  ), [activeGames, refreshToken, loading, scanning, scanCompletedAt, onLoad, busy, onAdd, onDropGame,
      chooseHomeGame, setNotice, renderFavorite, homeDragOver]);
  const renderLibrary = useCallback<RenderPage>(active => (
    <Library
      key={settingsRevision}
      onVersionsRemoved={() => setRefreshToken(++revisionClock.current)}
      downloadVersion={downloadVersion}
      navigate={navigate}
      active={active}
      run={run}
      busy={busy}
      message={setNotice}
      refreshToken={refreshToken}
    />
  ), [settingsRevision, downloadVersion, navigate, run, busy, setNotice, refreshToken]);
  const renderAddons = useCallback<RenderPage>(active => (
    <Addons message={setNotice} ask={ask} active={active} refreshToken={refreshToken}/>
  ), [setNotice, ask, refreshToken]);
  const renderOverlay = useCallback<RenderPage>(active => (
    <Overlay message={setNotice} active={active} refreshToken={refreshToken}
                  onOpenGame={chooseGame}
                  monitor={{games:activeGames,dir:selected,onGame:setSelected,target:monitorTarget,onTarget:setMonitorTarget,
                    run:run,busy:busy}}/>
  ), [setNotice, refreshToken, chooseGame, activeGames, selected, monitorTarget, run, busy]);
  const renderHistory = useCallback<RenderPage>(active => (
    <History
      message={setNotice}
      ask={ask}
      games={activeGames}
      onOpenGame={chooseGame}
      active={active} refreshToken={refreshToken}
    />
  ), [setNotice, ask, activeGames, chooseGame, refreshToken]);
  const renderSettings = useCallback<RenderPage>(active => (
    <Settings
      category={settingsView.category}
      onCategory={category => setSettingsView({category, releaseOpen: false})}
      update={{result:launchRelease, onResult:setLaunchRelease, version:runningVersion,
        open:active && settingsView.releaseOpen,
        onOpen:open => setSettingsView(view => ({...view, releaseOpen: open && view.category === "updates"}))}}
      active={active}
      refreshToken={refreshToken}
      operationBusy={busy}
      runExclusive={runExclusive}
      message={setNotice}
      theme={theme}
      onTheme={onTheme}
      motion={motion}
      onMotion={value => { setMotion(value); writeStorage(motionKey, value); }}
      backdrop={backdrop}
      onBackdrop={value => { setBackdrop(value); writeStorage(backdropKey, value); }}
      libraryRevision={libraryRevision}
      onLibraryChange={onLoad}
      onLibraryReset={async () => {
        setDrafts({});
        setDraftReset(previous => ({ seq: previous.seq + 1 }));
        await onLoad();
      }}
      onSettingsReset={async () => {
        const { resetDownloadSources } = await import("./downloadSources.ts");
        const sourcesReset = resetDownloadSources();
        removeStorage("neuralframe.gameListWidth");
        setFontScale(14);
        removeStorage(motionKey);
        removeStorage(backdropKey);
        setMotion("auto");
        setBackdrop("cover");
        setSettingsRevision(value => value + 1);
        setDrafts({});
        await onReadPreferences();
        await onLoad();
        return sourcesReset ? undefined : t("下载源设置未重置。请检查本机存储空间或权限后，在组件页重新保存下载设置。");
      }}
      onGroupingChange={setGroupGames}
      fontScale={fontScale}
      onFontScale={setFontScale}
      ask={ask}
    />
  ), [settingsView, launchRelease, runningVersion, refreshToken, busy, runExclusive, setNotice, theme,
      onTheme, motion, backdrop, libraryRevision, onLoad, onReadPreferences, fontScale, ask]);

  const renderNavItem = ({ id, label, icon: Icon }: (typeof nav)[number], page: string) => {
    const active = page === id;
    const current = active ? "page" : undefined;
    return (
      <button key={id} type="button" role="tab" aria-selected={active}
        tabIndex={active ? 0 : -1}
        className={active ? "nav-item active" : "nav-item"} data-tooltip={t(label)}
        aria-current={current} onClick={() => navigate(id)}
        onFocus={() => { void navPreloaders[id]?.preload().catch(() => {}); }}
        onPointerEnter={() => { void navPreloaders[id]?.preload().catch(() => {}); }}>
        {active && (
          <NavHighlight roundedRect />
        )}
        <Icon className="relative z-20" aria-hidden="true" />
        <span className="relative z-20">{t(label)}</span>
      </button>
    );
  };
  return (
    <GlassSurfaceProvider surface="hybrid">
    <TransferFeedback feedback={operation.feedback}><div className="app-shell">
      <Backdrop />
      <header
        className="titlebar"
        onDoubleClick={() => windowAction("maximize")}
      >
        <img src={mark} alt="" />
        <strong>NeuralFrame</strong>
        <span>{runningVersion}</span>
        {launchRelease?.newer && launchRelease.latest && <button
          className="release-notice" onClick={() => { navigate("settings"); setSettingsView({category: "updates", releaseOpen: true}); }}
          onDoubleClick={event => event.stopPropagation()}>
          {t(launchRelease.staged ? "更新 {0} 已就绪" : launchRelease.downloading ? "正在下载 {0}" : "发现新版本 {0}", [launchRelease.latest])}
        </button>}
        <div className="window-controls" onDoubleClick={(event) => event.stopPropagation()}>
          <button
            aria-label={t("最小化")}
            onClick={() => windowAction("minimize")}
          >
            <Minus size={15} />
          </button>
          <button
            aria-label={t(maximized ? "向下还原" : "最大化")}
            onClick={() => windowAction("maximize")}
          >
            {maximized ? (
              <svg width="13" height="13" viewBox="0 0 13 13" fill="none" stroke="currentColor" strokeWidth="1.2" aria-hidden="true">
                <rect x="1.5" y="3.5" width="7.5" height="7.5" rx="1" />
                <path d="M4.5 3.5V2.2c0-.4.3-.7.7-.7h5.6c.4 0 .7.3.7.7v5.6c0 .4-.3.7-.7.7H9.5" />
              </svg>
            ) : (
              <Square size={13} />
            )}
          </button>
          <button
            aria-label={t("关闭窗口")}
            onClick={() => windowAction("close")}
          >
            <X size={17} />
          </button>
        </div>
      </header>
      <NavigationLayout
        homeDragOver={homeDragOver} hasGames={activeGames.length > 0} setHomeDragOver={setHomeDragOver}
        renderPage={{ games: renderGames, home: renderHome, library: renderLibrary, addons: renderAddons,
          overlay: renderOverlay, history: renderHistory, settings: renderSettings }}
      >
        {(page, backwards, panels) => (
          <>
            <nav className="sidebar relative isolate" id="primary-navigation" data-glass-host="" aria-label={t("主导航")}>
              <GlassNavTrack value={page} orientation="vertical" />
              <div
                className="nav-tabs"
                role="tablist"
                aria-orientation="vertical"
                aria-label={t("主导航")}
                onKeyDown={(event) => {
                  const buttons = Array.from(
                    event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]:not(:disabled)'),
                  );
                  const index = buttons.indexOf(event.target as HTMLButtonElement);
                  const next = nextSidebarTabIndex(event, index, buttons.length);
                  if (next < 0) return;
                  event.preventDefault();
                  buttons[next].focus();
                  buttons[next].click();
                }}
              >
                <div className="nav-primary">{nav.map(item => renderNavItem(item, page))}</div>
                {renderNavItem(settingsPage, page)}
              </div>
            </nav>
            <main
              className="app-content"
              data-page={page}
              data-backwards={backwards || undefined}
              onDragOver={(e) => {
                if (page === "home" && activeGames.length > 0 && e.dataTransfer.types.includes("Files")) {
                  e.preventDefault();
                  const blocked = loading || operation.busy;
                  e.dataTransfer.dropEffect = blocked ? "none" : "copy";
                  setHomeDragOver(!blocked);
                }
              }}
              onDragLeave={(e) => {
                if (page === "home" && !(e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget))) {
                  setHomeDragOver(false);
                }
              }}
              onDrop={(e) => {
                if (page !== "home" || !activeGames.length) return;
                e.preventDefault();
                setHomeDragOver(false);
                if (loading || operation.busy || !e.dataTransfer.files.length) return;
                const dir = getBridge().pathForFile(e.dataTransfer.files[0]);
                if (dir) void dropGame(dir);
                else setNotice(t("请选择游戏文件夹。"), "error");
              }}
            >
              <div className="page-content">{panels}</div>
            </main>
            <AppToaster page={page} />
          </>
        )}
      </NavigationLayout>
      {batchOpen && (
        <Suspense fallback={null}>
          <BatchScan games={activeGames} onClose={() => setBatchOpen(false)} onOpenGame={select} message={setNotice} />
        </Suspense>
      )}
      {managedUpdatesOpen && (
        <Suspense fallback={null}>
          <ManagedUpdatesModal
            games={activeGames}
            onCount={setManagedUpdateCount}
            onClose={() => setManagedUpdatesOpen(false)}
            onOpenGame={select}
            onInventoryChanged={async (dirs) => {
              for (const dir of dirs) {
                const game = gamesRef.current.find(item => gamePathKey(item.dir) === gamePathKey(dir));
                if (game) await scanCard(game.dir);
              }
              refreshData();
            }}
            message={setNotice}
          />
        </Suspense>
      )}
      {operation.dialog}
    </div></TransferFeedback>
    </GlassSurfaceProvider>
  );
});
