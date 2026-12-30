# Applying XOS and Post-Install Setup

Based on Naene's guide. If you have not installed stock Windows yet, start with [Installing Stock Windows](install-windows.md).

> [!NOTE]
> Installed Windows from a custom XOS ISO? XOS installs and applies automatically on first sign-in. Skip straight to [After installation](#after-installation).

## Apply XOS

<details>
<summary>Video guide: Applying XOS</summary>

https://github.com/user-attachments/assets/0d2ae2e7-cd53-4f51-a7e7-e49f8a92c70a

</details>

1. **Uninstall any third-party antivirus.** XOS does not install while one is registered.
2. **Install and open XOS.** Run `XOS-Installer-<version>.exe`.
   - If your browser blocks the download, choose **Keep**, then **Keep anyway**.
   - If Windows shows "Windows protected your PC", click **More info**, then **Run anyway**.
   - Dismiss the notice on first launch with **OK**.
3. **Meet the requirements.** Open **XOS Setup** in XOS's sidebar (keep **Mode** set to **Install on this PC**). Under **Requirements**, click **Open Windows Security**, turn off **Real-time protection**, **Cloud-delivered protection** and **Tamper Protection**, and make sure **Smart App Control** is **Off** (Windows 11). Go back to XOS and click **Re-check**; every requirement must show **OK** (**Met**).
4. **Pick your options.** Optionally click **Check for updates** under **Playbook** if you are online, then pick your options (Defender, UAC, Edge, wallpaper, printing and optional removals). The defaults suit most people.
5. **Run the installation.** Save your work, close your other apps and click **Install** (confirm with **Yes**). It takes roughly 5 to 20 minutes depending on your hardware; do not turn the PC off. Windows signs out and restarts by itself at the end, unless you untick **Restart automatically when finished**.

<details>
<summary>Upgrading an existing XOS installation (or migrating from AME Wizard)</summary>

- **Already using XOS?** Update XOS when it offers a new version, then open **XOS Setup** and click **Upgrade** to apply the newer playbook over your current installation. Running it again also helps after a large Windows update, which can reset some settings or bring back removed apps.
- **Installed XOS with AME Wizard?** You do not need AME Wizard any more: XOS now installs and upgrades itself. Install the newest `XOS-Installer-<version>.exe` over your current XOS, open **XOS Setup** and click **Upgrade**. Your Windows stays as it is; do not uninstall anything first.

</details>

## After installation

1. **Connect and set the clock.** Connect to the internet, set your time zone, and click **Sync now** under **Settings > Time & language > Date & time**.
2. **Install runtimes and apps.** In XOS, open **App Installer** and install everything under **Essential Runtimes**. If you removed Edge, install a browser from the same page.
3. **Choose an update policy.** Open XOS's **Updates** page and pick one of the four modes:
   - **Normal:** turns Windows Update fully back on. Choose this if you use the Microsoft Store or play on FACEIT or ESEA.
   - **Security Focused:** delays feature upgrades and previews.
   - **Disabled** (XOS default): stops automatic updates; you update yourself from Settings.
   - **Hard Disabled:** also blocks the update services and can break the Microsoft Store. Unavailable while a Microsoft account is signed in.

   Driver updates through Windows Update are a separate switch under **Driver & Store Updates**.
4. **Install your graphics driver.**
   - **NVIDIA:** install the latest driver from NVIDIA and choose a custom installation, or strip it down with [NVCleanstall](https://www.techpowerup.com/nvcleanstall/) (run it as administrator). If you need ShadowPlay, tick ShadowPlay in NVCleanstall and accept its component dependencies. Then open XOS's **Gaming** page and click **Apply XOS.nip** under NVIDIA Profile Inspector.
   - **AMD:** for RDNA2 (RX 6000) and older cards, [Radeon-ID drivers](https://rdn-id.com/) are a good choice. For newer cards, use AMD's latest driver, optionally trimmed with [Radeon Software Slimmer](https://github.com/GSDragoon/RadeonSoftwareSlimmer). Optionally, apply **Safe** under AMD Radeon GPU Tweaks on the **Gaming** page and restart. **Experimental** goes further and may not suit every system.

## Need help?

Check the [FAQ](faq.md) first, then search [existing issues](https://github.com/imribiy/XOS/issues). To report a bug, open XOS's **Troubleshooting** page and click **Report a Problem**.
