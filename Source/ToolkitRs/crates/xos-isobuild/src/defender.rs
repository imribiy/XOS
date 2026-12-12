use anyhow::{bail, Result};
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegLoadKeyW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, RegUnLoadKeyW, HKEY,
    HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, REG_DWORD, REG_OPTION_BACKUP_RESTORE, REG_VALUE_TYPE,
};

use crate::job::Ctx;

pub const OPTION: &str = "disable-defender";

pub const SERVICES: &[&str] = &["WinDefend", "WdFilter", "WdBoot", "WdNisDrv", "WdNisSvc", "MDCoreSvc", "Sense"];

pub fn wanted(options: &[String]) -> bool {
    options.iter().any(|o| o == OPTION)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn missing(e: WIN32_ERROR) -> bool {
    e == ERROR_FILE_NOT_FOUND || e == ERROR_PATH_NOT_FOUND
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn open(parent: HKEY, sub: &str) -> Result<Option<Key>> {
    let s = wide(sub);
    let mut hk = HKEY::default();
    let e = unsafe { RegOpenKeyExW(parent, PCWSTR(s.as_ptr()), Some(REG_OPTION_BACKUP_RESTORE.0), KEY_ALL_ACCESS, &mut hk) };
    if missing(e) {
        return Ok(None);
    }
    if e != ERROR_SUCCESS {
        bail!("opening {sub} in the offline SYSTEM hive failed (Win32 error {})", e.0);
    }
    Ok(Some(Key(hk)))
}

fn read_dword(k: &Key, name: &str) -> Option<u32> {
    let n = wide(name);
    let mut kind = REG_VALUE_TYPE(0);
    let mut data = [0u8; 4];
    let mut len = 4u32;
    let e = unsafe {
        RegQueryValueExW(k.0, PCWSTR(n.as_ptr()), None, Some(&mut kind), Some(data.as_mut_ptr()), Some(&mut len))
    };
    (e == ERROR_SUCCESS && kind == REG_DWORD && len == 4).then(|| u32::from_le_bytes(data))
}

fn write_dword(k: &Key, name: &str, v: u32) -> Result<()> {
    let n = wide(name);
    let e = unsafe { RegSetValueExW(k.0, PCWSTR(n.as_ptr()), None, REG_DWORD, Some(&v.to_le_bytes())) };
    if e != ERROR_SUCCESS {
        bail!("writing {name} failed (Win32 error {})", e.0);
    }
    Ok(())
}

struct Loaded {
    name: Vec<u16>,
    live: bool,
}

impl Loaded {
    fn unload(&mut self) -> Result<()> {
        if !self.live {
            return Ok(());
        }
        let mut e = ERROR_SUCCESS;
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            e = unsafe { RegUnLoadKeyW(HKEY_LOCAL_MACHINE, PCWSTR(self.name.as_ptr())) };
            if e == ERROR_SUCCESS {
                self.live = false;
                return Ok(());
            }
        }
        bail!("unloading the image's SYSTEM hive failed (Win32 error {}); DISM may not be able to save the image", e.0)
    }
}

impl Drop for Loaded {
    fn drop(&mut self) {
        let _ = self.unload();
    }
}

pub fn control_set_name(current: Option<u32>) -> String {
    format!("ControlSet{:03}", current.filter(|c| (1..=999).contains(c)).unwrap_or(1))
}

pub fn disable_offline(ctx: &Ctx, mount_dir: &Path) -> Result<usize> {
    xos_playbook::identity::enable_privileges(&["SeBackupPrivilege", "SeRestorePrivilege"]);
    let hive_file = mount_dir.join("Windows").join("System32").join("config").join("SYSTEM");
    if !hive_file.is_file() {
        bail!("the image has no SYSTEM hive at {}", hive_file.display());
    }
    let name = format!("XOS_ISO_SYSTEM_{}", std::process::id());
    let wname = wide(&name);
    let wfile = wide(&hive_file.to_string_lossy());
    let e = unsafe { RegLoadKeyW(HKEY_LOCAL_MACHINE, PCWSTR(wname.as_ptr()), PCWSTR(wfile.as_ptr())) };
    if e != ERROR_SUCCESS {
        ctx.log(&format!(
            "Defender: RegLoadKey failed (Win32 error {}); editing the hive file with the offline registry library",
            e.0
        ));
        return offline::disable(ctx, &hive_file)
            .map_err(|o| anyhow::anyhow!("loading the image's SYSTEM hive failed (Win32 error {}), and {o}", e.0));
    }
    let mut loaded = Loaded { name: wname, live: true };
    let result = set_services(ctx, &name);
    let unloaded = loaded.unload();
    let changed = result?;
    unloaded?;
    Ok(changed)
}

fn set_services(ctx: &Ctx, name: &str) -> Result<usize> {
    let Some(root) = open(HKEY_LOCAL_MACHINE, name)? else {
        bail!("the loaded SYSTEM hive could not be opened");
    };
    let current = open(root.0, "Select")?.and_then(|k| read_dword(&k, "Current"));
    let set = control_set_name(current);
    let mut changed = 0usize;
    for svc in SERVICES {
        let Some(k) = open(root.0, &format!("{set}\\Services\\{svc}"))? else {
            ctx.log(&format!("Defender: {svc} is not in this image"));
            continue;
        };
        let before = read_dword(&k, "Start");
        let wrote = write_dword(&k, "Start", 4).and_then(|_| {
            if read_dword(&k, "Start") == Some(4) {
                Ok(())
            } else {
                bail!("{svc} Start did not read back as 4")
            }
        });
        if let Err(e) = wrote {
            bail!("{e} ({changed} of the Defender services were already set to Disabled)");
        }
        ctx.log(&format!(
            "Defender: {svc} Start {} -> 4",
            before.map(|b| b.to_string()).unwrap_or_else(|| "unset".into())
        ));
        changed += 1;
    }
    drop(root);
    if changed == 0 {
        bail!("no Defender service was found in {set} of the image");
    }
    Ok(changed)
}

pub mod offline {
    use super::{control_set_name, wide, SERVICES};
    use crate::job::Ctx;
    use anyhow::{anyhow, bail, Result};
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    }

    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
    const OK: u32 = 0;
    const NOT_FOUND: u32 = 2;
    const REG_DWORD: u32 = 4;

    type LoadHiveFn = unsafe extern "system" fn(*const u16, *mut *mut c_void) -> u32;
    type OpenKeyFn = unsafe extern "system" fn(*mut c_void, *const u16, *mut *mut c_void) -> u32;
    type GetValueFn = unsafe extern "system" fn(*mut c_void, *const u16, *const u16, *mut u32, *mut c_void, *mut u32) -> u32;
    type SetValueFn = unsafe extern "system" fn(*mut c_void, *const u16, u32, *const u8, u32) -> u32;
    type CloseFn = unsafe extern "system" fn(*mut c_void) -> u32;
    type SaveHiveFn = unsafe extern "system" fn(*mut c_void, *const u16, u32, u32) -> u32;

    struct Api {
        load_hive: LoadHiveFn,
        open_key: OpenKeyFn,
        get_value: GetValueFn,
        set_value: SetValueFn,
        close_key: CloseFn,
        save_hive: SaveHiveFn,
        close_hive: CloseFn,
    }

    fn api() -> Result<&'static Api> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        API.get_or_init(|| unsafe {
            let name = wide("offreg.dll");
            let module = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if module.is_null() {
                return None;
            }
            let f = |n: &[u8]| {
                let p = GetProcAddress(module, n.as_ptr());
                (!p.is_null()).then_some(p)
            };
            Some(Api {
                load_hive: std::mem::transmute::<*mut c_void, LoadHiveFn>(f(b"OROpenHive\0")?),
                open_key: std::mem::transmute::<*mut c_void, OpenKeyFn>(f(b"OROpenKey\0")?),
                get_value: std::mem::transmute::<*mut c_void, GetValueFn>(f(b"ORGetValue\0")?),
                set_value: std::mem::transmute::<*mut c_void, SetValueFn>(f(b"ORSetValue\0")?),
                close_key: std::mem::transmute::<*mut c_void, CloseFn>(f(b"ORCloseKey\0")?),
                save_hive: std::mem::transmute::<*mut c_void, SaveHiveFn>(f(b"ORSaveHive\0")?),
                close_hive: std::mem::transmute::<*mut c_void, CloseFn>(f(b"ORCloseHive\0")?),
            })
        })
        .as_ref()
        .ok_or_else(|| anyhow!("offreg.dll is not available"))
    }

    struct Hive(&'static Api, *mut c_void);

    impl Drop for Hive {
        fn drop(&mut self) {
            unsafe {
                (self.0.close_hive)(self.1);
            }
        }
    }

    struct Key(&'static Api, *mut c_void);

    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                (self.0.close_key)(self.1);
            }
        }
    }

    fn open(a: &'static Api, parent: *mut c_void, sub: &str) -> Result<Option<Key>> {
        let s = wide(sub);
        let mut k = std::ptr::null_mut();
        let e = unsafe { (a.open_key)(parent, s.as_ptr(), &mut k) };
        match e {
            OK => Ok(Some(Key(a, k))),
            NOT_FOUND | 3 => Ok(None),
            _ => bail!("OROpenKey {sub} failed (Win32 error {e})"),
        }
    }

    fn read_dword(a: &'static Api, k: &Key, name: &str) -> Option<u32> {
        let n = wide(name);
        let mut kind = 0u32;
        let mut data = 0u32;
        let mut len = 4u32;
        let e = unsafe {
            (a.get_value)(k.1, std::ptr::null(), n.as_ptr(), &mut kind, &mut data as *mut u32 as *mut c_void, &mut len)
        };
        (e == OK && kind == REG_DWORD && len == 4).then_some(data)
    }

    pub fn is_clean(header: &[u8]) -> bool {
        header.len() >= 0x94
            && &header[0..4] == b"regf"
            && header[4..8] == header[8..12]
            && header[0x90..0x94] == [0, 0, 0, 0]
    }

    fn sibling(p: &Path, suffix: &str) -> PathBuf {
        let mut s = p.as_os_str().to_owned();
        s.push(suffix);
        PathBuf::from(s)
    }

    pub fn disable(ctx: &Ctx, hive_file: &Path) -> Result<usize> {
        let mut header = [0u8; 0x94];
        {
            use std::io::Read;
            std::fs::File::open(hive_file)?.read_exact(&mut header)?;
        }
        if !is_clean(&header) {
            bail!("the image's SYSTEM hive has unflushed changes, so the offline edit was refused");
        }
        let a = api()?;
        let path = wide(&hive_file.to_string_lossy());
        let mut h = std::ptr::null_mut();
        let e = unsafe { (a.load_hive)(path.as_ptr(), &mut h) };
        if e != OK {
            bail!("OROpenHive failed (Win32 error {e})");
        }
        let hive = Hive(a, h);
        let current = open(a, hive.1, "Select")?.and_then(|k| read_dword(a, &k, "Current"));
        let set = control_set_name(current);
        let mut changed = 0usize;
        for svc in SERVICES {
            let Some(k) = open(a, hive.1, &format!("{set}\\Services\\{svc}"))? else {
                ctx.log(&format!("Defender: {svc} is not in this image"));
                continue;
            };
            let before = read_dword(a, &k, "Start");
            let n = wide("Start");
            let v = 4u32.to_le_bytes();
            let e = unsafe { (a.set_value)(k.1, n.as_ptr(), REG_DWORD, v.as_ptr(), 4) };
            if e != OK || read_dword(a, &k, "Start") != Some(4) {
                bail!("ORSetValue {svc} Start failed (Win32 error {e})");
            }
            ctx.log(&format!(
                "Defender: {svc} Start {} -> 4 (offline registry library)",
                before.map(|b| b.to_string()).unwrap_or_else(|| "unset".into())
            ));
            changed += 1;
        }
        if changed == 0 {
            bail!("no Defender service was found in {set} of the image");
        }
        let new_file = sibling(hive_file, ".xosnew");
        let _ = std::fs::remove_file(&new_file);
        let wnew = wide(&new_file.to_string_lossy());
        let mut e = unsafe { (a.save_hive)(hive.1, wnew.as_ptr(), 10, 0) };
        if e != OK {
            let _ = std::fs::remove_file(&new_file);
            e = unsafe { (a.save_hive)(hive.1, wnew.as_ptr(), 6, 3) };
        }
        drop(hive);
        if e != OK {
            let _ = std::fs::remove_file(&new_file);
            bail!("ORSaveHive failed (Win32 error {e})");
        }
        let edited = std::fs::read(&new_file);
        let _ = std::fs::remove_file(&new_file);
        let edited = edited.map_err(|e| anyhow!("reading the edited hive failed: {e}"))?;
        let original = std::fs::read(hive_file).map_err(|e| anyhow!("reading the original hive failed: {e}"))?;
        if let Err(e) = overwrite(hive_file, &edited) {
            let restored = overwrite(hive_file, &original);
            bail!(
                "writing the edited SYSTEM hive failed: {e}{}",
                if restored.is_ok() { "" } else { "; restoring the original failed too, so the image is damaged" }
            );
        }
        for log in [".LOG1", ".LOG2"] {
            let p = sibling(hive_file, log);
            if p.exists() {
                if let Err(e) = std::fs::remove_file(&p) {
                    ctx.warn(&format!("Defender: the stale hive log {} could not be deleted: {e}", p.display()));
                }
            }
        }
        Ok(changed)
    }

    fn overwrite(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().write(true).truncate(true).open(path)?;
        f.write_all(bytes)?;
        f.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_gate() {
        assert!(wanted(&["x".into(), "disable-defender".into()]));
        assert!(!wanted(&["enable-defender".into()]));
    }

    #[test]
    fn hive_clean_check() {
        let mut h = b"regf".to_vec();
        h.extend_from_slice(&7u32.to_le_bytes());
        h.extend_from_slice(&7u32.to_le_bytes());
        h.resize(0x200, 0);
        assert!(offline::is_clean(&h));
        h[0x90] = 1;
        assert!(!offline::is_clean(&h));
        h[0x90] = 0;
        h[8] = 8;
        assert!(!offline::is_clean(&h));
        assert!(!offline::is_clean(&h[..12]));
        assert!(!offline::is_clean(b"xxxx"));
    }

    #[test]
    fn control_set_names() {
        assert_eq!(control_set_name(Some(1)), "ControlSet001");
        assert_eq!(control_set_name(Some(2)), "ControlSet002");
        assert_eq!(control_set_name(None), "ControlSet001");
        assert_eq!(control_set_name(Some(0)), "ControlSet001");
    }
}
