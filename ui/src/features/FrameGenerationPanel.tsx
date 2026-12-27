import reno from "../../../src/shared/renodx-mfg.js";
import { renoEngines, renoMultiplier, renoSettings } from "./renoSettings";
import { Select } from "../Select";
import { pluginDescription } from "./pluginPreset";
import { GlassButton } from "../components/GlassControls";
import { frameRouteLabels } from "../gameIdentity";
import { t } from "../i18n";
import type { GraphicsRouteStatus } from "../types";
import { frameModeLabel } from "./PendingSetting";
import { PendingFieldFeedback } from "./PendingFieldFeedback";
import { canRestoreFrameMultiplier } from "./graphicsPanelHelpers";

export function FrameSettingsReadout({ installed }: { installed: GraphicsRouteStatus }) {
  const flag = (value?:boolean|null) => t(value == null ? "未记录" : value ? "开启" : "关闭");
  if (installed.route === "mfg-renodx-standalone") {
    const g = renoSettings(installed);
    const scene = installed.providerVersion === reno.latestVersion && g.addFrameGeneration;
    const showFrames = scene && installed.input === "scene" && g.renoEngine !== "cuda";
    return <dl className="module-facts">
      <div><dt>{t("独立版版本")}</dt><dd>RenoDX MFG Unlock · <span data-copyable={!!installed.providerVersion}>{installed.providerVersion || t("版本待核验")}</span></dd></div>
      <div><dt>{t("加载入口")}</dt><dd>{g.entry}</dd></div>
      <div><dt>{t("帧生成引擎")}</dt><dd>{renoEngines[g.renoEngine]} · {installed.enabled && !(showFrames && !g.sceneFrameGeneration) ? renoMultiplier(g,t) : t("关闭")}</dd></div>
      <div><dt>{t(installed.input === "scene" ? "实验性场景输入" : "添加帧生成（实验性）")}</dt><dd>{flag(g.addFrameGeneration)}</dd></div>
      {showFrames && <div><dt>{t("生成中间帧")}</dt><dd>{flag(g.sceneFrameGeneration)}</dd></div>}
      {scene && <div><dt>{t("自主估算深度和运动")}</dt><dd>{flag(g.sceneForce)}</dd></div>}
      {showFrames && g.sceneDlss && <div><dt>{t("亚像素抖动")}</dt><dd>{flag(g.sceneJitter)}</dd></div>}
      {g.milesRuntimePair && <div><dt>{t("迈尔斯原生 DLSS-G 与 Streamline")}</dt><dd>{flag(g.milesRuntimePair)}</dd></div>}
      <div><dt>{t("神经渲染")}</dt><dd>{g.neural ? (installed.neuralModelId || "DLSS NR")+" · "+g.neuralScale+"%" : t("关闭")}</dd></div>
      <div><dt>{t("目标程序")}</dt><dd className="path">{installed.exePath}</dd></div>
    </dl>;
  }
  const optiFg = installed.route === "optifg";
  const sceneFeed = installed.route === "mfg-scene-feed";
  return <dl className="module-facts">
    <div><dt>{t(optiFg ? "已识别宿主" : "已部署的补帧插件")}</dt><dd>{optiFg ? "OptiScaler" : "MFG Unlocker"} · <span data-copyable={!!installed.providerVersion}>{installed.providerVersion || t("版本待核验")}</span></dd></div>
    {optiFg ? <>
      <div><dt>{t("已保存的 OptiFG 开关")}</dt><dd>{flag(installed.enabled)}</dd></div>
      <div><dt>{t("补帧设置")}</dt><dd>{t("OptiScaler 游戏内菜单")}</dd></div>
    </> : installed.route === "xemfg-optiscaler" || installed.useOptiScaler ? <>
      <div><dt>{t("已识别宿主")}</dt><dd>{installed.hostVersion?.replace(/^mfgunlocker-v/,"OptiScaler · ") || "OptiScaler"}</dd></div>
      <div><dt>{t("倍率设置")}</dt><dd>{installed.pluginSettings ? pluginDescription(installed.pluginSettings,t) : t("OptiScaler 游戏内菜单")}</dd></div>
    </> : sceneFeed ? <>
      <div><dt>{t("补件路径")}</dt><dd>{installed.vendor === "xemfg" ? "RTXMFG-XeSS (AMD/Intel)" : installed.streamlineInstalled === false ? t("使用游戏自带的 DLSS") : "RTXMFG-Streamline (NVIDIA RTX)"}</dd></div>
      <div><dt>{t("配置文件")}</dt><dd>{installed.controlRel || "MFG-Unlocker/RTXMFG-Universal.json"}</dd></div>
      <div><dt>{t("已保存的固定倍率")}</dt><dd>{installed.multiplier ? installed.multiplier + "×" : t("跟随游戏内设置（Backspace）")}</dd></div>
    </> : <>
      <div><dt>{t("已保存的 XeMFG 开关")}</dt><dd>{flag(installed.enabled)}</dd></div>
      <div><dt>{t("已保存的动态补帧")}</dt><dd>{flag(installed.dynamic)}</dd></div>
      <div><dt>{t("已保存的固定倍率")}</dt><dd>{installed.multiplier ? installed.multiplier + "×" : t("未记录")}</dd></div>
    </>}
    <div><dt>{t("目标程序")}</dt><dd className="path">{installed.exePath}</dd></div>
  </dl>;
}

