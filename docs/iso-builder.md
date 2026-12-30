# Optional: Build an XOS ISO

> [!NOTE]
> **This step is optional.** You do not need to build an ISO to use XOS. Installing stock Windows and applying XOS afterwards ([Installing Stock Windows](install-windows.md) and [Applying XOS](install-xos.md)) is still the standard and recommended method. The ISO builder is included for users who prefer installing Windows from a pre-configured ISO.

> [!WARNING]
> **The ISO builder can still be unreliable.** As a best practice, also keep a separate clean stock Windows ISO on your USB stick and use Ventoy for a better chance of a smooth install and an easy fallback if the custom ISO fails.

<details>
<summary>Video guide: Building an XOS ISO</summary>

https://github.com/user-attachments/assets/3d684883-2d65-4a4e-81f9-965100f6ae4f

</details>

## Steps

1. **Open the ISO builder.** Install and run XOS on an existing 64-bit Windows PC, open **XOS Setup** in the sidebar, and switch **Mode** from **Install on this PC** to **Build an XOS ISO**.
2. **1. Source:** click **Choose ISO...** and select your stock 64-bit Windows ISO (one of the [supported builds](install-windows.md#1-check-supported-windows-builds)). Pick the **Edition** you want to keep (keeping one edition skips the edition and product key screens during setup and makes the ISO smaller; **Pro** is recommended if you have a license). Under **Playbook**, you can use the built-in playbook, click **Check for updates**, or load an `.apbx` file.
3. **2. Windows Setup:** optionally configure a local account (no Microsoft account or internet needed), bypass Windows 11 hardware checks (TPM, Secure Boot, RAM, CPU), skip the privacy and region screens, and set your computer name or time zone.
4. **3. Remove:** choose which apps and app groups XOS removes (Edge, OneDrive, Teams, WSL, Photos, Xbox, AI, built-in media codecs, built-in utilities, productivity and mail apps, Phone Link; untick any you want to keep), optionally tick **Remove XOS-removed apps from the image** to strip them offline, and choose any Windows components to remove. Removed components cannot be restored without reinstalling Windows. **Deep removal (risky)** is opt-in and uses unsupported servicing changes that can break cumulative updates and cannot be undone by XOS; keeping removals minimal and configuring features later from the XOS app is recommended.
5. **4. Add:** optionally select a **Drivers folder** and **Updates folder** (`.msu` or `.cab`) to integrate into the ISO, tick **Do not get drivers from Windows Update** if you want to block automatic driver downloads during setup, and choose any Windows features to turn on (such as `.NET Framework 3.5` or `DirectPlay`).
6. **5. Customize:** pick your remaining XOS system and behavior preferences (Defender, UAC, wallpaper, printing, and taskbar and Start Menu cleanup). Options already removed in step 3 are locked automatically.
7. **6. Build:** review the **Summary**, optionally enable **Clean up the component store (ResetBase)** to make the ISO smaller, click **Save as...** to pick the output `.iso` path (requires roughly 25 GB or more of free disk space), and click **Build an XOS ISO**. Building takes roughly 5 to 30 minutes depending on your hardware.

## Installing from your XOS ISO

XOS never writes directly to a USB drive. Copy the built `.iso` onto a Ventoy USB drive (or write it with Rufus, or install it with InstallWindowsWithoutUSB; see [Prepare installation media](install-windows.md#3-prepare-installation-media)) and install Windows from it.

You do not need to download XOS or the playbook again: XOS installs and applies automatically on first sign-in. Once Windows finishes setting up, continue at [After installation](install-xos.md#after-installation).
