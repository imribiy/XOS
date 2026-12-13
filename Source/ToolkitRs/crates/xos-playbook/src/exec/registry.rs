use super::process::{launch_code, Launch};
use super::{ActionResult, ExecCtx, Failure};
use crate::model::{ProcessSpec, RunAs};
use crate::model::{ActionKind, RegKeyOp, RegType, RegValueOp};
use std::io;
use std::sync::atomic::Ordering;
use winreg::enums::{
    HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_SET_VALUE, KEY_WOW64_64KEY, KEY_WRITE, REG_BINARY, REG_DWORD, REG_EXPAND_SZ,
    REG_MULTI_SZ, REG_NONE, REG_QWORD, REG_SZ,
};
use winreg::{RegKey, RegValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hive {
    LocalMachine,
    Users,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedPath {
    pub hive: Hive,
    pub sub_key: String,
}

fn starts_with_ci(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len() && text.is_char_boundary(prefix.len()) && text[..prefix.len()].eq_ignore_ascii_case(prefix)
}

pub fn map_path(path: &str, sid: &str) -> Result<MappedPath, String> {
    let trimmed = path.trim().trim_start_matches('\\');
    let (root, rest) = match trimmed.find('\\') {
        Some(i) => (&trimmed[..i], &trimmed[i + 1..]),
        None => (trimmed, ""),
    };
    let root_up = root.to_ascii_uppercase();
    match root_up.as_str() {
        "HKLM" | "HKEY_LOCAL_MACHINE" => Ok(MappedPath {
            hive: Hive::LocalMachine,
            sub_key: rest.to_string(),
        }),
        "HKCR" | "HKEY_CLASSES_ROOT" => Ok(MappedPath {
            hive: Hive::LocalMachine,
            sub_key: if rest.is_empty() {
                r"SOFTWARE\Classes".to_string()
            } else {
                format!(r"SOFTWARE\Classes\{}", rest)
            },
        }),
        "HKU" | "HKEY_USERS" => Ok(MappedPath {
            hive: Hive::Users,
            sub_key: rest.to_string(),
        }),
        "HKCU" | "HKEY_CURRENT_USER" => {
            if sid.is_empty() {
                return Err("HKCU needs the interactive user's SID".to_string());
            }
            let classes = r"Software\Classes";
            if starts_with_ci(rest, classes) && (rest.len() == classes.len() || rest.as_bytes()[classes.len()] == b'\\') {
                let tail = &rest[classes.len()..];
                Ok(MappedPath {
                    hive: Hive::Users,
                    sub_key: format!("{}_Classes{}", sid, tail),
                })
            } else if rest.is_empty() {
                Ok(MappedPath {
                    hive: Hive::Users,
                    sub_key: sid.to_string(),
                })
            } else {
                Ok(MappedPath {
                    hive: Hive::Users,
                    sub_key: format!(r"{}\{}", sid, rest),
                })
            }
        }
        _ => Err(format!("Unsupported registry root '{}'", root)),
    }
}

pub fn value_name(raw: &str) -> &str {
    if raw.eq_ignore_ascii_case("(Default)") {
        ""
    } else {
        raw
    }
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().chain(Some(0)).flat_map(|u| u.to_le_bytes()).collect()
}

fn parse_u64(text: &str) -> Result<u64, String> {
    let t = text.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).map_err(|_| format!("'{}' is not a valid number", text));
    }
    if let Ok(v) = t.parse::<u64>() {
        return Ok(v);
    }
    t.parse::<i64>()
        .map(|v| v as u64)
        .map_err(|_| format!("'{}' is not a valid number", text))
}

fn parse_dword(text: &str) -> Result<u32, String> {
    let bad = || format!("'{}' is not a valid DWORD value", text);
    let t = text.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u32::from_str_radix(hex, 16).map_err(|_| bad());
    }
    if let Ok(v) = t.parse::<u32>() {
        return Ok(v);
    }
    match t.parse::<i32>() {
        Ok(v) => Ok(v as u32),
        Err(_) => Err(bad()),
    }
}

fn clean_hex(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ',' && *c != '-')
        .collect();
    cleaned.trim_start_matches("0x").to_string()
}

fn multi_sz_parts(data: &str) -> impl Iterator<Item = &str> {
    data.split(['\n', '\0']).filter(|p| !p.is_empty())
}

