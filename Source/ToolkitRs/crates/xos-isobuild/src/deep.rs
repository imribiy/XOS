use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

use crate::dism::{self, NamedState};
use crate::hive::OfflineHive;
use crate::job::Ctx;

#[derive(Debug, Clone, Copy)]
pub struct DeepComponent {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub breaks: &'static str,
    pub packages: &'static [&'static str],
    pub appx: &'static [&'static str],
    pub inbox_apps: &'static [&'static str],
    pub paths: &'static [&'static str],
    pub software_keys: &'static [&'static str],
    pub services: &'static [&'static str],
}

const NONE: &[&str] = &[];

pub const CATALOG: &[DeepComponent] = &[
    DeepComponent {
        id: "defender",
        title: "Microsoft Defender Antivirus, completely",
        description: "Removes Defender's packages, files, drivers and every Defender service (also Security Center, the Windows Security service and Web Threat Defense) instead of only turning Defender off. The Windows Security app itself stays installed because Windows does not let it be removed, but it no longer works.",
        breaks: "Windows has no antivirus until you install one. The Windows Security app no longer works (its firewall and device security pages too; the firewall itself keeps running), programs that ask Security Center for the antivirus state get no answer, the Defender switch in XOS cannot turn Defender back on, and cumulative updates may fail or bring parts of Defender back. Only a reinstall from an ISO built without this brings it back.",
        packages: &["Windows-Defender-*", "Windows-Shield-Provider-Core*"],
        appx: NONE,
        inbox_apps: NONE,
        paths: &[
            "Program Files\\Windows Defender",
            "Program Files\\Windows Defender Advanced Threat Protection",
            "Program Files (x86)\\Windows Defender",
            "ProgramData\\Microsoft\\Windows Defender",
            "ProgramData\\Microsoft\\Windows Defender Advanced Threat Protection",
            "Windows\\System32\\drivers\\wd",
            "Windows\\System32\\drivers\\WdBoot.sys",
            "Windows\\System32\\drivers\\WdFilter.sys",
            "Windows\\System32\\drivers\\WdNisDrv.sys",
            "Windows\\ELAMBKUP\\WdBoot.sys",
        ],
        software_keys: NONE,
        services: &[
            "WinDefend",
            "WdFilter",
            "WdBoot",
            "WdNisDrv",
            "WdNisSvc",
            "MDCoreSvc",
            "Sense",
            "wscsvc",
            "SecurityHealthService",
            "MsSecCore",
            "MsSecWfp",
            "MsSecFlt",
            "SgrmBroker",
            "wtd",
            "webthreatdefsvc",
            "webthreatdefusersvc",
        ],
    },
    DeepComponent {
        id: "smartscreen",
        title: "SmartScreen",
        description: "The SmartScreen check that warns before unknown downloaded programs run.",
        breaks: "Downloaded programs run without a reputation warning. Parts of the Windows Security app show errors.",
        packages: NONE,
        appx: NONE,
        inbox_apps: NONE,
        paths: &["Windows\\System32\\smartscreen.exe", "Windows\\SysWOW64\\smartscreen.exe"],
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "edge",
        title: "Microsoft Edge browser",
        description: "The Edge browser and its updater. Edge WebView2, which apps use to show web pages, is a separate choice.",
        breaks: "Windows has no browser until you install one; links and .html files open nothing. Windows Update or the Store may install Edge again.",
        packages: NONE,
        appx: NONE,
        inbox_apps: NONE,
        paths: &[
            "Program Files (x86)\\Microsoft\\Edge",
            "Program Files (x86)\\Microsoft\\EdgeUpdate",
            "Program Files (x86)\\Microsoft\\EdgeCore",
            "ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\Microsoft Edge.lnk",
            "Users\\Public\\Desktop\\Microsoft Edge.lnk",
        ],
        software_keys: &[
            "WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Microsoft Edge",
            "WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Microsoft Edge Update",
            "WOW6432Node\\Microsoft\\EdgeUpdate",
        ],
        services: &["edgeupdate", "edgeupdatem", "MicrosoftEdgeElevationService"],
    },
    DeepComponent {
        id: "edge-webview",
        title: "Microsoft Edge WebView2",
        description: "The web engine apps use to show web content inside their windows.",
        breaks: "Widgets, the new Outlook, Teams, parts of Settings and many apps that show web content stop working. DISM repairs (RestoreHealth) may fail.",
        packages: &["Microsoft-Edge-WebView-FOD-Package*"],
        appx: NONE,
        inbox_apps: NONE,
        paths: &["Program Files (x86)\\Microsoft\\EdgeWebView", "Windows\\System32\\Microsoft-Edge-Webview"],
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "onedrive",
        title: "OneDrive",
        description: "The OneDrive installer that sets OneDrive up for every new user.",
        breaks: "OneDrive is not installed; you can still download it from Microsoft.",
        packages: &["Microsoft-Windows-OneDrive-Setup-*"],
        appx: NONE,
        inbox_apps: NONE,
        paths: &["Windows\\System32\\OneDriveSetup.exe", "Windows\\System32\\OneDrive.ico", "Windows\\SysWOW64\\OneDriveSetup.exe"],
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "telemetry",
        title: "Telemetry services",
        description: "The Connected User Experiences and Telemetry service (DiagTrack) and the WAP push routing service.",
        breaks: "Feedback Hub and the Diagnostic Data Viewer stop working. Cumulative updates may bring the services back.",
        packages: NONE,
        appx: NONE,
        inbox_apps: NONE,
        paths: NONE,
        software_keys: NONE,
        services: &["DiagTrack", "dmwappushservice"],
    },
    DeepComponent {
        id: "offline-files",
        title: "Offline Files and Sync Center",
        description: "Offline copies of network folders and the Sync Center.",
        breaks: "Network folders can no longer be made available offline.",
        packages: &["Microsoft-Windows-OfflineFiles-*"],
        appx: NONE,
        inbox_apps: NONE,
        paths: NONE,
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "mixed-reality",
        title: "Windows Mixed Reality",
        description: "The Mixed Reality platform for VR headsets.",
        breaks: "Windows Mixed Reality headsets do not work.",
        packages: &["Microsoft-Windows-Holographic-Desktop-*"],
        appx: NONE,
        inbox_apps: NONE,
        paths: NONE,
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "remote-assistance",
        title: "Windows Remote Assistance",
        description: "The classic Remote Assistance tool (msra.exe). Remote Desktop and Quick Assist are separate.",
        breaks: "Remote Assistance invitations cannot be sent or answered.",
        packages: &["Microsoft-Windows-RemoteAssistance-Package*"],
        appx: NONE,
        inbox_apps: NONE,
        paths: NONE,
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "copilot",
        title: "Copilot",
        description: "The Copilot package built into Windows.",
        breaks: "The Copilot key and Copilot entry points do nothing until you install the Copilot app.",
        packages: &["Microsoft-Copilot-Package*"],
        appx: &["Microsoft.Copilot", "Microsoft.Windows.Ai.Copilot.Provider"],
        inbox_apps: NONE,
        paths: NONE,
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "recovery-environment",
        title: "Windows Recovery Environment",
        description: "The recovery image (winre.wim, about 500 MB to 1 GB) used by Startup Repair and Reset this PC.",
        breaks: "Startup Repair, Reset this PC, System Restore from boot and the advanced startup options are not available. Repairs need installation media.",
        packages: NONE,
        appx: NONE,
        inbox_apps: NONE,
        paths: NONE,
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "content-delivery",
        title: "Content Delivery Manager",
        description: "The system app that delivers Windows Spotlight images, suggested apps and tips.",
        breaks: "Windows Spotlight on the lock screen and desktop, suggestions and tips stop.",
        packages: NONE,
        appx: NONE,
        inbox_apps: &["Microsoft.Windows.ContentDeliveryManager"],
        paths: NONE,
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "people-bar",
        title: "People experience host",
        description: "The system app behind contact cards and the People features of the taskbar.",
        breaks: "Contact cards and People pinning stop working.",
        packages: NONE,
        appx: NONE,
        inbox_apps: &["Microsoft.Windows.PeopleExperienceHost"],
        paths: NONE,
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "xbox-system",
        title: "Xbox game UI",
        description: "The system app that shows Xbox sign-in and game invitations inside games.",
        breaks: "Xbox sign-in and invitation dialogs in games may not appear; some Game Pass games may not start.",
        packages: NONE,
        appx: NONE,
        inbox_apps: &["Microsoft.XboxGameCallableUI"],
        paths: NONE,
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "narrator-quickstart",
        title: "Narrator quick start",
        description: "The welcome guide shown when Narrator starts. Narrator itself stays.",
        breaks: "Narrator starts without its guide.",
        packages: NONE,
        appx: NONE,
        inbox_apps: &["microsoft.windows.narratorquickstart"],
        paths: NONE,
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "take-a-test",
        title: "Take a Test",
        description: "The locked-down exam browser used by schools.",
        breaks: "School exams that need Take a Test do not start.",
        packages: NONE,
        appx: NONE,
        inbox_apps: &["Microsoft.Windows.SecureAssessmentBrowser"],
        paths: NONE,
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "kiosk-lock",
        title: "Kiosk mode lock screen",
        description: "The lock app used by assigned access (kiosk mode).",
        breaks: "Kiosk mode (assigned access) does not work.",
        packages: NONE,
        appx: NONE,
        inbox_apps: &["Microsoft.Windows.AssignedAccessLockApp"],
        paths: NONE,
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "parental-controls",
        title: "Parental controls app",
        description: "The system app that shows Microsoft Family Safety limits (only on builds that include it).",
        breaks: "Microsoft Family Safety screen-time and content limits do not work on this PC.",
        packages: NONE,
        appx: NONE,
        inbox_apps: &["ParentalControls"],
        paths: NONE,
        software_keys: NONE,
        services: NONE,
    },
    DeepComponent {
        id: "eye-control",
        title: "Eye control",
        description: "The system app for controlling Windows with an eye tracker.",
        breaks: "Eye trackers cannot control Windows.",
        packages: NONE,
        appx: NONE,
        inbox_apps: &["Microsoft.ECApp"],
        paths: NONE,
        software_keys: NONE,
        services: NONE,
    },
];

