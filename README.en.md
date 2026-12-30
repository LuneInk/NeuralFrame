<p align="center"><img src="assets/neuralframe/mark-ui.png" width="72" height="72" alt=""></p>
<h1 align="center">NeuralFrame</h1>
<p align="center"><strong>Manage upscaling, neural rendering and frame generation per game on Windows.</strong></p>
<p align="center"><a href="README.md">简体中文</a> · <strong>English</strong>　|　<a href="https://github.com/LuneInk/NeuralFrame/releases/latest">Latest stable release</a> · <a href="https://github.com/LuneInk/NeuralFrame/releases">All releases</a> · <a href="LICENSE">MIT license</a></p>

**Windows x64 · [1.1.0](https://github.com/LuneInk/NeuralFrame/releases/tag/v1.1.0)**　[Installer](https://github.com/LuneInk/NeuralFrame/releases/download/v1.1.0/NeuralFrame-1.1.0-Native-Setup-x64.exe) · [Portable EXE](https://github.com/LuneInk/NeuralFrame/releases/download/v1.1.0/NeuralFrame-1.1.0-Native-Portable-x64.exe) · [Standalone ZIP](https://github.com/LuneInk/NeuralFrame/releases/download/v1.1.0/NeuralFrame-1.1.0-x64-Standalone.zip) · [SHA-256 checksums](https://github.com/LuneInk/NeuralFrame/releases/download/v1.1.0/SHA256SUMS.txt)

> [!IMPORTANT]
> **Switching from 0.x requires a manual download.** Close your games, restore deployments and remove standalone F8 add-ons using the old app, then quit it from the tray. Use Windows 10 or 11 x64. It uses a separate profile in `%APPDATA%\NeuralFrame-Native`. Settings, history and credentials stay in the old profile. Scan your library again after switching.

NeuralFrame checks a game's executable, graphics API and available inputs against your GPU. Pin a working component version for one title and follow compatible updates for another. Review file changes before applying them, then check what actually loaded in the running game. The interface is available in English and Simplified Chinese.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/game-dark.png">
  <img src="docs/screenshots/game-light.png" width="100%" alt="The 0.2.0 game view compares graphics options for the selected executable and rendering API. The screenshot uses the Chinese UI and sample games.">
</picture>

The screenshot shows version 0.2.0 with sample data. [Liquid Glass Beta 0.2.1-beta.1](https://github.com/LuneInk/NeuralFrame/releases/tag/v0.2.1-beta.1) remains a separate experiment.

## Choosing a route

| Hardware | What to check first |
| --- | --- |
| **GeForce RTX 50** | Start with native Multi Frame Generation if the game supports DLSS Frame Generation. Verify model compatibility and VRAM before enabling neural rendering. |
| **GeForce RTX 40** | Look for native DLSS Super Resolution or Frame Generation. RenoDX, OptiScaler and community frame generation plugins offer additional options in supported titles. |
| **GeForce RTX 20 / 30** | Check the game's upscaling or ray reconstruction inputs, then review the requirements for OptiScaler, sm86, ANR FG or XeMFG. |
| **Radeon / Intel Arc** | Check for usable XeSS or FSR inputs and a compatible host. Options include XeMFG with Intel XeFG or OptiFG with AMD FSR Frame Generation. Supported Radeon devices also have AFMF setup guidance. |

For games without native DLSS, RTX users can check Feeder, ReShade or RTX Encore where applicable. Selected 64-bit DX11 and DX12 titles can also try experimental MFG scene input. Availability depends on the game, API, driver, GPU and model. [NVIDIA DLSS feature support](https://www.nvidia.com/en-us/geforce/technologies/dlss/) · [Detailed compatibility guide in Chinese](docs/README.md#游戏适配与补帧路线)

## First game

1. Scan Steam, Epic, GOG or Xbox libraries, or add the game manually. Pick the executable that renders the game.
2. Review the detected API and suggested configuration. Check the component's publisher, verification status and dependencies before choosing a version. Downloading to the library leaves game files untouched.
3. Close the game and review the proposed changes. NeuralFrame backs up managed originals and records file operations for recovery. Keep the game's `_DLSS5_Backup` directory.
4. Restart the game and enter a playable scene. Use runtime diagnostics to compare the loaded modules and reported frame rates. On supported setups, F7 controls the performance display and F8 opens the in-game panel.

> [!WARNING]
> Use with offline or single-player games and respect each game's rules. Some routes block deployment when known anti-cheat components are detected. Detection is limited.

## Downloads and recovery

- **Updates.** The installer and portable app check for updates of the same type. ZIP users should extract each new release into a fresh folder and keep the `runtime` directory next to the executable.
- **Verify a download.** Windows packages are unsigned. Run `Get-FileHash .\NeuralFrame-1.1.0-Native-Setup-x64.exe -Algorithm SHA256` in PowerShell and compare the result with the matching release checksum. Substitute the filename of your download as needed.
- **Slow downloads.** The component library checks a public version index. If needed, configure a trusted mirror and choose which source to try first.
- **Restore files.** Close the game. Roll back a component from the version panel or restore the whole deployment from the game's actions menu. Review any conflict with files changed by other tools.
- **Share diagnostics.** Preview the short report before exporting. It omits usernames, local paths and raw logs. Full reports can contain personal information.

## Development

Windows x64 uses the [Tauri 2 and Rust backend](docs/native-windows.md) with the existing React UI and C++ F8 add-on. The installer and portable EXE use the shared WebView2 Runtime. If it is missing, choose the Microsoft bootstrapper or the official download page. The Standalone ZIP bundles the browser for offline startup. Game components are still downloaded on demand. It keeps its own profile in `%APPDATA%\NeuralFrame-Native`. Before moving from 0.x, use the original manager to restore your games, especially shared Vulkan layers and standalone F8 installations.

Install Node.js 26, Rust for x64 MSVC, Visual Studio C++ Build Tools and the Windows SDK. From a checkout of this branch, run the following commands.

~~~powershell
npm ci
npm run dev
~~~

`npm start` uses the locally built UI. `npm run build` produces an installer, portable executable and Standalone ZIP. Follow the [native packaging instructions](docs/native-windows.md#准备组件与打包) to import the bootstrap files and build the C++ add-on first. The original Electron app remains available through `npm run dev:electron` and for Linux / Proton.

See the [build guide](docs/development.md) and [user manual](docs/README.md) in Chinese.

## Credits and licensing

NeuralFrame builds on skyi7943-cmd's [DLSS5-Swapper-Enhanced](https://github.com/skyi7943-cmd/DLSS5-Swapper-Enhanced) 2.3.0 and MIT-licensed code from Rakan Alkhaldi's DLSS 5 Swapper through v2.2.9. NVIDIA App inspired the desktop layout. The manager is [MIT licensed](LICENSE). Models, runtimes and plugins retain their [respective licenses](THIRD_PARTY_NOTICES.md). See the [code of conduct](.github/CODE_OF_CONDUCT.md).