fn parse_hex_bytes(text: &str) -> Result<Vec<u8>, String> {
    let cleaned = clean_hex(text);
    if cleaned.len() % 2 != 0 {
        return Err(format!("'{}' is not an even number of hex digits", text));
    }
    (0..cleaned.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&cleaned[i..i + 2], 16).map_err(|_| format!("'{}' is not valid hex", text)))
        .collect()
}

pub fn encode_data(kind: RegType, data: &str) -> Result<(winreg::enums::RegType, Vec<u8>), String> {
    Ok(match kind {
        RegType::Sz => (REG_SZ, utf16(data)),
        RegType::ExpandSz => (REG_EXPAND_SZ, utf16(data)),
        RegType::Dword => (REG_DWORD, parse_dword(data)?.to_le_bytes().to_vec()),
        RegType::Qword => (REG_QWORD, parse_u64(data)?.to_le_bytes().to_vec()),
        RegType::MultiSz => {
            let mut bytes = Vec::new();
            for part in multi_sz_parts(data) {
                bytes.extend(utf16(part));
            }
            bytes.extend([0, 0]);
            (REG_MULTI_SZ, bytes)
        }
        RegType::Binary => (REG_BINARY, parse_hex_bytes(data)?),
        RegType::None => (REG_NONE, parse_hex_bytes(data)?),
    })
}

pub fn io_failure(e: &io::Error) -> (String, String) {
    if super::is_access_denied(e) {
        (
            "UnauthorizedAccessException".to_string(),
            "Attempted to perform an unauthorized operation.".to_string(),
        )
    } else {
        ("IOException".to_string(), e.to_string())
    }
}

fn root(hive: Hive) -> RegKey {
    RegKey::predef(match hive {
        Hive::LocalMachine => HKEY_LOCAL_MACHINE,
        Hive::Users => HKEY_USERS,
    })
}

pub fn write_value(
    mapped: &MappedPath,
    name: &str,
    kind: winreg::enums::RegType,
    bytes: Vec<u8>,
) -> io::Result<()> {
    let (key, _) = root(mapped.hive).create_subkey_with_flags(&mapped.sub_key, KEY_WRITE | KEY_WOW64_64KEY)?;
    key.set_raw_value(name, &RegValue { bytes: bytes.into(), vtype: kind })
}

