use std::ffi::c_void;
use std::path::Path;
use std::sync::OnceLock;

use anyhow::{anyhow, bail, Result};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LocalFree(mem: *mut c_void) -> *mut c_void;
    fn GetLastError() -> u32;
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

type CreateFileFn = unsafe extern "system" fn(*const u16, u32, u32, u32, u32, *mut u32) -> *mut c_void;
type SetTempFn = unsafe extern "system" fn(*mut c_void, *const u16) -> i32;
type LoadImageFn = unsafe extern "system" fn(*mut c_void, u32) -> *mut c_void;
type GetInfoFn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void, *mut u32) -> i32;
type SetInfoFn = unsafe extern "system" fn(*mut c_void, *const c_void, u32) -> i32;
type ExtractImagePathFn = unsafe extern "system" fn(*mut c_void, *const u16, *const u16, u32) -> i32;
type CloseFn = unsafe extern "system" fn(*mut c_void) -> i32;

struct Api {
    create_file: CreateFileFn,
    set_temp: SetTempFn,
    load_image: LoadImageFn,
    get_info: GetInfoFn,
    set_info: SetInfoFn,
    extract_image_path: Option<ExtractImagePathFn>,
    close: CloseFn,
}

fn api() -> Result<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let name: Vec<u16> = "wimgapi.dll".encode_utf16().chain(Some(0)).collect();
        let module = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if module.is_null() {
            return None;
        }
        let f = |n: &[u8]| GetProcAddress(module, n.as_ptr());
        let (a, b, c, d, e, g) = (
            f(b"WIMCreateFile\0"),
            f(b"WIMSetTemporaryPath\0"),
            f(b"WIMLoadImage\0"),
            f(b"WIMGetImageInformation\0"),
            f(b"WIMSetImageInformation\0"),
            f(b"WIMCloseHandle\0"),
        );
        if [a, b, c, d, e, g].iter().any(|p| p.is_null()) {
            return None;
        }
        let extract = f(b"WIMExtractImagePath\0");
        Some(Api {
            create_file: std::mem::transmute::<*mut c_void, CreateFileFn>(a),
            set_temp: std::mem::transmute::<*mut c_void, SetTempFn>(b),
            load_image: std::mem::transmute::<*mut c_void, LoadImageFn>(c),
            get_info: std::mem::transmute::<*mut c_void, GetInfoFn>(d),
            set_info: std::mem::transmute::<*mut c_void, SetInfoFn>(e),
            extract_image_path: (!extract.is_null())
                .then(|| std::mem::transmute::<*mut c_void, ExtractImagePathFn>(extract)),
            close: std::mem::transmute::<*mut c_void, CloseFn>(g),
        })
    })
    .as_ref()
    .ok_or_else(|| anyhow!("wimgapi.dll is not available on this PC"))
}

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const OPEN_EXISTING: u32 = 3;
const WIM_FLAG_ALLOW_LZMS: u32 = 0x2000_0000;

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect()
}

struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            if let Ok(a) = api() {
                unsafe { (a.close)(self.0) };
            }
        }
    }
}

fn open_image(wim: &Path, temp: &Path, index: u32, write: bool) -> Result<(Handle, Handle)> {
    let w = wide(wim);
    let t = wide(temp);
    let access = if write { GENERIC_READ | GENERIC_WRITE } else { GENERIC_READ };
    let flags = if write { 0 } else { WIM_FLAG_ALLOW_LZMS };
    let a = api()?;
    unsafe {
        let mut result = 0u32;
        let file = Handle((a.create_file)(w.as_ptr(), access, OPEN_EXISTING, flags, 0, &mut result));
        if file.0.is_null() {
            bail!("wimgapi could not open {}: error {}", wim.display(), GetLastError());
        }
        (a.set_temp)(file.0, t.as_ptr());
        let image = Handle((a.load_image)(file.0, index));
        if image.0.is_null() {
            bail!("wimgapi could not load image {index} of {}: error {}", wim.display(), GetLastError());
        }
        Ok((file, image))
    }
}

fn read_xml(image: &Handle) -> Result<String> {
    let a = api()?;
    unsafe {
        let mut buf: *mut c_void = std::ptr::null_mut();
        let mut size = 0u32;
        if (a.get_info)(image.0, &mut buf, &mut size) == 0 {
            return Err(anyhow!("WIMGetImageInformation failed: error {}", GetLastError()));
        }
        let units = std::slice::from_raw_parts(buf as *const u16, size as usize / 2);
        let text = String::from_utf16_lossy(units).trim_start_matches('\u{feff}').to_string();
        LocalFree(buf);
        Ok(text)
    }
}

