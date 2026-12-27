import type {RouteTarget} from "./install-routes";
export const route: "mfg-renodx-standalone";
export const legacyPack: "mfg-renodx-standalone-200";
export const latestVersion: "2.1.1";
export const legacyVersion: "2.0.0";
export type RenoSettings = {
  entry:string; renoEngine:"dlssg"|"xmx"|"cuda"; multiplier:number; xeMultiplier:number;
  dynamic:boolean; dynamicMax:number; targetFps:number; fpsCap:number;
  addFrameGeneration:boolean; sceneDlss:boolean; dlssMode:"dlaa"|"quality"|"balanced"|"performance"|"ultra_performance";
  sceneFrameGeneration:boolean; sceneForce:boolean; sceneJitter:boolean; milesRuntimePair:boolean;
  neural:boolean; neuralScale:number; runtimeSource:number; srPreset:number; rrPreset:number;
  fgPreset:number; hdrMode:number; perfOverlay:boolean; language:string; renoPackageId:string;
};
export type RenoTarget = (Partial<RouteTarget> & {milesPairAvailable?:boolean}) | null;
export function steamMiles(target?:RenoTarget):boolean;
export function canPair(target?:RenoTarget):boolean;
export const defaults: Readonly<RenoSettings>;
export const choices: { readonly [K in Exclude<keyof RenoSettings,"renoPackageId">]: readonly RenoSettings[K][] };
export function entriesFor(target?:RenoTarget):string[];
export function hasFg(target?:RenoTarget):boolean;
export function canAddDlss(target?:RenoTarget):boolean;
export function parse(value:unknown):Partial<RenoSettings>;
export function effective(value:Partial<RenoSettings>,target?:RenoTarget):RenoSettings;
export function plan(value:Partial<RenoSettings>,target?:RenoTarget):{
  input:"native"|"streamline"|"dlss"|"scene"; privateFg:boolean; privateSr:boolean; intel:boolean; entry:string;
};
