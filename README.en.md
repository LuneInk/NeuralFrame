<p align="center"><img src="assets/neuralframe/mark-ui.png" width="72" height="72" alt=""></p>
<h1 align="center">NeuralFrame</h1>
<p align="center"><strong>Manage upscaling, neural rendering and frame generation per game on Windows.</strong></p>
<p align="center"><a href="README.md">简体中文</a> · <strong>English</strong>　|　<a href="https://github.com/LuneInk/NeuralFrame/releases/latest">Latest stable release</a> · <a href="https://github.com/LuneInk/NeuralFrame/releases">All releases</a> · <a href="LICENSE">MIT license</a></p>

**Windows x64 · 0.2.0**　[Installer](https://github.com/LuneInk/NeuralFrame/releases/download/v0.2.0/NeuralFrame-0.2.0-Setup-x64.exe) · [Portable EXE](https://github.com/LuneInk/NeuralFrame/releases/download/v0.2.0/NeuralFrame-0.2.0-Portable-x64.exe) · [SHA-256 checksums](https://github.com/LuneInk/NeuralFrame/releases/download/v0.2.0/SHA256SUMS.txt)

NeuralFrame checks a game's executable, graphics API and available inputs against your GPU. Pin a working component version for one title and follow compatible updates for another. Review file changes before applying them, then check what actually loaded in the running game. The interface is available in English and Simplified Chinese.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/game-dark.png">
  <img src="docs/screenshots/game-light.png" width="100%" alt="The 0.2.0 game view compares graphics options for the selected executable and rendering API. The screenshot uses the Chinese UI and sample games.">
</picture>

The screenshot shows the stable app with sample data. [Liquid Glass Beta 0.2.1-beta.1](https://github.com/LuneInk/NeuralFrame/releases/tag/v0.2.1-beta.1) is a separate manual download. The two editions use separate profiles but can modify the same game files. Restore a deployment with the version that created it before switching editions.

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

- **Upgrading from 0.2.0.** When the next stable version ships, download the matching installer or portable EXE from [Latest stable release](https://github.com/LuneInk/NeuralFrame/releases/latest). The 0.2.0 updater still checks file URLs against the previous repository name.
- **Verify a download.** Windows packages are unsigned. Run `Get-FileHash .\NeuralFrame-0.2.0-Setup-x64.exe -Algorithm SHA256` in PowerShell and compare the result with the matching release checksum. Substitute the portable filename if needed.
- **Slow downloads.** The component library checks a public version index. If needed, configure a trusted mirror and choose which source to try first.
- **Restore files.** Close the game. Roll back a component from the version panel or restore the whole deployment from the game's actions menu. Review any conflict with files changed by other tools.
- **Share diagnostics.** Preview the short report before exporting. It omits usernames, local paths and raw logs. Full reports can contain personal information.

## Development

Use the [complete source bundle](https://github.com/LuneInk/NeuralFrame/releases/download/v0.2.0/NeuralFrame-0.2.0-Source.zip) for a local build. It includes the native bootstrap and F8 bridge omitted from GitHub's automatic source archives. With Node.js 26 installed, run these commands in the extracted project directory.

~~~powershell
npm ci
node node_modules/electron/install.js
npm run dev
~~~

See the [build guide](docs/development.md) and [user manual](docs/README.md) in Chinese.

## Credits and licensing

NeuralFrame builds on skyi7943-cmd's [DLSS5-Swapper-Enhanced](https://github.com/skyi7943-cmd/DLSS5-Swapper-Enhanced) 2.3.0 and MIT-licensed code from Rakan Alkhaldi's DLSS 5 Swapper through v2.2.9. NVIDIA App inspired the desktop layout. The manager is [MIT licensed](LICENSE). Models, runtimes and plugins retain their [respective licenses](THIRD_PARTY_NOTICES.md). See the [code of conduct](.github/CODE_OF_CONDUCT.md).
