import { lazy, type ReactNode } from "react";
import sm86Modes from "../../../src/shared/sm86-modes.js";
import type { ComponentRoute } from "../../../src/shared/install-routes.js";
import { t } from "../i18n";
import { Checkbox } from "../components/GlassFields";
import { Select } from "../Select";
import { GlassButton } from "../components/GlassControls";
import pluginConfig from "../../../src/shared/mfg-plugin-settings.js";
import { EngineVersion } from "./EngineVersion";
import { frameModeLabel } from "./PendingSetting";
import { PendingFieldFeedback } from "./PendingFieldFeedback";
import type { GraphicsRouteValues, MfgPluginOptions } from "./gameDrafts";
import type {
  GameExecutable,
  GraphicsRouteSettings,
  GraphicsRouteStatus,
  Library,
  NativeRuntimeKind,
} from "../types";

const RenoMfgControls = lazy(() => import("./RenoMfgControls").then(m => ({ default: m.RenoMfgControls })));
const FrameGenerationPanel = lazy(() => import("./FrameGenerationPanel").then(m => ({ default: m.FrameGenerationPanel })));
const PluginSettingsDetails = lazy(() => import("./PluginSettingsDetails").then(m => ({ default: m.PluginSettingsDetails })));

export const UNAVAILABLE_COMPONENT_CHOICE = "所选组件已不可用，请重新选择";

