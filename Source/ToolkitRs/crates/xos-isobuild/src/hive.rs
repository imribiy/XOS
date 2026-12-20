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
const PATH_NOT_FOUND: u32 = 3;
const NO_MORE_ITEMS: u32 = 259;
const MORE_DATA: u32 = 234;
const REG_SZ: u32 = 1;
const REG_EXPAND_SZ: u32 = 2;
const REG_DWORD: u32 = 4;

type OpenHiveFn = unsafe extern "system" fn(*const u16, *mut *mut c_void) -> u32;
type OpenKeyFn = unsafe extern "system" fn(*mut c_void, *const u16, *mut *mut c_void) -> u32;
type GetValueFn = unsafe extern "system" fn(*mut c_void, *const u16, *const u16, *mut u32, *mut c_void, *mut u32) -> u32;
type SetValueFn = unsafe extern "system" fn(*mut c_void, *const u16, u32, *const u8, u32) -> u32;
type DeleteKeyFn = unsafe extern "system" fn(*mut c_void, *const u16) -> u32;
type CreateKeyFn =
    unsafe extern "system" fn(*mut c_void, *const u16, *const u16, u32, *const c_void, *mut *mut c_void, *mut u32) -> u32;
type EnumKeyFn =
    unsafe extern "system" fn(*mut c_void, u32, *mut u16, *mut u32, *mut u16, *mut u32, *mut c_void) -> u32;
type CloseFn = unsafe extern "system" fn(*mut c_void) -> u32;
type SaveHiveFn = unsafe extern "system" fn(*mut c_void, *const u16, u32, u32) -> u32;

struct Api {
    open_hive: OpenHiveFn,
    open_key: OpenKeyFn,
    get_value: GetValueFn,
    set_value: SetValueFn,
    delete_key: DeleteKeyFn,
    create_key: CreateKeyFn,
    enum_key: EnumKeyFn,
    close_key: CloseFn,
    save_hive: SaveHiveFn,
    close_hive: CloseFn,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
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
            open_hive: std::mem::transmute::<*mut c_void, OpenHiveFn>(f(b"OROpenHive\0")?),
            open_key: std::mem::transmute::<*mut c_void, OpenKeyFn>(f(b"OROpenKey\0")?),
            get_value: std::mem::transmute::<*mut c_void, GetValueFn>(f(b"ORGetValue\0")?),
            set_value: std::mem::transmute::<*mut c_void, SetValueFn>(f(b"ORSetValue\0")?),
            delete_key: std::mem::transmute::<*mut c_void, DeleteKeyFn>(f(b"ORDeleteKey\0")?),
            create_key: std::mem::transmute::<*mut c_void, CreateKeyFn>(f(b"ORCreateKey\0")?),
            enum_key: std::mem::transmute::<*mut c_void, EnumKeyFn>(f(b"OREnumKey\0")?),
            close_key: std::mem::transmute::<*mut c_void, CloseFn>(f(b"ORCloseKey\0")?),
            save_hive: std::mem::transmute::<*mut c_void, SaveHiveFn>(f(b"ORSaveHive\0")?),
            close_hive: std::mem::transmute::<*mut c_void, CloseFn>(f(b"ORCloseHive\0")?),
        })
    })
    .as_ref()
    .ok_or_else(|| anyhow!("offreg.dll is not available"))
}

struct Key(&'static Api, *mut c_void);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            (self.0.close_key)(self.1);
        }
    }
}

pub fn is_clean(header: &[u8]) -> bool {
    header.len() >= 0x94 && &header[0..4] == b"regf" && header[4..8] == header[8..12] && header[0x90..0x94] == [0, 0, 0, 0]
}

fn sibling(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

pub struct OfflineHive {
    api: &'static Api,
    handle: *mut c_void,
    file: PathBuf,
    changed: bool,
    read_only: bool,
}

impl Drop for OfflineHive {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                (self.api.close_hive)(self.handle);
            }
        }
    }
}