pub const CBS_PACKAGES: &str = "Microsoft\\Windows\\CurrentVersion\\Component Based Servicing\\Packages";
pub const INBOX_APPS: &str = "Microsoft\\Windows\\CurrentVersion\\Appx\\AppxAllUserStore\\InboxApplications";

pub const RECOVERY_ID: &str = "recovery-environment";

pub const WINRE_PATH: &str = "Windows\\System32\\Recovery\\Winre.wim";

pub fn first_logon_paths(id: &str) -> &'static [&'static str] {
    if id.eq_ignore_ascii_case(RECOVERY_ID) {
        &[WINRE_PATH]
    } else {
        NONE
    }
}

pub fn find(id: &str) -> Option<&'static DeepComponent> {
    CATALOG.iter().find(|c| c.id.eq_ignore_ascii_case(id))
}

pub fn unknown_ids(ids: &[String]) -> Vec<String> {
    ids.iter().filter(|i| find(i).is_none()).cloned().collect()
}

pub fn glob(pattern: &str, text: &str) -> bool {
    let p = pattern.to_ascii_lowercase();
    let t = text.to_ascii_lowercase();
    match p.strip_suffix('*') {
        Some(prefix) => t.starts_with(prefix),
        None => t == p,
    }
}

fn package_head(identity: &str) -> &str {
    identity.split('~').next().unwrap_or(identity)
}

