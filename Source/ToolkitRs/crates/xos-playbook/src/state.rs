use crate::host::{AppliedState, ApplyKind};
use std::cmp::Ordering;
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, KEY_WRITE};
use winreg::RegKey;

pub const STATE_KEY: &str = r"SOFTWARE\XOSToolkit\Playbook";
pub const OEM_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\OEMInformation";

pub fn write_state(s: &AppliedState) -> std::io::Result<()> {
    let (key, _) = RegKey::predef(HKEY_LOCAL_MACHINE).create_subkey_with_flags(STATE_KEY, KEY_WRITE | KEY_WOW64_64KEY)?;
    key.set_value("Version", &s.version)?;
    key.set_value("UniqueId", &s.unique_id)?;
    key.set_value("Options", &s.options)?;
    key.set_value("Result", &s.result)?;
    key.set_value("AppliedUtc", &s.applied_utc)?;
    key.set_value("Engine", &s.engine)?;
    key.set_value("RunDir", &s.run_dir)?;
    Ok(())
}

pub fn read_state() -> Option<AppliedState> {
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(STATE_KEY, KEY_READ | KEY_WOW64_64KEY)
        .ok()?;
    Some(AppliedState {
        version: key.get_value("Version").ok()?,
        unique_id: key.get_value("UniqueId").unwrap_or_default(),
        options: key.get_value("Options").unwrap_or_default(),
        result: key.get_value("Result").unwrap_or_default(),
        applied_utc: key.get_value("AppliedUtc").unwrap_or_default(),
        engine: key.get_value("Engine").unwrap_or_default(),
        run_dir: key.get_value("RunDir").unwrap_or_default(),
    })
}

pub fn oem_is_xos() -> bool {
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(OEM_KEY, KEY_READ | KEY_WOW64_64KEY)
        .ok()
        .and_then(|k| k.get_value::<String, _>("Manufacturer").ok())
        .map(|m| m.trim().eq_ignore_ascii_case("XOS"))
        .unwrap_or(false)
}

pub fn parse_version(text: &str) -> Vec<u64> {
    text.trim()
        .trim_start_matches(['V', 'v'])
        .split('.')
        .map(|p| p.trim().parse::<u64>().unwrap_or(0))
        .collect()
}

pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let (x, y) = (parse_version(a), parse_version(b));
    let n = x.len().max(y.len());
    for i in 0..n {
        let (l, r) = (x.get(i).copied().unwrap_or(0), y.get(i).copied().unwrap_or(0));
        if l != r {
            return l.cmp(&r);
        }
    }
    Ordering::Equal
}

pub const BOOT_ENTRY_PREFIX: &str = "XOS-Playbook-V";

pub fn boot_entry_version(bcdedit: &str) -> Option<String> {
    let at = bcdedit.find(BOOT_ENTRY_PREFIX)? + BOOT_ENTRY_PREFIX.len();
    let version: String = bcdedit[at..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    (!version.is_empty() && version.chars().any(|c| c.is_ascii_digit())).then_some(version)
}

pub fn newest_version(recorded: Option<String>, boot_entry: Option<String>) -> Option<String> {
    match (recorded.filter(|v| !v.trim().is_empty()), boot_entry) {
        (Some(a), Some(b)) => Some(if compare_versions(&a, &b) == Ordering::Less { b } else { a }),
        (a, b) => a.or(b),
    }
}

pub fn installed_version() -> Option<String> {
    if !oem_is_xos() {
        return None;
    }
    let boot = xos_sys::run_cmd_capture("bcdedit.exe", "/enum {current}");
    newest_version(read_state().map(|s| s.version), boot_entry_version(&boot.1))
}

pub fn kind_for(state: Option<&AppliedState>, oem_xos: bool, conf_version: &str) -> ApplyKind {
    match state {
        Some(s) => {
            if compare_versions(&s.version, conf_version) == Ordering::Equal {
                ApplyKind::RunAgain
            } else {
                ApplyKind::Upgrade
            }
        }
        None if oem_xos => ApplyKind::Upgrade,
        None => ApplyKind::Install,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(v: &str) -> AppliedState {
        AppliedState {
            version: v.into(),
            unique_id: String::new(),
            options: vec![],
            result: String::new(),
            applied_utc: String::new(),
            engine: String::new(),
            run_dir: String::new(),
        }
    }

    #[test]
    fn version_order() {
        assert_eq!(compare_versions("0.819", "0.819"), Ordering::Equal);
        assert_eq!(compare_versions("0.819", "0.820"), Ordering::Less);
        assert_eq!(compare_versions("1.0.0", "1.0"), Ordering::Equal);
        assert_eq!(compare_versions("V0.9", "0.10"), Ordering::Less);
    }

    #[test]
    fn installed_version_sources() {
        let entry = "Windows Boot Loader\r\nidentifier              {current}\r\ndescription             XOS-Playbook-V0.824\r\nlocale                  en-US\r\n";
        assert_eq!(boot_entry_version(entry).as_deref(), Some("0.824"));
        assert_eq!(boot_entry_version("description   Windows 11"), None);
        assert_eq!(boot_entry_version("description   XOS-Playbook-V"), None);
        let v = |s: &str| Some(s.to_string());
        assert_eq!(newest_version(None, v("0.819")), v("0.819"));
        assert_eq!(newest_version(v("0.824"), None), v("0.824"));
        assert_eq!(newest_version(v("0.820"), v("0.824")), v("0.824"));
        assert_eq!(newest_version(v("0.824"), v("0.820")), v("0.824"));
        assert_eq!(newest_version(v(" "), None), None);
    }

    #[test]
    fn apply_kind_table() {
        assert_eq!(kind_for(None, false, "0.819"), ApplyKind::Install);
        assert_eq!(kind_for(None, true, "0.819"), ApplyKind::Upgrade);
        assert_eq!(kind_for(Some(&st("0.819")), true, "0.819"), ApplyKind::RunAgain);
        assert_eq!(kind_for(Some(&st("0.800")), true, "0.819"), ApplyKind::Upgrade);
        assert_eq!(kind_for(Some(&st("0.900")), true, "0.819"), ApplyKind::Upgrade);
    }
}
