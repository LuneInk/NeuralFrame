# NeuralFrame Windows 原生桌面

Windows x64 默认通过 Tauri 2 启动。React 继续使用 `window.lab`。Rust 在主进程内分发 117 个页面请求，负责游戏扫描、硬件检测、组件目录和下载、配置、变更预览、部署、日志、还原以及软件更新。F8 面板仍通过命名管道与 C++ 插件通信。发行包无需安装 Node.js、Electron 或 Rust。

## 运行与版本切换

适用于 Windows 10 / 11 x64。游戏库和程序设置在 1.x 的三个版本之间共用。

| 文件后缀 | 运行方式 |
| --- | --- |
| `x64-Standalone.zip` | 自带固定版本 WebView2，支持断网启动。完整解压到本地新目录，保留 `NeuralFrame.exe` 旁的 `runtime` 目录。更新时手动替换整套文件。 |
| `Setup-x64.exe` | 安装到独立的 NeuralFrame Native 目录，保留原版程序、快捷方式和配置。 |
| `Portable-x64.exe` | 直接启动单文件便携版。与安装版共用原生版配置。 |

安装版和便携版启动前通过 WebView2 API 检测运行库。已经安装时直接进入主界面。缺失时可选联网安装、微软官网、重新检测或退出。程序只会在用户选择联网安装后，校验并运行随包的微软引导程序。安装失败或取消后可重试。请勿单独下载来源不明的 DLL。