export function FrameRouteSection({
  frameRoute,
  onRefresh,
  currentGraphics,
  optiFgInputs,
  gameSwitch,
  graphicsValues,
  graphicsDraft,
  engineLibrary,
  engineLibraryError,
  onRetryEngineLibrary,
  onBrowseEngines,
  intelOptions,
  exe,
  requireStreamline,
  showIntel,
  sceneFeedVendor,
  pluginOptions,
  graphicsIssue,
  graphicsBlocked,
  graphicsBlockedReason,
  vulkan,
  patchGraphics,
  onApply,
}: {
  frameRoute: "xemfg" | "xemfg-optiscaler" | "optifg" | "mfg-scene-feed" | "mfg-renodx-standalone";
  currentGraphics?: GraphicsRouteStatus;
  optiFgInputs?: string[];
  onRefresh?: () => void;
  gameSwitch: boolean;
  graphicsValues: GraphicsRouteValues;
  graphicsDraft?: GraphicsRouteSettings;
  engineLibrary?: Library;
  engineLibraryError: string;
  onRetryEngineLibrary: () => void;
  onBrowseEngines: () => void;
  intelOptions: string[][];
  exe?: GameExecutable;
  requireStreamline: boolean;
  showIntel?: boolean;
  sceneFeedVendor?: "nvidia" | "xemfg" | null;
  pluginOptions?: MfgPluginOptions;
  graphicsIssue?: string;
  graphicsBlocked: boolean;
  graphicsBlockedReason?: string;
  vulkan: boolean;
  patchGraphics: (patch: GraphicsRouteSettings) => void;
  onApply: () => void;
}) {
  if (frameRoute === "mfg-renodx-standalone") return <RenoMfgControls
    values={graphicsValues} installed={currentGraphics} draft={graphicsDraft} target={exe}
    library={engineLibrary} libraryError={engineLibraryError} retry={onRetryEngineLibrary} browse={onBrowseEngines}
    issue={graphicsIssue} blocked={graphicsBlocked} blockedReason={graphicsBlockedReason}
    change={patchGraphics} apply={onApply} />;
  const displayIntel = showIntel ?? frameRoute === "xemfg";
  const isSceneFeed = frameRoute === "mfg-scene-feed";
  const hosted = isSceneFeed && !!graphicsValues.useOptiScaler;
  const plugin = frameRoute === "xemfg-optiscaler" || hosted;
  const hostVersion = (currentGraphics?.hostVersion || exe?.xeMfgHostVersion)?.replace(/^mfgunlocker-v/,"");
  return (
    <FrameGenerationPanel
      installed={currentGraphics}
      route={frameRoute}
      optiFgInputs={optiFgInputs}
      nativeMode={gameSwitch ? graphicsValues.xeMode || "auto" : undefined}
      sceneFeedVendor={sceneFeedVendor}
      hosted={hosted}
      requireStreamline={requireStreamline}
      controls={
        <>
          {plugin && pluginConfig.supports(currentGraphics?.providerVersion) && <>
            {currentGraphics?.pluginSettings && <PluginSettingsDetails values={currentGraphics.pluginSettings}
              input={currentGraphics.pluginInput} entry={currentGraphics.hostEntry} title="已读取的游戏内设置"/>}
            <div className="inline-actions">
              <GlassButton size="sm" onClick={onRefresh}>{t("重新读取")}</GlassButton>
              <small>{t("在游戏内保存并退出后，可重新读取设置。")}</small>
            </div>
          </>}
          {plugin && graphicsDraft?.pluginSettings && <PluginSettingsDetails
            values={{...currentGraphics?.pluginSettings,...graphicsDraft.pluginSettings}}
            input={hosted ? "MFGUnlocker" : "Upscaler"} entry={graphicsDraft.hostEntry || currentGraphics?.hostEntry}
            title="待应用的插件设置"/>}
          {plugin && graphicsDraft?.hostEntry && <div className="inline-actions">
            <span>{t("预设入口")} · {graphicsDraft.hostEntry}</span>
            <GlassButton size="sm" onClick={()=>patchGraphics({hostEntry:undefined})}>{t("使用本机默认入口")}</GlassButton>
          </div>}
          {isSceneFeed && (
            <label className="setup-field">
              <span>
                <Checkbox
                  checked={hosted}
                  disabled={!!currentGraphics || !!exe?.sceneFeedHost}
                  onChange={useOptiScaler => patchGraphics({ useOptiScaler })}
                />{" "}
                {t("使用 OptiScaler 插件模式")}
              </span>
              {currentGraphics && <small>{t("切换加载方式前，请先卸载并恢复当前安装。")}</small>}
            </label>
          )}
          {frameRoute !== "optifg" && (
            <EngineVersion
              component="mfg-universal"
              xeMfg={!isSceneFeed}
              sceneFeed={isSceneFeed}
              requireStreamline={requireStreamline}
              vulkan={vulkan}
              pairedHost={plugin}
              library={engineLibrary}
              current={
                currentGraphics?.providerVersion
                  ? { version: currentGraphics.providerVersion, packageId: currentGraphics.mfgPackageId }
                  : undefined
              }
              value={graphicsDraft?.mfgPackageId}
              onChange={mfgPackageId => patchGraphics({ mfgPackageId })}
              onBrowse={onBrowseEngines}
              error={engineLibraryError}
              onRetry={onRetryEngineLibrary}
            />
          )}
          {displayIntel && (
            <div className="setup-field">
              <span>{t("Intel XeSS 帧生成与 XeLL")}</span>
              <Select
                label={t("Intel XeSS 帧生成与 XeLL")}
                value={graphicsValues.intelPackageId || ""}
                options={intelOptions}
                onChange={value => patchGraphics({ intelPackageId: value })}
              />
            </div>
          )}
          {gameSwitch ? (
            <div className="setup-field">
              <span>{t("XeMFG 接入方式")}</span>
              <Select
                label={t("XeMFG 接入方式")}
                value={graphicsValues.xeMode || "auto"}
                options={[
                  ["auto", t("自动 · 使用游戏内帧生成开关")],
                  ["compatibility", t("兼容模式 · 交换链")],
                ]}
                onChange={value => patchGraphics({ xeMode: value as "auto" | "compatibility" })}
              />
            </div>
          ) : plugin && currentGraphics?.upgradeHost ? (
            <p className="footnote">{t("配套宿主由 NeuralFrame 管理，切换引擎时会同步换版。")}</p>
          ) : plugin && !exe?.xeMfgOptiHost ? (
            <p className="footnote">{t("将自动安装所选版本的配套宿主和运行库，使用 {0} 加载。", [graphicsDraft?.hostEntry || (vulkan ? "winmm.dll" : "dxgi.dll")])}</p>
          ) : plugin ? (
            <label className="setup-field">
              <span>
                <Checkbox
                  checked={!!graphicsValues.upgradeHost}
                  onChange={upgradeHost => patchGraphics({ upgradeHost })}
                />{" "}
                {t("同步更新已识别的 OptiScaler 宿主")}
              </span>
              <small>{hostVersion && t("现有宿主 {0}。", [hostVersion])}{t("原宿主随部署备份，还原时恢复。")}</small>
            </label>
          ) : undefined}
          {plugin && pluginOptions?.unsupportedVersion && currentGraphics?.supplementFg && (
            <p className="footnote">{t("此版本不支持补件，应用后仅移除 NeuralFrame 安装的补件。")}</p>
          )}
          {plugin && pluginOptions?.bilingual && (
            <label className="setup-field" data-changed={graphicsDraft?.bilingualHost !== undefined || undefined}>
              <span>
                <Checkbox
                  checked={!!(graphicsValues.bilingualHost ?? exe?.xeMfgBilingualHost)}
                  disabled={!pluginOptions.managed}
                  onChange={bilingualHost => patchGraphics({ bilingualHost })}
                />{" "}
                {t("使用 RTXManager 双语宿主")}
              </span>
              <small>{pluginOptions.managed
                ? t("默认使用作者原版。双语版按 Insert 打开中英文菜单，保留已有语言设置。")
                : t("要更换宿主，请先勾选同步更新已识别的宿主。")}</small>
            </label>
          )}
          {plugin && pluginOptions && !pluginOptions.bilingual && currentGraphics?.bilingualHost && (
            <p className="footnote">{t("所选版本没有双语宿主，将恢复对应的作者原版。")}</p>
          )}
          {plugin && pluginOptions?.supplement === "native" && (
            <p className="footnote">{t("已识别游戏自带的帧生成输入，无需另装 MFG 补件。")}</p>
          )}
          {plugin && pluginOptions && (pluginOptions.supplement === "fg" || pluginOptions.supplement === "fg-sr" ||
            (currentGraphics?.supplementFg && !pluginOptions.supplement && !pluginOptions.unsupportedVersion)) && (
            <label className="setup-field" data-changed={graphicsDraft?.supplementFg !== undefined || undefined}>
              <span>
                <Checkbox
                  checked={!!graphicsValues.supplementFg && (pluginOptions.managed || !!currentGraphics?.supplementFg)}
                  disabled={!pluginOptions.managed && !currentGraphics?.supplementFg}
                  onChange={supplementFg => patchGraphics({ supplementFg })}
                />{" "}
                {t("启用 MFG 帧生成补件")}
              </span>
              <small>{!pluginOptions.supplement
                ? t("暂时无法确认 RTX 支持，请重新检测显卡或关闭补件。")
                : currentGraphics?.supplementManual
                ? t("复用手动安装的补件，关闭或卸载时保留原文件。")
                : !pluginOptions.managed && !currentGraphics?.supplementFg
                  ? t("仅使用配套宿主时可安装 MFG 补件。")
                  : pluginOptions.supplement === "fg"
                    ? t("复用游戏自带的 DLSS 超分，只补齐帧生成运行库。")
                    : t("在插件独立目录补齐帧生成和 DLSS 超分运行库。")}</small>
            </label>
          )}
        </>
      }
      draftMultiplier={graphicsDraft?.multiplier}
      issue={graphicsIssue}
      blocked={graphicsBlocked}
      blockedReason={graphicsBlockedReason}
      vulkan={vulkan}
      onResetMultiplier={() => patchGraphics({ multiplier: undefined })}
      change={multiplier => patchGraphics({ multiplier })}
      apply={onApply}
    />
  );
}

