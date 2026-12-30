<p align="center">
  <img src="assets/neuralframe/mark-ui.png" width="72" height="72" alt="">
</p>
<h1 align="center">NeuralFrame</h1>

<p align="center">
  <strong>为每款 Windows 游戏单独管理超分辨率、神经渲染与帧生成</strong><br>
  Manage upscaling, neural rendering and frame generation per game on Windows.
</p>

<p align="center">
  <a href="https://github.com/LuneInk/NeuralFrame/releases/latest"><img src="https://img.shields.io/github/v/release/LuneInk/NeuralFrame?label=stable&amp;color=1677bd" alt="最新正式版"></a>
  <img src="https://img.shields.io/badge/Windows-x64-1667a6" alt="Windows x64">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-27815c" alt="MIT 许可"></a>
  <img src="https://img.shields.io/badge/UI-%E4%B8%AD%E6%96%87%20%2F%20English-52637b" alt="简体中文与英文界面">
</p>

<p align="center">
  <strong>简体中文</strong> · <a href="README.en.md">English</a>　|　<a href="docs/README.md">使用手册</a> · <a href="docs/development.md">开发与构建</a> · <a href="https://github.com/LuneInk/NeuralFrame/releases">全部版本</a>
</p>

<p align="center">
  <a href="https://github.com/LuneInk/NeuralFrame/releases/download/v1.0.0/NeuralFrame-1.0.0-Native-Setup-x64.exe"><strong>下载安装版</strong></a>　·　<a href="https://github.com/LuneInk/NeuralFrame/releases/download/v1.0.0/NeuralFrame-1.0.0-Native-Portable-x64.exe"><strong>下载便携版</strong></a>　·　<a href="https://github.com/LuneInk/NeuralFrame/releases/download/v1.0.0/NeuralFrame-1.0.0-Native-x64.zip">解压版 ZIP</a>　·　<a href="https://github.com/LuneInk/NeuralFrame/releases/download/v1.0.0/SHA256SUMS.txt">SHA-256 校验清单</a>
</p>