pub fn delete_value(mapped: &MappedPath, name: &str) -> io::Result<()> {
    match root(mapped.hive).open_subkey_with_flags(&mapped.sub_key, KEY_SET_VALUE | KEY_WOW64_64KEY) {
        Ok(key) => match key.delete_value(name) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

pub fn check_delete_key(mapped: &MappedPath) -> Result<(), String> {
    let depth = mapped.sub_key.split('\\').filter(|p| !p.is_empty()).count();
    if depth <= 1 {
        return Err(format!(
            "Refusing to delete '{}': a hive root or top-level key is never deleted.",
            reg_exe_key(mapped)
        ));
    }
    Ok(())
}

pub fn delete_key(mapped: &MappedPath) -> io::Result<()> {
    check_delete_key(mapped).map_err(|m| io::Error::new(io::ErrorKind::InvalidInput, m))?;
    match root(mapped.hive).delete_subkey_all(&mapped.sub_key) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

pub fn create_key(mapped: &MappedPath) -> io::Result<()> {
    root(mapped.hive)
        .create_subkey_with_flags(&mapped.sub_key, KEY_WRITE | KEY_WOW64_64KEY)
        .map(|_| ())
}

fn failure(action: &str, verb: &str, target: &str, e: &io::Error) -> Failure {
    let (kind, message) = io_failure(e);
    let summary = format!("{} failed to {} {}", action, verb, target);
    let detail = format!("[{}] {}", kind, message);
    if super::is_access_denied(e) {
        Failure::access_denied(summary, detail)
    } else {
        Failure::with_detail(summary, detail)
    }
}

pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| c == ' ' || c == '\t' || c == '"') {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut slashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

pub fn reg_exe_key(mapped: &MappedPath) -> String {
    let root = match mapped.hive {
        Hive::LocalMachine => "HKLM",
        Hive::Users => "HKU",
    };
    if mapped.sub_key.is_empty() {
        root.to_string()
    } else {
        format!("{}\\{}", root, mapped.sub_key)
    }
}

pub fn reg_type_name(kind: RegType) -> &'static str {
    match kind {
        RegType::Dword => "REG_DWORD",
        RegType::Qword => "REG_QWORD",
        RegType::Sz => "REG_SZ",
        RegType::ExpandSz => "REG_EXPAND_SZ",
        RegType::MultiSz => "REG_MULTI_SZ",
        RegType::Binary => "REG_BINARY",
        RegType::None => "REG_NONE",
    }
}

fn value_args(name: &str) -> Vec<String> {
    if name.is_empty() {
        vec!["/ve".to_string()]
    } else {
        vec!["/v".to_string(), quote_arg(name)]
    }
}

pub fn reg_exe_path() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    format!(r"{}\System32\reg.exe", root.trim_end_matches('\\'))
}

pub fn reg_exe_line(op: &RegFallback) -> String {
    reg_exe_line_with(&reg_exe_path(), op)
}

fn reg_data_arg(kind: RegType, data: &str) -> String {
    match kind {
        RegType::Dword => parse_dword(data).map(|v| v.to_string()).unwrap_or_else(|_| data.to_string()),
        RegType::Qword => parse_u64(data).map(|v| v.to_string()).unwrap_or_else(|_| data.to_string()),
        RegType::MultiSz => multi_sz_parts(data).collect::<Vec<_>>().join("\\0"),
        RegType::Binary | RegType::None => clean_hex(data),
        RegType::Sz | RegType::ExpandSz => data.to_string(),
    }
}

pub fn reg_exe_line_with(exe: &str, op: &RegFallback) -> String {
    let mut a: Vec<String> = vec![quote_arg(exe)];
    match op {
        RegFallback::AddValue { key, name, kind, data } => {
            a.push("add".into());
            a.push(quote_arg(key));
            a.extend(value_args(name));
            a.push("/t".into());
            a.push(reg_type_name(*kind).into());
            a.push("/d".into());
            a.push(quote_arg(&reg_data_arg(*kind, data)));
            a.push("/f".into());
        }
        RegFallback::DeleteValue { key, name } => {
            a.push("delete".into());
            a.push(quote_arg(key));
            a.extend(value_args(name));
            a.push("/f".into());
        }
        RegFallback::DeleteKey { key } => {
            a.push("delete".into());
            a.push(quote_arg(key));
            a.push("/f".into());
        }
        RegFallback::AddKey { key } => {
            a.push("add".into());
            a.push(quote_arg(key));
            a.push("/f".into());
        }
    }
    a.push("/reg:64".into());
    a.join(" ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegFallback {
    AddValue { key: String, name: String, kind: RegType, data: String },
    DeleteValue { key: String, name: String },
    DeleteKey { key: String },
    AddKey { key: String },
}

mod privileged {
    use super::{Hive, MappedPath};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
        HKEY, HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_ALL_ACCESS, KEY_WOW64_64KEY, REG_OPTION_BACKUP_RESTORE, REG_VALUE_TYPE,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn root(h: Hive) -> HKEY {
        match h {
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
            Hive::Users => HKEY_USERS,
        }
    }

    fn missing(e: WIN32_ERROR) -> bool {
        e == ERROR_FILE_NOT_FOUND || e == ERROR_PATH_NOT_FOUND
    }

    fn check(e: WIN32_ERROR) -> Result<(), String> {
        if e == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("Win32 error {}", e.0))
        }
    }

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    fn create(m: &MappedPath) -> Result<Key, String> {
        let sub = wide(&m.sub_key);
        let mut hk = HKEY::default();
        let e = unsafe {
            RegCreateKeyExW(
                root(m.hive),
                PCWSTR(sub.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_BACKUP_RESTORE,
                KEY_ALL_ACCESS | KEY_WOW64_64KEY,
                None,
                &mut hk,
                None,
            )
        };
        check(e).map(|_| Key(hk))
    }

    fn open(hive: HKEY, sub_key: &str) -> Result<Option<Key>, String> {
        let sub = wide(sub_key);
        let mut hk = HKEY::default();
        let e = unsafe {
            RegOpenKeyExW(
                hive,
                PCWSTR(sub.as_ptr()),
                Some(REG_OPTION_BACKUP_RESTORE.0),
                KEY_ALL_ACCESS | KEY_WOW64_64KEY,
                &mut hk,
            )
        };
        if missing(e) {
            return Ok(None);
        }
        check(e).map(|_| Some(Key(hk)))
    }

    pub fn set_value(m: &MappedPath, name: &str, kind: u32, bytes: &[u8]) -> Result<(), String> {
        let k = create(m)?;
        let n = wide(name);
        check(unsafe { RegSetValueExW(k.0, PCWSTR(n.as_ptr()), None, REG_VALUE_TYPE(kind), Some(bytes)) })
    }

    pub fn delete_value(m: &MappedPath, name: &str) -> Result<(), String> {
        let Some(k) = open(root(m.hive), &m.sub_key)? else { return Ok(()) };
        let n = wide(name);
        let e = unsafe { RegDeleteValueW(k.0, PCWSTR(n.as_ptr())) };
        if missing(e) {
            return Ok(());
        }
        check(e)
    }

    pub fn create_key(m: &MappedPath) -> Result<(), String> {
        create(m).map(|_| ())
    }

}

fn privileged_retry(mapped: &MappedPath, op: &RegFallback) -> Result<(), String> {
    match op {
        RegFallback::AddValue { name, kind, data, .. } => {
            let (vt, bytes) = encode_data(*kind, data)?;
            privileged::set_value(mapped, name, vt as u32, &bytes)
        }
        RegFallback::DeleteValue { name, .. } => privileged::delete_value(mapped, name),
        RegFallback::DeleteKey { .. } => Err("key deletion is left to the TrustedInstaller retry".to_string()),
        RegFallback::AddKey { .. } => privileged::create_key(mapped),
    }
}

enum RetryError {
    Refused(String),
    Cancelled,
}

fn retry_chain(ctx: &ExecCtx, mapped: &MappedPath, summary: &str, op: &RegFallback) -> Result<(), RetryError> {
    if matches!(op, RegFallback::DeleteKey { .. }) {
        check_delete_key(mapped).map_err(RetryError::Refused)?;
    }
    if privileged_retry(mapped, op).is_ok() {
        return Ok(());
    }
    let line = reg_exe_line(op);
    let l = Launch {
        line,
        runas: RunAs::TrustedInstaller,
        spec: ProcessSpec {
            exe_dir: false,
            wait: true,
            runas: RunAs::TrustedInstaller,
            timeout_ms: Some(120_000),
        },
        label: "Registry fallback",
        show_out: true,
        show_err: true,
        xsudo: true,
    };
    match launch_code(ctx, &l) {
        Ok(Some(0)) => Ok(()),
        Ok(code) => Err(RetryError::Refused(format!(
            "{}; the retry as TrustedInstaller was refused too (exit code {}). The value is protected on this Windows image and was left as it is.",
            summary,
            code.map(|c| c.to_string()).unwrap_or_else(|| "unknown".into())
        ))),
        Err(e) if e.cancelled => Err(RetryError::Cancelled),
        Err(e) => Err(RetryError::Refused(format!(
            "{}; the retry as TrustedInstaller failed: {}",
            summary, e.summary
        ))),
    }
}

pub fn apply_entry(ctx: &ExecCtx, mapped: &MappedPath, op: RegFallback) -> ActionResult {
    let summary = format!("Registry change on {}", reg_exe_key(mapped));
    let first = match &op {
        RegFallback::AddValue { name, kind, data, .. } => encode_data(*kind, data)
            .map_err(|m| Failure::with_detail(summary.clone(), m))
            .and_then(|(vt, bytes)| write_value(mapped, name, vt, bytes).map_err(|e| failure("RegistryValueAction", "add value", &reg_exe_key(mapped), &e))),
        RegFallback::DeleteValue { name, .. } => {
            delete_value(mapped, name).map_err(|e| failure("RegistryValueAction", "delete value", &reg_exe_key(mapped), &e))
        }
        RegFallback::DeleteKey { .. } => {
            delete_key(mapped).map_err(|e| failure("RegistryKeyAction", "delete key", &reg_exe_key(mapped), &e))
        }
        RegFallback::AddKey { .. } => create_key(mapped).map_err(|e| failure("RegistryKeyAction", "add key", &reg_exe_key(mapped), &e)),
    };
    let f = match first {
        Ok(()) => return Ok(()),
        Err(f) if f.denied => f,
        Err(f) => return Err(f),
    };
    match retry_chain(ctx, mapped, &f.summary, &op) {
        Ok(()) => Ok(()),
        Err(RetryError::Cancelled) => Err(Failure::cancelled()),
        Err(RetryError::Refused(refused)) => {
            ctx.log.info(&refused);
            Err(f)
        }
    }
}

fn with_fallback(
    ctx: &ExecCtx,
    mapped: &MappedPath,
    first: Result<(), Failure>,
    op: RegFallback,
    path: &str,
) -> ActionResult {
    let f = match first {
        Ok(()) => return Ok(()),
        Err(f) if f.denied => f,
        Err(f) => return Err(f),
    };
    ctx.log.info("Access denied; retrying with higher rights.");
    match retry_chain(ctx, mapped, &f.summary, &op) {
        Ok(()) => Ok(()),
        Err(RetryError::Cancelled) => Err(Failure::cancelled()),
        Err(RetryError::Refused(refused)) => {
            ctx.log.info(&refused);
            if ctx.defer_refused {
                let entry = super::deferred::DeferredEntry::from_op(mapped, &op, path, ctx.line.load(Ordering::Relaxed));
                match super::deferred::append(&ctx.run_dir, &entry) {
                    Ok(()) => ctx.log.info("Refused in this boot; will be applied again after the next restart."),
                    Err(e) => ctx.log.warning(&format!("Could not record the refused write for the next restart: {}", e)),
                }
            }
            Err(f)
        }
    }
}

pub fn run(ctx: &ExecCtx, kind: &ActionKind) -> ActionResult {
    match kind {
        ActionKind::RegistryValue {
            path,
            value,
            value_type,
            data,
            operation,
        } => {
            let mapped = map_path(path, &ctx.user.sid).map_err(Failure::new)?;
            let name = value_name(value);
            let target = format!("'{}' in key '{}'", value, path);
            match operation {
                RegValueOp::Delete => {
                    ctx.log.info(&format!("Deleting value '{}' in key '{}'...", value, path));
                    let first = delete_value(&mapped, name).map_err(|e| failure("RegistryValueAction", "delete value", &target, &e));
                    with_fallback(
                        ctx,
                        &mapped,
                        first,
                        RegFallback::DeleteValue { key: reg_exe_key(&mapped), name: name.to_string() },
                        path,
                    )
                }
                RegValueOp::Add | RegValueOp::Set => {
                    ctx.log.info(&format!("Adding value '{}' in key '{}'...", value, path));
                    let t = value_type.ok_or_else(|| Failure::new("registry value has no type"))?;
                    let (vt, bytes) = encode_data(t, data).map_err(|m| {
                        Failure::with_detail(format!("RegistryValueAction failed to add value {}", target), m)
                    })?;
                    let first = write_value(&mapped, name, vt, bytes)
                        .map_err(|e| failure("RegistryValueAction", "add value", &target, &e));
                    with_fallback(
                        ctx,
                        &mapped,
                        first,
                        RegFallback::AddValue { key: reg_exe_key(&mapped), name: name.to_string(), kind: t, data: data.clone() },
                        path,
                    )
                }
            }
        }
        ActionKind::RegistryKey { path, operation } => {
            let mapped = map_path(path, &ctx.user.sid).map_err(Failure::new)?;
            let target = format!("'{}'", path);
            match operation {
                RegKeyOp::Delete => {
                    ctx.log.info(&format!("Deleting registry key '{}'...", path));
                    let first = delete_key(&mapped).map_err(|e| failure("RegistryKeyAction", "delete key", &target, &e));
                    with_fallback(ctx, &mapped, first, RegFallback::DeleteKey { key: reg_exe_key(&mapped) }, path)
                }
                RegKeyOp::Add => {
                    ctx.log.info(&format!("Adding registry key '{}'...", path));
                    let first = create_key(&mapped).map_err(|e| failure("RegistryKeyAction", "add key", &target, &e));
                    with_fallback(ctx, &mapped, first, RegFallback::AddKey { key: reg_exe_key(&mapped) }, path)
                }
            }
        }
        _ => Err(Failure::new("not a registry action")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SID: &str = "S-1-5-21-1-2-3-1001";

    fn m(p: &str) -> MappedPath {
        map_path(p, SID).unwrap()
    }

    #[test]
    fn hklm_and_hku_pass_through() {
        assert_eq!(
            m(r"HKLM\SOFTWARE\XOSToolkit"),
            MappedPath {
                hive: Hive::LocalMachine,
                sub_key: r"SOFTWARE\XOSToolkit".into()
            }
        );
        assert_eq!(
            m(r"HKEY_USERS\S-1-5-20\Software\X"),
            MappedPath {
                hive: Hive::Users,
                sub_key: r"S-1-5-20\Software\X".into()
            }
        );
        assert_eq!(m(r"HKU\.DEFAULT\Control Panel\Desktop").sub_key, r".DEFAULT\Control Panel\Desktop");
    }

    #[test]
    fn hkcr_maps_to_machine_classes() {
        assert_eq!(
            m(r"HKCR\.psm1\OpenWithProgids"),
            MappedPath {
                hive: Hive::LocalMachine,
                sub_key: r"SOFTWARE\Classes\.psm1\OpenWithProgids".into()
            }
        );
    }

    #[test]
    fn hkcu_maps_to_the_user_hive_and_classes() {
        assert_eq!(
            m(r"HKCU\SOFTWARE\Microsoft\Windows"),
            MappedPath {
                hive: Hive::Users,
                sub_key: format!(r"{}\SOFTWARE\Microsoft\Windows", SID)
            }
        );
        assert_eq!(m(r"HKCU\Software\Classes\.x\Shell").sub_key, format!(r"{}_Classes\.x\Shell", SID));
        assert_eq!(m(r"hkcu\software\classes").sub_key, format!("{}_Classes", SID));
        assert_eq!(
            m(r"HKCU\Software\ClassesX\Foo").sub_key,
            format!(r"{}\Software\ClassesX\Foo", SID)
        );
        assert!(map_path(r"HKCU\X", "").is_err());
        assert!(map_path(r"HKXX\X", SID).is_err());
    }

    #[test]
    fn wow6432node_is_literal() {
        assert_eq!(
            m(r"HKLM\SOFTWARE\WOW6432Node\Policies").sub_key,
            r"SOFTWARE\WOW6432Node\Policies"
        );
    }

    #[test]
    fn default_value_names() {
        assert_eq!(value_name(""), "");
        assert_eq!(value_name("(Default)"), "");
        assert_eq!(value_name("(default)"), "");
        assert_eq!(value_name("(DEFAULT)"), "");
        assert_eq!(value_name("Start"), "Start");
    }

    #[test]
    fn dword_range_is_checked() {
        assert!(encode_data(RegType::Dword, "4294967295").is_ok());
        assert!(encode_data(RegType::Dword, "4294967296").is_err());
        assert!(encode_data(RegType::Dword, "0xFFFFFFFF").is_ok());
        assert!(encode_data(RegType::Dword, "0x100000000").is_err());
        assert!(encode_data(RegType::Dword, "-2147483648").is_ok());
        assert!(encode_data(RegType::Dword, "-2147483649").is_err());
        assert!(encode_data(RegType::Qword, "4294967296").is_ok());
    }

    #[test]
    fn access_denied_is_a_denied_failure() {
        let e = io::Error::from_raw_os_error(5);
        let f = failure("RegistryValueAction", "add value", "'x'", &e);
        assert!(f.denied);
        assert!(f.detail.unwrap().starts_with("[UnauthorizedAccessException]"));
        let e = io::Error::from_raw_os_error(87);
        assert!(!failure("RegistryValueAction", "add value", "'x'", &e).denied);
    }

    #[test]
    fn reg_exe_fallback_lines() {
        let k = reg_exe_key(&m(r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Shell\ShellUIHosts\CrossDeviceResumeHost"));
        let line = reg_exe_line_with("reg.exe", &RegFallback::AddValue {
            key: k,
            name: "ProcessPath".into(),
            kind: RegType::Sz,
            data: r"%SystemRoot%\system32\ShellHost.exe".into(),
        });
        assert_eq!(
            line,
            r"reg.exe add HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Shell\ShellUIHosts\CrossDeviceResumeHost /v ProcessPath /t REG_SZ /d %SystemRoot%\system32\ShellHost.exe /f /reg:64"
        );
        let line = reg_exe_line_with("reg.exe", &RegFallback::AddValue {
            key: r"HKU\S-1\Software\A B".into(),
            name: "".into(),
            kind: RegType::ExpandSz,
            data: r#""%SystemRoot%\x.exe" "%1""#.into(),
        });
        assert_eq!(line, r#"reg.exe add "HKU\S-1\Software\A B" /ve /t REG_EXPAND_SZ /d "\"%SystemRoot%\x.exe\" \"%1\"" /f /reg:64"#);
        let add = |kind: RegType, data: &str| {
            reg_exe_line_with(
                "reg.exe",
                &RegFallback::AddValue { key: "HKLM\\K".into(), name: "D".into(), kind, data: data.into() },
            )
        };
        assert_eq!(add(RegType::Dword, "0x10"), r"reg.exe add HKLM\K /v D /t REG_DWORD /d 16 /f /reg:64");
        assert_eq!(add(RegType::Dword, "-1"), r"reg.exe add HKLM\K /v D /t REG_DWORD /d 4294967295 /f /reg:64");
        assert_eq!(add(RegType::Qword, "0x10"), r"reg.exe add HKLM\K /v D /t REG_QWORD /d 16 /f /reg:64");
        assert_eq!(add(RegType::Binary, "01 FF-0a"), r"reg.exe add HKLM\K /v D /t REG_BINARY /d 01FF0a /f /reg:64");
        assert_eq!(add(RegType::None, "0x0102"), r"reg.exe add HKLM\K /v D /t REG_NONE /d 0102 /f /reg:64");
        assert_eq!(add(RegType::MultiSz, "a\n\nb"), r"reg.exe add HKLM\K /v D /t REG_MULTI_SZ /d a\0b /f /reg:64");
        assert_eq!(add(RegType::MultiSz, "a\0b"), r"reg.exe add HKLM\K /v D /t REG_MULTI_SZ /d a\0b /f /reg:64");
        assert_eq!(
            reg_exe_line_with("reg.exe", &RegFallback::DeleteKey { key: "HKLM\\K".into() }),
            r"reg.exe delete HKLM\K /f /reg:64"
        );
        assert_eq!(quote_arg(r"C:\a b\"), r#""C:\a b\\""#);
    }

    #[test]
    fn reg_exe_uses_the_system_directory() {
        let line = reg_exe_line(&RegFallback::AddKey { key: "HKLM\\K".into() });
        assert!(line.to_ascii_lowercase().ends_with(r"\system32\reg.exe add hklm\k /f /reg:64"), "{}", line);
        assert!(!line.starts_with("reg.exe"));
    }

    #[test]
    fn hive_roots_and_top_level_keys_are_never_deleted() {
        assert!(check_delete_key(&m(r"HKLM\SOFTWARE")).is_err());
        assert!(check_delete_key(&m("HKLM")).is_err());
        assert!(check_delete_key(&m(r"HKU")).is_err());
        assert!(check_delete_key(&m(&format!(r"HKU\{}", SID))).is_err());
        assert!(check_delete_key(&m(r"HKCU")).is_err());
        assert!(check_delete_key(&m(r"HKCU\Software\Classes")).is_err());
        assert!(check_delete_key(&m(r"HKLM\SOFTWARE\XOSToolkit")).is_ok());
        assert!(check_delete_key(&m(r"HKCU\Software")).is_ok());
        assert!(check_delete_key(&m(r"HKCR\.psm1")).is_ok());
        let e = delete_key(&m(r"HKLM\SOFTWARE")).unwrap_err();
        assert!(e.to_string().contains("Refusing to delete"));
        assert!(!super::super::is_access_denied(&e));
    }

    #[test]
    fn data_encoding() {
        assert_eq!(encode_data(RegType::Dword, "3670016").unwrap().1, 3670016u32.to_le_bytes().to_vec());
        assert_eq!(encode_data(RegType::Dword, "0x10").unwrap().1, 16u32.to_le_bytes().to_vec());
        assert_eq!(encode_data(RegType::Dword, "-1").unwrap().1, u32::MAX.to_le_bytes().to_vec());
        assert!(encode_data(RegType::Dword, "abc").is_err());
        assert_eq!(encode_data(RegType::Sz, "").unwrap().1, vec![0, 0]);
        assert_eq!(encode_data(RegType::Sz, "A").unwrap().1, vec![65, 0, 0, 0]);
        assert_eq!(encode_data(RegType::Qword, "5").unwrap().1, 5u64.to_le_bytes().to_vec());
        assert_eq!(encode_data(RegType::Binary, "01 ff").unwrap().1, vec![1, 255]);
        assert_eq!(encode_data(RegType::MultiSz, "a\nb").unwrap().1, vec![97, 0, 0, 0, 98, 0, 0, 0, 0, 0]);
    }
}