fn package_present(state: &str) -> bool {
    let s = state.to_ascii_lowercase();
    s == "installed" || s == "install pending" || s == "staged" || s == "partially installed"
}

pub fn cbs_state_name(state: u32) -> &'static str {
    match state {
        0x00 => "Not Present",
        0x05 => "Uninstall Pending",
        0x20 => "Resolved",
        0x40 => "Staged",
        0x50 => "Superseded",
        0x60 => "Install Pending",
        0x65 => "Partially Installed",
        0x70 => "Installed",
        0x80 => "Permanent",
        _ => "Unknown",
    }
}

pub fn hive_packages(software: &OfflineHive) -> Result<Vec<NamedState>> {
    let mut out = Vec::new();
    for name in software.subkeys(CBS_PACKAGES)? {
        let state = software.dword(&format!("{CBS_PACKAGES}\\{name}"), "CurrentState")?.unwrap_or(0);
        out.push(NamedState { name, state: cbs_state_name(state).to_string() });
    }
    Ok(out)
}

fn still_present(config: &Path, id: &str) -> bool {
    let Ok(software) = OfflineHive::open(&config.join("SOFTWARE")) else { return true };
    match software.dword(&format!("{CBS_PACKAGES}\\{id}"), "CurrentState") {
        Ok(Some(state)) => state != 0,
        Ok(None) => !matches!(software.exists(&format!("{CBS_PACKAGES}\\{id}")), Ok(false)),
        Err(_) => true,
    }
}