fn tag_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let s = xml.find(&open)? + open.len();
    let e = xml[s..].find(&close)? + s;
    Some(xml[s..e].trim())
}

pub fn patched_xml(xml: &str, languages: &[String], default_language: &str) -> Option<String> {
    let windows_at = xml.find("<WINDOWS>")?;
    let mut add = String::new();
    let edition = tag_text(xml, "FLAGS").unwrap_or("").to_string();
    if !xml.contains("<EDITIONID>") && !edition.is_empty() {
        add.push_str(&format!("<EDITIONID>{edition}</EDITIONID>"));
    }
    if !xml.contains("<INSTALLATIONTYPE>") {
        let kind = if edition.to_ascii_lowercase().starts_with("server") { "Server" } else { "Client" };
        add.push_str(&format!("<INSTALLATIONTYPE>{kind}</INSTALLATIONTYPE>"));
    }
    if !xml.contains("<PRODUCTTYPE>") {
        add.push_str("<PRODUCTTYPE>WinNT</PRODUCTTYPE>");
    }
    if !xml.contains("<PRODUCTSUITE>") {
        add.push_str("<PRODUCTSUITE>Terminal Server</PRODUCTSUITE>");
    }
    if !xml.contains("<LANGUAGES>") && !default_language.is_empty() {
        let mut list = String::new();
        let all: Vec<&str> = if languages.is_empty() { vec![default_language] } else { languages.iter().map(String::as_str).collect() };
        for l in all {
            list.push_str(&format!("<LANGUAGE>{l}</LANGUAGE>"));
        }
        add.push_str(&format!("<LANGUAGES>{list}<DEFAULT>{default_language}</DEFAULT></LANGUAGES>"));
    }
    if add.is_empty() {
        return None;
    }
    let at = windows_at + "<WINDOWS>".len();
    let mut out = String::with_capacity(xml.len() + add.len());
    out.push_str(&xml[..at]);
    out.push_str(&add);
    out.push_str(&xml[at..]);
    Some(out)
}

pub fn ensure_edition_metadata(wim: &Path, temp: &Path, index: u32, languages: &[String], default_language: &str) -> Result<bool> {
    let xml = {
        let (_file, image) = open_image(wim, temp, index, false)?;
        read_xml(&image)?
    };
    let Some(new_xml) = patched_xml(&xml, languages, default_language) else { return Ok(false) };
    let (_file, image) = open_image(wim, temp, index, true)?;
    let mut bytes: Vec<u8> = vec![0xFF, 0xFE];
    bytes.extend(new_xml.encode_utf16().flat_map(|u| u.to_le_bytes()));
    let a = api()?;
    unsafe {
        if (a.set_info)(image.0, bytes.as_ptr() as *const c_void, bytes.len() as u32) == 0 {
            bail!("WIMSetImageInformation failed for image {index}: error {}", GetLastError());
        }
    }
    Ok(true)
}

pub fn extract_file(wim: &Path, temp: &Path, index: u32, image_path: &str, dest: &Path) -> Result<()> {
    let a = api()?;
    let extract = a
        .extract_image_path
        .ok_or_else(|| anyhow!("WIMExtractImagePath is not available in wimgapi.dll"))?;
    let (_file, image) = open_image(wim, temp, index, false)?;
    let src: Vec<u16> = image_path.encode_utf16().chain(Some(0)).collect();
    let dst = wide(dest);
    unsafe {
        if extract(image.0, src.as_ptr(), dst.as_ptr(), 0) == 0 {
            bail!(
                "WIMExtractImagePath failed for {} (index {}) from {}: error {}",
                image_path,
                index,
                wim.display(),
                GetLastError()
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = "<IMAGE INDEX=\"1\"><WINDOWS><ARCH>9</ARCH></WINDOWS><NAME>Windows 11 Pro</NAME><FLAGS>Professional</FLAGS></IMAGE>";

    #[test]
    fn adds_missing_edition_fields() {
        let out = patched_xml(XML, &["en-US".into()], "en-US").unwrap();
        assert!(out.contains("<EDITIONID>Professional</EDITIONID>"));
        assert!(out.contains("<INSTALLATIONTYPE>Client</INSTALLATIONTYPE>"));
        assert!(out.contains("<LANGUAGES><LANGUAGE>en-US</LANGUAGE><DEFAULT>en-US</DEFAULT></LANGUAGES>"));
        assert!(out.find("<EDITIONID>").unwrap() > out.find("<WINDOWS>").unwrap());
        assert!(patched_xml(&out, &["en-US".into()], "en-US").is_none());
    }
}
