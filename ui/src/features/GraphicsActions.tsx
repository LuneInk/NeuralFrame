import { Children, Fragment, isValidElement, type MouseEventHandler, type ReactElement, type ReactNode } from "react";
import { Ellipsis, Undo2 } from "lucide-react";
import type { Draft, Status } from "../types";
import type { applyPatch } from "../domain";
import { t } from "../i18n";
import { GlassButton } from "../components/GlassControls";
import {
  GlassDropdownMenu,
  GlassDropdownMenuContent,
  GlassDropdownMenuItem,
  GlassDropdownMenuSeparator,
  GlassDropdownMenuTrigger,
} from "@/components/liquid-glass/glass-dropdown-menu";

type ButtonElementProps = {
  children?: ReactNode;
  className?: string;
  disabled?: boolean;
  title?: string;
  onClick?: MouseEventHandler<HTMLButtonElement>;
};

function flattenActionButtons(nodes: ReactNode): ReactElement<ButtonElementProps>[] {
  const result: ReactElement<ButtonElementProps>[] = [];
  for (const child of Children.toArray(nodes)) {
    if (!isValidElement(child)) continue;
    if (child.type === Fragment) {
      result.push(...flattenActionButtons((child.props as { children?: ReactNode }).children));
    } else {
      result.push(child as ReactElement<ButtonElementProps>);
    }
  }
  return result;
}

export function ActionMenu({ children, label = "更多操作", triggerRef }: {
  children: ReactNode; label?: string; triggerRef?: (node: HTMLButtonElement | null) => void;
}) {
  const items = flattenActionButtons(children);
  return (
    <div className="action-menu">
      <GlassDropdownMenu tempo="quick">
        <GlassDropdownMenuTrigger
          ref={triggerRef}
          aria-label={t(label)}
          data-tooltip={t(label)}
          className="h-[32px]! w-[32px]! px-0!"
        >
          <Ellipsis size={17} />
        </GlassDropdownMenuTrigger>
        <GlassDropdownMenuContent align="end" className="min-w-48">
          {items.map((item, index) => {
            const { children: content, className, disabled, title, onClick } = item.props;
            const destructive = Boolean(className?.includes("danger"));
            const prevDestructive = index > 0 && Boolean(items[index - 1].props.className?.includes("danger"));
            return (
              <Fragment key={item.key ?? index}>
                {destructive && index > 0 && !prevDestructive && <GlassDropdownMenuSeparator />}
                <GlassDropdownMenuItem
                  disabled={disabled}
                  destructive={destructive}
                  title={title}
                  onSelect={() => onClick?.({} as Parameters<MouseEventHandler<HTMLButtonElement>>[0])}
                >
                  {content}
                </GlassDropdownMenuItem>
              </Fragment>
            );
          })}
        </GlassDropdownMenuContent>
      </GlassDropdownMenu>
    </div>
  );
}

type Scope = NonNullable<Parameters<typeof applyPatch>[2]>;
export function GraphicsActions({ draft, status, configured, changed, busy, canRestore, undo, apply, restore, rescan, setupAction, parametersOnly, setupBlocked, setupBlockedReason, applyIssue, menuPreset }: {
  draft?: Draft | null; status?: Status; configured?: boolean; changed: boolean; busy: boolean; canRestore: boolean;
  undo: () => void; apply: (scope: Scope) => void; restore: () => void;
  rescan: () => void;
  setupAction?: () => void;
  parametersOnly?: boolean;
  setupBlocked: boolean;
  setupBlockedReason?: string;
  menuPreset: ReactNode;
  applyIssue: (scope: Scope) => string | null | undefined;
}) {
  const disabled = busy || !draft || !status?.ok;
  const enableBoth = !!status?.launcherProtected && !changed && draft?.neuralMode === "off" && draft.mfgMode === "off";
  const issue = !setupAction && (changed || enableBoth) ? applyIssue(enableBoth ? "enableBoth" : "changed") : null;
  // A deployed classic route with no pending edits keeps one useful action:
  // rescan, instead of a disabled preview and a disabled revert.
  const rescanPrimary = !!configured && !changed && !setupAction && !enableBoth;
  const primaryBlocked = setupAction ? busy || setupBlocked : disabled || (!changed && !enableBoth) || !!issue;
  const enableBothIssue = status?.launcherProtected && !enableBoth ? applyIssue("enableBoth") : null;
  const bothIssue = applyIssue("both");
  const blockedReason = primaryBlocked
    ? busy ? t("正在处理…")
      : !status?.ok ? t("读取游戏配置…")
        : setupAction && setupBlockedReason ? t(setupBlockedReason)
          : issue ? t(issue)
            : !changed && !enableBoth && !setupAction ? t("没有待应用的修改。")
              : t("先选择安装方式或路线")
    : undefined;
  return <>
    {changed && <GlassButton size="sm" disabled={busy} onClick={undo}>{t("撤销")}</GlassButton>}
    {rescanPrimary ? (
      <GlassButton variant="tinted" size="sm" disabled={busy} onClick={rescan}>{t("重新检测文件")}</GlassButton>
    ) : (
      <GlassButton variant="tinted" size="sm" title={blockedReason}
        disabled={primaryBlocked}
        onClick={() => setupAction ? setupAction() : apply(enableBoth ? "enableBoth" : "changed")}>
        {t(parametersOnly ? "预览并应用参数" : setupAction ? (changed ? "预览并应用安装方式" : "预览推荐方案") : enableBoth ? "一键启用神经渲染与补帧" : "预览并应用")}
      </GlassButton>
    )}
    <ActionMenu>
      {menuPreset}
      {!rescanPrimary && <button disabled={busy} onClick={rescan}>{t("重新检测文件")}</button>}
      {status?.launcherProtected && !enableBoth && <button disabled={disabled || !!enableBothIssue}
        title={enableBothIssue ? t(enableBothIssue) : undefined}
        onClick={() => apply("enableBoth")}>{t("一键启用神经渲染与补帧")}</button>}
      <button disabled={disabled || !!bothIssue} title={bothIssue ? t(bothIssue) : undefined}
        onClick={() => void apply("both")}>{t("重新应用当前配置")}</button>
      <button className="danger" disabled={busy || !canRestore} onClick={restore}><Undo2 size={15} />{t("一键卸载并恢复")}</button>
    </ActionMenu>
  </>;
}
