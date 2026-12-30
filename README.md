# XOS

XOS is a Windows optimization suite for gaming and privacy. It removes bloat, turns off telemetry and background noise, and tunes Windows for low latency, while keeping every change reversible from the XOS app.

[![Support XOS on Ko-fi](https://ko-fi.com/img/githubbutton_sm.svg)](https://ko-fi.com/imribiy)

## Download

**[Get the latest XOS release](https://github.com/imribiy/XOS/releases/latest)**: download `XOS-Installer-<version>.exe`. Earlier releases are on the [releases page](https://github.com/imribiy/XOS/releases).

**Supported Windows builds:**

- Windows 10 22H2 (build 19045)
- Windows 11 23H2 (22631), 25H2 (26200) and 26H2 (26300)

Pro is recommended over Home.

<details>
<summary>Developer betas (advanced users only)</summary>

> [!WARNING]
> **Developer betas are for advanced users only.** New builds are tested first as betas: releases tagged `v<version>-beta` and marked Pre-release on the [releases page](https://github.com/imribiy/XOS/releases). They are tested only in virtual machines, not on real hardware: expect bugs, back up important files and keep a Windows setup USB at hand in case the system no longer starts. If you are not sure, use the stable release above. XOS updates itself on the channel you installed: a beta build offers newer betas, a stable build offers only stable releases.

</details>

## Guides & Documentation

| Guide | What it covers |
|---|---|
| [Installing Stock Windows](docs/install-windows.md) | Supported builds, stock ISO downloads, Ventoy / Rufus / no-USB install, local account and Smart App Control |
| [Applying XOS & Post-Install](docs/install-xos.md) | Running **XOS Setup**, upgrading from an older XOS or AME Wizard, Essential Runtimes, Windows Update policies and GPU drivers |
| [Optional: Build an XOS ISO](docs/iso-builder.md) | Building a custom Windows ISO with XOS pre-configured (optional; stock install + **XOS Setup** is recommended) |
| [FAQ](docs/faq.md) | Troubleshooting drivers, broken features, Microsoft Store, anti-cheat (VBS/HVCI), FiveM and tweaking rules |
| [Building from Source](docs/building.md) | Prerequisites, third-party files and compiling XOS, `XOS-CpuService` and `XSudo` |

## Quick start

1. **Install stock Windows** on a supported build ([guide](docs/install-windows.md)), or optionally build a custom XOS ISO first ([guide](docs/iso-builder.md)).
2. **Run `XOS-Installer-<version>.exe`**, open **XOS Setup**, disable Windows Security protections as prompted and click **Install** ([guide](docs/install-xos.md)).
3. **Finish post-install setup:** sync the clock, install **Essential Runtimes** from **App Installer**, pick your Windows Update mode and install your GPU driver ([guide](docs/install-xos.md#after-installation)).

## What XOS does

Most items show their current state and have their own apply, enable, disable or restore control, so you can undo one change without resetting the rest. The app is written in Rust with a [Slint](https://slint.dev) interface and asks for administrator rights on launch.

<details>
<summary>Full feature list</summary>

- **XOS Setup:** install or upgrade the XOS playbook on your PC, check for playbook updates, or optionally build a custom XOS Windows ISO from a stock image.
- **System:** Defender, UAC, notifications, power savings, the XOS power plan, hibernation, virtualization (VBS/HVCI), Hyper-V, RDP, Windows Search and service grouping.
- **Visuals:** themes, Alt-Tab style, Widgets, shell folder entries, the power plan context menu, Open-Shell with the XOS skin, and file security prompts.
- **Gaming:** Game Bar, fullscreen and windowed-game optimizations, CPU/GPU priorities, hardware-accelerated GPU scheduling, VRR, Auto HDR, overlays, and Nvidia/AMD GPU tweaks.
- **MSI Mode and Services:** configure Message Signaled Interrupts (MSI) and interrupt priority on supported PCI devices, and inspect or toggle Windows services.
- **CPU affinity:** per-process CPU Set or affinity rules through `XOS-CpuService`, with presets for hybrid and multi-CCD CPUs.
- **Network and peripherals:** Wi-Fi, Bluetooth, VPN, adapter tweaks, Edge auto-install, WebView2 install/removal, USB power saving, printing, serial ports and clipboard features.
- **Apps and cleanup:** Chocolatey installs, AppX removal, startup entries, driver store cleanup and disk cleanup.
- **Updates:** update policy, delivery optimization, restart behaviour, Known Game List metadata and root certificates.
- **Repair:** network reset, shell folder repair, time sync, Windows or XOS service defaults, a diagnostic ZIP, and XOS uninstall.
- **Backup and monitoring:** JSON configuration export/import with a diff preview, and critical/error events from the System and Application logs.

Some changes need a restart. When they do, the app asks for one or restarts the PC.

</details>

<details>
<summary>Included components (XOS-CpuService, XSudo, Open-Shell skin) and Uninstall</summary>

- **XOS-CpuService:** XOS creates CPU rules and the service applies them via a scheduled task (`XOS CPU Service`) at sign-in. CPU Set is the default and works with most games and anti-cheat software. Affinity is stricter, but most anti-cheats block or override it, and it is limited to 64 logical processors. Presets cover P-cores/E-cores, 3D V-Cache and CCD layouts, and physical or logical cores. Manage rules and export/import from the **CPU Affinity** page.
- **XSudo:** XOS's own helper that runs programs as TrustedInstaller (`XSudo/`). The installer places it in `%ProgramFiles%\XSudo` with an "XSudo" Start menu shortcut. Its Explorer right-click entries (Run, Import and Open as TrustedInstaller) are off on a standalone install and enabled by the XOS playbook. Uninstalling XOS removes XSudo, its shortcut and its right-click entries; your saved list in `%AppData%\XSudo` is kept. See [XSudo's README](XSudo/README.md).
- **Open-Shell skin:** XOS ships its own skin for [Open-Shell](https://open-shell.github.io/Open-Shell-Menu/), `XOS.skin7`, in `Source/ToolkitRs/resources`, applied from the **Visuals** page.
- **Uninstall:** **Troubleshooting > Uninstall XOS** and the per-page restore controls return XOS-changed settings to Windows defaults. This does not restore your previous configuration, and removed Store apps have to be reinstalled by hand. Use XOS on a system you can reinstall if something goes wrong.

</details>

## Problems & Bug Reports

Read the [FAQ](docs/faq.md) first, then search [existing issues](https://github.com/imribiy/XOS/issues). To report a problem, open XOS's **Troubleshooting** page and click **Report a Problem**: it creates a diagnostic ZIP with personal details removed and opens a bug report with your XOS and Windows versions filled in. Drag the ZIP into the report; reports are public, so look through it first.

## Repository Layout

<details>
<summary>Folders in this repository (stable source on main, developer betas on dev)</summary>

| Folder | What it is |
|---|---|
| `docs` | Installation, ISO builder, FAQ and build guides |
| `Source/Playbook` | The XOS playbook: configuration and helper scripts built into XOS |
| `Source/ToolkitRs` | XOS desktop app (Rust + Slint) and the `XOS-CpuService` companion |
| `XSudo` | Elevation helper that runs programs as TrustedInstaller |
| `branding` | Wallpapers (`xos-modern-wallpaper.jpg`, `xos-legacy-wallpaper.jpg`, `xos-babyblue.jpg`, `xos_2026wallpaper.jpg`, `xos-florida.png`, `phone_wallpaper.jpg`) and source artwork (`XOS.psd`) |
| `.github` | Bug report form, code owners and funding links |

The XOS NVIDIA profile (`XOS.nip`) is in `Source/ToolkitRs/resources/Nvidia Profile Inspector` and is applied from the **Gaming** page. See [Building from Source](docs/building.md) to compile XOS yourself.

</details>

## Credits & License

<details>
<summary>Third-party credits and branding</summary>

- Nvidia Profile Inspector by Orbmu2k (MIT) and the Chocolatey installer (Apache 2.0) are bundled in the XOS installer; each keeps its own licence.
- `DefenderOFF.ps1` is based on LeanAndMean by AveYo (MIT).
- The playbook format comes from [AME Wizard](https://ameliorated.io) by Ameliorated; XOS runs it with its own engine.
- XSudo and the XOS Open-Shell skin are part of XOS and covered by the XOS license.
- The XOS name and logo belong to the project. Please do not use them for other projects or modified builds.

</details>

Copyright (c) 2026 XOS (imribiy). XOS is licensed under [CC BY-NC-ND 4.0](LICENSE): you may share it unchanged, with credit, for non-commercial purposes. You may not sell it, use it commercially, or distribute modified or rebranded versions.
