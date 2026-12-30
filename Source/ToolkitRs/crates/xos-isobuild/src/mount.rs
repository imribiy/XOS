use crate::dism;
use crate::hive;
use crate::job::Ctx;
use crate::wiminfo;
use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetDriveTypeW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::Storage::Vhd::{
    AttachVirtualDisk, DetachVirtualDisk, GetVirtualDiskPhysicalPath, OpenVirtualDisk,
    ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY, DETACH_VIRTUAL_DISK_FLAG_NONE, OPEN_VIRTUAL_DISK_FLAG_NONE,
    VIRTUAL_DISK_ACCESS_ATTACH_RO, VIRTUAL_DISK_ACCESS_DETACH, VIRTUAL_DISK_ACCESS_GET_INFO,
    VIRTUAL_STORAGE_TYPE, VIRTUAL_STORAGE_TYPE_DEVICE_ISO, VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
};
use windows::Win32::System::IO::DeviceIoControl;

const DRIVE_CDROM: u32 = 5;
const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
const MOUNT_ATTACH_TIMEOUT: Duration = Duration::from_secs(20);
const MOUNT_ROOT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct EditionInfo {
    pub index: u32,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct IsoInfo {
    pub build: u32,
    pub editions: Vec<EditionInfo>,
    pub default_language: String,
    pub languages: Vec<String>,
    pub architecture: String,
    pub image_file: String,
}

pub struct IsoMount {
    handle: HANDLE,
    root: PathBuf,
}

unsafe impl Send for IsoMount {}

impl IsoMount {
    pub fn attach(iso: &Path) -> Result<IsoMount> {
        Self::attach_logged(&Ctx::detached(), iso)
    }

    pub fn attach_logged(ctx: &Ctx, iso: &Path) -> Result<IsoMount> {
        let wide_path = wide(&iso.to_string_lossy());
        let storage = VIRTUAL_STORAGE_TYPE {
            DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_ISO,
            VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
        };
        let mut handle = HANDLE::default();
        ctx.log(&format!("Opening virtual disk for {}", iso.display()));
        let rc = unsafe {
            OpenVirtualDisk(
                &storage,
                PCWSTR(wide_path.as_ptr()),
                VIRTUAL_DISK_ACCESS_ATTACH_RO | VIRTUAL_DISK_ACCESS_DETACH | VIRTUAL_DISK_ACCESS_GET_INFO,
                OPEN_VIRTUAL_DISK_FLAG_NONE,
                None,
                &mut handle,
            )
        };
        if rc.0 != 0 {
            bail!("The ISO {} could not be opened for mounting (error 0x{:08X}).", iso.display(), rc.0);
        }
        ctx.log("Attaching virtual disk (read-only)...");
        let rc = unsafe { AttachVirtualDisk(handle, None, ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY, 0, None, None) };
        if rc.0 != 0 {
            unsafe {
                let _ = CloseHandle(handle);
            }
            bail!("The ISO {} could not be mounted (error 0x{:08X}).", iso.display(), rc.0);
        }
        ctx.log("Virtual disk attached; waiting for drive letter...");
        let mut mount = IsoMount { handle, root: PathBuf::new() };
        match mount.find_root(ctx) {
            Ok(root) => {
                mount.root = root;
                Ok(mount)
            }
            Err(e) => Err(e),
        }
    }

    pub fn attach_with_timeout(ctx: &Ctx, iso: &Path) -> Result<IsoMount> {
        let (tx, rx) = std::sync::mpsc::channel();
        let iso_owned = iso.to_path_buf();
        let thread_ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = Self::attach_logged(&thread_ctx, &iso_owned);
            let _ = tx.send(res);
        });
        wait_for_mount(ctx, rx, MOUNT_ATTACH_TIMEOUT + MOUNT_ROOT_TIMEOUT)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn find_root(&self, ctx: &Ctx) -> Result<PathBuf> {
        let mut size = 520u32;
        let mut buf = vec![0u16; 260];
        let rc = unsafe {
            GetVirtualDiskPhysicalPath(self.handle, &mut size, windows::core::PWSTR(buf.as_mut_ptr()))
        };
        if rc.0 != 0 {
            bail!("The mounted ISO has no device path (error 0x{:08X}).", rc.0);
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let phys = String::from_utf16_lossy(&buf[..len]);
        let digits: String = phys.chars().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
        let number: u32 = digits.parse().map_err(|_| anyhow!("Unexpected device path '{}' for the mounted ISO.", phys))?;
        let deadline = Instant::now() + MOUNT_ROOT_TIMEOUT;
        loop {
            ctx.check_cancel()?;
            for letter in b'A'..=b'Z' {
                let root = format!("{}:\\", letter as char);
                let w = wide(&root);
                if unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) } != DRIVE_CDROM {
                    continue;
                }
                if device_number(letter as char) == Some(number) {
                    return Ok(PathBuf::from(root));
                }
            }
            if Instant::now() > deadline {
                bail!("The mounted ISO did not get a drive letter within {} seconds.", MOUNT_ROOT_TIMEOUT.as_secs());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

fn wait_for_mount<T>(ctx: &Ctx, rx: std::sync::mpsc::Receiver<Result<T>>, timeout: Duration) -> Result<T> {
    let deadline = Instant::now() + timeout;
    loop {
        ctx.check_cancel()?;
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            bail!("Windows took more than {} seconds to mount the ISO.", timeout.as_secs());
        };
        let step = remaining.min(Duration::from_millis(250));
        match rx.recv_timeout(step) {
            Ok(res) => return res,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                bail!("ISO mount thread stopped unexpectedly.")
            }
        }
    }
}

impl Drop for IsoMount {
    fn drop(&mut self) {
        unsafe {
            let _ = DetachVirtualDisk(self.handle, DETACH_VIRTUAL_DISK_FLAG_NONE, 0);
            let _ = CloseHandle(self.handle);
        }
    }
}

fn device_number(letter: char) -> Option<u32> {
    let path = wide(&format!("\\\\.\\{}:", letter));
    unsafe {
        let h = CreateFileW(
            PCWSTR(path.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .ok()?;
        let mut out = [0u32; 3];
        let mut returned = 0u32;
        let ok = DeviceIoControl(
            h,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            None,
            0,
            Some(out.as_mut_ptr() as *mut c_void),
            12,
            Some(&mut returned),
            None,
        )
        .is_ok();
        let _ = CloseHandle(h);
        if ok {
            Some(out[1])
        } else {
            None
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub enum OpenMode {
    Full(PathBuf),
    ImageOnly(PathBuf),
}

pub struct Source {
    pub root: PathBuf,
    pub extracted: bool,
    _mount: Option<IsoMount>,
    cleanup: Option<PathBuf>,
}

impl Drop for Source {
    fn drop(&mut self) {
        if let Some(d) = &self.cleanup {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

pub fn find_7z() -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(v) = std::env::var_os(var) {
            cands.push(PathBuf::from(v).join("7-Zip").join("7z.exe"));
        }
    }
    let data = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    cands.push(data.join("chocolatey").join("bin").join("7z.exe"));
    cands.into_iter().find(|c| c.is_file())
}

fn start_value(service: &str) -> Option<u32> {
    use winreg::enums::HKEY_LOCAL_MACHINE;
    use winreg::RegKey;
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(format!(r"SYSTEM\CurrentControlSet\Services\{}", service))
        .ok()?
        .get_value::<u32, _>("Start")
        .ok()
}

const MOUNT_SERVICES: &[&str] = &["vdrvroot", "vhdmp", "cdrom"];

pub fn disabled_mount_services() -> Vec<&'static str> {
    MOUNT_SERVICES
        .iter()
        .copied()
        .filter(|s| start_value(s) == Some(4))
        .collect()
}

pub fn mounting_disabled() -> bool {
    !disabled_mount_services().is_empty()
}

fn has_image_file(root: &Path) -> bool {
    ["install.wim", "install.esd"]
        .iter()
        .any(|name| root.join("sources").join(name).is_file())
}

fn no_mount_message_for(disabled: &[&str], detail: &str) -> String {
    if disabled.is_empty() {
        return format!("Windows could not open the ISO ({detail}) and 7-Zip is not installed. Install 7-Zip from the App Installer, or check that the file is a valid Windows ISO.");
    }
    let has_ui_services = disabled.iter().any(|&s| s == "vdrvroot" || s == "cdrom");
    let has_vhdmp = disabled.contains(&"vhdmp");
    match (has_ui_services, has_vhdmp) {
        (true, false) => "Windows cannot open ISO files on this PC because ISO mounting is turned off. Turn on Microsoft Virtual Drive Enumerator and CD-ROM Drive in XOS > Services (Virtual Disk) and restart, or install 7-Zip from the App Installer.".to_string(),
        (true, true) => "Windows cannot open ISO files on this PC because ISO mounting is turned off (also disabled: vhdmp). Turn on Microsoft Virtual Drive Enumerator and CD-ROM Drive in XOS > Services (Virtual Disk), re-enable vhdmp and restart, or install 7-Zip from the App Installer.".to_string(),
        (false, true) => "Windows cannot open ISO files on this PC because the Microsoft Virtual Hard Disk driver (vhdmp) is disabled. Re-enable vhdmp and restart, or install 7-Zip from the App Installer.".to_string(),
        (false, false) => format!("Windows cannot open ISO files on this PC because ISO mounting is disabled ({}). Re-enable those services and restart, or install 7-Zip from the App Installer.", disabled.join(", ")),
    }
}

fn no_mount_message(detail: &str) -> String {
    no_mount_message_for(&disabled_mount_services(), detail)
}

fn extract_with_7z(ctx: &Ctx, sevenzip: &Path, iso: &Path, dest: &Path, members: &[&str]) -> Result<()> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    std::fs::create_dir_all(dest)?;
    let mut cmd = Command::new(sevenzip);
    cmd.arg("x").arg("-y").arg("-bso0").arg("-bsp1").arg(format!("-o{}", dest.display())).arg(iso);
    for m in members {
        cmd.arg(m);
    }
    ctx.log(&format!("7z extracting {} to {}", iso.display(), dest.display()));
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn()
        .map_err(|e| anyhow!("7z.exe could not be started: {e}"))?;
    let mut out = child.stdout.take().ok_or_else(|| anyhow!("no 7z output"))?;
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let reader = std::thread::spawn(move || {
        let mut buf = [0u8; 2048];
        while let Ok(n) = out.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut pending = String::new();
    let mut cancelled = false;
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(chunk) => {
                pending.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(i) = pending.find(['\r', '\n']) {
                    let line: String = pending.drain(..=i).collect();
                    let t = line.trim_start();
                    if let Some(pos) = t.find('%') {
                        if let Ok(v) = t[..pos].trim().parse::<f32>() {
                            ctx.sub_progress(v);
                        }
                    }
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if ctx.is_cancelled() && !cancelled {
            cancelled = true;
            let _ = child.kill();
        }
    }
    let _ = reader.join();
    let status = child.wait()?;
    if cancelled {
        return Err(dism::Cancelled.into());
    }
    let code = status.code().unwrap_or(-1);
    if code != 0 && !(code == 1 && !members.is_empty()) {
        bail!("7-Zip failed to extract the ISO (exit code {}).", code);
    }
    Ok(())
}

impl Source {
    pub fn open(ctx: &Ctx, path: &Path, mode: OpenMode) -> Result<Source> {
        if path.is_dir() {
            return Ok(Source { root: path.to_path_buf(), extracted: false, _mount: None, cleanup: None });
        }
        let disabled = disabled_mount_services();
        let mount_error = if !disabled.is_empty() {
            let msg = format!("ISO mounting is disabled (Start=4 for: {}).", disabled.join(", "));
            ctx.log(&msg);
            anyhow!("{msg}")
        } else {
            match IsoMount::attach_with_timeout(ctx, path) {
                Ok(m) => {
                    let root = m.root().to_path_buf();
                    ctx.log(&format!("ISO mounted at {}", root.display()));
                    if has_image_file(&root) {
                        return Ok(Source { root, extracted: false, _mount: Some(m), cleanup: None });
                    }
                    drop(m);
                    let msg = format!(
                        "The mounted ISO at {} has no sources\\install.wim or sources\\install.esd.",
                        root.display()
                    );
                    ctx.log(&msg);
                    anyhow!("{msg}")
                }
                Err(e) if dism::is_cancelled(&e) => return Err(e),
                Err(e) => {
                    ctx.log(&format!("ISO mount failed: {e}"));
                    e
                }
            }
        };
        let Some(sevenzip) = find_7z() else {
            bail!("{}", no_mount_message(&mount_error.to_string()));
        };
        ctx.log(&format!("Falling back to 7-Zip extraction ({}).", sevenzip.display()));
        match mode {
            OpenMode::Full(dest) => {
                extract_with_7z(ctx, &sevenzip, path, &dest, &[])?;
                Ok(Source { root: dest, extracted: true, _mount: None, cleanup: None })
            }
            OpenMode::ImageOnly(dest) => {
                if let Err(e) = extract_with_7z(ctx, &sevenzip, path, &dest, &["sources\\install.wim", "sources\\install.esd"]) {
                    let _ = std::fs::remove_dir_all(&dest);
                    return Err(e);
                }
                Ok(Source { root: dest.clone(), extracted: false, _mount: None, cleanup: Some(dest) })
            }
        }
    }

    pub fn image_file(&self) -> Result<PathBuf> {
        for name in ["install.wim", "install.esd"] {
            let p = self.root.join("sources").join(name);
            if p.is_file() {
                return Ok(p);
            }
        }
        bail!("The source has no sources\\install.wim or sources\\install.esd.")
    }
}

pub fn read_iso_info(path: &Path) -> Result<IsoInfo> {
    let ctx = Ctx::detached();
    let scratch = std::env::temp_dir().join(format!("XOS-IsoInfo-{}", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    let source = Source::open(&ctx, path, OpenMode::ImageOnly(scratch)).with_context(|| format!("opening {}", path.display()))?;
    let image = source.image_file()?;
    info_from_image(&image)
}

pub fn is_enablement_base_build(build: u32) -> bool {
    matches!(build, 19041 | 22621 | 26100)
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn read_build_from_software_hive(hive_path: &Path) -> Result<Option<u32>> {
    let h = hive::OfflineHive::open_read_only(hive_path)?;
    for name in ["CurrentBuild", "CurrentBuildNumber"] {
        if let Some(val) = h.string(r"Microsoft\Windows NT\CurrentVersion", name)? {
            if let Ok(b) = val.trim().parse::<u32>() {
                if b > 0 {
                    return Ok(Some(b));
                }
            }
        }
    }
    Ok(None)
}

fn resolve_enablement_build(image: &Path, index: u32, wim_build: u32) -> u32 {
    if !is_enablement_base_build(wim_build) {
        return wim_build;
    }
    let stamp = chrono::Local::now().timestamp_nanos_opt().unwrap_or(0);
    let temp = TempDir(std::env::temp_dir().join(format!("XOS-WimBuild-{}-{}", std::process::id(), stamp)));
    if std::fs::create_dir_all(&temp.0).is_err() {
        return wim_build;
    }
    let hive_path = temp.0.join("SOFTWARE");
    if wiminfo::extract_file(image, &temp.0, index, r"Windows\System32\config\SOFTWARE", &hive_path).is_err() {
        return wim_build;
    }
    match read_build_from_software_hive(&hive_path) {
        Ok(Some(b)) if b >= wim_build => b,
        _ => wim_build,
    }
}

pub fn info_from_image(image: &Path) -> Result<IsoInfo> {
    let editions = dism::wim_editions(image)?;
    let first = editions.first().ok_or_else(|| anyhow!("The image has no editions."))?;
    let detail = dism::wim_detail(image, first.index)?;
    let build = resolve_enablement_build(image, first.index, detail.build);
    Ok(IsoInfo {
        build,
        editions,
        default_language: detail.default_language,
        languages: detail.languages,
        architecture: detail.architecture,
        image_file: image.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_enablement_base_builds() {
        assert!(is_enablement_base_build(19041));
        assert!(is_enablement_base_build(22621));
        assert!(is_enablement_base_build(26100));
        assert!(!is_enablement_base_build(19045));
        assert!(!is_enablement_base_build(22631));
        assert!(!is_enablement_base_build(26200));
        assert!(!is_enablement_base_build(26300));
    }

    #[test]
    fn detects_image_file_in_sources() {
        let stamp = chrono::Local::now().timestamp_nanos_opt().unwrap_or(0);
        let dir = TempDir(std::env::temp_dir().join(format!("XOS-MountTest-{}-{}", std::process::id(), stamp)));
        let sources = dir.0.join("sources");
        std::fs::create_dir_all(&sources).unwrap();
        assert!(!has_image_file(&dir.0));
        std::fs::write(sources.join("boot.wim"), b"x").unwrap();
        assert!(!has_image_file(&dir.0));
        std::fs::write(sources.join("install.wim"), b"x").unwrap();
        assert!(has_image_file(&dir.0));
        std::fs::remove_file(sources.join("install.wim")).unwrap();
        std::fs::write(sources.join("install.esd"), b"x").unwrap();
        assert!(has_image_file(&dir.0));
    }

    #[test]
    fn wait_for_mount_handles_result_timeout_and_cancel() {
        let ctx = Ctx::detached();
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok(42u32)).unwrap();
        assert_eq!(wait_for_mount(&ctx, rx, Duration::from_secs(1)).unwrap(), 42);

        let (tx, rx) = std::sync::mpsc::channel::<Result<u32>>();
        tx.send(Err(anyhow!("boom"))).unwrap();
        assert!(wait_for_mount(&ctx, rx, Duration::from_secs(1)).unwrap_err().to_string().contains("boom"));

        let (_tx, rx) = std::sync::mpsc::channel::<Result<u32>>();
        let err = wait_for_mount(&ctx, rx, Duration::from_millis(50)).unwrap_err();
        assert!(err.to_string().contains("mount the ISO"));

        let (_tx, rx) = std::sync::mpsc::channel::<Result<u32>>();
        ctx.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        let err = wait_for_mount(&ctx, rx, Duration::from_secs(5)).unwrap_err();
        assert!(dism::is_cancelled(&err));
    }

    #[test]
    fn no_mount_message_names_vhdmp_when_disabled() {
        let generic = no_mount_message_for(&[], "boom");
        assert!(generic.contains("boom"));
        assert!(!generic.contains("vhdmp"));

        let cdrom_only = no_mount_message_for(&["cdrom"], "ignored");
        assert!(cdrom_only.contains("XOS > Services (Virtual Disk)"));
        assert!(!cdrom_only.contains("vhdmp"));

        let vhdmp_only = no_mount_message_for(&["vhdmp"], "ignored");
        assert!(vhdmp_only.contains("vhdmp"));
        assert!(!vhdmp_only.contains("XOS > Services (Virtual Disk)"));

        let both = no_mount_message_for(&["cdrom", "vhdmp"], "ignored");
        assert!(both.contains("XOS > Services (Virtual Disk)"));
        assert!(both.contains("vhdmp"));
    }

    #[test]
    fn mount_services_are_not_disabled_by_default() {
        let tsv = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/XOS-ServiceDefaults.tsv"),
        )
        .expect("XOS-ServiceDefaults.tsv");
        for &svc in MOUNT_SERVICES {
            let (start, overrides) = tsv
                .lines()
                .filter_map(|line| {
                    let mut cols = line.split('\t');
                    let name = cols.next()?;
                    let start = cols.next()?;
                    let overrides = cols.next().unwrap_or("");
                    name.eq_ignore_ascii_case(svc)
                        .then(|| start.trim().parse::<u32>().ok().map(|s| (s, overrides)))
                        .flatten()
                })
                .next()
                .unwrap_or_else(|| panic!("{svc} missing from XOS-ServiceDefaults.tsv"));
            assert_ne!(start, 4, "{svc} has stock Start=4 and must not be in MOUNT_SERVICES");
            for token in overrides.split([',', ';', ' ']).filter(|t| !t.is_empty()) {
                if let Some((_, val)) = token.rsplit_once(':') {
                    if let Ok(ovr) = val.trim().parse::<u32>() {
                        assert_ne!(
                            ovr, 4,
                            "{svc} has stock override {token} with Start=4 and must not be in MOUNT_SERVICES"
                        );
                    }
                }
            }
        }
    }
}
