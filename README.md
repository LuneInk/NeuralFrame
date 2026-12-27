<p align="center"><img src="assets/neuralframe/mark-ui.png" width="68" height="68" alt=""></p>
<h1 align="center">NeuralFrame v0.2.1-beta.1</h1>
<p align="center"><strong>液态玻璃 Beta 测试版 · Windows x64</strong></p>
<p align="center"><a href="https://github.com/LuneInk/NeuralFrame/releases/download/v0.2.1-beta.1/NeuralFrame-0.2.1-beta.1-Setup-x64.exe"><strong>下载安装版</strong></a> · <a href="https://github.com/LuneInk/NeuralFrame/releases/download/v0.2.1-beta.1/NeuralFrame-0.2.1-beta.1-Portable-x64.exe"><strong>下载便携版</strong></a> · <a href="https://github.com/LuneInk/NeuralFrame/releases/download/v0.2.1-beta.1/SHA256SUMS.txt">SHA-256 校验清单</a></p>
<p align="center"><a href="https://github.com/LuneInk/NeuralFrame/releases/download/v0.2.1-beta.1/NeuralFrame-0.2.1-beta.1-Source.zip"><strong>下载可构建的源码资源包</strong></a> · <a href="docs/beta.md">测试版说明</a> · <a href="https://github.com/LuneInk/NeuralFrame/releases/tag/v0.2.1-beta.1">预发布页</a> · <a href="https://github.com/LuneInk/NeuralFrame/releases/tag/v0.2.0">正式版 0.2.0</a></p>

NeuralFrame 根据每款游戏的可执行文件、图形 API 和显卡列出可用组件。你可以比较模型和补帧引擎，先预览将要改动的文件，再按游戏应用配置。当前发行包适用于 **Windows x64**，附带简体中文与英文界面。

## 开始使用

> 分支中的后续修正只在最新源码中生效。上方下载链接对应原始 Beta 预发布，程序不会自动更新到分支最新提交。

下载上方安装版或便携版即可使用。开发者可按[测试版说明](docs/beta.md)从源码启动。测试版使用独立的 `NeuralFrame-Preview` 配置目录，液态玻璃首次加载可能出现短暂停顿。仅体验界面时无需部署游戏文件。

在首页扫描游戏库，选中实际运行的游戏 EXE，预览要部署的文件，再应用配置。进入游戏后，可在「运行诊断」查看本次会话加载的组件和输出。

| 想做什么 | 手册入口 |
| --- | --- |
| 配置第一款游戏，或还原已部署的文件 | [首次配置](docs/README.md#安装与首次配置) · [诊断与回滚](docs/README.md#运行诊断回滚与恢复) |
| 为 RTX 或 Radeon 选择路线 | [游戏输入与补帧引擎](docs/README.md#游戏适配与补帧路线) · [离线游戏的 RTX Encore](docs/README.md#rtx-encore-部署指南) |
| 核对组件版本、调整模型或倍率 | [组件来源](docs/README.md#组件来源与用途) · [画质与补帧参数](docs/README.md#画质与补帧参数) |

| 组件库 · 核对作者与适配版本 | 叠加层 · 为目标程序配置监控 |
| --- | --- |
| [![NeuralFrame 0.1.8 组件库，右侧列出 MFG 插件的来源、依赖与支持状态](docs/screenshots/neuralframe-018-components.png)](docs/README.md#组件来源与用途) | [![NeuralFrame 0.1.8 叠加层，以《赛博朋克 2077》示例数据展示 F7 性能监控与 F8 内置控制面板](docs/screenshots/neuralframe-018-overlay.png)](docs/README.md#游戏内面板) |

## 源码与项目来源

除安装版和便携版外，本次预发布还提供[源码资源包](https://github.com/LuneInk/NeuralFrame/releases/download/v0.2.1-beta.1/NeuralFrame-0.2.1-beta.1-Source.zip)和项目说明。包内附有测试版专用的 F8 桥接与启动资源，可按[开发与构建指南](docs/development.md)运行或自行打包。GitHub 自动生成的代码归档缺少这两组原生输入。

NeuralFrame 基于 skyi7943-cmd 的 DLSS5-Swapper-Enhanced 2.3.0，继承 Rakan Alkhaldi 的 DLSS 5 Swapper（截至 v2.2.9）的 MIT 代码。桌面布局参考 NVIDIA App。管理器使用 MIT 许可，模型、运行库与插件遵循各自许可。[Enhanced 上游](https://github.com/skyi7943-cmd/DLSS5-Swapper-Enhanced) · [MIT 许可](LICENSE) · [第三方声明](THIRD_PARTY_NOTICES.md)

[使用手册](docs/README.md) · [开发与构建](docs/development.md) · [版本记录](docs/README.md#版本记录) · [待实机验证](docs/README.md#待实机验证) · [社区行为准则](.github/CODE_OF_CONDUCT.md)