export type AlternativeRouteProps = {
  graphicsRoute: ComponentRoute;
  statusOk: boolean;
  exe?: GameExecutable;
  currentGraphics?: GraphicsRouteStatus;
  graphicsValues: GraphicsRouteValues;
  graphicsDraft?: GraphicsRouteSettings;
  graphicsIssue?: string;
  graphicsBlocked: boolean;
  graphicsBlockedReason?: string;
  anrNeuralIssue: string | null;
  sm86Builds: Library["runtimePacks"];
  missingBuild: boolean;
  milesR3: boolean;
  silverPalaceRisk: boolean;
  nativeKinds: NativeRuntimeKind[];
  selectedKinds: NativeRuntimeKind[];
  patchGraphics: (patch: GraphicsRouteSettings) => void;
};

const switchLabel = (value: string) => t(value === "true" ? "开启" : "关闭");

function GraphicsFieldFeedback({
  fieldKey,
  label,
  graphicsDraft,
  currentGraphics,
  format = String,
  resetDisabled = false,
  onReset,
}: {
  fieldKey: keyof GraphicsRouteSettings;
  label: string;
  graphicsDraft?: GraphicsRouteSettings;
  currentGraphics?: GraphicsRouteStatus;
  format?: (value: string) => string;
  resetDisabled?: boolean;
  onReset: () => void;
}) {
  const value = graphicsDraft?.[fieldKey];
  if (value == null) return null;
  const saved = currentGraphics?.filesPresent && !currentGraphics.error ? currentGraphics[fieldKey] : undefined;
  return (
    <PendingFieldFeedback
      fieldLabel={t(label)}
      before={saved == null ? undefined : format(String(saved))}
      after={format(String(value))}
      resetDisabled={resetDisabled}
      onReset={onReset}
    />
  );
}

