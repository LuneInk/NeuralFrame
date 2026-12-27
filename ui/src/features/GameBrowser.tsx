import { memo, useCallback, useEffect, type RefObject, useLayoutEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { animateMotion } from "../motion";
import { slideDuration } from "../motionTiming";
import { useListMotion } from "../useListMotion";
import { ButtonCount, CountLabel } from "../components/MotionCount";
import { usePanelToggle } from "../menuFocus";
import { LibrarySearch } from "../TextFields";
import { ArrowUpCircle, Eye, FolderPlus, Plus, ScanSearch, SlidersHorizontal, Star, X } from "lucide-react";
import { Artwork, Empty } from "../components";
import { Select } from "../Select";
import { GlassButtonGroup, GlassButtonGroupItem } from "@/components/liquid-glass/glass-button-group";
import { GlassButton } from "../components/GlassControls";
import { getBridge } from "../bridge";
import { displayGameName, launcherLabel } from "../gameIdentity";
import { groupByLauncher } from "../domain";
import { locale, t, tWithLiterals } from "../i18n";
import { onWindowVisibility, windowHidden } from "../windowVisibility";
import { readStorage, writeStorage } from "../storage.ts";
import type { Game } from "../types";
import { gameMenuEvents, type GameMenuHandler } from "../GameCard";
import {
  buildListLayoutKey,
  isRowVisibleInScroll,
  shouldSkipReactivationReveal,
  type RevealSnapshot,
} from "./gameBrowserScroll";
import * as filters from "../../../src/shared/game-filters.js";

const all = { api: "all", dlss: "all", addon: "all", favorite: "all", hidden: "active" };
const widthKey = "neuralframe.gameListWidth";
const clampWidth = (width: number, { min, max }: { min: number; max: number }) => Math.max(min, Math.min(max, Math.round(width)));
const widthLimits = (list: HTMLElement) => {
  const min = Math.min(180, parseFloat(getComputedStyle(list).getPropertyValue("--game-list-default")) || 290);
  const max = Math.max(min, Math.min(520, Math.floor((list.parentElement?.clientWidth || 0) * 0.45)));
  return { min, max };
};
const apiNames: Record<string, string> = {
  pending: "待扫描",
  unknown: "API 未识别",
  error: "扫描失败",
  "no-graphics-exe": "未识别图形程序",
  "no-exe": "没有可执行文件",
  "renderer-in-dll": "渲染器位于 DLL",
};
const dlssFilterNames: Record<string, string> = {
  ready: "可配置",
  present: "有 DLSS",
  absent: "无 DLSS",
  installed: "已安装",
  upgradable: "可升级",
};

function rowMeta(game: Game, groupedHeader: boolean, bundledDlss: string | null) {
  const scan = game.cached;
  const rawApi = filters.apiKey(game);
  const shortApi = scan?.ok && !apiNames[rawApi]
    ? rawApi.replace(/^DirectX\s+/, "DX")
    : "";
  const deployed = filters.isInstalled(game, bundledDlss);
  const upgradable = filters.hasDlssUpdate(game, bundledDlss);
  const status = deployed
    ? t("已部署")
    : filters.hasDlss(game)
      ? "DLSS"
      : scan && !scan.ok
        ? t(apiNames[rawApi] || "未检测")
        : "";
  const launcher = t(launcherLabel(game.launcher));
  const parts = groupedHeader
    ? [shortApi, status].filter(Boolean)
    : [launcher, shortApi, status].filter(Boolean);
  return {
    subtitle: parts.length ? parts.join(" · ") : launcher,
    deployed,
    upgradable,
  };
}

// A draft or selection only affects the corresponding rows. Language is a
// prop because localized labels are read through the shared translation table.
const GameRow = memo(function GameRow({game, selected, selectedRow, dirty, grouped, bundledDlss, language, matchedExe, menu, onSelect, onUnhide, busy}: {
  game: Game;
  selected: boolean;
  selectedRow?: RefObject<HTMLButtonElement | null>;
  dirty: boolean;
  grouped: boolean;
  bundledDlss: string | null;
  language: string;
  matchedExe?: string;
  menu: RefObject<GameMenuHandler>;
  onSelect: (dir: string) => void;
  onUnhide?: (game: Game) => void;
  busy?: boolean;
}) {
  const menuHandlers = gameMenuEvents(game, (item, position) => menu.current(item, position));
  const { subtitle, deployed, upgradable } = rowMeta(game, grouped, bundledDlss);
  const title = displayGameName(game, language);
  const rowButton = (
    <button
      ref={selectedRow}
      onContextMenu={menuHandlers.onContextMenu}
      onKeyDown={(e) => {
        menuHandlers.onKeyDown(e);
        if (e.defaultPrevented) return;
        if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(e.key)) return;
        const rows = Array.from(e.currentTarget.closest(".game-list")?.querySelectorAll<HTMLButtonElement>(".game-row") || []);
        const current = rows.indexOf(e.currentTarget);
        if (current < 0 || rows.length < 2) return;
        e.preventDefault();
        const nextIndex = e.key === "Home"
          ? 0
          : e.key === "End"
            ? rows.length - 1
            : Math.max(0, Math.min(rows.length - 1, current + (e.key === "ArrowDown" ? 1 : -1)));
        const target = rows[nextIndex];
        if (target && target !== e.currentTarget) {
          target.focus({ preventScroll: true });
          // A changed selection is revealed by the shared layout effect.
          if (target.getAttribute("aria-pressed") === "true") target.scrollIntoView({ block: "nearest" });
          else target.click();
        }
      }}
      className={`game-row ${selected ? "selected" : ""}${game.hidden ? " is-hidden" : ""}`}
      aria-pressed={selected}
      onClick={() => onSelect(game.dir)}
    >
      <Artwork game={game} />
      <span className="game-row-copy">
        <strong title={game.name}>
          {game.favorite && <Star size={12} className="game-row-star" aria-hidden="true" />}
          {title}
        </strong>
        <small data-deployed={deployed || undefined} title={matchedExe}>
          {matchedExe ? matchedExe + " · " + subtitle : subtitle}
        </small>
      </span>
      {upgradable && !dirty && !game.hidden && (
        <i
          className="game-row-update"
          aria-hidden="true"
          title={t("DLSS 运行库有更新版本（{0} → {1}）", [
            game.cached?.dlss || "—",
            bundledDlss || "—",
          ])}
        />
      )}
      {dirty && !game.hidden && (
        <i
          className="game-row-dirty"
          title={t("有待应用的修改")}
          aria-label={t("有待应用的修改")}
        />
      )}
    </button>
  );
  if (!game.hidden || !onUnhide) return rowButton;
  return (
    <div className="game-row-item">
      {rowButton}
      <GlassButton
        size="sm"
        className="game-row-restore h-7! w-7! px-0!"
        disabled={busy}
        data-tooltip={t("恢复显示")}
        aria-label={tWithLiterals("恢复显示：{0}", [title])}
        onClick={() => onUnhide(game)}
      >
        <Eye size={14} aria-hidden="true" />
      </GlassButton>
    </div>
  );
});

