import reno, { type RenoSettings } from "../../../src/shared/renodx-mfg.js";
import { Select } from "../Select";
import { GlassButton } from "../components/GlassControls";
import { Switch } from "../components/GlassFields";
import { frameRouteLabels } from "../gameIdentity";
import { t } from "../i18n";
import type { GameExecutable, GraphicsRouteSettings, GraphicsRouteStatus, Library } from "../types";
import { PendingFieldFeedback } from "./PendingFieldFeedback";
import { FrameSettingsReadout } from "./FrameGenerationPanel";
import { renoEngines, renoInputs, renoPackages, renoSettings } from "./renoSettings";
import "./RenoMfgControls.css";

const languages:Record<string,string> = {
  auto:"自动", "zh-CN":"简体中文", en:"English", ja:"日本語", ko:"한국어", ru:"Русский",
  fr:"Français", es:"Español", "pt-BR":"Português (Brasil)", uk:"Українська",
};
const quality = { dlaa:"DLAA", quality:"质量", balanced:"平衡", performance:"性能", ultra_performance:"超高性能" };
const hdr = ["原生", "界面合成", "自动保护与界面合成", "最终画面回退"];
const sources = ["跟随游戏", "优先本地运行库", "NVIDIA OTA"];
const engineLabel = (value:number) => value ? value+"×" : t("跟随游戏");
const presetLabel = (value:number) => value ? String.fromCharCode(64+value) : t("跟随游戏");
const fps = (value:number, fallback:string) => value ? value+" FPS" : t(fallback);

type Props = {
  values:Partial<GraphicsRouteStatus>;
  installed?:GraphicsRouteStatus;
  draft?:GraphicsRouteSettings;
  target?:GameExecutable;
  library?:Library;
  libraryError:string;
  retry:()=>void;
  browse:()=>void;
  issue?:string;
  blocked:boolean;
  blockedReason?:string;
  change:(patch:GraphicsRouteSettings)=>void;
  apply:()=>void;
};