function AlternativeRouteControls({
  graphicsRoute,
  currentGraphics,
  graphicsValues,
  graphicsDraft,
  graphicsIssue,
  anrNeuralIssue,
  sm86Builds,
  missingBuild,
  milesR3,
  patchGraphics,
}: Omit<AlternativeRouteProps, "statusOk" | "exe" | "graphicsBlocked" | "graphicsBlockedReason" | "silverPalaceRisk" | "nativeKinds" | "selectedKinds">) {
  const qualityKey = graphicsValues.engine === "XeSS" ? "xessQuality" : "dlssQuality";
  return (
    <>
      {currentGraphics && (!currentGraphics.filesPresent || currentGraphics.error) && (
        <p className="error" role="alert">{t(currentGraphics.error || "配套文件尚不完整")}</p>
      )}
      {graphicsIssue && <p className="error" role="alert">{t(graphicsIssue)}</p>}
      {anrNeuralIssue && <p>{t(anrNeuralIssue)}</p>}
      <div className={graphicsRoute.startsWith("sm86") ? "setup-fields sm86-fields" : "setup-fields"}>
        {graphicsRoute.startsWith("sm86") && (
          <div className="setup-field">
            <span>{t("sm86 组件版本")}</span>
            <Select
              label={t("sm86 组件版本")}
              value={graphicsValues.buildId || graphicsRoute}
              options={[
                ...sm86Builds.map(p => [p.id, t(p.name)]),
                ...(missingBuild ? [[graphicsValues.buildId!, t(UNAVAILABLE_COMPONENT_CHOICE)]] : []),
              ]}
              onChange={buildId =>
                patchGraphics({
                  buildId,
                  ...(graphicsValues.srMode && !sm86Modes.srModes(graphicsRoute, buildId).includes(graphicsValues.srMode) && { srMode: "Off" }),
                })
              }
            />
          </div>
        )}
        {graphicsRoute.startsWith("sm86") && (
          <div className="setup-field">
            <span>{t("超分模式")}</span>
            <Select
              label={t("超分模式")}
              value={graphicsValues.srMode || "Off"}
              options={sm86Modes.srModes(graphicsRoute, graphicsValues.buildId).map(mode => [mode, mode === "Off" ? t("关闭") : mode])}
              onChange={srMode => patchGraphics({ srMode })}
            />
            <GraphicsFieldFeedback
              fieldKey="srMode"
              label="超分模式"
              graphicsDraft={graphicsDraft}
              currentGraphics={currentGraphics}
              format={v => (v === "Off" ? t("关闭") : v)}
              resetDisabled={!!currentGraphics?.srMode && !sm86Modes.srModes(graphicsRoute, graphicsValues.buildId).includes(currentGraphics.srMode)}
              onReset={() => patchGraphics({ srMode: undefined })}
            />
          </div>
        )}
        {graphicsRoute.startsWith("sm86") && sm86Modes.supportsQuality(graphicsRoute, graphicsValues.buildId) && (
          <>
            <div className="setup-field">
              <span>{t("帧生成质量")}</span>
              <Select
                label={t("帧生成质量")}
                value={graphicsValues[qualityKey] || "Quality"}
                options={[["Quality", t("质量")], ["Performance", t("性能")]]}
                onChange={value => patchGraphics({ [qualityKey]: value })}
              />
              <GraphicsFieldFeedback
                fieldKey={qualityKey}
                label="帧生成质量"
                graphicsDraft={graphicsDraft}
                currentGraphics={currentGraphics}
                format={v => t(v === "Quality" ? "质量" : "性能")}
                onReset={() => patchGraphics({ [qualityKey]: undefined })}
              />
            </div>
            <div className="setup-field">
              <span>{t("光线重建模式")}</span>
              <Select
                label={t("光线重建模式")}
                value={graphicsValues.rrMode || "Off"}
                options={[["Off", t("关闭")], ["Mixed", t("混合精度")], ["Performance", t("性能")]]}
                onChange={value => patchGraphics({ rrMode: value as GraphicsRouteSettings["rrMode"] })}
              />
              <GraphicsFieldFeedback
                fieldKey="rrMode"
                label="光线重建模式"
                graphicsDraft={graphicsDraft}
                currentGraphics={currentGraphics}
                format={v => t(v === "Off" ? "关闭" : v === "Mixed" ? "混合精度" : "性能")}
                onReset={() => patchGraphics({ rrMode: undefined })}
              />
              <small>{t("RR 加速需 RTX 20/30 系列和 R580+ 驱动。")}</small>
            </div>
          </>
        )}
        {graphicsRoute.startsWith("sm86") && (
          <div className="setup-field">
            <span>{t("补帧算法")}</span>
            <Select
              label={t("补帧算法")}
              value={graphicsValues.engine || "DLSS"}
              options={[["DLSS", "DLSS"], ["XeSS", "XeSS"]]}
              onChange={value =>
                patchGraphics({
                  engine: value as "DLSS" | "XeSS",
                  ...(value === "XeSS" && (graphicsValues.multiplier || 4) > 4 ? { multiplier: 4 } : {}),
                })
              }
            />
            <GraphicsFieldFeedback
              fieldKey="engine"
              label="补帧算法"
              graphicsDraft={graphicsDraft}
              currentGraphics={currentGraphics}
              resetDisabled={currentGraphics?.engine === "XeSS" && (graphicsValues.multiplier ?? 4) > 4}
              onReset={() => patchGraphics({ engine: undefined })}
            />
          </div>
        )}
        <div className="setup-field">
          <span>{t("倍率上限")}</span>
          <Select
            label={t("倍率上限")}
            value={String(graphicsValues.multiplier || (graphicsRoute.startsWith("anr") ? 6 : 4))}
            options={[
              ...(milesR3 ? [1] : []),
              2,
              3,
              4,
              ...(graphicsRoute.startsWith("anr") || (graphicsRoute.startsWith("sm86") && graphicsValues.engine !== "XeSS") ? [5, 6] : []),
            ].map(n => [String(n), n === 1 ? t("跟随驱动默认") : `${n}×`])}
            onChange={value => patchGraphics({ multiplier: Number(value) })}
          />
          {graphicsDraft?.multiplier != null && (
            <PendingFieldFeedback
              fieldLabel={t("倍率上限")}
              before={
                currentGraphics?.driverDefault
                  ? frameModeLabel(1)
                  : currentGraphics?.multiplier != null
                    ? frameModeLabel(currentGraphics.multiplier)
                    : undefined
              }
              after={frameModeLabel(graphicsDraft.multiplier)}
              onReset={() => patchGraphics({ multiplier: undefined })}
              resetDisabled={graphicsValues.engine === "XeSS" && (currentGraphics?.multiplier ?? 4) > 4}
            />
          )}
        </div>
        {graphicsRoute.startsWith("anr") && (
          <div className="setup-field">
            <span>{t("切镜保护")}</span>
            <Select
              label={t("切镜保护")}
              value={String(graphicsValues.sceneCut ?? true)}
              options={[["true", t("开启")], ["false", t("关闭")]]}
              onChange={value => patchGraphics({ sceneCut: value === "true" })}
            />
            <GraphicsFieldFeedback
              fieldKey="sceneCut"
              label="切镜保护"
              graphicsDraft={graphicsDraft}
              currentGraphics={currentGraphics}
              format={switchLabel}
              onReset={() => patchGraphics({ sceneCut: undefined })}
            />
          </div>
        )}
      </div>
    </>
  );
}

