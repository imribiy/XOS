use crate::job::Ctx;
use crate::mount::EditionInfo;
use anyhow::{anyhow, bail, Result};
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const ERROR_NOT_APPLICABLE: u32 = 0x800F_081E;
pub const ERROR_INVALID_ACL: u32 = 0x8007_0228;

pub fn is_invalid_acl(code: u32) -> bool {
    code == ERROR_INVALID_ACL || code == ERROR_INVALID_ACL & 0xFFFF
}

#[derive(Debug)]
pub struct DismError {
    pub code: u32,
    pub what: String,
    pub tail: String,
}

impl std::fmt::Display for DismError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DISM {} failed with exit code 0x{:08X}", self.what, self.code)?;
        if !self.tail.is_empty() {
            write!(f, ": {}", self.tail)?;
        }
        Ok(())
    }
}

impl std::error::Error for DismError {}

#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "The build was cancelled.")
    }
}

impl std::error::Error for Cancelled {}

pub fn is_cancelled(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Cancelled>().is_some()
}

pub fn dism_path() -> PathBuf {
    let windir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    windir.join("System32").join("dism.exe")
}

pub fn percent_of(line: &str) -> Option<f32> {
    let pct = line.find('%')?;
    let head = &line[..pct];
    let start = head.rfind(|c: char| !(c.is_ascii_digit() || c == '.')).map(|i| i + 1).unwrap_or(0);
    let value = head[start..].parse::<f32>().ok()?;
    if line.contains('[') && (0.0..=100.0).contains(&value) {
        Some(value)
    } else {
        None
    }
}

fn is_noise(line: &str) -> bool {
    line.is_empty()
        || line.starts_with("Deployment Image Servicing")
        || line.starts_with("Version:")
        || line.starts_with("Image Version:")
}

pub fn run(ctx: &Ctx, what: &str, args: &[String]) -> Result<String> {
    if ctx.is_cancelled() {
        return Err(Cancelled.into());
    }
    let mut full: Vec<String> = vec!["/English".into()];
    full.extend(args.iter().cloned());
    let servicing = what.starts_with("Mount-Image")
        || what.starts_with("Unmount-Image")
        || what == "Export-Image"
        || args.iter().any(|a| a.starts_with("/Image:"));
    if servicing {
        if let Some(scratch) = ctx.scratch() {
            full.push(format!("/ScratchDir:{}", p(&scratch)));
        }
    }
    ctx.log(&format!("dism {}", full.join(" ")));
    let mut child = Command::new(dism_path())
        .args(&full)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| anyhow!("dism.exe could not be started: {e}"))?;
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let mut readers = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let tx = tx.clone();
        readers.push(std::thread::spawn(move || pump(&mut out, tx)));
    }
    if let Some(mut err) = child.stderr.take() {
        let tx = tx.clone();
        readers.push(std::thread::spawn(move || pump(&mut err, tx)));
    }
    drop(tx);
    let mut pending = String::new();
    let mut all = String::new();
    let mut tail: Vec<String> = Vec::new();
    let mut cancelled = false;
    let handle_line = |line: &str, all: &mut String, tail: &mut Vec<String>| {
        let line = line.trim();
        if let Some(p) = percent_of(line) {
            ctx.sub_progress(p);
            return;
        }
        if is_noise(line) {
            return;
        }
        all.push_str(line);
        all.push('\n');
        ctx.log(line);
        tail.push(line.to_string());
        if tail.len() > 4 {
            tail.remove(0);
        }
    };
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(chunk) => {
                pending.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(i) = pending.find(['\r', '\n']) {
                    let line: String = pending.drain(..=i).collect();
                    handle_line(&line, &mut all, &mut tail);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if ctx.cancel.load(Ordering::SeqCst) && !cancelled {
            cancelled = true;
            let _ = child.kill();
        }
    }
    if !pending.trim().is_empty() {
        let rest = std::mem::take(&mut pending);
        handle_line(&rest, &mut all, &mut tail);
    }
    for r in readers {
        let _ = r.join();
    }
    let status = child.wait().map_err(|e| anyhow!("waiting for dism.exe: {e}"))?;
    if cancelled {
        return Err(Cancelled.into());
    }
    let code = status.code().unwrap_or(-1) as u32;
    if code != 0 && code != 3010 {
        return Err(DismError { code, what: what.to_string(), tail: tail.join(" | ") }.into());
    }
    Ok(all)
}