独立版只从解压目录中的 `runtime/WebView2` 启动固定版浏览器，使用单独的浏览器缓存。请保留完整目录结构并在本地磁盘上使用。Windows 10 首次运行会按[微软的分发说明](https://learn.microsoft.com/microsoft-edge/webview2/concepts/distribution#the-fixed-version-runtime-distribution-mode)为此目录设置应用容器所需的读取和执行权限。运行库随新版 ZIP 更新。离线启动不包含尚未下载的游戏组件。

本地构建会生成各文件的 `.sha256` 和总清单。请用 `Get-FileHash -Algorithm SHA256` 与发布页的 `SHA256SUMS.txt` 核对。桌面程序本身未签名。

**从 0.x 切换前请先还原游戏。** 原生版保存在 `%APPDATA%\NeuralFrame-Native`，不自动导入 Electron 的配置、凭据、历史、版本锁或 F8 登记。通过候选源码工具创建的预发布版使用独立的 `%APPDATA%\NeuralFrame-Preview-Native`。游戏目录内的旧版部署记录可供还原，但共享 Vulkan 图层依赖原配置的所有权登记。请先用执行安装的版本恢复原始文件、移除独立 F8，再从托盘退出。另一版本启动后重新扫描游戏。不要让两版交替修改同一部署。卸载管理器不会替你还原游戏。

安装版和便携版只接受同一通道、同一类型的文件。为让 v1.0.0 识别更新，v1.1.0 的两个 EXE 沿用原文件名格式。之后按 `NeuralFrame-<版本>-x64-Setup.exe` 与 `NeuralFrame-<版本>-x64-Portable.exe` 发布，避开旧版 Electron 的命名。软件检查使用项目发布仓库，核对文件名、来源、大小和 SHA-256。自动预下载需要手动开启，后台文件不带可执行扩展名。用户点击应用后再次校验，安装版打开安装器，便携版定位到下载文件。开发版、预发布版本和 ZIP 沿用手动更新。可设置 `NEURALFRAME_DISABLE_APP_UPDATES=1` 禁用管理器在线更新。组件更新独立运行。

### 游戏库和窗口

拖入游戏时请选择安装目录。手动添加已隐藏的目录会重新显示该游戏，并清除挡住它的搜索筛选。普通扫描仍会跳过隐藏项。扫描完成前切到其他页面会保留当前页面。

开启“记住窗口位置和大小”后，程序按目标显示器的缩放比例和工作区还原窗口。旧配置没有记录缩放比例，首次还原时会保留原像素尺寸，并在工作区允许时保证至少有 960 × 640 的界面空间。

## 本地运行

使用 Windows x64、MSVC C++ 构建工具和 Windows SDK、WebView2 Runtime、Rust 的 `x86_64-pc-windows-msvc` 工具链，以及 x64 Node.js。验证环境为 Rust 1.101.0 和 Node.js 26.15.1。首次安装依赖和构建需要联网，Cargo 与 npm 分别使用仓库内的锁文件。

在包含 `src-tauri` 的本分支根目录运行以下 PowerShell 命令。

~~~powershell
npm ci
npm run dev
~~~

- `npm run dev` 或 `npm run dev:native` 启动 Rust 调试程序与 Vite，使用 `127.0.0.1:5173`。React 和 CSS 保存后自动更新。退出应用后 Vite 停止。Rust 改动需要重启开发命令。
- `npm start` 先检查类型并将界面构建到 `src-tauri/ui-dist`，随后加载嵌入式页面。发行构建不接受开发服务器页面。
- `npm run prepare:native` 编译应用和差异测试所需的 Node-API 绑定，不打开窗口。缺少启动资源时可检查基础界面和扫描。安装及 F8 功能请先准备下列文件。
- 旧版回归可用 `node node_modules/electron/install.js`、`npm run start:electron` 和 `npm run dev:electron`。Linux / Proton 的 AppImage、deb、回环面板和兼容层继续由 Electron 入口提供。

## 准备组件与打包

下载 [NeuralFrame-1.1.0-Source.zip](https://github.com/LuneInk/NeuralFrame/releases/download/v1.1.0/NeuralFrame-1.1.0-Source.zip)，用 [1.1.0 校验清单](https://github.com/LuneInk/NeuralFrame/releases/download/v1.1.0/SHA256SUMS.txt) 核对 SHA-256。解压后保留 `dist/runtime-bootstrap` 与 `dist/overlay-native`，安装依赖后直接运行 `npm run build` 和 `npm run test:native:windows`。另附的 `dist/overlay` 用于旧版入口。

GitHub 自动生成的仓库快照和 Git 克隆不含这些二进制文件。使用 Git 工作区时，可以从上面的源码包复制这三个目录，或者只导入启动文件，再从本仓库的 C++ 源码编译原生版 F8 插件。

~~~powershell
npm run resources:native -- "C:\Downloads\NeuralFrame-1.1.0-Source.zip"
npm run overlay:prepare
npm run overlay:build:native
npm run build
npm run test:native:windows
~~~

- 将第一行替换为本地 ZIP 路径。导入器仅提取仓库清单内的启动文件与许可，逐个检查大小和 SHA-256。现有 `dist/runtime-bootstrap` 只做校验，校验失败时保留原目录。
- `overlay:prepare` 在 `tools` 内准备固定版本的 Zig、ReShade 和 ImGui。`overlay:build:native` 把面板编译至 `dist/overlay-native`，使用原生版专属的配置目录与管道名。不要用原版 `dist/overlay` 替代。
- `npm run build` 在 `dist/` 生成 ZIP、安装版、单文件便携版、各自的 SHA-256 和更新器使用的 `SHA256SUMS.txt`。只需 ZIP 时运行 `npm run build:native`，只需要便携版时运行 `npm run build:portable`。脚本不会上传或发布文件。
- 打包前按 `build/native-inputs.json` 核对面板源码、二进制和许可证，随后仅加入白名单文件。安装器沿用已有 NSIS 模板，输入为原生程序及其资源。React、Lucide 和 Rust 依赖声明位于 `runtime/UI-NOTICES.txt` 与 `runtime/Rust-NOTICES.txt`。大型组件按需下载。
- 每次更新版本时同步检查 `package.json`、`package-lock.json`、`src-tauri/tauri.conf.json` 以及 Rust workspace 清单与锁文件。原生构建只替换总清单中对应的记录，保留其他版本和源码条目。正式发布时将总清单和原生 EXE 放在同一版本标签下。

### 更新 WebView2 构建输入

首次打包会按 `build/webview2.json` 从微软下载已锁定的引导程序和 x64 Fixed Version CAB。也可在构建前把原始文件按 URL 末尾的文件名放到 `dist/webview2-inputs`。打包前核对字节数和 SHA-256。独立版使用 Windows 的 `expand.exe` 展开 CAB，逐个校验解压文件，打包测试会再次核对整棵目录。

发布新版前请到[微软 WebView2 下载页](https://developer.microsoft.com/microsoft-edge/webview2/#download-section)核对固定版本是否有安全更新。更换版本时应验证两个原始文件和浏览器 EXE 的微软 Authenticode 签名，更新清单中的版本、URL、大小和摘要，再重新编译 Rust。目录摘要按相对路径排序，逐行拼接小写 SHA-256、两个空格、使用正斜杠的路径及 LF，再对 UTF-8 字节计算 SHA-256。引导程序或浏览器主文件不匹配时，发行版不会执行它。

## 代码边界

| 模块 | 责任 |
| --- | --- |
| [Tauri 主进程](../src-tauri/src/main.rs) | 单实例、托盘、窗口、原生对话框与菜单、拖放、应用退出和 WebView2 权限 |
| [后端分发](../src-tauri/src/backend.rs) | 页面参数、配置与历史、并发控制、错误响应和任务生命周期 |
| [Rust 核心](../src-tauri/crates/engine/src/lib.rs) | 组件解析及校验、游戏库、硬件和兼容性、图形路线、安装与维护 |
| [变更预览](../src-tauri/crates/engine/src/review.rs) · [文件事务](../src-tauri/crates/engine/src/storage.rs) | 一次性确认、备份与冲突检测、异常恢复和还原 |
| [组件更新](../src-tauri/crates/engine/src/components/updates.rs) · [软件更新](../src-tauri/crates/engine/src/software.rs) | 索引、来源与归档校验、取消、分段传输、版本和更新渠道 |
| [Node-API 绑定](../src-tauri/crates/bindings/src/lib.rs) · [兼容性测试服务](../src/native/host.cjs) | 开发时与旧实现对照，原生运行和打包不依赖这些文件 |
| [界面桥接](../src-tauri/src/bridge.js) | 延用 `preload.js` 的页面契约。封面使用受限资源协议，游戏内面板没有主窗口的操作权限 |
| [F8 面板](../src-tauri/src/panel.rs) | 游戏插件连接后创建独立 WebView2，处理输入并把 RGBA 帧交给已有面板传输逻辑 |

主窗口启动时，后端、窗口和 F8 共用一次解析的配置。启用硬件加速时，首页先绘制真实内容和控件，首次内容绘制后恢复渐变和阴影。隐藏窗口最多等待 1.5 秒。刷新页面、界面兼容模式和 F8 面板沿用原来的渲染流程。

`boot`、`settings`、`art-status` 和 `overlay-bridge` 是无参数的只读查询，优先通过 WebView2 消息调用同一个 Tauri `lab_request`。每次都读取当前状态。消息接口不可用时使用常规调用，已发出的请求失败后不会重发。写操作、带参数的请求和批量操作继续使用常规调用。升级 Tauri 时用 `test:ci` 和 `test:native:smoke` 核对回调释放、大配置响应和设置变更后的即时读取。

## 验证

~~~powershell
npm run test:ci
npm run test:linux
npm run test:native
npm run test:native:smoke
npm run test:native:dev
npm run test:native:windows
cargo fmt --manifest-path src-tauri/Cargo.toml --all --check
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --workspace --all-targets --features custom-protocol -- -D warnings
~~~

- `test:native` 运行 Rust 单测、启用 Rust 后的项目回归、IPC 与组件事务测试。`test:ci` 可单独跑原版基线。`test:linux` 校验 Linux / Proton 的原版入口、启动参数、回环通信和 AppImage 更新。
- `test:native:smoke` 使用临时配置与不可执行的 PE 样本，验证真实 WebView2、导航、封面、窗口、托盘、单实例和面板输入。测试会用独立配置对照 Electron 和 WebView2 的设置、组件清单、缓存与错误返回。在组件页选择本地版本、取消预览、模拟外部修改、核实旧确认被拒绝，然后重新应用，退出并重启，从原始备份恢复并核对文件内容。仅测试进程开放本机回环调试端口。运行前退出同一版本的应用，避免单实例唤回已打开的窗口。
- `test:native:dev` 使用实际开发入口，在临时样式表中触发热更新，检查当前页面保留后再验证窗口、面板与后台操作。
- `test:native:package` 需要先构建 ZIP。它会检查清单、校验值和运行时边界，解压到独立中文路径并移除 PATH 中的开发工具，再运行原生窗口测试。`test:native:windows` 还会模拟 GitHub 限流，用 Rust 更新器核对实际 EXE 的大小与总清单哈希，解包比对安装器载荷，启动便携版并逐项比对解压文件。测试不会运行系统安装器。
- 按[开发指南](development.md)准备真实组件测试资源，设置 `NEURALFRAME_TEST_PAYLOAD_DIR` 为已校验的完整组件视图，`NEURALFRAME_TEST_REFERENCE_DIR` 为原始归档目录。运行 `npm run test:native:runtime` 包含真实组件、OptiScaler 和鸣潮的离线用例，并在 WebView2 中验证从缺失依赖、准备、预览、拒绝变更目标到安装、重启与还原。还会检查 32 位 Feeder 的 64 位宿主隔离和还原。该流程会按正常安装逻辑检查显卡和运行库，需要兼容的 NVIDIA 环境及 x86、x64 两套 VC++ 运行库。
- `NEURALFRAME_ORIGIN_FIXTURES`、`NEURALFRAME_COMPONENT_UPDATE_FIXTURES` 和 `NEURALFRAME_MFG_ARCHIVES_DIR` 可提供额外归档。使用 `npm run prepare:native` 生成绑定后，在独立 PowerShell 会话设置 `$env:NEURALFRAME_USE_RUST='1'`，再运行 `npm run test:runtime:integration` 和 `npm test`。在原版基线会话中该变量应为 `0` 或未设置。

常规 F8 回归使用模拟插件验证按键、面板帧和控制指令。还可以按[开发指南](development.md#rust-主进程与-c-面板联调)用独立 DX11 和 DX12 宿主加载 C++ 测试插件，验证原生 ZIP 的画面与状态回传。这些测试不启动真实游戏，实际兼容性仍须按游戏分别验收。