impl OfflineHive {
    pub fn open(file: &Path) -> Result<OfflineHive> {
        let mut header = [0u8; 0x94];
        {
            use std::io::Read;
            std::fs::File::open(file)
                .map_err(|e| anyhow!("opening {} failed: {e}", file.display()))?
                .read_exact(&mut header)?;
        }
        if !is_clean(&header) {
            bail!("the hive {} has unflushed changes, so the offline edit was refused", file.display());
        }
        let api = api()?;
        let path = wide(&file.to_string_lossy());
        let mut h = std::ptr::null_mut();
        let e = unsafe { (api.open_hive)(path.as_ptr(), &mut h) };
        if e != OK {
            bail!("OROpenHive {} failed (Win32 error {e})", file.display());
        }
        Ok(OfflineHive { api, handle: h, file: file.to_path_buf(), changed: false, read_only: false })
    }

    pub fn open_read_only(file: &Path) -> Result<OfflineHive> {
        let api = api()?;
        let path = wide(&file.to_string_lossy());
        let mut h = std::ptr::null_mut();
        let e = unsafe { (api.open_hive)(path.as_ptr(), &mut h) };
        if e != OK {
            bail!("OROpenHive {} failed (Win32 error {e})", file.display());
        }
        Ok(OfflineHive { api, handle: h, file: file.to_path_buf(), changed: false, read_only: true })
    }

    fn key(&self, sub: &str) -> Result<Option<Key>> {
        let s = wide(sub);
        let mut k = std::ptr::null_mut();
        let e = unsafe { (self.api.open_key)(self.handle, s.as_ptr(), &mut k) };
        match e {
            OK => Ok(Some(Key(self.api, k))),
            NOT_FOUND | PATH_NOT_FOUND => Ok(None),
            _ => bail!("OROpenKey {sub} failed (Win32 error {e})"),
        }
    }

    pub fn exists(&self, sub: &str) -> Result<bool> {
        Ok(self.key(sub)?.is_some())
    }

    pub fn dword(&self, sub: &str, name: &str) -> Result<Option<u32>> {
        let Some(k) = self.key(sub)? else { return Ok(None) };
        let n = wide(name);
        let mut kind = 0u32;
        let mut data = 0u32;
        let mut len = 4u32;
        let e = unsafe {
            (self.api.get_value)(k.1, std::ptr::null(), n.as_ptr(), &mut kind, &mut data as *mut u32 as *mut c_void, &mut len)
        };
        Ok((e == OK && kind == REG_DWORD && len == 4).then_some(data))
    }

    pub fn string(&self, sub: &str, name: &str) -> Result<Option<String>> {
        let Some(k) = self.key(sub)? else { return Ok(None) };
        let n = wide(name);
        let mut kind = 0u32;
        let mut len = 0u32;
        let e = unsafe {
            (self.api.get_value)(k.1, std::ptr::null(), n.as_ptr(), &mut kind, std::ptr::null_mut(), &mut len)
        };
        if e == NOT_FOUND || e == PATH_NOT_FOUND {
            return Ok(None);
        }
        if e != OK {
            bail!("ORGetValue {sub}\\{name} failed (Win32 error {e})");
        }
        if kind != REG_SZ && kind != REG_EXPAND_SZ {
            return Ok(None);
        }
        if len == 0 {
            return Ok(Some(String::new()));
        }
        let mut buf = vec![0u16; (len as usize).div_ceil(2)];
        let mut cap = (buf.len() * 2) as u32;
        let e = unsafe {
            (self.api.get_value)(k.1, std::ptr::null(), n.as_ptr(), &mut kind, buf.as_mut_ptr() as *mut c_void, &mut cap)
        };
        if e != OK {
            bail!("ORGetValue {sub}\\{name} failed (Win32 error {e})");
        }
        let units = &buf[..(cap as usize / 2).min(buf.len())];
        Ok(Some(String::from_utf16_lossy(units).trim_end_matches('\0').to_string()))
    }

