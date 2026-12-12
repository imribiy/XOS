use std::ffi::c_void;
use std::path::Path;
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};

pub const LOCAL_BUILD: u16 = 1;
pub const TEST_EPOCH_YEAR: i32 = 2026;

pub fn file_version(path: &Path) -> Option<[u16; 4]> {
    unsafe {
        let wide: Vec<u16> = path.display().to_string().encode_utf16().chain(Some(0)).collect();
        let size = GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(wide.as_ptr()), None, size, data.as_mut_ptr() as *mut c_void).ok()?;
        let mut info: *mut c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let root: Vec<u16> = "\\".encode_utf16().chain(Some(0)).collect();
        if !VerQueryValueW(data.as_ptr() as *const c_void, PCWSTR(root.as_ptr()), &mut info, &mut len).as_bool()
            || info.is_null()
        {
            return None;
        }
        let f = &*(info as *const VS_FIXEDFILEINFO);
        Some([
            (f.dwFileVersionMS >> 16) as u16,
            (f.dwFileVersionMS & 0xFFFF) as u16,
            (f.dwFileVersionLS >> 16) as u16,
            (f.dwFileVersionLS & 0xFFFF) as u16,
        ])
    }
}

pub fn product_version_text(path: &Path) -> Option<String> {
    unsafe {
        let wide: Vec<u16> = path.display().to_string().encode_utf16().chain(Some(0)).collect();
        let size = GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(wide.as_ptr()), None, size, data.as_mut_ptr() as *mut c_void).ok()?;
        let query = |sub: &str| -> Option<(*mut c_void, u32)> {
            let mut info: *mut c_void = std::ptr::null_mut();
            let mut len = 0u32;
            let w: Vec<u16> = sub.encode_utf16().chain(Some(0)).collect();
            (VerQueryValueW(data.as_ptr() as *const c_void, PCWSTR(w.as_ptr()), &mut info, &mut len).as_bool()
                && !info.is_null())
            .then_some((info, len))
        };
        let mut pages = Vec::new();
        if let Some((info, len)) = query("\\VarFileInfo\\Translation") {
            let pairs = std::slice::from_raw_parts(info as *const u16, (len as usize) / 2);
            for c in pairs.chunks_exact(2) {
                pages.push(format!("{:04x}{:04x}", c[0], c[1]));
            }
        }
        pages.extend(["040904b0".to_string(), "040904e4".to_string(), "000004b0".to_string()]);
        for page in pages {
            if let Some((info, len)) = query(&format!("\\StringFileInfo\\{page}\\ProductVersion")) {
                let chars = std::slice::from_raw_parts(info as *const u16, len as usize);
                let end = chars.iter().position(|&c| c == 0).unwrap_or(chars.len());
                let text = String::from_utf16_lossy(&chars[..end]).trim().to_string();
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
        None
    }
}

pub fn parse_version(text: &str) -> Option<[u16; 4]> {
    let mut out = [0u16; 4];
    let mut any = false;
    for (slot, part) in out.iter_mut().zip(text.trim().split('.')) {
        *slot = part.trim().parse().ok()?;
        any = true;
    }
    any.then_some(out)
}

pub fn installer_version(path: &Path) -> Option<[u16; 4]> {
    match file_version(path) {
        Some(v) if v != [0, 0, 0, 0] => Some(v),
        _ => product_version_text(path).as_deref().and_then(parse_version),
    }
}

pub fn same_release(a: [u16; 4], b: [u16; 4]) -> bool {
    a[..3] == b[..3]
}

pub fn dotted(v: [u16; 4]) -> String {
    format!("{}.{}.{}.{}", v[0], v[1], v[2], v[3])
}

fn own_version() -> Option<[u16; 4]> {
    static OWN: OnceLock<Option<[u16; 4]>> = OnceLock::new();
    *OWN.get_or_init(|| std::env::current_exe().ok().and_then(|p| file_version(&p)))
}

fn release_parts(version: &str) -> [u16; 3] {
    let mut out = [0u16; 3];
    for (slot, part) in out.iter_mut().zip(version.split(['.', '-', '+'])) {
        *slot = part.parse().unwrap_or(0);
    }
    out
}

pub fn build_number_for(version: &str, own: Option<[u16; 4]>) -> u16 {
    match own {
        Some(v) if v[..3] == release_parts(version) => v[3],
        _ => 0,
    }
}

pub fn build_number() -> u16 {
    build_number_for(crate::VERSION, own_version())
}

pub fn full_version_for(version: &str, number: u16) -> String {
    if number == 0 {
        version.to_string()
    } else {
        format!("{version}.{number}")
    }
}

pub fn full_version() -> String {
    full_version_for(crate::VERSION, build_number())
}

pub fn test_build_time(number: u16) -> Option<chrono::DateTime<chrono::Utc>> {
    if number <= LOCAL_BUILD {
        return None;
    }
    let epoch = chrono::NaiveDate::from_ymd_opt(TEST_EPOCH_YEAR, 1, 1)?.and_hms_opt(0, 0, 0)?.and_utc();
    Some(epoch + chrono::Duration::hours(i64::from(number) - 2))
}

pub fn is_beta_channel(channel: Option<&str>) -> bool {
    channel.is_some_and(|c| c.trim().eq_ignore_ascii_case("beta"))
}

pub fn is_beta_build() -> bool {
    is_beta_channel(option_env!("XOS_CHANNEL"))
}

pub fn display_version_for(version: &str, number: u16, beta: bool) -> String {
    let full = full_version_for(version, number);
    if number == 0 && beta {
        format!("{full} Beta")
    } else {
        full
    }
}

pub fn display_version() -> String {
    display_version_for(crate::VERSION, build_number(), is_beta_build())
}

pub fn label_for(version: &str, number: u16, beta: bool) -> String {
    match number {
        0 => display_version_for(version, 0, beta),
        LOCAL_BUILD => format!("{version}.{number} (local build)"),
        n => match test_build_time(n) {
            Some(t) => format!("{version}.{n} (test build, {})", t.format("%Y-%m-%d %H:00 UTC")),
            None => format!("{version}.{n} (test build)"),
        },
    }
}

pub fn build_label() -> String {
    label_for(crate::VERSION, build_number(), is_beta_build())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_and_test_builds_read_apart() {
        assert_eq!(build_number_for("1.0.3", Some([1, 0, 3, 0])), 0);
        assert_eq!(build_number_for("1.0.3", Some([1, 0, 3, 8282])), 8282);
        assert_eq!(build_number_for("1.0.3", Some([1, 0, 2, 8282])), 0);
        assert_eq!(build_number_for("1.0.3", None), 0);
        assert_eq!(full_version_for("1.0.3", 0), "1.0.3");
        assert_eq!(full_version_for("1.0.3", 8282), "1.0.3.8282");
        assert_eq!(label_for("1.0.3", 0, false), "1.0.3");
        assert_eq!(label_for("1.1.1", 0, true), "1.1.1 Beta");
        assert_eq!(label_for("1.1.1", 8300, true), "1.1.1.8300 (test build, 2026-12-12 18:00 UTC)");
        assert_eq!(display_version_for("1.1.1", 0, true), "1.1.1 Beta");
        assert_eq!(display_version_for("1.1.1", 0, false), "1.1.1");
        assert_eq!(display_version_for("1.1.1", 1, true), "1.1.1.1");
        assert!(is_beta_channel(Some(" Beta ")));
        assert!(!is_beta_channel(Some("stable")));
        assert!(!is_beta_channel(None));
        assert_eq!(label_for("1.0.3", 1, false), "1.0.3.1 (local build)");
        assert_eq!(label_for("1.0.3", 2, false), "1.0.3.2 (test build, 2026-01-01 00:00 UTC)");
        assert_eq!(label_for("1.0.3", 8244, false), "1.0.3.8244 (test build, 2026-12-10 10:00 UTC)");
        assert!(same_release([1, 0, 3, 0], [1, 0, 3, 8244]));
        assert!(!same_release([1, 0, 3, 0], [1, 0, 4, 0]));
        assert_eq!(parse_version("1.0.3"), Some([1, 0, 3, 0]));
        assert_eq!(parse_version("1.0.3.8244"), Some([1, 0, 3, 8244]));
        assert_eq!(parse_version("1.0.3 beta"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn a_built_installer_reads_its_product_version() {
        let exe = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..").join("..").join("..").join("..").join("Test-Build").join("XOS-Toolkit-Setup.exe");
        if !exe.is_file() {
            return;
        }
        let v = installer_version(&exe).expect("installer version");
        assert_ne!(v, [0, 0, 0, 0]);
        assert!(v[0] >= 1, "{v:?}");
    }
}
