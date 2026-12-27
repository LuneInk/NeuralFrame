# NeuralFrame v0.2.1-beta.1 · 液态玻璃 Beta 测试版

本版供 Windows x64 用户和开发者测试界面与图形配置功能。请从[预发布页](https://github.com/LuneInk/NeuralFrame/releases/tag/v0.2.1-beta.1)选择安装版或便携版，按同页的 `SHA256SUMS.txt` 核对文件。需要自行构建时，请下载 [`NeuralFrame-0.2.1-beta.1-Source.zip`](https://github.com/LuneInk/NeuralFrame/releases/download/v0.2.1-beta.1/NeuralFrame-0.2.1-beta.1-Source.zip)。包内含项目源码、测试源码、构建脚本、图标、69 个启动资源、测试版专用 F8 桥接及许可文件。GitHub 自动生成的 Source code 归档仅含仓库文件。要直接运行正式版，请使用 [0.2.0](https://github.com/LuneInk/NeuralFrame/releases/tag/v0.2.0)。

## 从源码运行

1. 在预发布页核对 ZIP 的 SHA-256。将压缩包完整解压到可写目录，在含 `package.json` 的目录打开 PowerShell。
2. 安装 Node.js 26 和 npm。首次安装依赖、获取 Electron 与打包工具需要网络。依次运行下面的命令。

```powershell
npm.cmd ci
node node_modules/electron/install.js
npm.cmd run build:prepare
npm.cmd start
```

需要热更新时，可用 `npm.cmd run dev` 启动开发窗口。要在本机生成 Windows x64 便携版，请运行 `npm.cmd run build:portable`。程序输出到 `dist`，请保留其中的 `runtime-bootstrap` 和 `overlay` 两个输入目录。大型图形运行库和模型按需下载。

## 测试时请留意

- 测试版使用 `%APPDATA%\NeuralFrame-Preview` 和独立的 F8 连接。首次启动不会迁移正式版配置。程序更新通过本预发布页手动领取。
- 配置目录彼此独立，两个版本仍能读写同一个游戏目录。请先退出另一个版本，同一游戏由原部署版本完成还原后再换用。单纯体验界面无需应用任何游戏配置。
- 液态玻璃仍在试验。首次切页、首次加载着色器和大图库滚动可能有延迟或额外的显存开销。可以在「设置 → 界面外观」选择平衡或精简动效。遇到渲染异常时可开启界面兼容模式并重启管理器。
- 场景输入和多帧生成受游戏、驱动、渲染接口及已有插件影响。请先核对部署预览和回滚路径。桌面测试使用模拟游戏数据，不能代替目标游戏的实机验证。

## 新增

- **液态玻璃实验界面**。侧栏支持点击和按住拖动切页，分段控件、下拉菜单、开关和按钮会随操作反馈。可在「设置 → 界面外观」选择封面沉浸、柔和流光或极简纯色，动效支持自动选择及完整、平衡、精简三档。
- **RenoDX MFG Unlock 独立版**。在「游戏 → 画质与补帧」手动选择 2.1.1 或 2.0.0，可检查安装条件、配置输入和输出，并在预览里核对写入、备份与还原范围。
- **Vulkan 场景输入和配套宿主**。增加 MFG Unlocker 1.8.1 支持，在符合条件的干净目录中可自动安装匹配的 OptiScaler 宿主与运行库。支持可选的双语宿主、帧生成补件、插件设置回读和预设迁移。
- **游戏库与叠加层检查**。在游戏列表里筛选已隐藏项目并恢复显示。叠加层页可手动复查后台运行的其他叠加程序，便于排查冲突。

## 优化

- **组件版本选择**。折叠首行、展开列表与默认下载目标按上游发布时间对齐，共用发布页的构建按文件上传时间排序。版本旁显示日期，验证状态与游戏兼容性单独判断。
- **首次加载与图形资源**。按需加载页面、对话框和英文词条。切页时减少隐藏页面重复更新，复用可用纹理，空闲时回收临时画布和已完成过渡的纹理。无法使用 WebGL 时保留基础控件。
- **游戏识别**。部分 Unity 游戏把引擎合并进主程序时，可结合 EXE、同名数据目录和资源文件确认候选程序。存在多个候选时仍需手动核对。

## 修复

- **配置迁移与还原**。切换 MFG 插件或宿主版本时检查可沿用的值，并保留用户修改。卸载时遇到被游戏改名的入口，只在记录、文件标识和内容均能确认时清理唯一匹配项。
- **重复切换 RenoDX 版本**。当两个版本的声明文件大小相同且 Windows 沿用时间和文件标识时，重新核验文件内容，避免误报配套文件已变化。
- **快速切换游戏详情页签**。在另一个页签尚未加载完就返回运行诊断时，重新读取目标程序与组件清单，避免沿用上一次的结果。
- **界面显示**。修正深色模式首次打开下拉列表时的底色、侧栏点击后的选中框形状，以及中英文切换时「未验证」与「无法确认」互相混淆的问题。

[项目与代码](https://github.com/LuneInk/NeuralFrame/tree/v0.2.1-beta.1) · [操作手册](https://github.com/LuneInk/NeuralFrame/blob/v0.2.1-beta.1/docs/README.md) · [开发与构建](https://github.com/LuneInk/NeuralFrame/blob/v0.2.1-beta.1/docs/development.md) · [第三方声明](https://github.com/LuneInk/NeuralFrame/blob/v0.2.1-beta.1/THIRD_PARTY_NOTICES.md)
