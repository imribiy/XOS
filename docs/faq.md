# Frequently Asked Questions

Click any question below to expand the answer.

## Installation and setup

<details>
<summary>Is there a guide for installing XOS and what to do afterwards?</summary>

XOS is not meant for beginners. If you want to try anyway, follow [Installing Stock Windows](install-windows.md) and [Applying XOS and Post-Install Setup](install-xos.md). These community guides help too:

- [Fernbacher's guide](https://forged-blog.vercel.app/#/post/how-to-install-a-custom-windows-iso)
- [Cyanide's video guide](https://www.youtube.com/watch?v=FbkBdWbCXx8) (shows ReviOS, but the first 20 minutes, a clean Windows installation from a stock image, are the same for XOS)

</details>

<details>
<summary>Which tool should I use to write the Windows ISO to a USB drive?</summary>

[Ventoy](https://www.ventoy.net/en/download.html) rather than [Rufus](https://rufus.ie/en/). It is faster, and one USB drive can hold several ISO files plus your own data. See the Ventoy video guide in [Installing Stock Windows](install-windows.md#3-prepare-installation-media).

</details>

<details>
<summary>Can I install Windows without a USB drive?</summary>

If you dual-boot, [InstallWindowsWithoutUSB](https://github.com/imribiy/InstallWindowsWithoutUSB) is the fastest and easiest way. See the video guide in [Installing Stock Windows](install-windows.md#3-prepare-installation-media).

</details>

<details>
<summary>Why a playbook instead of a custom ISO?</summary>

A playbook is a script that XOS runs on your own installation of stock Windows; it applies all of XOS's optimizations, removals and tweaks in one go. Because Windows itself is untouched, drivers and Windows Update work far better than on a modified ISO, and both Home and Pro editions are supported. The trade-off is that stock Windows installs some extra apps and drivers of its own before you apply XOS.

XOS does not ship pre-built ISOs, and applying the playbook to stock Windows is still the recommended way. If you prefer installing from a custom ISO, you can optionally build one yourself from your stock Windows image using **Build an XOS ISO** in **XOS Setup** (see the [ISO Builder guide](iso-builder.md)).

</details>

<details>
<summary>Can I update XOS without reinstalling Windows?</summary>

Yes. Update XOS when it offers a new version, then open **XOS Setup** and click **Upgrade** to apply the newer playbook over your current installation. Running it again also helps after a large Windows update, which can reset some settings or bring back removed apps.

</details>

<details>
<summary>I installed XOS with AME Wizard. What changes for me?</summary>

You do not need AME Wizard any more: XOS now installs and upgrades itself. Install the newest `XOS-Installer-<version>.exe` over your current XOS, open **XOS Setup** and click **Upgrade**. Your Windows stays as it is; do not uninstall anything first.

</details>

<details>
<summary>What are the XOS-Playbook-&lt;version&gt;.apbx files?</summary>

A new playbook released without a new version of XOS. XOS offers and downloads them itself, so you normally do not need to. They are for XOS only, through **Load .apbx...** on the **XOS Setup** page; AME Wizard would apply them without installing XOS.

</details>

<details>
<summary>Where is the source?</summary>

In this repository, under the [CC BY-NC-ND 4.0 license](../LICENSE). [Building from source](building.md) explains how to compile it.

</details>

## Drivers and broken features

<details>
<summary>My internet, Bluetooth or second monitor doesn't work.</summary>

XOS pauses Windows Update, so Windows does not install drivers for you. Either download the drivers yourself from your motherboard maker's site (or your laptop or prebuilt PC's model page), or open XOS's **Updates** page and turn on Windows Update with **Driver & Store Updates**.

</details>

<details>
<summary>A Windows feature is missing or broken.</summary>

This is usually a disabled service. If the feature is not on the unsupported list, open XOS's **Troubleshooting** page, choose **Windows Defaults** under Restore Service Defaults, and restart your PC.

</details>

<details>
<summary>An app's pop-ups, overlay or new-message alerts don't show.</summary>

Most apps with overlays or pop-ups need **Notifications** or **Background Apps**, both on XOS's **System** page; browsers in particular. Restart after changing either.

- **Notifications:** NVIDIA App, WhatsApp, Clipboard History, Xbox Game Bar, the Xbox app, and Windows' own reminder and timer apps.
- **Background Apps:** WhatsApp, Telegram, Signal Desktop, Microsoft Teams and Discord (for message pop-ups while it is closed).
- **Xbox Game Bar** also needs **Enable Game Bar Only** under **Game Bar & Full Screen Mode** on the **Gaming** page.

</details>

<details>
<summary>An app won't start or shows an empty window.</summary>

Many apps need the Microsoft Edge WebView2 Runtime, among them the Microsoft Store, Microsoft Teams, Outlook, WhatsApp, Discord and Spotify. Install **Edge WebView2 Runtime** from **Essential Runtimes** on XOS's **App Installer** page, or get it from [Microsoft](https://developer.microsoft.com/en-us/microsoft-edge/webview2).

</details>

<details>
<summary>A script or app complains that it is running as administrator.</summary>

With User Account Control off, every program you start runs with administrator rights. Some PowerShell commands refuse that; Spicetify is a known case. Turn on **User Account Control (UAC)** on XOS's **System** page and restart.

</details>

<details>
<summary>My Xbox controller doesn't work over Bluetooth.</summary>

Click **Enable Bluetooth** on XOS's **Network** page, install your Bluetooth driver and restart. If the controller still does not work, install or update [Xbox Accessories](https://apps.microsoft.com/detail/9nblggh30xj3) from the Microsoft Store (see "The Microsoft Store doesn't work" below if the Store does not open).

</details>

<details>
<summary>My laptop's touchpad or another built-in device doesn't work.</summary>

Click **Enable Serial Ports** on XOS's **Peripherals** page and enable **Power Savings** on the **System** page, then restart your PC.

</details>

<details>
<summary>The Microsoft Store doesn't work.</summary>

Choose **Normal** on XOS's **Updates** page and restart your PC. On Windows 11 23H2 this can take several tries; the Store is more reliable on 25H2.

</details>

## Performance and tweaking (what not to do)

<details>
<summary>Can I add other tweak packs or .reg files?</summary>

No. Tweak packs and random `.reg` files conflict with XOS's own changes, and systems running them get no support. Use the options in XOS.

</details>

<details>
<summary>Which Windows version is best?</summary>

Choose Windows 11 if any of these apply:

- A Ryzen processor with more than one CCX (Ryzen 9, or the 1000, 2000 and 3000 series)
- An Intel processor with E-cores enabled
- You play modern AAA games
- Your mouse or keyboard polls faster than 1000 Hz

For anything else, test yourself or ask people with similar hardware.

</details>

<details>
<summary>Should I run sfc /scannow or use System Restore?</summary>

Never. Both are unreliable and are likely to break XOS's changes. If your system breaks, back up your files and reinstall Windows.

</details>

## Games and anti-cheat

<details>
<summary>Can I play on FACEIT or ESEA?</summary>

Yes, but both require the latest Windows security updates. Use a current Windows release (Windows 11 25H2 or newer) with every update installed.

</details>

<details>
<summary>Valorant, FACEIT, Fortnite or FiveM asks for VBS, HVCI or Core Isolation.</summary>

Go through this checklist in order; each step needs the one before it.

1. **TPM 2.0** is enabled in your BIOS (often called fTPM on AMD or PTT on Intel).
2. **BIOS mode is UEFI**, not Legacy or CSM. If it is Legacy, check whether your Windows drive is MBR or GPT (Disk Management, the disk's Properties, Volumes tab). An MBR drive must be converted to GPT first (Windows' `mbr2gpt` tool); then switch the BIOS to UEFI. Do not change Secure Boot settings until the BIOS mode is UEFI.
3. **Secure Boot** is enabled in your BIOS.
4. **CPU virtualization** (SVM on AMD, VT-x on Intel) and **IOMMU** (on Intel boards often listed as VT-d) are enabled in your BIOS.
5. Turn on **Virtualization-Based Security (VBS)** and then **Memory Integrity (HVCI)** on XOS's **System** page, and restart your PC.

</details>

<details>
<summary>FiveM doesn't start or doesn't work properly.</summary>

FiveM needs some services that XOS turns off. Click **Enable FiveM Services** on XOS's **Gaming** page and restart. If it still fails, also enable **GPU & Network Monitoring** and **System Usage & Diagnostics Reporting** on the **System** page.

</details>