pub fn package_targets(component: &DeepComponent, packages: &[NamedState]) -> Vec<String> {
    packages
        .iter()
        .filter(|p| package_present(&p.state) && component.packages.iter().any(|g| glob(g, package_head(&p.name))))
        .map(|p| p.name.clone())
        .collect()
}

pub fn inbox_targets(component: &DeepComponent, keys: &[String]) -> Vec<String> {
    keys.iter()
        .filter(|k| component.inbox_apps.iter().any(|a| k.to_ascii_lowercase().starts_with(&format!("{}_", a.to_ascii_lowercase()))))
        .cloned()
        .collect()
}

fn system_app_dirs(mount_dir: &Path, prefixes: &[&str]) -> Vec<PathBuf> {
    let dir = mount_dir.join("Windows").join("SystemApps");
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            prefixes.iter().any(|p| name.starts_with(&format!("{}_", p.to_ascii_lowercase())))
        })
        .map(|e| e.path())
        .collect()
}

pub mod force {
    use anyhow::{bail, Result};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FileBasicInfo, FileDispositionInfo, FileDispositionInfoEx, SetFileInformationByHandle,
        FILE_ATTRIBUTE_NORMAL, FILE_BASIC_INFO, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_DISPOSITION_INFO_EX_FLAGS, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES,
        OPEN_EXISTING,
    };

    struct Handle(HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    fn delete_one(path: &Path) -> Result<()> {
        let w: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let h = unsafe {
            CreateFileW(
                PCWSTR(w.as_ptr()),
                0x0001_0000 | FILE_WRITE_ATTRIBUTES.0 | GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
        };
        let h = match h {
            Ok(h) => Handle(h),
            Err(e) => bail!("opening {} failed: {e}", path.display()),
        };
        let ex = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_INFO_EX_FLAGS(
                FILE_DISPOSITION_FLAG_DELETE.0 | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS.0 | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE.0,
            ),
        };
        let done = unsafe {
            SetFileInformationByHandle(
                h.0,
                FileDispositionInfoEx,
                &ex as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
            )
        };
        if done.is_ok() {
            return Ok(());
        }
        let basic = FILE_BASIC_INFO { FileAttributes: FILE_ATTRIBUTE_NORMAL.0, ..Default::default() };
        unsafe {
            let _ = SetFileInformationByHandle(
                h.0,
                FileBasicInfo,
                &basic as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<FILE_BASIC_INFO>() as u32,
            );
        }
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        let r = unsafe {
            SetFileInformationByHandle(
                h.0,
                FileDispositionInfo,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        };
        if let Err(e) = r {
            bail!("deleting {} failed: {e}", path.display());
        }
        Ok(())
    }

    pub fn delete_tree(path: &Path) -> Result<usize> {
        let meta = match std::fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => bail!("reading {} failed: {e}", path.display()),
        };
        let mut count = 0usize;
        if meta.is_dir() && !meta.file_type().is_symlink() {
            for entry in std::fs::read_dir(path).map_err(|e| anyhow::anyhow!("listing {} failed: {e}", path.display()))? {
                let entry = entry?;
                count += delete_tree(&entry.path())?;
            }
        }
        delete_one(path)?;
        Ok(count + 1)
    }
}

#[derive(Debug, Default, Clone)]
pub struct DeepOutcome {
    pub removed: Vec<String>,
    pub incomplete: Vec<String>,
}

fn control_set(system: &OfflineHive) -> String {
    crate::defender::control_set_name(system.dword("Select", "Current").ok().flatten())
}