export function RenoMfgControls({
  values, installed, draft, target, library, libraryError, retry, browse, issue, blocked, blockedReason, change, apply,
}:Props) {
  const raw = renoSettings(values);
  const saved = renoSettings(installed || target?.renoDefaults || {});
  const g = reno.effective(raw,target);
  const plan = reno.plan(raw,target);
  const cuda = g.renoEngine === "cuda";
  const nvidia = g.renoEngine === "dlssg";
  const dynamicSupported = nvidia && target?.apiLabel === "DirectX 12";
  const entries = reno.entriesFor(target);
  const packages = renoPackages(library);
  const recommended = reno.latestVersion;
  const selected = packages.find(p=>p.id === raw.renoPackageId);
  const sceneOptions = !raw.renoPackageId || selected?.version === recommended;
  const sceneFrames = sceneOptions && plan.input === "scene" && g.addFrameGeneration && !cuda;
  const framesOff = sceneFrames && !g.sceneFrameGeneration;
  const legacy = raw.renoPackageId === reno.legacyPack || selected?.version === reno.legacyVersion;
  const dropsOptions = legacy && [saved,raw].some(item=>!item.sceneFrameGeneration || item.sceneForce || !item.sceneJitter);
  const pair = reno.canPair(target);
  const title = t(frameRouteLabels[reno.route]);
  const dependencies = [
    g.milesRuntimePair && t("迈尔斯原生 DLSS-G 与 Streamline"),
    plan.privateFg && "Streamline + DLSS-G",
    plan.privateSr && "DLSS SR",
    plan.intel && "XeFG + XeLL",
    g.neural && "DLSS NR",
  ].filter(Boolean).join(" · ");

  function field<K extends keyof RenoSettings>(key:K, label:string, render:(value:RenoSettings[K])=>string,
    options?:readonly RenoSettings[K][], disabled = false) {
    const changed = draft?.[key] !== undefined && raw[key] !== saved[key];
    const text = t(label);
    const booleanField = typeof g[key] === "boolean";
    return <div key={key} className="setup-field module-field" data-reno={key} data-changed={changed || undefined}>
      {booleanField ? <div className="reno-switch">
        <span>{text}</span>
        <Switch aria-label={text} checked={Boolean(g[key])} disabled={disabled}
          onChange={value => change({[key]:value})}/>
      </div> : <>
        <span>{text}</span>
        <Select label={text} value={String(g[key])} disabled={disabled}
          options={options!.map(value=>[String(value), render(value)])}
          onChange={id=>{
            const value = options!.find(item => String(item) === id);
            if (value !== undefined) change({[key]:value});
          }}/>
      </>}
      {changed && <PendingFieldFeedback fieldLabel={text} before={installed || target?.renoDefaults?.[key] !== undefined ? render(saved[key]) : undefined} after={render(raw[key])}
        onReset={()=>change({[key]:undefined})}/>}
    </div>;
  }

  function choice<K extends keyof typeof reno.choices>(key:K, label:string, render:(value:RenoSettings[K])=>string) {
    return field(key, label, render, reno.choices[key]);
  }
  const toggle = (key:"dynamic"|"addFrameGeneration"|"sceneDlss"|"sceneFrameGeneration"|"sceneForce"|"sceneJitter"|"milesRuntimePair"|"neural"|"perfOverlay", label:string, disabled=false) =>
    field(key,label,value=>t(value ? "开启" : "关闭"),undefined,disabled);

  return <section className="graphics-module frame-generation-panel reno-mfg" data-module="mfg" aria-label={title}>
    <header className="module-heading">
      <div><span className="module-eyebrow">{target?.apiLabel} · {t(plan.input === "scene" && !g.addFrameGeneration ? "场景输入已关闭" : renoInputs[plan.input])}</span><h2>{title}</h2></div>
      <span className="module-badge">{t(!installed ? "尚未部署" : installed.filesPresent && !installed.error
        ? "已部署 · 待运行验证" : "配套文件需检查")}</span>
    </header>
    {issue && <p className="error" role="alert">{t(issue)}</p>}
    {installed?.error && <p className="error" role="alert">{t(installed.error)}</p>}
    {installed && <div className="module-parameters"><FrameSettingsReadout installed={installed}/></div>}
    <div className="module-fields reno-fields">
      {field("renoPackageId","独立版版本",id=>{
        if (!id) return t("使用推荐版本 {0}",[recommended]);
        if (id === reno.legacyPack) return t("保留版本 {0}",[reno.legacyVersion]);
        const pkg = packages.find(p=>p.id===id);
        return pkg ? pkg.version+" · "+pkg.source : t("所选组件已不可用，请重新选择");
      },["",reno.legacyPack,...packages.map(p=>p.id),...(raw.renoPackageId && raw.renoPackageId !== reno.legacyPack && !selected ? [raw.renoPackageId] : [])])}
      {field("entry","加载入口",v=>v === "auto" ? t("自动 · {0}",[entries[0]]) : v,["auto",...entries])}
      {choice("renoEngine","帧生成引擎",v=>renoEngines[v])}
      {!framesOff && (cuda ? choice("xeMultiplier","XeMFG 固定倍率",engineLabel)
        : g.dynamic ? choice("dynamicMax","动态倍率上限",v=>v ? v+"×" : t("跟随驱动"))
        : choice("multiplier","固定倍率",engineLabel))}
      {dynamicSupported && !framesOff && toggle("dynamic","动态倍率")}
      {!framesOff && !cuda && (g.dynamic ? choice("targetFps","目标帧率",v=>fps(v,"跟随刷新率"))
        : choice("fpsCap","输出帧率上限",v=>fps(v,"不限制")))}
    </div>
    {dropsOptions && <p className="footnote" role="status">{t("2.0.0 无法沿用中间帧生成、深度和运动估算或亚像素抖动的自定义设置。回退时仅撤回本程序写入且未经修改的相关值。")}</p>}
    {(reno.steamMiles(target) || g.milesRuntimePair) && <section className="module-advanced">
      <h3>{t("Steam 版迈尔斯")}</h3>
      <div className="module-fields reno-fields">
        {toggle("milesRuntimePair","同步原生 DLSS-G 与 Streamline",!pair && !g.milesRuntimePair)}
      </div>
      {reno.steamMiles(target) && <p className="footnote">{t("推荐使用 d3d12.dll。首次创建核心配置时会启用提前加载，已保存的入口和配置优先。")}</p>}
      <p className="footnote">{t(pair
        ? "仅更新主程序旁的原生配套文件。替换前备份，取消勾选并应用可还原原件。此选项不随预设分享。"
        : "无法核实 Steam 版迈尔斯的原生 DLSS-G 与 Streamline 配套文件。")}</p>
    </section>}
    {g.dynamic && !framesOff && <p className="footnote">{t("需要 DLSS-G 310.9.1 及以上和 Streamline 2.14 及以上。开启垂直同步时目标帧率跟随刷新率。")}</p>}
    {cuda && <p className="footnote">{t("XeMFG CUDA 仅负责补帧，超分辨率由游戏控制。")}</p>}
    {libraryError && <p className="error" role="alert">{libraryError} <GlassButton size="sm" onClick={retry}>{t("重试")}</GlassButton></p>}
    <section className="module-advanced">
      <h3>{t("画面输入与神经渲染")}</h3>
      <div className="module-fields reno-fields">
        {!reno.hasFg(target) && toggle("addFrameGeneration",plan.input === "scene" ? "实验性场景输入" : "添加帧生成（实验性）",
          !!target?.legacyStreamline && !raw.addFrameGeneration)}
        {sceneFrames && toggle("sceneFrameGeneration","生成中间帧")}
        {sceneOptions && g.addFrameGeneration && toggle("sceneForce","自主估算深度和运动")}
        {sceneOptions && plan.privateSr && toggle("sceneJitter","亚像素抖动")}
        {plan.privateFg && plan.input === "scene" && !cuda && toggle("sceneDlss","场景输入 DLSS 超分")}
        {plan.privateSr && choice("dlssMode","DLSS 超分模式",v=>t(quality[v]))}
        {toggle("neural","DLSS 神经渲染")}
        {g.neural && choice("neuralScale","神经渲染分辨率",v=>v+"%")}
      </div>
      {sceneFrames && <p className="footnote">{t("关闭中间帧后可单独使用 DLSS 或 DLAA。文字或细线闪烁时，可尝试关闭亚像素抖动。")}</p>}
      {sceneOptions && g.addFrameGeneration && <p className="footnote">{t("游戏自带 DLSS 但未启用时，可尝试自主估算深度和运动。修改后需重启游戏。")}</p>}
      <p className="footnote">{t(reno.hasFg(target) ? "请在游戏内开启 DLSS 帧生成。"
        : target?.legacyStreamline ? "已有 Streamline 1.x，无法添加帧生成。"
        : plan.input === "scene" ? "未检测到原生 DLSS。开启后将尝试从场景深度和运动矢量生成帧，可能出现重影。"
        : "保留游戏自带的超分输入。没有原生帧生成时可尝试手动添加。")}</p>
      {g.neural && <p className="footnote">{t("神经渲染模型 · {0}",[values.neuralModelId || t("自动")])}</p>}
    </section>
    <section className="module-advanced">
      <h3>{t("运行库与模型预设")}</h3>
      <div className="module-fields reno-fields">
        {!cuda && choice("runtimeSource","运行库来源",v=>t(sources[v]))}
        {!cuda && choice("srPreset","超分辨率预设（SR）",presetLabel)}
        {!cuda && choice("rrPreset","光线重建预设（RR）",presetLabel)}
        {nvidia && choice("fgPreset","帧生成预设（FG）",presetLabel)}
        {choice("hdrMode","HDR 兼容模式",v=>t(hdr[v]))}
        {choice("language","游戏内菜单语言",v=>t(languages[v]))}
        {toggle("perfOverlay","性能监测（Shift + F10）")}
      </div>
    </section>
    <div className="module-options">
      <p className="module-note" data-reno-plan="true">{dependencies
        ? t("按需补齐 · {0}",[dependencies]) : t("无需额外配套运行库")}</p>
      <p className="footnote">{t("现有文件会在预览时核对。重启游戏后按 Ctrl + Home 查看实际运行状态。")}</p>
      <div className="module-actions">
        <GlassButton size="sm" onClick={browse}>{t("管理引擎版本与更新")}</GlassButton>
        <GlassButton size="sm" className="module-command" disabled={blocked} title={blockedReason}
          onClick={apply}>{t("预览帧生成设置")}</GlassButton>
      </div>
    </div>
  </section>;
}
