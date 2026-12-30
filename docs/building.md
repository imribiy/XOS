# Building from Source

## Prerequisites

Install:

- [Rust](https://rustup.rs) (stable, MSVC toolchain)
- Visual Studio 2022 Build Tools with the C++ workload (linker and Windows SDK)
- [Inno Setup 6](https://jrsoftware.org/isinfo.php), for the installer only

## Third-party files

Third-party files are not in the repository. XOS embeds them at compile time, so add them first:

| File | Source | Put it in |
|---|---|---|
| `nvidiaProfileInspector.exe`, `nvidiaProfileInspector.exe.config`, `Reference.xml` | [Nvidia Profile Inspector](https://github.com/Orbmu2k/nvidiaProfileInspector) | `Source/ToolkitRs/resources/Nvidia Profile Inspector/` |
| `chocolatey-2.7.1.0.msi` (installer only) | [Chocolatey](https://chocolatey.org/install) | `Source/ToolkitRs/resources/` |

## Build

`Source/Playbook/Executables/XSudo.exe` is XSudo as built from `XSudo`; to rebuild it, run `XSudo\build.ps1 -Install`.

The build embeds the whole `Source/Playbook` folder in the app. From `Source/ToolkitRs`:

```powershell
cargo build --release --locked -p xos-toolkit -p xos-cpuservice
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" installer.iss
```

The executables land in `target\release`, and the installer lands in `target\installer`.