    pub fn set_dword(&mut self, sub: &str, name: &str, value: u32) -> Result<bool> {
        if self.read_only {
            bail!("cannot modify a read-only hive");
        }
        let Some(k) = self.key(sub)? else { return Ok(false) };
        let n = wide(name);
        let v = value.to_le_bytes();
        let e = unsafe { (self.api.set_value)(k.1, n.as_ptr(), REG_DWORD, v.as_ptr(), 4) };
        if e != OK {
            bail!("ORSetValue {sub}\\{name} failed (Win32 error {e})");
        }
        self.changed = true;
        Ok(true)
    }

    pub fn create_key(&mut self, sub: &str) -> Result<()> {
        if self.read_only {
            bail!("cannot modify a read-only hive");
        }
        let mut path = String::new();
        for part in sub.split('\\').filter(|p| !p.is_empty()) {
            if !path.is_empty() {
                path.push('\\');
            }
            path.push_str(part);
            let w = wide(&path);
            let mut k = std::ptr::null_mut();
            let mut disposition = 0u32;
            let e = unsafe {
                (self.api.create_key)(self.handle, w.as_ptr(), std::ptr::null(), 0, std::ptr::null(), &mut k, &mut disposition)
            };
            if e != OK {
                bail!("ORCreateKey {path} failed (Win32 error {e})");
            }
            drop(Key(self.api, k));
            if disposition == 1 {
                self.changed = true;
            }
        }
        Ok(())
    }

    pub fn set_dword_create(&mut self, sub: &str, name: &str, value: u32) -> Result<()> {
        self.create_key(sub)?;
        if !self.set_dword(sub, name, value)? {
            bail!("the key {sub} is missing after it was created");
        }
        Ok(())
    }

    pub fn set_string(&mut self, sub: &str, name: &str, value: &str, expand: bool) -> Result<bool> {
        if self.read_only {
            bail!("cannot modify a read-only hive");
        }
        let Some(k) = self.key(sub)? else { return Ok(false) };
        let n = wide(name);
        let bytes: Vec<u8> = wide(value).into_iter().flat_map(|u| u.to_le_bytes()).collect();
        let kind = if expand { REG_EXPAND_SZ } else { REG_SZ };
        let e = unsafe { (self.api.set_value)(k.1, n.as_ptr(), kind, bytes.as_ptr(), bytes.len() as u32) };
        if e != OK {
            bail!("ORSetValue {sub}\\{name} failed (Win32 error {e})");
        }
        self.changed = true;
        Ok(true)
    }

    pub fn set_string_create(&mut self, sub: &str, name: &str, value: &str, expand: bool) -> Result<()> {
        self.create_key(sub)?;
        if !self.set_string(sub, name, value, expand)? {
            bail!("the key {sub} is missing after it was created");
        }
        Ok(())
    }

