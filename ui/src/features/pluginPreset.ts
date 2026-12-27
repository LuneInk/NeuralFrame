import plugin from "../../../src/shared/mfg-plugin-settings.js";
import type {PluginSettings} from "../../../src/shared/mfg-plugin-settings.js";
import type {GraphicsRouteSettings,GraphicsRouteStatus} from "../types.ts";

export type PluginSource = {installed:GraphicsRouteStatus; draft?:GraphicsRouteSettings};

export function pluginPreset(installed:GraphicsRouteStatus | undefined, draft:GraphicsRouteSettings | undefined, scene:boolean) {
  const current = installed?.filesPresent && !installed.error ? installed : undefined;
  const mfgPackageId = draft?.mfgPackageId ?? current?.mfgPackageId;
  const supplementFg = draft?.supplementFg ?? current?.supplementFg;
  const hostEntry = current?.hostEntry ?? draft?.hostEntry;
  const values = {...current?.pluginSettings,...draft?.pluginSettings};
  const input = current?.pluginInput ?? (scene ? "MFGUnlocker" : "Upscaler");
  // A new installation can start from an already validated, imported preset.
  // Only an installed engine has authoritative on-disk defaults.
  const portable = current?.pluginSettings
    ? plugin.capture(values,scene ? input : "Upscaler",current.providerVersion)
    : plugin.parse(draft?.pluginSettings,{capture:true,scene});
  return {
    ...(mfgPackageId !== undefined && {mfgPackageId}),
    ...(scene && {useOptiScaler:true}),
    ...(supplementFg !== undefined && {supplementFg}),
    ...(hostEntry && plugin.entries.includes(hostEntry) && {hostEntry}),
    ...(Object.keys(portable).length && {pluginSettings:portable}),
  };
}

export function pluginDescription(values:PluginSettings, tr:(source:string)=>string) {
  const {disabled,dynamic,count,target} = plugin.summary(values);
  const output = values.output === "custom" ? tr("自定义") : values.output === "auto" ? tr("自动") : values.output;
  const provider = values.output === "DLSSG" && values.provider && values.provider !== "auto"
    ? values.provider === "custom" ? tr("自定义") : values.provider : undefined;
  const ratio = disabled ? tr("关闭") : dynamic ? tr("动态倍率") : count ? count + "×" : undefined;
  const limit = values.limit && !["auto","custom","0"].includes(values.limit) ? tr("帧率上限") + " " + values.limit : undefined;
  return [output,provider,ratio,target && target+" FPS",limit].filter(Boolean).join(" · ") || tr("自动");
}