fn pump(r: &mut dyn Read, tx: mpsc::Sender<Vec<u8>>) {
    let mut buf = [0u8; 4096];
    loop {
        match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        }
    }
}

fn p(path: &Path) -> String {
    path.to_string_lossy().trim_end_matches('\\').to_string()
}

fn key_value(line: &str) -> Option<(&str, &str)> {
    let (k, v) = line.split_once(':')?;
    Some((k.trim(), v.trim()))
}

pub fn parse_editions(text: &str) -> Vec<EditionInfo> {
    let mut out = Vec::new();
    let mut index: Option<u32> = None;
    for line in text.lines() {
        let Some((k, v)) = key_value(line) else { continue };
        if k.eq_ignore_ascii_case("Index") {
            index = v.parse().ok();
        } else if k.eq_ignore_ascii_case("Name") {
            if let Some(i) = index.take() {
                out.push(EditionInfo { index: i, name: v.to_string() });
            }
        }
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WimDetail {
    pub build: u32,
    pub architecture: String,
    pub default_language: String,
    pub languages: Vec<String>,
    pub edition_id: String,
}

fn is_language_tag(token: &str) -> bool {
    let mut parts = token.split('-');
    let Some(first) = parts.next() else { return false };
    (2..=3).contains(&first.len())
        && first.chars().all(|c| c.is_ascii_lowercase())
        && token.len() <= 20
        && parts.all(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric()))
}

pub fn parse_detail(text: &str) -> WimDetail {
    let mut d = WimDetail::default();
    let mut in_languages = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if in_languages {
            let token = trimmed.split_whitespace().next().unwrap_or("");
            if is_language_tag(token) {
                d.languages.push(token.to_string());
                if trimmed.contains("(Default)") {
                    d.default_language = token.to_string();
                }
                continue;
            }
            if trimmed.is_empty() {
                continue;
            }
            in_languages = false;
        }
        let Some((k, v)) = key_value(line) else { continue };
        match k.to_ascii_lowercase().as_str() {
            "version" => {
                if let Some(b) = v.split('.').nth(2).and_then(|b| b.parse().ok()) {
                    d.build = b;
                }
            }
            "architecture" => d.architecture = v.to_string(),
            "edition" => d.edition_id = v.to_string(),
            "languages" => {
                in_languages = true;
                let token = v.split_whitespace().next().unwrap_or("");
                if is_language_tag(token) {
                    d.languages.push(token.to_string());
                    if v.contains("(Default)") {
                        d.default_language = token.to_string();
                    }
                }
            }
            _ => {}
        }
    }
    if d.default_language.is_empty() {
        if let Some(first) = d.languages.first() {
            d.default_language = first.clone();
        }
    }
    d
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provisioned {
    pub display_name: String,
    pub package_name: String,
}

pub fn parse_provisioned(text: &str) -> Vec<Provisioned> {
    let mut out = Vec::new();
    let mut display: Option<String> = None;
    for line in text.lines() {
        let Some((k, v)) = key_value(line) else { continue };
        if k.eq_ignore_ascii_case("DisplayName") {
            display = Some(v.to_string());
        } else if k.eq_ignore_ascii_case("PackageName") {
            if let Some(d) = display.take() {
                out.push(Provisioned { display_name: d, package_name: v.to_string() });
            }
        }
    }
    out
}

fn quiet_ctx_run(ctx: &Ctx, what: &str, args: Vec<String>) -> Result<String> {
    run(ctx, what, &args)
}

pub fn wim_editions(image: &Path) -> Result<Vec<EditionInfo>> {
    let ctx = Ctx::detached();
    let text = quiet_ctx_run(&ctx, "Get-WimInfo", vec!["/Get-WimInfo".into(), format!("/WimFile:{}", p(image))])?;
    let list = parse_editions(&text);
    if list.is_empty() {
        bail!("DISM listed no editions in {}.", image.display());
    }
    Ok(list)
}

pub fn wim_detail(image: &Path, index: u32) -> Result<WimDetail> {
    let ctx = Ctx::detached();
    let text = quiet_ctx_run(
        &ctx,
        "Get-WimInfo",
        vec!["/Get-WimInfo".into(), format!("/WimFile:{}", p(image)), format!("/Index:{}", index)],
    )?;
    let d = parse_detail(&text);
    if d.build == 0 {
        bail!("DISM did not report a Windows build for {} index {}.", image.display(), index);
    }
    Ok(d)
}

pub fn export_image(ctx: &Ctx, src: &Path, index: u32, dest: &Path, fast_compress: bool) -> Result<()> {
    let mut args = vec![
        "/Export-Image".to_string(),
        format!("/SourceImageFile:{}", p(src)),
        format!("/SourceIndex:{}", index),
        format!("/DestinationImageFile:{}", p(dest)),
    ];
    if fast_compress {
        args.push("/Compress:fast".into());
    }
    run(ctx, "Export-Image", &args).map(|_| ())
}

pub fn mount_image(ctx: &Ctx, wim: &Path, index: u32, dir: &Path) -> Result<()> {
    run(
        ctx,
        "Mount-Image",
        &[
            "/Mount-Image".into(),
            format!("/ImageFile:{}", p(wim)),
            format!("/Index:{}", index),
            format!("/MountDir:{}", p(dir)),
        ],
    )
    .map(|_| ())
}

pub fn unmount(ctx: &Ctx, dir: &Path, commit: bool) -> Result<()> {
    let flag = if commit { "/Commit" } else { "/Discard" };
    run(ctx, "Unmount-Image", &["/Unmount-Image".into(), format!("/MountDir:{}", p(dir)), flag.into()]).map(|_| ())
}

pub fn cleanup_mountpoints(ctx: &Ctx) -> bool {
    match run(ctx, "Cleanup-Mountpoints", &["/Cleanup-Mountpoints".into()]) {
        Ok(_) => true,
        Err(e) => {
            ctx.log(&format!("Cleanup-Mountpoints: {e}"));
            false
        }
    }
}

pub fn add_drivers(ctx: &Ctx, mount_dir: &Path, drivers: &Path) -> Result<()> {
    run(
        ctx,
        "Add-Driver",
        &[
            format!("/Image:{}", p(mount_dir)),
            "/Add-Driver".into(),
            format!("/Driver:{}", p(drivers)),
            "/Recurse".into(),
        ],
    )
    .map(|_| ())
}

pub fn add_package(ctx: &Ctx, mount_dir: &Path, package: &Path) -> Result<()> {
    run(
        ctx,
        "Add-Package",
        &[format!("/Image:{}", p(mount_dir)), "/Add-Package".into(), format!("/PackagePath:{}", p(package))],
    )
    .map(|_| ())
}

pub fn list_provisioned(ctx: &Ctx, mount_dir: &Path) -> Result<Vec<Provisioned>> {
    let text = run(
        ctx,
        "Get-ProvisionedAppxPackages",
        &[format!("/Image:{}", p(mount_dir)), "/Get-ProvisionedAppxPackages".into()],
    )?;
    Ok(parse_provisioned(&text))
}

pub fn remove_provisioned(ctx: &Ctx, mount_dir: &Path, package_name: &str) -> Result<()> {
    run(
        ctx,
        "Remove-ProvisionedAppxPackage",
        &[
            format!("/Image:{}", p(mount_dir)),
            "/Remove-ProvisionedAppxPackage".into(),
            format!("/PackageName:{}", package_name),
        ],
    )
    .map(|_| ())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedState {
    pub name: String,
    pub state: String,
}

pub fn parse_state_table(text: &str) -> Vec<NamedState> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((name, state)) = line.split_once('|') else { continue };
        let (name, state) = (name.trim(), state.trim());
        if name.is_empty() || state.is_empty() || name.contains(' ') || name.starts_with('-') {
            continue;
        }
        out.push(NamedState { name: name.to_string(), state: state.to_string() });
    }
    out
}