function AlternativeRouteDetails({
  graphicsRoute,
  silverPalaceRisk,
  milesR3,
  nativeKinds,
  selectedKinds,
  patchGraphics,
}: Pick<AlternativeRouteProps, "graphicsRoute" | "silverPalaceRisk" | "milesR3" | "nativeKinds" | "selectedKinds" | "patchGraphics">) {
  return (
    <>
      <p>
        {graphicsRoute.startsWith("anr")
          ? t("在游戏中启用 DLSS 帧生成。Insert 可打开 OptiScaler 菜单。")
          : t("在游戏中启用 DLSS 帧生成，重启后读取配置。")}
      </p>
      <p>
        {t(
          graphicsRoute.startsWith("anr")
            ? "显卡范围：RTX 20 及更新、GTX 16、Radeon RX 5000 及更新、Steam Deck、Intel Arc A/B。"
            : "显卡范围：GeForce RTX 20、30、40、50 系列。",
        )}
      </p>
      {silverPalaceRisk && (
        <div className="sm86-compatibility" role="status">
          <p>{t(sm86Modes.silverPalaceNotice)}</p>
          <GlassButton size="sm" onClick={() => patchGraphics({ engine: "DLSS" })}>
            {t("切回 DLSS 补帧")}
          </GlassButton>
        </div>
      )}
      {milesR3 && (
        <p className="footnote">{t("倍率会同步到 NVIDIA 的《迈尔斯》游戏配置。选择驱动默认或还原部署可恢复原设置。")}</p>
      )}
      {graphicsRoute.startsWith("sm86") && (
        <fieldset className="sm86-runtimes">
          <legend>{t("更新游戏现有运行库")}</legend>
          {(["sr", "rr", "fg", "streamline"] as NativeRuntimeKind[]).map(kind => {
            const selected = selectedKinds.includes(kind);
            const available = nativeKinds.includes(kind);
            const labels = {
              sr: "DLSS 超分辨率",
              rr: "DLSS 光线重建",
              fg: "DLSS 帧生成",
              streamline: "Streamline 插件",
            };
            return (
              <label key={kind}>
                <Checkbox
                  checked={selected}
                  disabled={!available && !selected}
                  onChange={checked =>
                    patchGraphics({
                      nativeRuntimes: checked ? [...selectedKinds, kind] : selectedKinds.filter(k => k !== kind),
                    })
                  }
                />
                <span>{t(labels[kind])}</span>
                {!available && <small>{t("未检测到")}</small>}
              </label>
            );
          })}
          <p className="footnote">{t("仅更新当前程序已识别的文件。取消勾选并应用可单独还原这一组。")}</p>
        </fieldset>
      )}
    </>
  );
}

