use crate::log::LogHeader;
use windows::core::PCWSTR;
use windows::Win32::Globalization::{GetSystemDefaultLocaleName, GetUserDefaultLocaleName};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY};

pub fn windows_build() -> u64 {
    xos_sys::get_windows_build_number().max(0) as u64
}

pub fn windows_version_text() -> String {
    let key = winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", KEY_READ | KEY_WOW64_64KEY);
    let Ok(key) = key else {
        return String::from("Windows");
    };
    let product: String = key.get_value("ProductName").unwrap_or_else(|_| "Windows".to_string());
    let build: String = key.get_value("CurrentBuildNumber").unwrap_or_default();
    let ubr: u32 = key.get_value("UBR").unwrap_or(0);
    let product = if windows_build() >= 22000 {
        product.replace("Windows 10", "Windows 11")
    } else {
        product
    };
    format!("{} {}.{}", product, build, ubr)
}

fn locale(f: impl Fn(&mut [u16]) -> i32) -> String {
    let mut buf = [0u16; 85];
    let n = f(&mut buf);
    if n <= 1 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..(n as usize - 1)])
}

fn memory_text() -> String {
    unsafe {
        let mut m = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if GlobalMemoryStatusEx(&mut m).is_ok() {
            format!("{} GB", (m.ullTotalPhys as f64 / 1024.0 / 1024.0 / 1024.0).round() as u64)
        } else {
            String::new()
        }
    }
}

fn free_space_text() -> String {
    unsafe {
        let root: Vec<u16> = "C:\\".encode_utf16().chain(Some(0)).collect();
        let mut free = 0u64;
        if GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), Some(&mut free), None, None).is_ok() {
            format!("{} GB", free / 1024 / 1024 / 1024)
        } else {
            String::new()
        }
    }
}

pub fn header(playbook: &str, version: &str, options: &[String]) -> LogHeader {
    LogHeader {
        engine: xos_core::build_id::full_version(),
        windows_version: windows_version_text(),
        system_language: locale(|b| unsafe { GetSystemDefaultLocaleName(b) }),
        user_language: locale(|b| unsafe { GetUserDefaultLocaleName(b) }),
        architecture: if cfg!(target_arch = "x86_64") { "X64" } else { "Arm64" }.to_string(),
        system_memory: memory_text(),
        system_threads: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        free_space: free_space_text(),
        playbook: playbook.to_string(),
        version: version.to_string(),
        options: options.to_vec(),
    }
}