pub fn list_capabilities(ctx: &Ctx, mount_dir: &Path) -> Result<Vec<NamedState>> {
    let text = run(
        ctx,
        "Get-Capabilities",
        &[format!("/Image:{}", p(mount_dir)), "/Get-Capabilities".into(), "/Format:Table".into()],
    )?;
    Ok(parse_state_table(&text))
}

pub fn list_features(ctx: &Ctx, mount_dir: &Path) -> Result<Vec<NamedState>> {
    let text = run(
        ctx,
        "Get-Features",
        &[format!("/Image:{}", p(mount_dir)), "/Get-Features".into(), "/Format:Table".into()],
    )?;
    Ok(parse_state_table(&text))
}

pub fn parse_packages(text: &str) -> Vec<NamedState> {
    parse_state_table(text)
        .into_iter()
        .filter(|p| p.name.contains('~'))
        .map(|p| NamedState { state: p.state.split('|').next().unwrap_or("").trim().to_string(), name: p.name })
        .collect()
}

pub fn list_packages(ctx: &Ctx, mount_dir: &Path) -> Result<Vec<NamedState>> {
    let text = run(
        ctx,
        "Get-Packages",
        &[format!("/Image:{}", p(mount_dir)), "/Get-Packages".into(), "/Format:Table".into()],
    )?;
    Ok(parse_packages(&text))
}