pub fn run(ctx: &Ctx, mount_dir: &Path, ids: &[String], image: &str) -> Result<DeepOutcome> {
    xos_playbook::identity::enable_privileges(&["SeBackupPrivilege", "SeRestorePrivilege", "SeTakeOwnershipPrivilege"]);
    let chosen: Vec<&DeepComponent> = CATALOG.iter().filter(|c| ids.iter().any(|i| i.eq_ignore_ascii_case(c.id))).collect();
    let mut outcome = DeepOutcome::default();
    if chosen.is_empty() {
        return Ok(outcome);
    }
    ctx.log(&format!(
        "Deep removal in {image}: {}",
        chosen.iter().map(|c| c.title).collect::<Vec<_>>().join(", ")
    ));
    let need_packages = chosen.iter().any(|c| !c.packages.is_empty());
    let config = mount_dir.join("Windows").join("System32").join("config");
    let mut failed: Vec<(&str, String)> = Vec::new();

    let mut targets: Vec<(&DeepComponent, Vec<String>)> = Vec::new();
    let mut given_up: Vec<String> = Vec::new();
    for pass in 0..3 {
        let mut pending: Vec<(usize, String)> = Vec::new();
        {
            let mut software = OfflineHive::open(&config.join("SOFTWARE"))?;
            let packages = if need_packages { hive_packages(&software)? } else { Vec::new() };
            let inbox_keys = if pass == 0 { software.subkeys(INBOX_APPS)? } else { Vec::new() };
            for (i, c) in chosen.iter().enumerate() {
                let pkgs: Vec<String> = package_targets(c, &packages).into_iter().filter(|id| !given_up.contains(id)).collect();
                for id in &pkgs {
                    let key = format!("{CBS_PACKAGES}\\{id}");
                    if software.set_dword(&key, "Visibility", 1)? {
                        software.delete_tree(&format!("{key}\\Owners"))?;
                    } else {
                        ctx.log(&format!("{}: {id} has no servicing record", c.title));
                    }
                    pending.push((i, id.clone()));
                }
                if pass == 0 {
                    for k in inbox_targets(c, &inbox_keys) {
                        software.delete_tree(&format!("{INBOX_APPS}\\{k}"))?;
                        ctx.log(&format!("{}: unregistered the inbox app {k}", c.title));
                    }
                    for k in c.software_keys {
                        if software.delete_tree(k)? {
                            ctx.log(&format!("{}: deleted HKLM\\SOFTWARE\\{k}", c.title));
                        }
                    }
                    targets.push((*c, Vec::new()));
                }
                targets[i].1.extend(pkgs);
            }
            software.save()?;
        }
        if pending.is_empty() {
            break;
        }
        if pass == 0 {
            ctx.log(&format!("Removing {} servicing packages", pending.len()));
        } else {
            ctx.log(&format!("Removing {} servicing packages that appeared after the first removals", pending.len()));
        }
        for round in 0..3 {
            if pending.is_empty() {
                break;
            }
            let mut next = Vec::new();
            for (i, id) in pending {
                ctx.check_cancel()?;
                match dism::remove_package(ctx, mount_dir, &id) {
                    Ok(()) => ctx.log(&format!("{}: removed {id}", targets[i].0.title)),
                    Err(e) if dism::is_cancelled(&e) => return Err(e),
                    Err(_) if !still_present(&config, &id) => {
                        ctx.log(&format!("{}: {id} went with another removed package", targets[i].0.title));
                    }
                    Err(e) => {
                        ctx.log(&format!("{}: {id} not removed in round {}: {e}", targets[i].0.title, round + 1));
                        next.push((i, id));
                    }
                }
            }
            pending = next;
        }
        given_up.extend(pending.into_iter().map(|(_, id)| id));
    }
    if need_packages {
        match OfflineHive::open(&config.join("SOFTWARE")).and_then(|h| hive_packages(&h)) {
            Ok(after) => {
                for (c, _) in &targets {
                    let left = package_targets(c, &after);
                    if !left.is_empty() {
                        failed.push((c.id, format!("{} servicing package(s) remain: {}", left.len(), left.join(", "))));
                    }
                }
            }
            Err(e) => {
                for (c, pkgs) in &targets {
                    if !pkgs.is_empty() {
                        failed.push((c.id, format!("the servicing packages could not be checked after removal: {e}")));
                    }
                }
            }
        }
    }

    let services: Vec<(&DeepComponent, &str)> =
        chosen.iter().flat_map(|c| c.services.iter().map(move |s| (*c, *s))).collect();
    if !services.is_empty() {
        let mut system = OfflineHive::open(&config.join("SYSTEM"))?;
        let set = control_set(&system);
        for (c, svc) in services {
            if system.delete_tree(&format!("{set}\\Services\\{svc}"))? {
                ctx.log(&format!("{}: deleted the service {svc}", c.title));
            }
        }
        system.save()?;
    }

    let appx_patterns: Vec<String> = chosen.iter().flat_map(|c| c.appx.iter().map(|s| s.to_string())).collect();
    if !appx_patterns.is_empty() {
        let provisioned = dism::list_provisioned(ctx, mount_dir)?;
        for v in crate::appx::select(&appx_patterns, &provisioned) {
            match dism::remove_provisioned(ctx, mount_dir, &v.package_name) {
                Ok(()) => ctx.log(&format!("Deprovisioned {}", v.package_name)),
                Err(e) if dism::is_cancelled(&e) => return Err(e),
                Err(e) => {
                    let owner = chosen.iter().find(|c| crate::appx::select(&c.appx.iter().map(|s| s.to_string()).collect::<Vec<_>>(), std::slice::from_ref(&v)).len() == 1);
                    match owner {
                        Some(c) => failed.push((c.id, format!("{} could not be deprovisioned: {e}", v.package_name))),
                        None => ctx.log(&format!("Could not deprovision {}: {e}", v.package_name)),
                    }
                }
            }
        }
    }

    for c in &chosen {
        let mut paths: Vec<PathBuf> = c.paths.iter().map(|p| mount_dir.join(p)).collect();
        paths.extend(system_app_dirs(mount_dir, c.inbox_apps));
        for p in paths {
            if std::fs::symlink_metadata(&p).is_err() {
                continue;
            }
            match force::delete_tree(&p) {
                Ok(n) => ctx.log(&format!("{}: deleted {} ({n} entries)", c.title, p.display())),
                Err(e) => failed.push((c.id, format!("{} could not be deleted: {e}", p.display()))),
            }
        }
    }

    for c in &chosen {
        let problems: Vec<&String> = failed.iter().filter(|(id, _)| *id == c.id).map(|(_, m)| m).collect();
        if problems.is_empty() && !first_logon_paths(c.id).is_empty() {
            ctx.log(&format!("{}: removed at the first logon (Windows Setup needs it while installing)", c.title));
            outcome.removed.push(c.id.to_string());
        } else if problems.is_empty() {
            ctx.log(&format!("{}: removed", c.title));
            outcome.removed.push(c.id.to_string());
        } else {
            for m in &problems {
                ctx.log(&format!("{}: {m}", c.title));
            }
            outcome.incomplete.push(c.id.to_string());
        }
    }
    Ok(outcome)
}

