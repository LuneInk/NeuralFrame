export type PluginField = "enabled" | "output" | "provider" | "dlssCount" | "xeCount" | "xeDynamic" |
  "xeTarget" | "xeRounding" | "xeAllow1x" | "xeTargetAsCap" | "dlssOverrideDynamic" |
  "dlssDynamic" | "dlssTarget" | "reflexMarkers" | "dlssOverride" | "xeOverride" | "limit" |
  "sceneEnabled" | "sceneDlss" | "sceneMode" | "sceneJitter";
export type PluginSettings = Partial<Record<PluginField, string>>;
export const entries: readonly string[];
export const specs: Readonly<Record<PluginField, {section:string;key:string;values:readonly string[];min?:number}>>;
export function isScene(key:PluginField):boolean;
export function supports(version?:string):boolean;
export function supportsScene(version?:string):boolean;
export function normalize(key:PluginField,raw:unknown):string|null;
export function visible(key:PluginField,values:PluginSettings,input?:string):boolean;
export function parse(value:unknown, options?:{capture?:boolean;scene?:boolean;version?:string}):PluginSettings;
export function capture(values:PluginSettings,input?:string,version?:string):PluginSettings;
export function summary(values:PluginSettings):{disabled:boolean;dynamic:boolean;count:number|null;target:string|null};