pub fn enable_feature(ctx: &Ctx, mount_dir: &Path, name: &str, source: Option<&Path>) -> Result<()> {
    let mut args = vec![format!("/Image:{}", p(mount_dir)), "/Enable-Feature".into(), format!("/FeatureName:{name}"), "/All".into()];
    if let Some(s) = source {
        args.push(format!("/Source:{}", p(s)));
        args.push("/LimitAccess".into());
    }
    run(ctx, "Enable-Feature", &args).map(|_| ())
}

pub fn remove_package(ctx: &Ctx, mount_dir: &Path, identity: &str) -> Result<()> {
    run(
        ctx,
        "Remove-Package",
        &[format!("/Image:{}", p(mount_dir)), "/Remove-Package".into(), format!("/PackageName:{identity}")],
    )
    .map(|_| ())
}

pub fn remove_capability(ctx: &Ctx, mount_dir: &Path, name: &str) -> Result<()> {
    run(
        ctx,
        "Remove-Capability",
        &[format!("/Image:{}", p(mount_dir)), "/Remove-Capability".into(), format!("/CapabilityName:{name}")],
    )
    .map(|_| ())
}

pub fn reset_base(ctx: &Ctx, mount_dir: &Path) -> Result<()> {
    run(
        ctx,
        "Cleanup-Image",
        &[
            format!("/Image:{}", p(mount_dir)),
            "/Cleanup-Image".into(),
            "/StartComponentCleanup".into(),
            "/ResetBase".into(),
        ],
    )
    .map(|_| ())
}

pub fn remove_feature(ctx: &Ctx, mount_dir: &Path, name: &str) -> Result<()> {
    run(
        ctx,
        "Disable-Feature",
        &[
            format!("/Image:{}", p(mount_dir)),
            "/Disable-Feature".into(),
            format!("/FeatureName:{name}"),
            "/Remove".into(),
        ],
    )
    .map(|_| ())
}

