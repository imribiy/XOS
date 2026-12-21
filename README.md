# XOS

XOS is a Windows optimization suite for gaming and privacy. It removes bloat, turns off telemetry and background noise, and tunes Windows for low latency, while keeping every change reversible from the XOS app.

[![Support XOS on Ko-fi](https://ko-fi.com/img/githubbutton_sm.svg)](https://ko-fi.com/imribiy)

## Download

**[Get the latest XOS release](https://github.com/imribiy/XOS/releases/latest)**: download `XOS-Installer-<version>.exe`. Earlier releases are on the [releases page](https://github.com/imribiy/XOS/releases).

> [!WARNING]
> **Developer betas are for advanced users only.** New builds are tested first as betas: releases tagged `v<version>-beta` and marked Pre-release on the [releases page](https://github.com/imribiy/XOS/releases). They are tested only in virtual machines, not on real hardware: expect bugs, back up important files and keep a Windows setup USB at hand in case the system no longer starts. If you are not sure, use the stable release above. XOS updates itself on the channel you installed: a beta build offers newer betas, a stable build offers only stable releases.

Questions and bug reports go to GitHub issues; read [Problems](#problems) before opening one.

## The project

This repository holds everything public about XOS.

| Folder | What it is |
|---|---|
| `Source/Playbook` | The XOS playbook: the configuration and helper scripts XOS applies to Windows. It is built into XOS |
| `Source/ToolkitRs` | XOS, the desktop app for applying and undoing XOS tweaks one at a time, with the XOS-CpuService CPU affinity companion |
| `XSudo` | XSudo, the elevation helper that runs programs as TrustedInstaller |
| `.github` | Bug report form, code owners and funding links |

Developer betas live on the `dev` branch, stable source on `main`.

## Installation guide

Based on Naene's guide. Apply XOS to a stock Windows installation, ideally a fresh one. Don't run it over another optimization playbook or a modified ISO. You can apply a newer XOS release over an existing XOS installation.

The standard way is to install stock Windows and apply XOS from **XOS Setup** (steps 1 to 4). If you prefer installing Windows from a custom ISO, you can optionally build one yourself from your stock Windows ISO before step 2.

### 1. Before you start

1. **Get XOS.** Download `XOS-Installer-<version>.exe` from the [releases page](https://github.com/imribiy/XOS/releases/latest). It is the only file you need. If you reinstall Windows first, keep it on a USB drive.
2. **Pick a supported Windows version.** XOS installs only on these builds:
   - Windows 10 22H2 (build 19045)
   - Windows 11 23H2 (22631), 25H2 (26200) and 26H2 (26300)

   Any other version, including older Windows 10 releases, Windows 11 24H2 and the device-only Windows 11 26H1, is refused by XOS. Use the **Pro** edition if you can: on Home, Windows ignores the policy XOS uses to turn off automatic updates. XOS only tests Pro and Home editions.
3. **Get a stock ISO.** Download Windows from Microsoft: [Windows 11](https://www.microsoft.com/software-download/windows11) or [Windows 10](https://www.microsoft.com/software-download/windows10). Microsoft only offers the current release. For an older build, or if the Microsoft download fails, these sites offer stock images:
   - [MASSgrave](https://massgrave.dev/genuine-installation-media)
   - [OSclick](https://os.click/en) (downloads can be slow)
   - [RGadguard](https://files.rg-adguard.net/version/83fb91c9-107c-bdda-1ffc-2952d753a472)
   - [UUP dump](https://uupdump.net/)
   - [BobPony](https://bobpony.com/downloads/)
   - [Internet Archive](https://archive.org/details/english_windows_collection) (scroll down and use the side panel to browse the contents)

   Whichever source you use, pick one of the supported builds above.
4. **Choose how to install Windows:** from a USB drive made with Ventoy (recommended) or [Rufus](https://rufus.ie/en/), or without a USB drive using InstallWindowsWithoutUSB. [Installation and setup](#installation-and-setup) in the FAQ explains both and has a video guide for each. If you want to build a custom XOS ISO, do the optional step below before writing the ISO to a USB drive.

### Optional: Build an XOS ISO

> [!NOTE]
> **This step is optional.** You do not need to build an ISO to use XOS. Installing stock Windows and applying XOS afterwards (steps 2 and 3) is still the standard and recommended method. The ISO builder is included for users who prefer installing Windows from a pre-configured ISO.

> [!WARNING]
> **The ISO builder can still be unreliable.** As a best practice, also keep a separate clean stock Windows ISO on your USB stick and use Ventoy for a better chance of a smooth install and an easy fallback if the custom ISO fails.

**Video guide:**

https://github.com/user-attachments/assets/3d684883-2d65-4a4e-81f9-965100f6ae4f

1. **Open the ISO builder.** Install and run XOS on an existing 64-bit Windows PC, open **XOS Setup** in the sidebar, and switch **Mode** from **Install on this PC** to **Build an XOS ISO**.
2. **1. Source:** click **Choose ISO...** and select your stock 64-bit Windows ISO (one of the supported builds in step 1.2). Pick the **Edition** you want to keep (keeping one edition skips the edition and product key screens during setup and makes the ISO smaller; **Pro** is recommended if you have a license). Under **Playbook**, you can use the built-in playbook, click **Check for updates**, or load an `.apbx` file.
3. **2. Windows Setup:** optionally configure a local account (no Microsoft account or internet needed), bypass Windows 11 hardware checks (TPM, Secure Boot, RAM, CPU), skip the privacy and region screens, and set your computer name or time zone.
4. **3. Remove:** choose which apps and app groups XOS removes (Edge, OneDrive, Teams, WSL, Photos, Xbox, AI, built-in media codecs, built-in utilities, productivity and mail apps, Phone Link; untick any you want to keep), optionally tick **Remove XOS-removed apps from the image** to strip them offline, and choose any Windows components to remove. Removed components cannot be restored without reinstalling Windows. **Deep removal (risky)** is opt-in and uses unsupported servicing changes that can break cumulative updates and cannot be undone by XOS; keeping removals minimal and configuring features later from the XOS app is recommended.
5. **4. Add:** optionally select a **Drivers folder** and **Updates folder** (`.msu` or `.cab`) to integrate into the ISO, tick **Do not get drivers from Windows Update** if you want to block automatic driver downloads during setup, and choose any Windows features to turn on (such as `.NET Framework 3.5` or `DirectPlay`).
6. **5. Customize:** pick your remaining XOS system and behavior preferences (Defender, UAC, wallpaper, printing, and taskbar and Start Menu cleanup). Options already removed in step 3 are locked automatically.
7. **6. Build:** review the **Summary**, optionally enable **Clean up the component store (ResetBase)** to make the ISO smaller, click **Save as...** to pick the output `.iso` path (requires roughly 25 GB or more of free disk space), and click **Build an XOS ISO**. Building takes roughly 5 to 30 minutes depending on your hardware.

XOS never writes directly to a USB drive. Copy the built `.iso` onto a Ventoy USB drive (or write it with Rufus, or install it with InstallWindowsWithoutUSB) and install Windows from it. You do not need to download XOS or the playbook again: XOS installs and applies automatically on first sign-in, so you can skip step 3 and continue at [step 4](#4-after-installation).

### 2. Install Windows

1. **Stay offline.** Disconnect the network cable and don't join Wi-Fi before the first boot. This avoids updates during setup and lets you make a local account. If you want updates during setup, stay connected, but you will need the next step to avoid a Microsoft account.
2. **Create a local account.** (Skip if you pre-configured a local account in an XOS ISO.) On Windows 11, when setup asks for a network or a Microsoft account, press `Shift + F10` and run `start ms-cxh:localonly`, then create a local account. On older Windows 11 builds where that does nothing, run `oobe\bypassnro` instead; the PC restarts and offers "I don't have internet". On Windows 10, choose "Offline account" (or "Domain join instead" on Pro).
3. **Turn off Smart App Control** (Windows 11, stock install only): Windows Security > App & browser control > Smart App Control settings > Off. When it is on, it can block XOS, which has no paid signing certificate. Once off, Smart App Control can only be turned back on by reinstalling Windows.

### 3. Apply XOS

> Skip this step if you installed Windows from an XOS ISO built in the optional step above: XOS installs and applies automatically on first sign-in.

**Video guide:**

https://github.com/user-attachments/assets/0d2ae2e7-cd53-4f51-a7e7-e49f8a92c70a

1. Uninstall any third-party antivirus; XOS does not install while one is registered.
2. Run `XOS-Installer-<version>.exe` and open XOS. If your browser blocks the download, choose **Keep**, then **Keep anyway**; if Windows shows "Windows protected your PC", click **More info**, then **Run anyway**. Dismiss the notice on first launch with **OK**.
3. Open **XOS Setup** in XOS's sidebar (keep **Mode** set to **Install on this PC**). Under **Requirements**, click **Open Windows Security**, turn off **Real-time protection**, **Cloud-delivered protection** and **Tamper Protection**, and make sure **Smart App Control** is **Off** (Windows 11, step 2.3). Go back to XOS and click **Re-check**; every requirement must show **OK** (**Met**).
4. Optionally click **Check for updates** under **Playbook** if you are online, then pick your options (Defender, UAC, Edge, wallpaper, printing and the optional removals). The defaults suit most people.
5. Save your work, close your other apps and click **Install** (confirm with **Yes**). It takes roughly 5 to 20 minutes depending on your hardware; don't turn the PC off. Windows signs out and restarts by itself at the end, unless you untick **Restart automatically when finished**.

Already using XOS? The same page shows **Upgrade** when it has a newer playbook than the one on your PC. XOS also tells you when a new version of itself or of the playbook is out.

### 4. After installation

1. **Connect and set the clock.** Connect to the internet, set your time zone, and use **Sync now** under Settings > Time & language > Date & time.
2. **Install runtimes and apps.** In XOS, open **App Installer** and install everything under **Essential Runtimes**. If you removed Edge, install a browser from the same page.
3. **Choose an update policy.** XOS's **Updates** page has four modes:
   - **Normal** turns Windows Update fully back on. Choose it if you use the Microsoft Store or play on FACEIT or ESEA.
   - **Security Focused** delays feature upgrades and previews.
   - **Disabled**, the XOS default, stops automatic updates; you update yourself from Settings.
   - **Hard Disabled** also blocks the update services and can break the Microsoft Store. It is unavailable while a Microsoft account is signed in.

   Driver updates through Windows Update are a separate switch under **Driver & Store Updates**.
4. **Install your graphics driver.**
   - **NVIDIA:** install the latest driver from NVIDIA and choose a custom installation, or strip it down with [NVCleanstall](https://www.techpowerup.com/nvcleanstall/) (run it as administrator). If you need ShadowPlay, tick ShadowPlay in NVCleanstall and accept its component dependencies. Then open XOS's **Gaming** page and click **Apply XOS.nip** under NVIDIA Profile Inspector.
   - **AMD:** for RDNA2 (RX 6000) and older cards, [Radeon-ID drivers](https://rdn-id.com/) are a good choice. For newer cards, use AMD's latest driver, optionally trimmed with [Radeon Software Slimmer](https://github.com/GSDragoon/RadeonSoftwareSlimmer). Optionally, apply **Safe** under AMD Radeon GPU Tweaks on the **Gaming** page and restart. **Experimental** goes further and may not suit every system.

### Problems

Read the [FAQ](#faq) below, then search the [existing issues](https://github.com/imribiy/XOS/issues), since your question may already be answered. To report a problem, click **Report a Problem** on XOS's **Troubleshooting** page: it creates a diagnostic bundle with personal details removed and opens a bug report with your XOS and Windows versions filled in. Drag the ZIP into the report; reports are public, so look through it first.

## FAQ

### Installation and setup

**Is there a guide for installing XOS and what to do afterwards?**
XOS is not meant for beginners. If you want to try anyway, follow the [installation guide](#installation-guide) above. These community guides help too:

- [Fernbacher's guide](https://forged-blog.vercel.app/#/post/how-to-install-a-custom-windows-iso)
- [Cyanide's video guide](https://www.youtube.com/watch?v=FbkBdWbCXx8). It shows ReviOS, but the first 20 minutes, a clean Windows installation from a stock image, are the same for XOS.

**Which tool should I use to write the Windows ISO to a USB drive?**
[Ventoy](https://www.ventoy.net/en/download.html) rather than Rufus. It is faster, and one USB drive can hold several ISO files plus your own data. Video guide, preparing a USB drive with Ventoy:

https://github.com/user-attachments/assets/ab9c1a1c-6c76-4b11-a40c-1acec17bbea5

**Can I install Windows without a USB drive?**
If you dual-boot, [InstallWindowsWithoutUSB](https://github.com/imribiy/InstallWindowsWithoutUSB) is the fastest and easiest way. Video guide:

https://github.com/user-attachments/assets/29b0c219-ed0b-4ef0-baef-7e72aed6499c

**Why a playbook instead of a custom ISO?**
A playbook is a script that XOS runs on your own installation of stock Windows; it applies all of XOS's optimizations, removals and tweaks in one go. Because Windows itself is untouched, drivers and Windows Update work far better than on a modified ISO, and both Home and Pro editions are supported. The trade-off is that stock Windows installs some extra apps and drivers of its own before you apply XOS. XOS does not ship pre-built ISOs, and applying the playbook to stock Windows is still the recommended way. If you prefer installing from a custom ISO, you can optionally build one yourself from your stock Windows image using **Build an XOS ISO** in **XOS Setup** (see [Optional: Build an XOS ISO](#optional-build-an-xos-iso)).

**Can I update XOS without reinstalling Windows?**
Yes. Update XOS when it offers a new version, then open **XOS Setup** and click **Upgrade** to apply the newer playbook over your current installation. Running it again also helps after a large Windows update, which can reset some settings or bring back removed apps.

**I installed XOS with AME Wizard. What changes for me?**
You don't need AME Wizard any more: XOS now installs and upgrades itself. Install the newest `XOS-Installer-<version>.exe` over your current XOS, open **XOS Setup** and click **Upgrade**. Your Windows stays as it is; don't uninstall anything first.

**What are the `XOS-Playbook-<version>.apbx` files?**
A new playbook released without a new version of XOS. XOS offers and downloads them itself, so you normally don't need to. They are for XOS only, through **Load .apbx...** on the **XOS Setup** page; AME Wizard would apply them without installing XOS.

**Where is the source?**
In this repository, under the [license](#license) below. [Building from source](#building-from-source) explains how to compile it.

### Drivers and broken features

**My internet, Bluetooth or second monitor doesn't work.**
XOS pauses Windows Update, so Windows doesn't install drivers for you. Either download the drivers yourself from your motherboard maker's site (or your laptop or prebuilt PC's model page), or open XOS's **Updates** page and turn on Windows Update with **Driver & Store Updates**.

**A Windows feature is missing or broken.**
This is usually a disabled service. If the feature isn't on the unsupported list, open XOS's **Troubleshooting** page, choose **Windows Defaults** under Restore Service Defaults, and restart your PC.

**An app's pop-ups, overlay or new-message alerts don't show.**
Most apps with overlays or pop-ups need **Notifications** or **Background Apps**, both on XOS's **System** page; browsers in particular. Restart after changing either.

- **Notifications:** NVIDIA App, WhatsApp, Clipboard History, Xbox Game Bar, the Xbox app, and Windows' own reminder and timer apps.
- **Background Apps:** WhatsApp, Telegram, Signal Desktop, Microsoft Teams and Discord (for message pop-ups while it is closed).
- **Xbox Game Bar** also needs **Enable Game Bar Only** under **Game Bar & Full Screen Mode** on the **Gaming** page.

**An app won't start or shows an empty window.**
Many apps need the Microsoft Edge WebView2 Runtime, among them the Microsoft Store, Microsoft Teams, Outlook, WhatsApp, Discord and Spotify. Install **Edge WebView2 Runtime** from **Essential Runtimes** on XOS's **App Installer** page, or get it from [Microsoft](https://developer.microsoft.com/en-us/microsoft-edge/webview2).

**A script or app complains that it is running as administrator.**
With User Account Control off, every program you start runs with administrator rights. Some PowerShell commands refuse that; Spicetify is a known case. Turn on **User Account Control (UAC)** on XOS's **System** page and restart.

**My Xbox controller doesn't work over Bluetooth.**
Click **Enable Bluetooth** on XOS's **Network** page, install your Bluetooth driver and restart. If the controller still doesn't work, install or update [Xbox Accessories](https://apps.microsoft.com/detail/9nblggh30xj3) from the Microsoft Store (see the Microsoft Store answer below if the Store doesn't open).

**My laptop's touchpad or another built-in device doesn't work.**
Click **Enable Serial Ports** on XOS's **Peripherals** page and enable **Power Savings** on the **System** page, then restart your PC.

**The Microsoft Store doesn't work.**
Choose **Normal** on XOS's **Updates** page and restart your PC. On Windows 11 23H2 this can take several tries; the Store is more reliable on 25H2.

### Performance and tweaking (what not to do)

**Can I add other tweak packs or .reg files?**
No. Tweak packs and random `.reg` files conflict with XOS's own changes, and systems running them get no support. Use the options in XOS.

**Which Windows version is best?**
Choose Windows 11 if any of these apply:

- A Ryzen processor with more than one CCX (Ryzen 9, or the 1000, 2000 and 3000 series)
- An Intel processor with E-cores enabled
- You play modern AAA games
- Your mouse or keyboard polls faster than 1000 Hz

For anything else, test yourself or ask people with similar hardware.

**Should I run `sfc /scannow` or use System Restore?**
Never. Both are unreliable and are likely to break XOS's changes. If your system breaks, back up your files and reinstall Windows.

### Games and anti-cheat

**Can I play on FACEIT or ESEA?**
Yes, but both require the latest Windows security updates. Use a current Windows release (Windows 11 25H2 or newer) with every update installed.

**Valorant, FACEIT, Fortnite or FiveM asks for VBS, HVCI or Core Isolation.**
Go through this checklist in order; each step needs the one before it.

1. **TPM 2.0** is enabled in your BIOS (often called fTPM on AMD or PTT on Intel).
2. **BIOS mode is UEFI**, not Legacy or CSM. If it is Legacy, check whether your Windows drive is MBR or GPT (Disk Management, the disk's Properties, Volumes tab). An MBR drive must be converted to GPT first (Windows' `mbr2gpt` tool); then switch the BIOS to UEFI. Don't change Secure Boot settings until the BIOS mode is UEFI.
3. **Secure Boot** is enabled in your BIOS.
4. **CPU virtualization** (SVM on AMD, VT-x on Intel) and **IOMMU** (on Intel boards often listed as VT-d) are enabled in your BIOS.
5. Turn on **Virtualization-Based Security (VBS)** and then **Memory Integrity (HVCI)** on XOS's **System** page, and restart your PC.

**FiveM doesn't start or doesn't work properly.**
FiveM needs some services that XOS turns off. Click **Enable FiveM Services** on XOS's **Gaming** page and restart. If it still fails, also enable **GPU & Network Monitoring** and **System Usage & Diagnostics Reporting** on the **System** page.

## What XOS does

Most items show their current state and have their own apply, enable, disable or restore control. You can undo one change without resetting the rest. The app is written in Rust with a [Slint](https://slint.dev) interface and asks for administrator rights on launch.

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

### XOS-CpuService

XOS creates the CPU rules and the service applies them. A scheduled task named `XOS CPU Service` starts it at sign-in with elevated rights, and it polls for matching processes. CPU Set is the default and works with most games and anti-cheat software. Affinity is stricter, but most anti-cheats block or override it, and it is limited to 64 logical processors. Presets cover P-cores/E-cores, 3D V-Cache and CCD layouts, and physical or logical cores. Turn the service on or off and export or import rules from the CPU Affinity page.

### XSudo

XSudo is XOS's own helper that runs programs as TrustedInstaller; its source is in `XSudo`. The installer puts it in `%ProgramFiles%\XSudo` with an "XSudo" Start menu shortcut. Its Explorer right-click entries (Run, Import and Open as TrustedInstaller) are off on a standalone install; turn them on in XSudo's Options menu. The XOS playbook turns them on. Uninstalling XOS removes XSudo, its shortcut and its right-click entries; your saved XSudo list in `%AppData%\XSudo` is kept. [XSudo's README](XSudo/README.md) has the details.

### Open-Shell skin

XOS ships its own skin for [Open-Shell](https://open-shell.github.io/Open-Shell-Menu/), `XOS.skin7`, in `Source/ToolkitRs/resources`. The Visuals page applies it. The skin is part of XOS and covered by the XOS license.

### Uninstall

XOS's **Troubleshooting > Uninstall XOS** and the restore controls on each page return XOS-changed settings to Windows defaults. That does not restore your previous configuration, and removed Store apps have to be reinstalled by hand. XOS writes to services, drivers, scheduled tasks and the registry: use it on a system you can reinstall if something goes wrong.

## Building from source

Install:

- [Rust](https://rustup.rs) (stable, MSVC toolchain)
- Visual Studio 2022 Build Tools with the C++ workload (linker and Windows SDK)
- [Inno Setup 6](https://jrsoftware.org/isinfo.php), for the installer only

Third-party files are not in the repository. XOS embeds them at compile time, so add them first:

| File | Source | Put it in |
|---|---|---|
| `nvidiaProfileInspector.exe`, `nvidiaProfileInspector.exe.config`, `Reference.xml` | [Nvidia Profile Inspector](https://github.com/Orbmu2k/nvidiaProfileInspector) | `Source/ToolkitRs/resources/Nvidia Profile Inspector/` |
| `chocolatey-2.7.1.0.msi` (installer only) | [Chocolatey](https://chocolatey.org/install) | `Source/ToolkitRs/resources/` |

`Source/Playbook/Executables/XSudo.exe` is XSudo as built from `XSudo`; to rebuild it, run `XSudo\build.ps1 -Install`. The build embeds the whole `Source/Playbook` folder in the app. Then, from `Source/ToolkitRs`:

```powershell
cargo build --release --locked -p xos-toolkit -p xos-cpuservice
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" installer.iss
```

The executables land in `target\release`, the installer in `target\installer`.

## Branding

Wallpapers (`xos-modern-wallpaper.jpg`, `xos-legacy-wallpaper.jpg`, `xos-babyblue.jpg`, `xos_2026wallpaper.jpg`, `xos-florida.png`, `phone_wallpaper.jpg`) and the source artwork (`XOS.psd`) are in [`branding/`](branding/). The XOS NVIDIA profile (`XOS.nip`) is in `Source/ToolkitRs/resources/Nvidia Profile Inspector`; XOS applies it from the Gaming page.

The XOS name and logo belong to the project. Please don't use them for other projects or modified builds.

## Credits

- Nvidia Profile Inspector by Orbmu2k (MIT) and the Chocolatey installer (Apache 2.0) are bundled in the XOS installer; each keeps its own licence.
- `DefenderOFF.ps1` is based on LeanAndMean by AveYo (MIT).
- The playbook format comes from [AME Wizard](https://ameliorated.io) by Ameliorated; XOS runs it with its own engine.
- XSudo and the XOS Open-Shell skin are part of XOS and covered by the XOS license.

## License

Copyright (c) 2026 XOS (imribiy). XOS is licensed under [CC BY-NC-ND 4.0](LICENSE): you may share it unchanged, with credit, for non-commercial purposes. You may not sell it, use it commercially, or distribute modified or rebranded versions.