    pub fn subkeys(&self, sub: &str) -> Result<Vec<String>> {
        let opened = if sub.is_empty() { None } else { self.key(sub)? };
        if !sub.is_empty() && opened.is_none() {
            return Ok(Vec::new());
        }
        let handle = opened.as_ref().map(|k| k.1).unwrap_or(self.handle);
        let mut out = Vec::new();
        let mut index = 0u32;
        loop {
            let mut buf = vec![0u16; 512];
            let mut len = buf.len() as u32;
            let e = unsafe {
                (self.api.enum_key)(
                    handle,
                    index,
                    buf.as_mut_ptr(),
                    &mut len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            match e {
                OK => out.push(String::from_utf16_lossy(&buf[..len as usize])),
                NO_MORE_ITEMS => break,
                MORE_DATA => bail!("OREnumKey {sub}: a subkey name is longer than 512 characters"),
                _ => bail!("OREnumKey {sub} failed (Win32 error {e})"),
            }
            index += 1;
        }
        Ok(out)
    }

    pub fn delete_tree(&mut self, sub: &str) -> Result<bool> {
        if self.read_only {
            bail!("cannot modify a read-only hive");
        }
        if self.key(sub)?.is_none() {
            return Ok(false);
        }
        for child in self.subkeys(sub)? {
            self.delete_tree(&format!("{sub}\\{child}"))?;
        }
        let (parent, leaf) = match sub.rfind('\\') {
            Some(i) => (&sub[..i], &sub[i + 1..]),
            None => ("", sub),
        };
        let leaf_w = wide(leaf);
        let e = if parent.is_empty() {
            unsafe { (self.api.delete_key)(self.handle, leaf_w.as_ptr()) }
        } else {
            let Some(p) = self.key(parent)? else { return Ok(false) };
            unsafe { (self.api.delete_key)(p.1, leaf_w.as_ptr()) }
        };
        if e != OK {
            bail!("ORDeleteKey {sub} failed (Win32 error {e})");
        }
        self.changed = true;
        Ok(true)
    }

    pub fn save(mut self) -> Result<bool> {
        if self.read_only {
            bail!("cannot save a read-only hive");
        }
        if !self.changed {
            return Ok(false);
        }
        let new_file = sibling(&self.file, ".xosnew");
        let _ = std::fs::remove_file(&new_file);
        let wnew = wide(&new_file.to_string_lossy());
        let mut e = unsafe { (self.api.save_hive)(self.handle, wnew.as_ptr(), 10, 0) };
        if e != OK {
            let _ = std::fs::remove_file(&new_file);
            e = unsafe { (self.api.save_hive)(self.handle, wnew.as_ptr(), 6, 3) };
        }
        unsafe {
            (self.api.close_hive)(self.handle);
        }
        self.handle = std::ptr::null_mut();
        if e != OK {
            let _ = std::fs::remove_file(&new_file);
            bail!("ORSaveHive failed (Win32 error {e})");
        }
        let edited = std::fs::read(&new_file);
        let _ = std::fs::remove_file(&new_file);
        let edited = edited.map_err(|e| anyhow!("reading the edited hive failed: {e}"))?;
        let original = std::fs::read(&self.file).map_err(|e| anyhow!("reading the original hive failed: {e}"))?;
        if let Err(e) = overwrite(&self.file, &edited) {
            let intact = std::fs::read(&self.file).map(|b| b == original).unwrap_or(false);
            let restored = intact || overwrite(&self.file, &original).is_ok();
            bail!(
                "writing the edited hive {} failed: {e}{}",
                self.file.display(),
                if restored { "" } else { "; restoring the original failed too, so the image is damaged" }
            );
        }
        for log in [".LOG1", ".LOG2"] {
            let p = sibling(&self.file, log);
            if p.exists() {
                let _ = std::fs::remove_file(&p);
            }
        }
        Ok(true)
    }
}

fn overwrite(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().write(true).truncate(true).open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_header() {
        let mut h = b"regf".to_vec();
        h.extend_from_slice(&3u32.to_le_bytes());
        h.extend_from_slice(&3u32.to_le_bytes());
        h.resize(0x200, 0);
        assert!(is_clean(&h));
        h[8] = 4;
        assert!(!is_clean(&h));
    }

    #[test]
    fn edit_a_real_hive_copy() {
        let dir = std::env::temp_dir().join(format!("xos-hive-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("TEST");
        let _ = std::fs::remove_file(&file);
        let Ok(a) = api() else { return };
        type CreateHiveFn = unsafe extern "system" fn(*mut *mut c_void) -> u32;
        type CreateKeyFn = unsafe extern "system" fn(
            *mut c_void,
            *const u16,
            *const u16,
            u32,
            *const c_void,
            *mut *mut c_void,
            *mut u32,
        ) -> u32;
        unsafe {
            let name = wide("offreg.dll");
            let module = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            let create_hive: CreateHiveFn = std::mem::transmute(GetProcAddress(module, b"ORCreateHive\0".as_ptr()));
            let create_key: CreateKeyFn = std::mem::transmute(GetProcAddress(module, b"ORCreateKey\0".as_ptr()));
            let mut h = std::ptr::null_mut();
            assert_eq!(create_hive(&mut h), 0);
            for sub in ["A", "A\\Owners", "A\\Owners\\Deep", "B"] {
                let s = wide(sub);
                let mut k = std::ptr::null_mut();
                assert_eq!(create_key(h, s.as_ptr(), std::ptr::null(), 0, std::ptr::null(), &mut k, std::ptr::null_mut()), 0);
                (a.close_key)(k);
            }
            let w = wide(&file.to_string_lossy());
            assert_eq!((a.save_hive)(h, w.as_ptr(), 6, 3), 0);
            (a.close_hive)(h);
        }
        let mut hive = OfflineHive::open(&file).unwrap();
        assert_eq!(hive.subkeys("").unwrap().len(), 2);
        assert!(hive.set_dword("A", "Visibility", 1).unwrap());
        assert!(!hive.set_dword("Missing", "Visibility", 1).unwrap());
        assert!(hive.delete_tree("A\\Owners").unwrap());
        assert!(!hive.delete_tree("A\\Owners").unwrap());
        assert!(hive.delete_tree("B").unwrap());
        hive.set_dword_create("A\\New\\Deeper", "Value", 7).unwrap();
        hive.set_dword_create("A\\New\\Deeper", "Value", 8).unwrap();
        hive.set_string_create("A\\New\\Deeper", "Cmd", "cmd.exe /c \"%WINDIR%\\test.cmd\"", true).unwrap();
        assert!(hive.save().unwrap());
        let hive = OfflineHive::open(&file).unwrap();
        assert_eq!(hive.dword("A\\New\\Deeper", "Value").unwrap(), Some(8));
        assert_eq!(hive.string("A\\New\\Deeper", "Cmd").unwrap().as_deref(), Some("cmd.exe /c \"%WINDIR%\\test.cmd\""));
        assert_eq!(hive.dword("A", "Visibility").unwrap(), Some(1));
        assert!(!hive.exists("A\\Owners").unwrap());
        assert!(!hive.exists("B").unwrap());
        assert!(hive.exists("A").unwrap());
        drop(hive);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_only_hive_reads_strings_and_refuses_writes() {
        let dir = std::env::temp_dir().join(format!("xos-hive-ro-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("SOFTWARE");
        let _ = std::fs::remove_file(&file);
        let Ok(a) = api() else { return };
        type CreateHiveFn = unsafe extern "system" fn(*mut *mut c_void) -> u32;
        type CreateKeyFn = unsafe extern "system" fn(
            *mut c_void,
            *const u16,
            *const u16,
            u32,
            *const c_void,
            *mut *mut c_void,
            *mut u32,
        ) -> u32;
        unsafe {
            let name = wide("offreg.dll");
            let module = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            let create_hive: CreateHiveFn = std::mem::transmute(GetProcAddress(module, b"ORCreateHive\0".as_ptr()));
            let create_key: CreateKeyFn = std::mem::transmute(GetProcAddress(module, b"ORCreateKey\0".as_ptr()));
            let mut h = std::ptr::null_mut();
            assert_eq!(create_hive(&mut h), 0);
            let mut cur = h;
            let mut opened = Vec::new();
            for part in ["Microsoft", "Windows NT", "CurrentVersion"] {
                let s = wide(part);
                let mut k = std::ptr::null_mut();
                assert_eq!(create_key(cur, s.as_ptr(), std::ptr::null(), 0, std::ptr::null(), &mut k, std::ptr::null_mut()), 0);
                opened.push(k);
                cur = k;
            }
            let val_name = wide("CurrentBuild");
            let val_data: Vec<u8> = wide("19045").into_iter().flat_map(|u| u.to_le_bytes()).collect();
            assert_eq!((a.set_value)(cur, val_name.as_ptr(), REG_SZ, val_data.as_ptr(), val_data.len() as u32), 0);
            for k in opened.into_iter().rev() {
                (a.close_key)(k);
            }
            let w = wide(&file.to_string_lossy());
            assert_eq!((a.save_hive)(h, w.as_ptr(), 6, 3), 0);
            (a.close_hive)(h);
        }
        let mut hive = OfflineHive::open_read_only(&file).unwrap();
        assert_eq!(
            hive.string(r"Microsoft\Windows NT\CurrentVersion", "CurrentBuild").unwrap().as_deref(),
            Some("19045")
        );
        assert_eq!(hive.string(r"Microsoft\Windows NT\CurrentVersion", "Missing").unwrap(), None);
        assert!(hive.set_dword(r"Microsoft\Windows NT\CurrentVersion", "X", 1).is_err());
        assert!(hive.save().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
