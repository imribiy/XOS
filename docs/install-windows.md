# Installing Stock Windows

Apply XOS to a stock Windows installation, ideally a fresh one. Do not run XOS over another optimization playbook or a modified ISO.

> [!NOTE]
> Prefer installing Windows from a pre-configured XOS ISO instead of applying XOS afterwards? See the optional [ISO Builder guide](iso-builder.md) before writing your ISO to a USB drive.

## 1. Check supported Windows builds

XOS installs only on these builds:

- Windows 10 22H2 (build 19045)
- Windows 11 23H2 (22631), 25H2 (26200) and 26H2 (26300)

Any other version, including older Windows 10 releases, Windows 11 24H2 and the device-only Windows 11 26H1, is refused by XOS.

Use the **Pro** edition if you can: on Home, Windows ignores the policy XOS uses to turn off automatic updates. XOS only tests Pro and Home editions.

<details>
<summary>Which Windows version should I choose?</summary>

Choose Windows 11 if any of these apply:

- A Ryzen processor with more than one CCX (Ryzen 9, or the 1000, 2000 and 3000 series)
- An Intel processor with E-cores enabled
- You play modern AAA games
- Your mouse or keyboard polls faster than 1000 Hz

For anything else, test yourself or ask people with similar hardware.

</details>

## 2. Download XOS and a stock Windows ISO

1. Download `XOS-Installer-<version>.exe` from the [latest release](https://github.com/imribiy/XOS/releases/latest) and copy it to your USB drive so it is ready after reinstalling Windows.
2. Download a stock Windows ISO from Microsoft: [Windows 11](https://www.microsoft.com/software-download/windows11) or [Windows 10](https://www.microsoft.com/software-download/windows10).

<details>
<summary>Alternative stock ISO download sources (older supported builds or if Microsoft fails)</summary>

Microsoft only offers the current release. For an older supported build, or if the Microsoft download fails, these sites offer stock images:

- [MASSgrave](https://massgrave.dev/genuine-installation-media)
- [OSclick](https://os.click/en) (downloads can be slow)
- [RGadguard](https://files.rg-adguard.net/version/83fb91c9-107c-bdda-1ffc-2952d753a472)
- [UUP dump](https://uupdump.net/)
- [BobPony](https://bobpony.com/downloads/)
- [Internet Archive](https://archive.org/details/english_windows_collection) (scroll down and use the side panel to browse the contents)

Whichever source you use, pick one of the supported builds listed in step 1.

</details>

## 3. Prepare installation media

Choose one of the methods below to boot the Windows installer.

<details>
<summary>Option A: USB drive with Ventoy (recommended) or Rufus</summary>

[Ventoy](https://www.ventoy.net/en/download.html) is recommended over [Rufus](https://rufus.ie/en/). It is faster, and one USB drive can hold several ISO files plus your own files (such as `XOS-Installer-<version>.exe`).

**Video guide (preparing a USB drive with Ventoy):**

https://github.com/user-attachments/assets/ab9c1a1c-6c76-4b11-a40c-1acec17bbea5

</details>

<details>
<summary>Option B: Install Windows without a USB drive (dual-boot)</summary>

If you dual-boot, [InstallWindowsWithoutUSB](https://github.com/imribiy/InstallWindowsWithoutUSB) is the fastest and easiest way.

**Video guide:**

https://github.com/user-attachments/assets/29b0c219-ed0b-4ef0-baef-7e72aed6499c

</details>

<details>
<summary>Community Windows installation guides</summary>

- [Fernbacher's guide](https://forged-blog.vercel.app/#/post/how-to-install-a-custom-windows-iso)
- [Cyanide's video guide](https://www.youtube.com/watch?v=FbkBdWbCXx8) (shows ReviOS, but the first 20 minutes, a clean Windows installation from a stock image, are the same for XOS)

</details>

## 4. Install Windows

1. **Stay offline.** Disconnect the network cable and do not join Wi-Fi before the first boot. This avoids updates during setup and lets you create a local account. If you want updates during setup, stay connected, but you will need step 2 below to avoid a Microsoft account.
2. **Create a local account.** (Skip if you pre-configured a local account in an XOS ISO.)
   - **Windows 11:** when setup asks for a network or a Microsoft account, press `Shift + F10` and run `start ms-cxh:localonly`, then create a local account. On older Windows 11 builds where that does nothing, run `oobe\bypassnro` instead; the PC restarts and offers "I don't have internet".
   - **Windows 10:** choose "Offline account" (or "Domain join instead" on Pro).
3. **Turn off Smart App Control** (Windows 11, stock install only): open **Windows Security > App & browser control > Smart App Control settings** and set it to **Off**. When it is on, it can block XOS, which has no paid signing certificate. Once off, Smart App Control can only be turned back on by reinstalling Windows.

## Next step

- Installed stock Windows? Continue to [Applying XOS and Post-Install Setup](install-xos.md).
- Installed from a custom XOS ISO? XOS installs and applies automatically on first sign-in; skip straight to [After installation](install-xos.md#after-installation).