export type GameLibraryActions = {
  busy: boolean;
  loading: boolean;
  managedUpdateCount: number | null;
  onAddGame: () => void;
  onAddFolder: () => void;
  onBatchScan: () => void;
  onManagedUpdates: () => void;
};

export function GameBrowser({
  games,
  selected,
  onSelect,
  grouped,
  openMenu,
  onUnhide,
  dirtyDirs,
  active = true,
  refreshToken = 0,
  libraryActions,
}: {
  games: Game[];
  selected: string;
  onSelect: (dir: string) => void;
  grouped: boolean;
  openMenu: GameMenuHandler;
  onUnhide?: (game: Game) => void;
  dirtyDirs?: ReadonlySet<string>;
  active?: boolean;
  refreshToken?: number;
  libraryActions?: GameLibraryActions;
}) {
  const menu = useRef(openMenu);
  useLayoutEffect(() => { menu.current = openMenu; }, [openMenu]);
  const [query, setQuery] = useState("");
  const [criteria, setCriteria] = useState(all);
  const activeGames = useMemo(() => games.filter((game) => !game.hidden), [games]);
  const hiddenGames = useMemo(() => games.filter((game) => game.hidden), [games]);
  const viewingHidden = criteria.hidden === "only";
  const scopedGames = viewingHidden ? hiddenGames : activeGames;
  const [bundledDlss, setBundledDlss] = useState<string | null>(null);
  const needsBundledVersion = useMemo(() => scopedGames.some(game =>
    Boolean(game.cached?.dlss && (game.cached.managed || game.cached.optiscaler || game.cached.addon)),
  ), [scopedGames]);
  useEffect(() => {
    if (criteria.hidden === "only" && hiddenGames.length === 0) {
      setCriteria((prev) => (prev.hidden === "only" ? { ...prev, hidden: "active" } : prev));
    }
  }, [criteria.hidden, hiddenGames.length]);
  useEffect(() => {
    if (viewingHidden || !selected) return;
    const current = games.find((game) => game.dir === selected);
    if (current?.hidden) onSelect(activeGames[0]?.dir || "");
  }, [viewingHidden, selected, games, activeGames, onSelect]);
  useEffect(() => {
    if (!active || !needsBundledVersion) return;
    let current = true;
    void getBridge().bundledDlssVersion?.().catch(() => null).then(version => {
      if (current) setBundledDlss(version);
    });
    return () => { current = false; };
  }, [active, needsBundledVersion, refreshToken]);
  const asideRef = useRef<HTMLElement>(null);
  const separatorRef = useRef<HTMLDivElement>(null);
  const searchBarRef = useRef<HTMLDivElement>(null);
  const searchInput = useRef<HTMLInputElement>(null);
  const drag = useRef<{ id: number; startX: number; startWidth: number; initialStyle: string; pending: number; min: number; max: number } | null>(null);
  const frame = useRef<number | null>(null);
  const revealState = useRef<RevealSnapshot | null>(null);
  const wasActive = useRef(false);
  const displayWidth = useCallback((width: number) => {
    asideRef.current?.style.setProperty("--game-list-width", `${width}px`);
    separatorRef.current?.setAttribute("aria-valuenow", String(width));
    if (revealState.current) revealState.current.inView = false;
  }, []);
  const endResize = useCallback((pointerId?: number, clientX?: number) => {
    const current = drag.current;
    if (!current || (pointerId !== undefined && current.id !== pointerId)) return;
    drag.current = null;
    if (frame.current !== null) cancelAnimationFrame(frame.current);
    frame.current = null;
    const separator = separatorRef.current;
    if (separator?.hasPointerCapture(current.id)) separator.releasePointerCapture(current.id);
    const width = clientX === undefined ? current.startWidth
      : clampWidth(current.startWidth + clientX - current.startX, current);
    if (width !== current.startWidth) {
      displayWidth(width);
      writeStorage(widthKey, String(width));
    } else {
      // A cancelled first drag must leave the responsive default intact.
      asideRef.current?.style.setProperty("--game-list-width", current.initialStyle);
      separator?.setAttribute("aria-valuenow", String(current.startWidth));
    }
  }, [displayWidth]);
  const listScroll = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const list = asideRef.current!;
    const searchBar = searchBarRef.current!;
    const scroll = listScroll.current;
    const saved = Number(readStorage(widthKey));
    if (Number.isFinite(saved) && saved >= 150 && saved <= 520) displayWidth(saved);
    let lastObservedBox = "";
    const sync = () => {
      if (!list.offsetWidth) return;
      const { min, max } = widthLimits(list);
      const searchHeight = searchBar.offsetHeight;
      const scrollHeight = scroll?.clientHeight || list.parentElement?.clientHeight || 0;
      const box = `${list.offsetWidth}|${scrollHeight}|${searchHeight}`;
      const current = revealState.current;
      if (lastObservedBox && box !== lastObservedBox && current) {
        // Content may settle after the first reveal. Recheck the selected row
        // during this existing layout instead of forcing a full layout the next
        // time the hidden page opens. A scrolled or replaced row stays untrusted.
        current.inView = Boolean(scroll && current.row && current.atTop &&
          scroll.scrollTop === current.scrollTop && scroll.contains(current.row) &&
          isRowVisibleInScroll(scroll.getBoundingClientRect(), current.row.getBoundingClientRect(),
            searchBar.getBoundingClientRect().bottom));
      }
      lastObservedBox = box;
      list.style.setProperty("--game-search-bar-height", `${searchHeight}px`);
      separatorRef.current?.setAttribute("aria-valuemin", String(min));
      separatorRef.current?.setAttribute("aria-valuemax", String(max));
      separatorRef.current?.setAttribute("aria-valuenow", String(list.offsetWidth));
    };
    sync();
    const observer = new ResizeObserver(sync);
    observer.observe(list.parentElement!);
    if (scroll) observer.observe(scroll);
    observer.observe(searchBar, {box: "border-box"});
    return () => {
      observer.disconnect();
      endResize();
    };
  }, [endResize, displayWidth]);
  useLayoutEffect(() => {
    if (!active) { endResize(); return; }
    const cancel = () => endResize();
    const stop = onWindowVisibility(() => { if (windowHidden()) cancel(); });
    window.addEventListener("blur", cancel);
    window.addEventListener("pagehide", cancel);
    return () => {
      stop();
      window.removeEventListener("blur", cancel);
      window.removeEventListener("pagehide", cancel);
    };
  }, [active, endResize]);
  const [expanded, setExpanded] = useState(false);
  const filterPanel = usePanelToggle(setExpanded);
  const filtersVisible = expanded || filterPanel.closing;
  useEffect(() => {
    const container = listScroll.current;
    if (!container) return;
    const onScroll = () => {
      const current = revealState.current;
      if (!current) return;
      const nextTop = container.scrollTop;
      if (nextTop !== current.scrollTop) {
        current.inView = false;
        current.atTop = nextTop <= 1;
        current.scrollTop = nextTop;
      }
    };
    container.addEventListener("scroll", onScroll, { passive: true });
    return () => container.removeEventListener("scroll", onScroll);
  }, []);
  useLayoutEffect(() => {
    if (expanded && listScroll.current) {
      listScroll.current.scrollTop = 0;
      if (revealState.current) revealState.current.inView = false;
    }
  }, [expanded]);
  const selectedRow = useRef<HTMLButtonElement>(null);
  const lastRow = useRef<{ row: HTMLElement; offset: number; animation?: Animation }>(undefined);
  const update = useCallback((key: keyof typeof all, value: string) =>
    setCriteria((prev) => ({ ...prev, [key]: value })), []);
  const language = locale();
  const activeCount = Object.entries(criteria).filter(
    ([key, value]) => value !== all[key as keyof typeof all],
  ).length;
  const activeChips = useMemo(() => {
    const list: [keyof typeof all, string][] = [];
    if (criteria.hidden === "only") {
      list.push(["hidden", t("已隐藏")]);
    }
    if (criteria.favorite !== "all") {
      list.push(["favorite", t("已收藏")]);
    }
    if (criteria.api !== "all") {
      list.push([
        "api",
        criteria.api === "dx11-dx12" ? "DirectX 11 / 12" : t(apiNames[criteria.api] || criteria.api),
      ]);
    }
    if (criteria.dlss !== "all") {
      list.push([
        "dlss",
        criteria.dlss.startsWith("version:")
          ? "DLSS " + criteria.dlss.slice(8)
          : t(dlssFilterNames[criteria.dlss] || criteria.dlss),
      ]);
    }
    if (criteria.addon !== "all") {
      list.push(["addon", t(criteria.addon === "present" ? "有附加组件" : "无附加组件")]);
    }
    return list;
  }, [criteria, language]);
  const collator = useMemo(
    () => new Intl.Collator(language, { numeric: true }),
    [language],
  );
  const needle = query.normalize("NFKC").trim().toLowerCase();
  const visible = useMemo(() => games.filter(game =>
    filters.matches(game, criteria, bundledDlss) &&
    filters.matchesQuery(game, needle, t(launcherLabel(game.launcher))),
  ).sort((a, b) => (Number(Boolean(b.favorite)) - Number(Boolean(a.favorite))) ||
    collator.compare(displayGameName(a,language),displayGameName(b,language))), [games, criteria, bundledDlss, needle, collator, language]);
  const groups = useMemo(() => groupByLauncher(visible, grouped).map(group => ({
    ...group,
    readyInGroup: group.name ? group.games.filter(filters.canInstall).length : 0,
  })), [visible, grouped]);
  const layoutKey = useMemo(
    () => buildListLayoutKey(groups, selected, { expanded, filtersVisible, activeChipCount: activeChips.length }),
    [groups, selected, expanded, filtersVisible, activeChips.length],
  );
  useLayoutEffect(() => {
    const reactivated = active && !wasActive.current;
    wasActive.current = active;
    const row = selectedRow.current;
    const last = lastRow.current;
    const progress = last?.animation?.effect?.getComputedTiming().progress ?? 1;
    last?.animation?.finish();
    lastRow.current = undefined;
    if (!active) return;
    if (!row) {
      revealState.current = null;
      return;
    }
    const fontSize = document.documentElement.style.getPropertyValue("--user-font-size");
    const listWidth = asideRef.current?.style.getPropertyValue("--game-list-width") ?? "";
    const check = {
      selected,
      row,
      reactivated,
      viewportWidth: window.innerWidth,
      viewportHeight: window.innerHeight,
      fontSize,
      listWidth,
      layoutKey,
    };
    const previous = revealState.current;
    const sameSelectionReactivation =
      reactivated && previous?.selected === selected && previous?.row === row;
    if (shouldSkipReactivationReveal(previous, check)) {
      lastRow.current = { row, offset: 0, animation: undefined };
      return;
    }
    // Reveal the selection before starting the highlight. Scrolling afterwards
    // forces Chromium to resolve the new animation styles a second time.
    const container = listScroll.current;
    const searchBar = searchBarRef.current;
    if (reactivated && searchBar) {
      const searchHeight = searchBar.offsetHeight;
      if (searchHeight > 0) {
        asideRef.current?.style.setProperty("--game-search-bar-height", `${searchHeight}px`);
      }
    }
    const visibleNow = () => !!container && !!searchBar && isRowVisibleInScroll(
      container.getBoundingClientRect(), row.getBoundingClientRect(), searchBar.getBoundingClientRect().bottom,
    );
    const alreadyVisible = sameSelectionReactivation && visibleNow();
    if (!alreadyVisible) row.scrollIntoView({ block: "nearest" });
    const scrollTop = container?.scrollTop ?? 0;
    revealState.current = {
      selected,
      row,
      inView: alreadyVisible || visibleNow(),
      atTop: scrollTop <= 1,
      scrollTop,
      viewportWidth: check.viewportWidth,
      viewportHeight: check.viewportHeight,
      fontSize,
      listWidth,
      layoutKey,
    };
    const offset = last?.row.isConnected && last.row !== row
      ? last.row.offsetTop - row.offsetTop + last.offset * (1 - progress) : 0;
    // A decorative pseudo-element travels behind the rows. Never move the buttons
    // or create a WebGL texture covering a potentially very long game list.
    const animation = offset && Math.abs(offset) < (container?.clientHeight || 0)
      ? animateMotion(row, [{ transform: `translateY(${offset}px)` }, { transform: "translateY(0)" }],
        { pseudoElement: "::before", duration: slideDuration(offset) }) : undefined;
    lastRow.current = { row, offset, animation };

    if (!container || row !== document.activeElement) return;
    // The details footer can collapse and expand in a single commit. A fresh
    // observer sees the settled height even when the previous and final sizes
    // match. Stop following focus as soon as the user scrolls away.
    let anchoredTop = scrollTop;
    const observer = new ResizeObserver(() => {
      if (row !== document.activeElement || container.scrollTop !== anchoredTop) {
        observer.disconnect();
        return;
      }
      if (container.clientHeight && !visibleNow()) {
        row.scrollIntoView({ block: "nearest" });
        anchoredTop = container.scrollTop;
      }
    });
    observer.observe(container);
    return () => observer.disconnect();
  }, [selected, active]);
  useListMotion(listScroll, ".game-row", groups, active && visible.length <= 64);
  const counts = useMemo(() => {
    if (!filtersVisible) return null;
    const apis = new Set(["DirectX 12", "DirectX 11", "DirectX 10", "DirectX 9", "DirectX 8", "Vulkan", "OpenGL"]);
    let dx12 = 0, ready = 0, dlss = 0, favorites = 0, upgradable = 0;
    for (const game of scopedGames) {
      const api = filters.apiKey(game);
      apis.add(api);
      if (api === "DirectX 12") dx12++;
      if (filters.canInstall(game)) ready++;
      if (filters.hasDlss(game)) dlss++;
      if (game.favorite) favorites++;
      if (filters.hasDlssUpdate(game, bundledDlss)) upgradable++;
    }
    if (criteria.api !== "all" && criteria.api !== "dx11-dx12") apis.add(criteria.api);
    return { apis, dx12, ready, dlss, favorites, upgradable, hidden: hiddenGames.length, versions: filters.versions(scopedGames) };
  }, [scopedGames, hiddenGames.length, filtersVisible, bundledDlss, criteria.api]);
  const chips = useMemo<[keyof typeof all, string, string][]>(() => counts ? [
    ...(counts.favorites > 0 || criteria.favorite === "only" ? [["favorite", "only", t("已收藏 {0}", [counts.favorites])] as [keyof typeof all, string, string]] : []),
    ...(counts.hidden > 0 || criteria.hidden === "only" ? [["hidden", "only", t("已隐藏 {0}", [counts.hidden])] as [keyof typeof all, string, string]] : []),
    ...(counts.upgradable > 0 || criteria.dlss === "upgradable" ? [["dlss", "upgradable", t("可升级 {0}", [counts.upgradable])] as [keyof typeof all, string, string]] : []),
    ["api", "DirectX 12", `DirectX 12 · ${counts.dx12}`],
    ["dlss", "ready", t("可配置 {0}", [counts.ready])],
    ["dlss", "present", t("有 DLSS {0}", [counts.dlss])],
  ] : [], [counts, criteria.favorite, criteria.hidden, criteria.dlss, language]);
  const resize = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || drag.current || !asideRef.current || !active) return;
    event.preventDefault();
    try { event.currentTarget.setPointerCapture(event.pointerId); } catch { return; }
    const initialStyle = asideRef.current.style.getPropertyValue("--game-list-width");
    const startWidth = asideRef.current.offsetWidth;
    drag.current = { id: event.pointerId, startX: event.clientX, startWidth, initialStyle, pending: startWidth, ...widthLimits(asideRef.current) };
  };
  const moveResize = (event: ReactPointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (current?.id !== event.pointerId) return;
    current.pending = clampWidth(current.startWidth + event.clientX - current.startX, current);
    if (frame.current === null) frame.current = requestAnimationFrame(() => {
      frame.current = null;
      if (drag.current !== current) return;
      displayWidth(current.pending);
    });
  };
  const cancelResize = (event: ReactPointerEvent<HTMLDivElement>) => endResize(event.pointerId);
  return (
    <>
    <aside className="game-list" ref={asideRef}>
      <div className="game-list-scroll" ref={listScroll}>
        <div className="game-search-bar" ref={searchBarRef}>
          <div className="game-search glass-search-tools">
            <LibrarySearch input={searchInput} size="md" label={t("搜索游戏")} placeholder={t("搜索游戏")} tooltip={t("搜索游戏名称、别名或 EXE 文件名")} value={query} change={setQuery}
              onKeyDown={event => {
                if (event.key !== "ArrowDown" && event.key !== "Enter") return;
                const first = asideRef.current?.querySelector<HTMLButtonElement>(".game-row");
                if (!first) return;
                event.preventDefault();
                first.focus();
                if (event.key === "Enter") first.click();
              }}/>
            <GlassButton
              size="sm"
              variant={expanded || activeCount > 0 ? "tinted" : "clear"}
              className={`game-search-filter ${activeCount > 0 ? "px-2.5!" : "w-8! px-0!"}`}
              aria-label={t("筛选游戏")}
              data-tooltip={t("筛选游戏")}
              aria-expanded={expanded}
              data-active={activeCount > 0 || undefined}
              aria-controls="game-list-filters"
              onClick={() => filterPanel.toggle(!expanded)}
            >
              <SlidersHorizontal size={15} aria-hidden="true" />
              {activeCount > 0 && <span>{activeCount}</span>}
            </GlassButton>
          </div>
          {!filtersVisible && activeChips.length > 0 && (
            <div className="game-active-filters">
              {activeChips.map(([key, label]) => (
                <GlassButton size="sm"
                  key={key}
                  className="min-w-0 max-w-full px-2! text-xs!"
                  icon={<X size={12} />} iconPosition="end"
                  type="button"
                  title={label}
                  aria-label={t("移除筛选：{0}", [label])}
                  onClick={() => update(key, all[key])}
                >
                  <span className="block max-w-full truncate">{label}</span>
                </GlassButton>
              ))}
              <GlassButton size="sm"
                type="button"
                className="game-filter-clear px-2! text-xs!"
                onClick={() => { setQuery(""); setCriteria(all); }}
              >
                {t("清除筛选")}
              </GlassButton>
            </div>
          )}
        </div>
        {counts && (
          <div id="game-list-filters" className="filter-region" {...filterPanel.body}>
            <div className="game-list-filters">
              <span>{t("渲染 API")}</span>
              <Select
                label={t("渲染 API")}
                value={criteria.api}
                onChange={(v) => update("api", v)}
                options={[
                  ["all", t("所有图形 API")],
                  ["dx11-dx12", "DirectX 11 / 12"],
                  ...Array.from(counts.apis, (api) => [api, t(apiNames[api] || api)]),
                ]}
              />
              <span>{t("DLSS 状态")}</span>
              <Select
                label={t("DLSS 状态")}
                value={criteria.dlss}
                onChange={(v) => update("dlss", v)}
                options={[
                  ["all", t("全部状态")],
                  ["ready", t("可配置")],
                  ["present", t("有 DLSS")],
                  ["absent", t("无 DLSS")],
                  ["installed", t("已安装")],
                  ...(counts.upgradable > 0 || criteria.dlss === "upgradable" ? [["upgradable", t("可升级")]] : []),
                  ...counts.versions.map((v) => ["version:" + v, "DLSS " + v]),
                  ...(criteria.dlss.startsWith("version:") && !counts.versions.includes(criteria.dlss.slice(8))
                    ? [[criteria.dlss, "DLSS " + criteria.dlss.slice(8)]] : []),
                ]}
              />
              <span>{t("附加组件")}</span>
              <Select
                label={t("附加组件筛选")}
                value={criteria.addon}
                onChange={(v) => update("addon", v)}
                options={[
                  ["all", t("全部状态")],
                  ["present", t("有附加组件")],
                  ["absent", t("无附加组件")],
                ]}
              />
              <div className="quick-filters">
                {chips.map(([key, value, label]) => (
                  <GlassButton
                    size="sm"
                    variant={criteria[key] === value ? "tinted" : "clear"}
                    className="h-7! px-2.5! text-xs!"
                    key={`${key}-${value}`}
                    aria-pressed={criteria[key] === value}
                    onClick={() =>
                      update(key, criteria[key] === value ? all[key] : value)
                    }
                  >
                    {label}
                  </GlassButton>
                ))}
              </div>
              <GlassButton
                size="sm"
                disabled={!query && !activeCount}
                onClick={() => {
                  setQuery("");
                  setCriteria(all);
                }}
              >
                {t("清除筛选")}
              </GlassButton>
            </div>
          </div>
        )}
        {groups.map(({ name, games: list, readyInGroup }) => (
          <div key={name}>
            {name && (
              <h3 className="game-group-name">
                <span>
                  {t(launcherLabel(name))} · {list.length}
                </span>
                {readyInGroup > 0 && (
                  <small className="game-group-ready">
                    {t("{0} 可配置", [readyInGroup])}
                  </small>
                )}
              </h3>
            )}
            {list.map(game => {
              const rowBundledDlss = game.cached?.dlss && (game.cached.addon || game.cached.managed || game.cached.optiscaler)
                ? bundledDlss
                : null;
              return <GameRow key={game.key} game={game} grouped={Boolean(name)}
                matchedExe={needle ? filters.matchedExecutable(game, needle) : undefined}
                bundledDlss={rowBundledDlss} language={language} menu={menu} onSelect={onSelect}
                onUnhide={onUnhide} busy={libraryActions?.busy}
                dirty={Boolean(dirtyDirs?.has(game.dir))} selected={game.dir === selected}
                selectedRow={game.dir === selected ? selectedRow : undefined} />;
            })}
          </div>
        ))}
        {!visible.length && (
          <Empty>
            {!viewingHidden && !activeGames.length && hiddenGames.length > 0 ? (
              <>
                {t("当前没有显示的游戏，另有 {0} 款已隐藏", [hiddenGames.length])}
                <div className="inline-actions">
                  <GlassButton size="sm" onClick={() => update("hidden", "only")}>
                    {t("查看已隐藏")}
                  </GlassButton>
                </div>
              </>
            ) : (
              <>
                {t(scopedGames.length ? "没有匹配的游戏" : "添加游戏或扫描游戏目录")}
                {scopedGames.length > 0 && !expanded && !activeChips.length && query && (
                  <div className="inline-actions">
                    <GlassButton size="sm" onClick={() => { setQuery(""); setCriteria(all); }}>
                      {t("清除筛选")}
                    </GlassButton>
                  </div>
                )}
              </>
            )}
          </Empty>
        )}
      </div>
      <div className="list-footer">
        <span className="list-count" role="status">
          {viewingHidden
            ? t("已隐藏 {0} / {1}", [visible.length, hiddenGames.length])
            : t("显示 {0} / {1}", [visible.length, activeGames.length])}
        </span>
        {libraryActions && (
          <div className="game-list-actions">
            <GlassButtonGroup size="sm" aria-label={t("游戏库操作")}>
              <GlassButtonGroupItem
                className="w-7! px-0!"
                disabled={libraryActions.busy}
                aria-label={t("添加游戏")}
                data-tooltip={t("添加游戏")}
                onClick={libraryActions.onAddGame}
              >
                <Plus size={15} aria-hidden="true" />
              </GlassButtonGroupItem>
              <GlassButtonGroupItem
                className="w-7! px-0!"
                disabled={libraryActions.busy}
                aria-label={t("添加扫描文件夹")}
                data-tooltip={t("添加扫描文件夹")}
                onClick={libraryActions.onAddFolder}
              >
                <FolderPlus size={14} aria-hidden="true" />
              </GlassButtonGroupItem>
              <GlassButtonGroupItem
                className="w-7! px-0!"
                disabled={libraryActions.busy || !activeGames.length}
                aria-label={t("批量扫描")}
                data-tooltip={t("批量扫描")}
                onClick={libraryActions.onBatchScan}
              >
                <ScanSearch size={14} aria-hidden="true" />
              </GlassButtonGroupItem>
              <ButtonCount value={libraryActions.managedUpdateCount ?? 0}>
                <GlassButtonGroupItem
                  className={`game-list-upgrade ${libraryActions.managedUpdateCount ? "px-2!" : "w-7! px-0!"}`}
                  disabled={libraryActions.busy || libraryActions.loading}
                  aria-label={libraryActions.managedUpdateCount
                    ? `${t("升级已部署")} (${libraryActions.managedUpdateCount})`
                    : t("升级已部署")}
                  data-tooltip={libraryActions.managedUpdateCount
                    ? t("上次检查有 {0} 款游戏可升级", [libraryActions.managedUpdateCount])
                    : t("升级已部署")}
                  onClick={libraryActions.onManagedUpdates}
                >
                  <ArrowUpCircle size={14} aria-hidden="true" />
                  <CountLabel badge decorative/>
                </GlassButtonGroupItem>
              </ButtonCount>
            </GlassButtonGroup>
          </div>
        )}
      </div>
    </aside>
    <div className="game-list-resizer" ref={separatorRef} role="separator" aria-label={t("调整游戏列表宽度")} aria-orientation="vertical" aria-valuemin={180} aria-valuemax={520} tabIndex={0}
      onPointerDown={resize} onPointerMove={moveResize} onPointerUp={event => endResize(event.pointerId, event.clientX)} onPointerCancel={cancelResize} onLostPointerCapture={cancelResize}
      onKeyDown={event => {
        if (drag.current || !asideRef.current || !["ArrowLeft", "ArrowRight"].includes(event.key)) return;
        event.preventDefault();
        const width = clampWidth(asideRef.current.offsetWidth + (event.key === "ArrowRight" ? 16 : -16), widthLimits(asideRef.current));
        displayWidth(width);
        writeStorage(widthKey, String(width));
      }} />
    </>
  );
}