pub fn removes_defender(ids: &[String]) -> bool {
    ids.iter().any(|i| i.eq_ignore_ascii_case("defender"))
}

pub struct OptionLock {
    pub option: &'static str,
    pub conflicts: &'static [&'static str],
    pub deep: &'static [&'static str],
    pub components: &'static [&'static str],
    pub reason: &'static str,
}

pub const OPTION_LOCKS: &[OptionLock] = &[
    OptionLock {
        option: "disable-defender",
        conflicts: &["enable-defender"],
        deep: &["defender"],
        components: &[],
        reason: "Defender is removed completely in the ISO (Remove step).",
    },
    OptionLock {
        option: "remove-edge",
        conflicts: &["keep-edge"],
        deep: &["edge"],
        components: &[],
        reason: "Microsoft Edge is removed in the ISO (Remove step).",
    },
    OptionLock {
        option: "remove-onedrive",
        conflicts: &[],
        deep: &["onedrive"],
        components: &[],
        reason: "OneDrive is removed in the ISO (Remove step).",
    },
    OptionLock {
        option: "remove-ai",
        conflicts: &[],
        deep: &["copilot"],
        components: &["recall"],
        reason: "Copilot and Recall are removed in the ISO (Remove step).",
    },
];

fn has(list: &[String], id: &str) -> bool {
    list.iter().any(|x| x.eq_ignore_ascii_case(id))
}

pub fn active_locks(deep_ids: &[String], component_ids: &[String]) -> Vec<&'static OptionLock> {
    OPTION_LOCKS
        .iter()
        .filter(|l| l.deep.iter().all(|d| has(deep_ids, d)) && l.components.iter().all(|c| has(component_ids, c)))
        .collect()
}