export function buildAlternativeRouteView(props: AlternativeRouteProps): {
  supportedModes: string;
  blocked: boolean;
  blockedReason?: string;
  neuralControl: ReactNode;
  controls: ReactNode;
  details: ReactNode;
} {
  const {
    graphicsRoute,
    statusOk,
    exe,
    currentGraphics,
    graphicsValues,
    graphicsDraft,
    graphicsIssue,
    graphicsBlocked,
    graphicsBlockedReason,
    anrNeuralIssue,
    sm86Builds,
    missingBuild,
    milesR3,
    silverPalaceRisk,
    nativeKinds,
    selectedKinds,
    patchGraphics,
  } = props;
  return {
    supportedModes: graphicsRoute.startsWith("anr")
      ? t("2×–6× · 实验性")
      : graphicsValues.engine === "XeSS"
        ? "XeSS · 2×–4×"
        : "DLSS · 2×–6×",
    blocked: graphicsBlocked,
    blockedReason: graphicsBlockedReason,
    neuralControl: graphicsRoute === "anr" && (exe?.hasNativeDlss || graphicsValues.neural) && (
      <div className="setup-field">
        <span>{t("同时启用 DLSS 神经渲染")}</span>
        <Select
          label={t("同时启用 DLSS 神经渲染")}
          value={String(graphicsValues.neural ?? false)}
          disabled={!statusOk || !!(anrNeuralIssue && !graphicsValues.neural)}
          options={[["true", t("开启")], ["false", t("关闭")]]}
          onChange={value => patchGraphics({ neural: value === "true" })}
        />
        <GraphicsFieldFeedback
          fieldKey="neural"
          label="同时启用 DLSS 神经渲染"
          graphicsDraft={graphicsDraft}
          currentGraphics={currentGraphics}
          format={switchLabel}
          resetDisabled={!!anrNeuralIssue && !!currentGraphics?.neural}
          onReset={() => patchGraphics({ neural: undefined })}
        />
      </div>
    ),
    controls: (
      <AlternativeRouteControls
        graphicsRoute={graphicsRoute}
        currentGraphics={currentGraphics}
        graphicsValues={graphicsValues}
        graphicsDraft={graphicsDraft}
        graphicsIssue={graphicsIssue}
        anrNeuralIssue={anrNeuralIssue}
        sm86Builds={sm86Builds}
        missingBuild={missingBuild}
        milesR3={milesR3}
        patchGraphics={patchGraphics}
      />
    ),
    details: (
      <AlternativeRouteDetails
        graphicsRoute={graphicsRoute}
        silverPalaceRisk={silverPalaceRisk}
        milesR3={milesR3}
        nativeKinds={nativeKinds}
        selectedKinds={selectedKinds}
        patchGraphics={patchGraphics}
      />
    ),
  };
}