**[1.0.0 正式版](https://github.com/LuneInk/NeuralFrame/releases/tag/v1.0.0)** 将 Windows 后端迁至 Rust 和 Tauri 2，沿用 React 界面与 C++ F8 插件。请使用装有 WebView2 Runtime 的 Windows 10 / 11 x64。

> [!IMPORTANT]
> **从 0.x 切换时请手动下载。** 退出游戏，用旧版还原已部署的游戏、移除独立 F8，再从托盘退出旧版。新版使用独立的 `%APPDATA%\NeuralFrame-Native`，不会自动导入旧版配置、历史或凭据。启动后请重新扫描游戏。[切换步骤](docs/native-windows.md#运行与版本切换)

使用 **RTX 20–50、Radeon 或 Intel Arc** 时，NeuralFrame 会根据显卡和游戏的图形接口推荐方案。你可以让一款游戏跟随最新兼容版本，另一款固定在已验证的组合。应用前预览文件变更，运行后核对补帧效果，需要时再从备份恢复。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/game-dark.png">
  <img src="docs/screenshots/game-light.png" width="100%" alt="NeuralFrame 0.2.0 游戏页，按目标程序和渲染 API 比较原生 DLSS、Feeder、OptiScaler 与帧生成方案">
</picture>

上图为 0.2.0 的游戏页示例。液态玻璃和封面背景实验保留在独立的 [0.2.1-beta.1 测试版](https://github.com/LuneInk/NeuralFrame/releases/tag/v0.2.1-beta.1)。

## 我的显卡可以用什么？

| 显卡 | 先看游戏提供的输入 | 可尝试的方案 |
| --- | --- | --- |
| **GeForce RTX 50** | 游戏支持原生 DLSS 帧生成 | 优先使用原生多帧生成。需要调整神经渲染时再核对模型与显存。 |
| **GeForce RTX 40** | 原生 DLSS 超分或帧生成 | 优先考虑原生 DLSS。可按需选择 RenoDX、OptiScaler 或社区多帧生成插件。 |
| **GeForce RTX 20 / 30** | DLSS 超分、光线重建或可用的宿主输入 | 查看 OptiScaler、sm86、ANR FG 或 XeMFG 的适配要求。 |
| **Radeon / Intel Arc** | 可读取的 XeSS、FSR 等输入，或已有兼容宿主 | 查看 XeMFG（Intel XeFG）和 OptiFG（FSR FG）。部分 Radeon 另有 AFMF 驱动设置指引。 |

**游戏没有原生 DLSS？** RTX 用户可先看 [Feeder + ReShade](docs/README.md#游戏适配与补帧路线) 或适用于离线游戏的 [RTX Encore](docs/README.md#rtx-encore-部署指南)。部分 64 位 DX11 / DX12 游戏可手动试用 [MFG 场景输入](docs/README.md#radeon-与没有原生补帧的游戏)。实际选项还取决于 EXE、图形 API、驱动、模型架构和游戏提供的场景数据。

[NVIDIA 原生 DLSS 功能对照](https://www.nvidia.com/en-us/geforce/technologies/dlss/) · [社区插件与支持条件](docs/README.md#插件与帧生成) · [不同引擎的倍率含义](docs/README.md#帧生成)

## 配置第一款游戏

1. **找到游戏。** 在首页扫描 Steam、Epic、GOG、Xbox 等游戏库，或手动添加独立客户端。支持按已收录的中文名和原名搜索。
2. **选对程序。** 打开「游戏 → 画质与补帧」，选择实际渲染画面的 EXE，核对 API 和推荐方案。需要指定版本时，进入「组件与版本」。
3. **确认变更。** 退出游戏，在预览中检查新增、替换和保留的文件。确认后再应用。管理器会备份受管原件并记录操作，供回滚和中断恢复使用。
4. **验证效果。** 重启游戏，进入实际场景，在「运行诊断 → 立即检测」查看加载的模块、会话时间和实际输出。设置为 3× 后，可对照同一会话的基础帧率与输出帧率。

> [!WARNING]
> 建议在单机或离线游戏中使用。检测到已知反作弊组件时，部分方案会阻止部署。检测范围有限。请遵守游戏方关于插件和文件修改的规则。

## 日常使用

- **按游戏调画质。** 分别核对 DLSS 超分辨率（SR）、光线重建（RR）、帧生成（FG）与神经渲染（NR）的支持状态。需要反复切换组合时，可以保存预设。[画质与补帧参数](docs/README.md#画质与补帧参数)
- **选版本，查来源。** 组件库区分原作者构建和社区分发，列出依赖、验证状态与适用范围。下载的文件先进入组件库。应用到游戏前，还可以选择跟随推荐、跟随最新兼容或固定版本。[组件来源与用途](docs/README.md#组件来源与用途)
- **游戏内看效果。** 在支持的路线中，F7 切换性能监控，F8 打开实时控制面板，Home 打开中文单遍调校。按键功能取决于实际加载的插件。[游戏内面板](docs/README.md#游戏内面板)
- **排查问题，保留隐私。** 导出诊断报告时可先预览精简分享副本，其中省略本机路径、用户名和原始日志。完整报告需要单独确认。[诊断、回滚与恢复](docs/README.md#运行诊断回滚与恢复)
- **调整桌面体验。** 在设置里切换深色或浅色主题、调整字号。如果想减少界面动效，可从完整、平衡、精简三档中选择。

| 首页 · 最近配置与收藏 | 部署 · 确认文件变更 |
| :---: | :---: |
| [![扫描游戏库、继续配置与收藏](docs/screenshots/home.png)](docs/screenshots/home.png) | [![应用前确认新增文件及保留的原件](docs/screenshots/deploy.png)](docs/screenshots/deploy.png) |
| **组件 · 模型版本与来源** | **叠加层 · F7 监控与 F8 控制** |
| [![展开组件的其他版本，查看来源与支持状态](docs/screenshots/components.png)](docs/screenshots/components.png) | [![设置监控位置、面板外观与快捷键](docs/screenshots/overlay.png)](docs/screenshots/overlay.png) |

以上为 0.2.0 实际界面，游戏库、组件和部署记录均为演示数据。点击小图可查看原图。

## 常见问题

<details>
<summary><strong>需要什么系统？必须开启 HAGS 吗？</strong></summary>

发布包面向 Windows x64。请在 Windows 10 / 11 上核对显卡驱动、可用显存和所选引擎的要求。部分帧生成方案需要硬件加速 GPU 计划（HAGS），按环境检查提示处理。便携版可直接运行，设置和组件缓存仍保存在应用数据目录。

</details>

<details>
<summary><strong>组件列表刷新慢，或从 GitHub 下载失败怎么办？</strong></summary>

「组件 → 检查更新」默认优先读取公共索引 v3。可在「下载源设置」填写可信的镜像前缀，选择「GitHub 优先」或「镜像优先」。首选源失败时会尝试备用源。已登记的配套包仍会按清单核对大小和 SHA-256。[下载与版本核验](docs/README.md#下载入库与其他版本)

</details>

<details>
<summary><strong>如何撤销修改或恢复游戏原件？</strong></summary>

还没应用时，撤销草稿即可。已应用的组件可在「组件与版本」回滚。要移除整套部署，请退出游戏，打开「更多操作 → 一键卸载并恢复」。保留游戏目录里的 `_DLSS5_Backup`。如果文件已被其他工具修改，请先核对冲突提示。

</details>

<details>
<summary><strong>下载后出现 SmartScreen 或安全软件提示，如何核对文件？</strong></summary>

当前 Windows 包未签名。在下载目录打开 PowerShell，用以下命令计算安装包的 SHA-256，逐字核对[同一正式版的校验清单](https://github.com/LuneInk/NeuralFrame/releases/download/v1.0.0/SHA256SUMS.txt)。便携版和 ZIP 请换成对应文件名。

~~~powershell
Get-FileHash .\NeuralFrame-1.0.0-Native-Setup-x64.exe -Algorithm SHA256
~~~

校验值一致仅表示文件与发布记录匹配。若来源不明、校验不符或安全告警尚未查明，请暂停运行并保留防护。[Microsoft 校验命令说明](https://learn.microsoft.com/zh-cn/powershell/module/microsoft.powershell.utility/get-filehash)

</details>

## 从源码运行

Windows x64 默认使用 [Tauri 2 和 Rust 后端](docs/native-windows.md)，沿用 React 界面和 C++ F8 插件。程序直接在本机处理扫描、组件下载、预览、安装、回滚和恢复。运行发行包需要 WebView2，无需安装 Node.js。原生版使用独立的 `%APPDATA%\NeuralFrame-Native` 配置。切换版本前请用原管理器恢复已部署的游戏，尤其是 Vulkan 共享图层和独立 F8 插件。

开发环境需要 Node.js 26、Rust 的 MSVC x64 工具链、Visual Studio C++ 构建工具和 Windows SDK。在当前分支根目录运行以下命令。

~~~powershell
npm ci
npm run dev
~~~

`npm start` 使用本地构建的界面。`npm run build` 生成原生 ZIP、安装版和单文件便携版。打包前按[原生版构建说明](docs/native-windows.md#准备组件与打包)导入经过校验的启动资源并构建 C++ 插件。GitHub 自动生成的源码归档不含这些二进制文件。旧版对照入口为 `npm run dev:electron`，Linux / Proton 暂沿用 Electron。

[使用手册](docs/README.md) · [画质与补帧参数](docs/README.md#画质与补帧参数) · [开发与构建](docs/development.md) · [版本记录](docs/README.md#版本记录) · [待实机验证](docs/README.md#待实机验证)

## 来源与许可

NeuralFrame 基于 skyi7943-cmd 的 [DLSS5-Swapper-Enhanced](https://github.com/skyi7943-cmd/DLSS5-Swapper-Enhanced) 2.3.0，继承 Rakan Alkhaldi 的 DLSS 5 Swapper（截至 v2.2.9）的 MIT 代码。桌面布局参考 NVIDIA App。管理器采用 [MIT 许可](LICENSE)，模型、运行库和插件遵循各自许可。详见[第三方声明](THIRD_PARTY_NOTICES.md)和[社区行为准则](.github/CODE_OF_CONDUCT.md)。
