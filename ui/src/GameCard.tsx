import { memo, useId, useSyncExternalStore } from "react";
import { t, tWithLiterals, useLanguage } from "./i18n";
import { ImagePlus, FolderOpen, EyeOff } from "lucide-react";
import { Artwork } from "./components";
import type { Game, MessageFn } from "./types";
import { getBridge } from "./bridge";
import { errorText } from "./gameIdentity";

export type CardAction =
  "poster" | "open" | "hide" | "unhide" | "scan" | "details" | "copy" | "restore";
type GameMenuPosition = { x?: number; y?: number; keyboard?: boolean };
export type GameMenuHandler = (game: Game, position: GameMenuPosition) => void;

export async function showGameMenu(
  game: Game,
  position: GameMenuPosition,
  busy: boolean,
  action: (game: Game, action: CardAction) => void,
  message: MessageFn,
) {
  try {
    const choice = await getBridge().gameMenu(game.dir, {
      position,
      busy,
      hidden: Boolean(game.hidden),
      labels: {
        details: t("查看游戏详情"),
        open: t("打开游戏目录"),
        copy: t("复制游戏目录"),
        scan: t("重新扫描游戏"),
        poster: t("更换封面"),
        restore: t("卸载并恢复游戏原始状态"),
        hide: t("隐藏游戏"),
        unhide: t("恢复显示"),
        cancel: t("取消"),
        confirmRestore: t("恢复这款游戏的原始文件？"),
        restoreHint: t(
          "将删除本次部署的文件，并从 _DLSS5_Backup 还原原始文件。游戏需要处于关闭状态。",
        ),
      },
    });
    if (
      choice === "open" ||
      choice === "copy" ||
      choice === "details" ||
      choice === "poster" ||
      choice === "restore" ||
      choice === "scan" ||
      choice === "hide" ||
      choice === "unhide"
    )
      action(game, choice);
  } catch (e) {
    message(errorText(e), "error");
  }
}
export function gameMenuEvents(game: Game, openMenu: GameMenuHandler) {
  return {
    onContextMenu: (e: React.MouseEvent) => {
      e.preventDefault();
      openMenu(game, { x: e.clientX, y: e.clientY });
    },
    onKeyDown: (e: React.KeyboardEvent) => {
      if (e.key !== "ContextMenu" && !(e.shiftKey && e.key === "F10")) return;
      e.preventDefault();
      const rect = e.currentTarget.getBoundingClientRect();
      openMenu(game, { keyboard: true, x: rect.left + 12, y: rect.top + 12 });
    },
  };
}

export function createCardScans() {
  const pending = new Map<string, symbol>();
  const listeners = new Set<() => void>();
  const notify = () => listeners.forEach(listener => listener());
  return {
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    has: (dir: string) => pending.has(dir),
    start(dir: string) {
      const token = Symbol(dir);
      pending.set(dir, token);
      notify();
      const current = () => pending.get(dir) === token;
      return {
        current,
        finish() {
          if (!current()) return;
          pending.delete(dir);
          notify();
        },
      };
    },
  };
}

export const GameCard = memo(function GameCard({
  game,
  title = game.name,
  busy,
  scans,
  onSelect,
  onAction,
  openMenu,
}: {
  game: Game;
  title?: string;
  busy: boolean;
  scans: ReturnType<typeof createCardScans>;
  onSelect: (dir: string) => void;
  onAction: (game: Game, action: CardAction) => void;
  openMenu: GameMenuHandler;
}) {
  useLanguage();
  const scanning = useSyncExternalStore(scans.subscribe, () => scans.has(game.dir));
  const statusId = useId();
  const scan = game.cached;
  const api = scan?.apiLabel || scan?.api;
  const hasDlss = Boolean(scan?.dlss || scan?.hasDlss);
  const hasAddon = Boolean(scan?.addon || scan?.optiscaler);
  const apiLabel =
    api?.replace(/^(?:DX|D3D|Direct3D)\s*(\d+(?:\.\d+)?)$/i, "DirectX $1") ||
    (scan ? t("API 未识别") : t("API 待检测"));
  return (
    <article
      className="home-game-card"
      aria-label={title}
      {...gameMenuEvents(game, openMenu)}
    >
      <div className="card-face">
        <button
          className="card-main"
          aria-label={title}
          aria-describedby={statusId}
          onPointerEnter={(e) => {
            const labelNode = e.currentTarget.querySelector(".card-title");
            const clipped = Boolean(
              labelNode &&
              (labelNode.scrollWidth > labelNode.clientWidth + 1 || labelNode.scrollHeight > labelNode.clientHeight + 1),
            );
            if (clipped) e.currentTarget.title = title;
            else e.currentTarget.removeAttribute("title");
          }}
          onClick={() => onSelect(game.dir)}
        >
          <span className="card-cover">
            <Artwork game={game} layout="cover" />
          </span>
          <strong className="card-title">{title}</strong>
          <span className="card-status" id={statusId}>
            {scan?.ok ? (
              <>
                <span
                  data-present={hasDlss || undefined}
                  title={scan.dlss ? `DLSS ${scan.dlss}` : undefined}
                >
                  {scan.dlss || t(hasDlss ? "有 DLSS" : "无 DLSS")}
                </span>
                <span data-present={hasAddon || undefined}>
                  {scan.optiscaler ? "OptiScaler" : t(hasAddon ? "插件" : "无插件")}
                </span>
              </>
            ) : (
              <span>
                {t(!scan ? "待扫描" : scan.reason === "error" ? "扫描失败" : "未检测")}
              </span>
            )}
          </span>
        </button>
        <div className="card-tools">
          <div
            className="card-actions"
            role="group"
            aria-label={tWithLiterals("{0} 操作", [title])}
          >
            <button
              disabled={busy}
              data-tooltip={t("更换封面")}
              aria-label={tWithLiterals("更换封面：{0}", [title])}
              onClick={() => onAction(game, "poster")}
            >
              <ImagePlus size={16} />
            </button>
            <button
              disabled={busy}
              data-tooltip={t("打开游戏目录")}
              aria-label={tWithLiterals("打开目录：{0}", [title])}
              onClick={() => onAction(game, "open")}
            >
              <FolderOpen size={16} />
            </button>
            <button
              disabled={busy}
              data-tooltip={t("隐藏游戏（可在游戏筛选中恢复）")}
              aria-label={tWithLiterals("隐藏游戏：{0}", [title])}
              onClick={() => onAction(game, "hide")}
            >
              <EyeOff size={16} />
            </button>
          </div>
          <button
            className="card-api"
            data-dx12={apiLabel === "DirectX 12" || undefined}
            disabled={busy}
            aria-busy={scanning || undefined}
            aria-disabled={scanning || undefined}
            data-tooltip={scanning ? t("正在检测…") : t("{0} · 点击重新检测", [api || "尚未识别图形 API"])}
            aria-label={tWithLiterals("检测图形 API：{0}", [title])}
            onClick={() => { if (!scanning) onAction(game, "scan"); }}
          >
            {apiLabel}
          </button>
        </div>
      </div>
    </article>
  );
});