const inputNames:Record<string,string> = {dlss:"DLSS",xess:"XeSS",ffx:"FidelityFX",fsr2:"FSR 2",fsr3:"FSR 3"};

export function FrameGenerationPanel({ installed, route, controls, optiFgInputs, draftMultiplier, blocked, blockedReason, issue, vulkan, nativeMode, sceneFeedVendor, hosted, requireStreamline, change, onResetMultiplier, apply }: {
  installed?:GraphicsRouteStatus; draftMultiplier?:number; blocked:boolean; blockedReason?:string;
  optiFgInputs?:string[]; controls?:import("react").ReactNode; nativeMode?:"auto"|"compatibility";
  sceneFeedVendor?:"nvidia"|"xemfg"|null;
  hosted?:boolean; requireStreamline?:boolean;
  issue?:string|null; vulkan:boolean; route:keyof typeof frameRouteLabels; change:(multiplier:number)=>void;
  onResetMultiplier?:()=>void; apply:()=>void;
}) {
  const multiplier = draftMultiplier ?? installed?.multiplier ?? 2;
  const savedMode = installed?.enabled === false ? "off" : installed?.dynamic ? "dynamic"
    : installed?.enabled === true && installed.dynamic === false ? installed.multiplier : undefined;
  const restoreMode = canRestoreFrameMultiplier({ draftMultiplier, installed, hasResetCallback: Boolean(onResetMultiplier) });
  const resetMultiplier = restoreMode === "callback"
    ? () => onResetMultiplier?.()
    : restoreMode === "fixed"
      ? () => change(installed!.multiplier!)
      : undefined;
  const title = t(frameRouteLabels[route]);
  const optiFg = route === "optifg";
  const sceneFeed = route === "mfg-scene-feed";
  const detectedInputs = optiFgInputs?.map(id=>inputNames[id]).filter(Boolean).join(" / ");
  const badge = optiFg
    ? installed ? installed.filesPresent && !installed.error ? "已配置 · 待游戏内验证" : "宿主配置或配套文件需检查" : "尚未配置"
    : installed ? installed.filesPresent ? "已部署 · 待运行验证" : "配套文件缺失 · 可重新应用" : "尚未部署";
  return <section className="graphics-module frame-generation-panel" data-module="mfg" aria-label={title}>
    <header className="module-heading">
      <div><span className="module-eyebrow">{optiFg ? "OptiScaler · AMD FidelityFX" : sceneFeed ? "MFG Unlocker" : "MFG Unlocker · Intel XeFG"}</span><h2>{title}</h2></div>
      <span className="module-badge">{t(badge)}</span>
    </header>
    {issue && <p className="error" role="alert">{t(issue)}</p>}
    {installed?.error && <p className="error" role="alert">{t(installed.error)}</p>}
    {installed && <div className="module-parameters"><FrameSettingsReadout installed={installed}/></div>}
    <div className="module-options">
    <div className="module-fields">
      {optiFg ? <>
        <p className="module-note">{t("使用游戏已有的 OptiScaler 和 AMD FSR 帧生成运行库。首次应用会在 OptiScaler.ini 中启用帧生成，选择 Upscaler 输入和 FSR FG 输出。")}</p>
        <p className="footnote">{t("应用时会关闭宿主已启用的 DLSS 神经渲染，并将自动或 DLSS 超分后端切换为 FidelityFX。")}</p>
        {detectedInputs && <p className="footnote">{t("可识别的游戏超分输入 · {0}",[detectedInputs])}</p>}
        <p className="footnote">{t("在游戏中开启宿主可读取的时间超分，例如已识别的 FSR 2 或 FSR 3。重启后打开 OptiScaler 菜单（默认 Insert），查看 Frame Gen、FG Active 和 HUD Fix。")}</p>
        {optiFgInputs?.length === 1 && optiFgInputs[0] === "dlss" && <p className="footnote">{t("游戏需要允许当前显卡开启 DLSS 超分，部分游戏仅向 NVIDIA 显卡提供此选项。")}</p>}
      </> : route === "xemfg-optiscaler" ? <>
        <p className="module-note">{t("使用游戏的超分输入和 OptiScaler 宿主运行 XeMFG。重启游戏后按 Insert 设置补帧倍率。")}</p>
        {vulkan && <p className="footnote">{t("Vulkan 下，1.7.2 宿主直接输出 XeFG。1.8.1 自动改用 DLSSG 输出，帧仍由 XeMFG 生成。")}</p>}
        <p className="footnote">{t("先在游戏中启用可用的超分输入。AMD 显卡可优先尝试游戏提供的 XeSS 或 FSR 3.1 及更新版超分。")}</p>
      </> : sceneFeed ? <>
        <p className="module-note">{t(vulkan
          ? "Vulkan 需要 MFG Unlocker 1.8.1。场景输入只负责补帧，超分仍由游戏控制。"
          : "适用于没有原生 DLSS 的 64 位 DX11 或 DX12 游戏。请手动选择支持场景输入的已验证 MFG Unlocker 版本。实际效果取决于游戏能否提供深度和运动矢量。")}</p>
        {hosted ? <>
          <p className="footnote">{t("帧生成输入设为 Plugin。重启游戏后按 Insert，在 OptiScaler 菜单中调节倍率。")}</p>
          {vulkan && sceneFeedVendor === "xemfg"
            ? <p className="footnote">{t("XeMFG 生成帧，OptiScaler/streamline 中的组件负责显示。")}</p>
            : sceneFeedVendor === "nvidia" && <p className="footnote">{t("RTX 补件随插件安装到 OptiScaler/streamline。")}</p>}
        </> : <>
        <p className="footnote">{t(sceneFeedVendor === "xemfg"
          ? "AMD 和 Intel 显卡使用 RTXMFG-XeSS 目录中的 Intel 帧生成与低延迟运行库。"
          : sceneFeedVendor === "nvidia"
            ? requireStreamline
              ? "RTX 显卡需要 RTXMFG-Streamline。将从 MFG 原包安装 sl.interposer.dll 和两份许可文件。"
              : "使用游戏自带的 DLSS"
            : "尚未确认支持的显卡型号（需 NVIDIA RTX 20–50、AMD Radeon 或 Intel Arc），请先完成硬件检测。")}</p>
        <div className="setup-field module-field" data-changed={draftMultiplier != null ? "true" : undefined}><span>{t("初始固定倍率（可选）")}</span>
          <Select label={t("初始固定倍率（可选）")} value={draftMultiplier != null ? String(draftMultiplier) : (installed?.multiplier ? String(installed.multiplier) : "")}
            options={[["", t("保持默认 / 游戏内调节")], ...[2,3,4,5,6].map(n=>[String(n),n+"×"])]} onChange={v=>{ if (v) change(Number(v)); else onResetMultiplier?.(); }}/>
        </div>
        <p className="footnote">{t("重启游戏后按 Backspace 打开 MFG Unlocker 菜单，查看场景输入状态。配置保存在 MFG-Unlocker/RTXMFG-Universal.json。")}</p>
        </>}
      </> : <>
      <div className="setup-field module-field" data-changed={draftMultiplier != null ? "true" : undefined}><span>{t("XeMFG 固定倍率")}</span>
        <Select label={t("XeMFG 固定倍率")} value={String(multiplier)}
          options={[2,3,4,5,6].map(n=>[String(n),n+"×"])} onChange={v=>change(Number(v))}/>
        {draftMultiplier != null && (
          <PendingFieldFeedback
            before={savedMode != null ? frameModeLabel(savedMode) : undefined}
            after={frameModeLabel(draftMultiplier)}
            fieldLabel={t("XeMFG 固定倍率")}
            onReset={resetMultiplier}
          />
        )}
      </div>
      {installed && (installed.dynamic || installed.enabled === false) && draftMultiplier == null &&
        <GlassButton size="sm" onClick={()=>change(multiplier)}>{t("切换为固定 {0}×", [multiplier])}</GlassButton>}
      {draftMultiplier != null && <p className="footnote">{t("应用后会启用 XeMFG，并使用所选固定倍率。")}</p>}
      {nativeMode ? <p className="module-note">{t(nativeMode === "auto"
        ? "在游戏设置中切换 DLSS 帧生成，可以启停所选固定倍率的 XeMFG。"
        : "兼容模式通过交换链输出 XeMFG，可在游戏开关无法启用补帧时使用。")}</p> :
        <p className="module-note">{t(vulkan
          ? "Vulkan 下需在游戏中启用原生 DLSS 超分或光线重建。部分游戏在 AMD 显卡上不提供这些选项。"
          : "在游戏中启用受支持的输入。AMD 显卡优先选择 XeSS 或 FSR 3.1 及更新版超分；有些游戏仅向 NVIDIA 显卡开放 DLSS。")}</p>}
      <p className="footnote">{t("关闭游戏自带的 FSR 或 XeFG 帧生成。重启后按 Backspace，在 XeMFG 菜单查看输入和运行状态。独立版需要游戏能加载 version.dll。")}</p>
      </>}
      {controls}
    </div>
    <div className="module-actions"><GlassButton size="sm" className="module-command" disabled={blocked} title={blocked ? blockedReason : undefined} onClick={apply}>{t("预览帧生成设置")}</GlassButton></div>
    </div>
  </section>;
}