pub fn lock_for(deep_ids: &[String], component_ids: &[String], option: &str) -> Option<&'static OptionLock> {
    active_locks(deep_ids, component_ids)
        .into_iter()
        .find(|l| l.option == option || l.conflicts.contains(&option))
}

pub fn apply_locks(deep_ids: &[String], component_ids: &[String], options: &mut Vec<String>) {
    for l in active_locks(deep_ids, component_ids) {
        options.retain(|o| !l.conflicts.contains(&o.as_str()));
        if !options.iter().any(|o| o == l.option) {
            options.push(l.option.to_string());
        }
    }
}

pub fn validate(ids: &[String], component_ids: &[String], options: &[String]) -> Result<()> {
    let unknown = unknown_ids(ids);
    if !unknown.is_empty() {
        bail!("Unknown deep removal item(s): {}.", unknown.join(", "));
    }
    for l in active_locks(ids, component_ids) {
        if let Some(c) = options.iter().find(|o| l.conflicts.contains(&o.as_str())) {
            bail!("The XOS option '{c}' contradicts the ISO: {} Choose '{}' instead.", l.reason, l.option);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ns(name: &str, state: &str) -> NamedState {
        NamedState { name: name.into(), state: state.into() }
    }

    #[test]
    fn ids_unique_lowercase_and_nonempty() {
        let mut seen = std::collections::HashSet::new();
        for c in CATALOG {
            assert!(seen.insert(c.id), "duplicate {}", c.id);
            assert_eq!(c.id, c.id.to_ascii_lowercase());
            assert!(!c.breaks.is_empty());
            assert!(
                !(c.packages.is_empty()
                    && c.appx.is_empty()
                    && c.inbox_apps.is_empty()
                    && c.paths.is_empty()
                    && c.software_keys.is_empty()
                    && c.services.is_empty()
                    && first_logon_paths(c.id).is_empty()),
                "{} removes nothing",
                c.id
            );
            assert!(crate::components::find(c.id).is_none(), "{} clashes with a component id", c.id);
        }
    }

    #[test]
    fn globbing() {
        assert!(glob("Windows-Defender-*", "Windows-Defender-Client-Package"));
        assert!(glob("windows-defender-*", "Windows-Defender-Group-Policy-Package"));
        assert!(!glob("Windows-Defender-*", "Microsoft-Windows-Defender"));
        assert!(glob("Microsoft-Copilot-Package*", "Microsoft-Copilot-Package"));
        assert!(!glob("Microsoft-Copilot-Package", "Microsoft-Copilot-Package-Wrapper"));
    }

    #[test]
    fn onedrive_takes_the_wow64_setup_package_too() {
        let pkgs = vec![
            ns("Microsoft-Windows-OneDrive-Setup-Package~31bf3856ad364e35~amd64~~10.0.22621.1", "Installed"),
            ns("Microsoft-Windows-OneDrive-Setup-WOW64-Package~31bf3856ad364e35~amd64~~10.0.22621.1", "Installed"),
            ns("Microsoft-Windows-OneDrive-Setup-WOW64-Package~31bf3856ad364e35~amd64~en-US~10.0.22621.1", "Installed"),
            ns("Microsoft-Windows-OneCore-Something-Package~31bf3856ad364e35~amd64~~10.0.22621.1", "Installed"),
        ];
        assert_eq!(package_targets(find("onedrive").unwrap(), &pkgs).len(), 3);
        for c in CATALOG.iter().filter(|c| c.id != "onedrive") {
            assert!(package_targets(c, &pkgs).is_empty(), "{} matched a OneDrive package", c.id);
        }
    }

    #[test]
    fn package_targets_skip_absent_and_protected() {
        let pkgs = vec![
            ns("Windows-Defender-Client-Package~31bf3856ad364e35~amd64~~10.0.19041.1", "Installed"),
            ns("Windows-Defender-Group-Policy-Package~31bf3856ad364e35~amd64~~10.0.22621.1", "Staged"),
            ns("Windows-Defender-AM-Default-Definitions-Package~31bf3856ad364e35~amd64~~10.0.22621.1", "Superseded"),
            ns("Microsoft-Windows-Client-Desktop-Required-Package~31bf3856ad364e35~amd64~~10.0.26100.1", "Installed"),
            ns("Microsoft-Windows-SearchEngine-Client-Package~31bf3856ad364e35~amd64~~10.0.26100.1", "Installed"),
            ns("Package_for_RollupFix~31bf3856ad364e35~amd64~~26100.10248.1.23", "Installed"),
        ];
        let d = find("defender").unwrap();
        assert_eq!(package_targets(d, &pkgs).len(), 2);
        for c in CATALOG {
            for t in package_targets(c, &pkgs) {
                assert!(t.starts_with("Windows-Defender"), "{} matched {t}", c.id);
            }
        }
    }

    #[test]
    fn cbs_states_map_to_dism_names() {
        assert!(package_present(cbs_state_name(0x70)));
        assert!(package_present(cbs_state_name(0x40)));
        assert!(package_present(cbs_state_name(0x60)));
        assert!(package_present(cbs_state_name(0x65)));
        assert!(!package_present(cbs_state_name(0x50)));
        assert!(!package_present(cbs_state_name(0x80)));
        assert!(!package_present(cbs_state_name(0)));
    }

    #[test]
    #[ignore]
    fn dump_hive_targets() {
        let path = std::env::var("XOS_SOFTWARE_HIVE").unwrap();
        let hive = OfflineHive::open(Path::new(&path)).unwrap();
        let pkgs = hive_packages(&hive).unwrap();
        println!("{} packages", pkgs.len());
        for c in CATALOG {
            for t in package_targets(c, &pkgs) {
                println!("{}: {t}", c.id);
            }
        }
    }

    #[test]
    fn inbox_matching_needs_the_underscore() {
        let keys = vec![
            "Microsoft.ECApp_10.0.26100.1_neutral__8wekyb3d8bbwe".to_string(),
            "Microsoft.ECAppX_1.0_x64__8wekyb3d8bbwe".to_string(),
            "Microsoft.Windows.ContentDeliveryManager_10.0.26100.1_neutral_neutral_cw5n1h2txyewy".to_string(),
        ];
        assert_eq!(inbox_targets(find("eye-control").unwrap(), &keys), vec![keys[0].clone()]);
        assert!(inbox_targets(find("defender").unwrap(), &keys).is_empty());
        assert_eq!(inbox_targets(find("content-delivery").unwrap(), &keys), vec![keys[2].clone()]);
    }

    #[test]
    fn validation() {
        assert!(validate(&["edge".into()], &[], &[]).is_ok());
        assert!(validate(&["nope".into()], &[], &[]).is_err());
        assert!(validate(&["defender".into()], &[], &["enable-defender".into()]).is_err());
        assert!(validate(&["defender".into()], &[], &["disable-defender".into()]).is_ok());
        assert!(validate(&["edge".into()], &[], &["keep-edge".into()]).is_err());
        assert!(validate(&["edge-webview".into()], &[], &["keep-edge".into()]).is_ok());
    }

    #[test]
    fn option_locks_follow_the_removals() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let mut o = s(&["enable-defender", "keep-edge", "cleanup-taskbar"]);
        apply_locks(&s(&["defender", "edge", "onedrive", "copilot"]), &[], &mut o);
        assert_eq!(o, s(&["cleanup-taskbar", "disable-defender", "remove-edge", "remove-onedrive"]));
        assert!(lock_for(&s(&["copilot"]), &[], "remove-ai").is_none());
        assert!(lock_for(&s(&["copilot"]), &s(&["recall"]), "remove-ai").is_some());
        assert!(lock_for(&s(&["defender"]), &[], "enable-defender").is_some());
        assert!(lock_for(&[], &[], "disable-defender").is_none());
        for l in OPTION_LOCKS {
            assert!(l.deep.iter().all(|d| find(d).is_some()), "{}", l.option);
            assert!(l.components.iter().all(|c| crate::components::find(c).is_some()), "{}", l.option);
        }
    }

    #[test]
    fn force_delete_removes_readonly_tree() {
        let dir = std::env::temp_dir().join(format!("xos-deep-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a").join("b")).unwrap();
        let f = dir.join("a").join("b").join("x.txt");
        std::fs::write(&f, b"x").unwrap();
        let mut perm = std::fs::metadata(&f).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&f, perm).unwrap();
        assert_eq!(force::delete_tree(&dir).unwrap(), 4);
        assert!(!dir.exists());
        assert_eq!(force::delete_tree(&dir).unwrap(), 0);
    }
}
