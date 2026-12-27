import plugin, {type PluginField,type PluginSettings} from "../../../src/shared/mfg-plugin-settings.js";
import {t} from "../i18n";
import {pluginDescription} from "./pluginPreset";

const titles:Record<PluginField,string> = {
  enabled:"帧生成",output:"帧生成输出",provider:"DLSSG 提供程序",
  xeCount:"XeFG 倍率",dlssCount:"DLSSG 倍率",xeDynamic:"XeFG 动态倍率",
  xeTarget:"XeFG 目标帧率",xeRounding:"动态倍率取整",xeAllow1x:"允许 1×",
  xeTargetAsCap:"使用目标帧率作为上限",dlssOverrideDynamic:"覆盖 DLSSG 动态倍率",
  dlssDynamic:"DLSSG 动态倍率",dlssTarget:"DLSSG 目标帧率",reflexMarkers:"使用游戏的 Reflex 标记",
  dlssOverride:"覆盖 DLSSG 倍率",xeOverride:"覆盖 XeFG 倍率",limit:"帧率上限",
  sceneEnabled:"启用场景输入",sceneDlss:"场景输入超分辨率",sceneMode:"场景输入画质",sceneJitter:"场景输入抖动采样",
};
function display(key:PluginField, value:string) {
  if (value === "auto" || value === "custom") return t(value === "auto" ? "自动" : "自定义");
  if (key === "xeCount" || key === "dlssCount" || key === "dlssOverride" || key === "xeOverride")
    return value === "0" ? t("关闭") : (Number(value)+1)+"×";
  if (key === "limit" || key === "xeTarget" || key === "dlssTarget") return value+" FPS";
  if (key === "xeRounding") return t(["不超过目标","接近目标","不低于目标"][Number(value)] || "自动");
  if (key === "sceneMode") return t(({dlaa:"DLAA",quality:"质量",balanced:"平衡",performance:"性能",
    ultra_performance:"极致性能"} as Record<string,string>)[value] || "自动");
  if (["true","false","0","1"].includes(value)) return t(value === "true" || value === "1" ? "开启" : "关闭");
  return value;
}

export function PluginSettingsDetails({values,input,entry,title}:{
  values:PluginSettings; input?:string; entry?:string; title:string;
}) {
  const keys = (Object.keys(titles) as PluginField[]).filter(key =>
    values[key] !== undefined && (input === undefined || plugin.visible(key,values,input)));
  return <details className="setup-field">
    <summary>{t(title)} · {pluginDescription(values,t)}</summary>
    <dl className="module-facts">
      {entry && <div><dt>{t("加载入口")}</dt><dd>{entry}</dd></div>}
      {input && <div><dt>{t("帧生成输入")}</dt><dd>{input === "custom" ? t("自定义") : input}</dd></div>}
      {keys.map(key=><div key={key}><dt>{t(titles[key])}</dt><dd>{display(key,values[key]!)}</dd></div>)}
    </dl>
  </details>;
}
