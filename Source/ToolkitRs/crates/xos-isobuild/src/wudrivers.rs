use crate::hive::OfflineHive;
use anyhow::Result;
use std::path::Path;

pub const VALUES: &[(&str, &str, u32)] = &[
    (r"Policies\Microsoft\Windows\WindowsUpdate", "ExcludeWUDriversInQualityUpdate", 1),
    (r"Policies\Microsoft\Windows\DriverSearching", "SearchOrderConfig", 0),
    (r"Policies\Microsoft\Windows\DriverSearching", "DontSearchWindowsUpdate", 1),
    (r"Policies\Microsoft\Windows\DriverSearching", "DontPromptForWindowsUpdate", 1),
    (r"Microsoft\Windows\CurrentVersion\DriverSearching", "SearchOrderConfig", 0),
    (r"Microsoft\Windows\CurrentVersion\DriverSearching", "DontSearchWindowsUpdate", 1),
    (r"Microsoft\Windows\CurrentVersion\Device Metadata", "PreventDeviceMetadataFromNetwork", 1),
    (r"Policies\Microsoft\Windows\Device Metadata", "PreventDeviceMetadataFromNetwork", 1),
];

pub fn apply(software: &mut OfflineHive) -> Result<usize> {
    for (key, name, value) in VALUES {
        software.set_dword_create(key, name, *value)?;
    }
    Ok(VALUES.len())
}

pub fn block_offline(mount_dir: &Path) -> Result<usize> {
    let file = mount_dir.join("Windows").join("System32").join("config").join("SOFTWARE");
    let mut software = OfflineHive::open(&file)?;
    let n = apply(&mut software)?;
    software.save()?;
    Ok(n)
}

pub fn missing<F: Fn(&str, &str) -> Option<u32>>(read: F) -> Vec<String> {
    VALUES
        .iter()
        .filter(|(key, name, value)| read(&format!(r"SOFTWARE\{key}"), name) != Some(*value))
        .map(|(key, name, _)| format!(r"HKLM\SOFTWARE\{key}\{name}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_match_the_update_page_block() {
        let page = include_str!("../../xos-page-update/src/page.rs");
        let start = page.find("fn drivers_block").expect("drivers_block in the Update page");
        let body = &page[start..start + page[start..].find("let resulting_state").unwrap()];
        let consts = include_str!("../../xos-page-update/src/consts.rs");
        let path_of = |c: &str| {
            let line = consts.lines().find(|l| l.starts_with(&format!("pub const {c}: &str"))).unwrap_or_default();
            line.split("r\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or_default().to_string()
        };
        let mut sets = Vec::new();
        for line in body.lines().map(str::trim).filter(|l| l.starts_with("reg_set_dword(")) {
            let args: Vec<&str> = line["reg_set_dword(".len()..].trim_end_matches(");").split(',').map(str::trim).collect();
            let path = path_of(args[0]);
            let key = path.strip_prefix(r"HKLM\SOFTWARE\").expect("HKLM SOFTWARE path").to_string();
            sets.push((key, args[1].trim_matches('"').to_string(), args[2].parse::<u32>().unwrap()));
        }
        let mine: Vec<(String, String, u32)> = VALUES.iter().map(|(k, n, v)| (k.to_string(), n.to_string(), *v)).collect();
        assert_eq!(mine, sets, "the ISO block must equal the Update page's Block, so that page reads it as Disabled and Allow undoes it");
    }

    #[test]
    fn missing_lists_absent_and_wrong_values() {
        assert!(missing(|k, n| VALUES.iter().find(|(vk, vn, _)| k == format!(r"SOFTWARE\{vk}") && n == *vn).map(|v| v.2)).is_empty());
        let m = missing(|k, n| if n == "SearchOrderConfig" && k.contains("CurrentVersion") { Some(1) } else { VALUES.iter().find(|(vk, vn, _)| k == format!(r"SOFTWARE\{vk}") && n == *vn).map(|v| v.2) });
        assert_eq!(m, vec![r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching\SearchOrderConfig".to_string()]);
        assert_eq!(missing(|_, _| None).len(), VALUES.len());
    }
}