pub fn mounted_images(ctx: &Ctx) -> Vec<String> {
    match run(ctx, "Get-MountedWimInfo", &["/Get-MountedWimInfo".into()]) {
        Ok(text) => text
            .lines()
            .filter_map(|l| key_value(l))
            .filter(|(k, _)| k.eq_ignore_ascii_case("Mount Dir"))
            .map(|(_, v)| v.to_string())
            .collect(),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_acl_matches_exit_code_and_hresult() {
        assert!(is_invalid_acl(0x228) && is_invalid_acl(0x8007_0228));
        assert!(!is_invalid_acl(ERROR_NOT_APPLICABLE) && !is_invalid_acl(5));
    }

    const LIST: &str = "\nDeployment Image Servicing and Management tool\nVersion: 10.0.26100.1\n\nDetails for image : D:\\sources\\install.wim\n\nIndex : 1\nName : Windows 11 Home\nDescription : Windows 11 Home\nSize : 17,000 bytes\n\nIndex : 6\nName : Windows 11 Pro\nDescription : Windows 11 Pro\nSize : 17,500 bytes\n\nThe operation completed successfully.\n";

    const DETAIL: &str = "Index : 6\nName : Windows 11 Pro\nWIM Bootable : No\nArchitecture : x64\nHal : <undefined>\nVersion : 10.0.26200\nServicePack Build : 6584\nEdition : Professional\nSystem Root : WINDOWS\nLanguages :\n\ten-US (Default)\n\tde-DE\n\nThe operation completed successfully.\n";

    const PROV: &str = "Image Version: 10.0.26200.6584\n\nPackages listing:\n\nDisplayName : Microsoft.BingNews\nVersion : 4.55.0.0\nArchitecture : neutral\nResourceId : ~\nPackageName : Microsoft.BingNews_4.55.0.0_neutral_~_8wekyb3d8bbwe\nRegions : None\n\nDisplayName : Microsoft.WindowsStore\nVersion : 22.0.0.0\nPackageName : Microsoft.WindowsStore_22.0.0.0_neutral_~_8wekyb3d8bbwe\n";

    #[test]
    fn editions() {
        let e = parse_editions(LIST);
        assert_eq!(e.len(), 2);
        assert_eq!(e[1], EditionInfo { index: 6, name: "Windows 11 Pro".into() });
    }

    #[test]
    fn detail() {
        let d = parse_detail(DETAIL);
        assert_eq!(d.build, 26200);
        assert_eq!(d.architecture, "x64");
        assert_eq!(d.default_language, "en-US");
        assert_eq!(d.languages, vec!["en-US", "de-DE"]);
        assert_eq!(d.edition_id, "Professional");
    }

    #[test]
    fn detail_single_line_language() {
        let d = parse_detail("Version : 10.0.19045\nLanguages : en-GB (Default)\n");
        assert_eq!(d.build, 19045);
        assert_eq!(d.default_language, "en-GB");
    }

    #[test]
    fn provisioned() {
        let v = parse_provisioned(PROV);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].display_name, "Microsoft.BingNews");
        assert!(v[1].package_name.starts_with("Microsoft.WindowsStore_"));
    }

    #[test]
    fn state_table() {
        let text = "Image Version: 10.0.26200.6584\n\nCapability listing:\n\n------------------------------------------- | -------------\nCapability Identity                         | State\n------------------------------------------- | -------------\nApp.StepsRecorder~~~~0.0.1.0                | Installed\nBrowser.InternetExplorer~~~~0.0.11.0        | Not Present\nLanguage.Basic~~~en-US~0.0.1.0              | Installed\n\nThe operation completed successfully.\n";
        let v = parse_state_table(text);
        assert_eq!(v.len(), 3);
        assert_eq!(v[0], NamedState { name: "App.StepsRecorder~~~~0.0.1.0".into(), state: "Installed".into() });
        assert_eq!(v[1].state, "Not Present");
        let f = parse_state_table("Feature Name | State\n------ | ------\nSMB1Protocol | Disabled\nMediaPlayback | Enabled\n");
        assert_eq!(f.len(), 2);
        assert_eq!(f[1].name, "MediaPlayback");
    }

    #[test]
    fn percent() {
        assert_eq!(percent_of("[=====                      10.0%                           ]"), Some(10.0));
        assert_eq!(percent_of("[==========================100.0%==========================]"), Some(100.0));
        assert_eq!(percent_of("Index : 1"), None);
        assert_eq!(percent_of("50% done"), None);
    }
}
