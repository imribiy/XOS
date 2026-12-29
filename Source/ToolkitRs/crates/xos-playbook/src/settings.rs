use crate::exec::registry::value_name as normalize_value_name;
use crate::model::{ActionKind, RegType, RegValueOp, ServiceOp};
use crate::payload::LoadedPlaybook;
use crate::plan::make_plan;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use winreg::enums::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_READ, KEY_WOW64_64KEY, KEY_WRITE,
    REG_DWORD, REG_EXPAND_SZ, REG_QWORD, REG_SZ,
};
use winreg::{RegKey, RegValue};

pub const EMBEDDED_REGISTRY_DEFAULTS_TSV: &str =
    include_str!("../../../resources/XOS-RegistryDefaults.tsv");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryDefaultRow {
    pub path: String,
    pub value: String,
    pub kind: String,
    pub data: String,
    pub builds: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedSetting {
    pub id: String,
    pub path: String,
    pub value: String,
    pub reg_type: String,
    pub xos_data: String,
    #[serde(default)]
    pub stock_kind: Option<String>,
    #[serde(default)]
    pub stock_data: Option<String>,
    #[serde(default)]
    pub source_file: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AppliedProvenance {
    #[serde(default)]
    pub playbook_version: String,
    #[serde(default)]
    pub applied_utc: String,
    #[serde(default)]
    pub applied_build: Option<u64>,
    #[serde(default)]
    pub user_sid: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub settings: Vec<ManagedSetting>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriftStatus {
    Intact,
    RevertedToStock,
    ModifiedByUserOrOther,
    Missing,
}

impl DriftStatus {
    pub fn label(self) -> &'static str {
        match self {
            DriftStatus::Intact => "Intact",
            DriftStatus::RevertedToStock => "Reverted to Windows default",
            DriftStatus::ModifiedByUserOrOther => "Changed from XOS value",
            DriftStatus::Missing => "Missing",
        }
    }

    pub fn is_auto_repairable(self) -> bool {
        matches!(self, DriftStatus::RevertedToStock | DriftStatus::Missing)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriftItem {
    pub setting: ManagedSetting,
    pub status: DriftStatus,
    pub live_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTarget {
    pub hive_name: &'static str,
    pub sub_key: String,
    pub allow_ti_fallback: bool,
    pub wow64_64: bool,
}

fn starts_with_ci(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len() && text[..prefix.len()].eq_ignore_ascii_case(prefix)
}

pub fn resolve_reg_target(path: &str, user_sid: &str) -> Result<ResolvedTarget, String> {
    let norm = normalize_reg_path(path);
    if let Some(sub) = norm.strip_prefix("HKLM\\") {
        return Ok(ResolvedTarget {
            hive_name: "HKLM",
            sub_key: sub.to_string(),
            allow_ti_fallback: true,
            wow64_64: true,
        });
    }
    if let Some(rest) = norm.strip_prefix("HKCU\\") {
        if !user_sid.trim().is_empty() {
            let sid = user_sid.trim();
            let classes = r"Software\Classes";
            let sub_key = if starts_with_ci(rest, classes)
                && (rest.len() == classes.len() || rest.as_bytes()[classes.len()] == b'\\')
            {
                let tail = &rest[classes.len()..];
                format!("{sid}_Classes{tail}")
            } else {
                format!(r"{sid}\{rest}")
            };
            return Ok(ResolvedTarget {
                hive_name: "HKU",
                sub_key,
                allow_ti_fallback: false,
                wow64_64: false,
            });
        }
        return Ok(ResolvedTarget {
            hive_name: "HKCU",
            sub_key: rest.to_string(),
            allow_ti_fallback: false,
            wow64_64: false,
        });
    }
    Err(format!("unsupported hive: {}", path))
}

fn open_root_hive(hive_name: &str) -> Option<RegKey> {
    match hive_name {
        "HKLM" => Some(RegKey::predef(HKEY_LOCAL_MACHINE)),
        "HKU" => Some(RegKey::predef(HKEY_USERS)),
        "HKCU" => Some(RegKey::predef(HKEY_CURRENT_USER)),
        _ => None,
    }
}

fn normalize_reg_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('\\');
    if starts_with_ci(trimmed, "HKEY_LOCAL_MACHINE\\") {
        format!("HKLM\\{}", &trimmed["HKEY_LOCAL_MACHINE\\".len()..])
    } else if starts_with_ci(trimmed, "HKEY_CURRENT_USER\\") {
        format!("HKCU\\{}", &trimmed["HKEY_CURRENT_USER\\".len()..])
    } else if starts_with_ci(trimmed, "HKEY_USERS\\") {
        format!("HKU\\{}", &trimmed["HKEY_USERS\\".len()..])
    } else {
        trimmed.to_string()
    }
}

fn canonical_key(path: &str, value: &str) -> String {
    format!(
        "{}\\{}",
        normalize_reg_path(path).to_ascii_lowercase(),
        normalize_value_name(value.trim()).to_ascii_lowercase()
    )
}

fn reg_type_name(rt: RegType) -> &'static str {
    match rt {
        RegType::Dword => "REG_DWORD",
        RegType::Qword => "REG_QWORD",
        RegType::Sz => "REG_SZ",
        RegType::ExpandSz => "REG_EXPAND_SZ",
        RegType::MultiSz => "REG_MULTI_SZ",
        RegType::Binary => "REG_BINARY",
        RegType::None => "REG_NONE",
    }
}

fn build_matches(builds_spec: &str, build: Option<u64>) -> bool {
    let spec = builds_spec.trim();
    if spec.is_empty() || spec == "*" {
        return true;
    }
    let Some(b) = build else {
        return true;
    };
    let b_str = b.to_string();
    spec.split(',').any(|part| part.trim() == b_str)
}

pub fn parse_registry_defaults(tsv: &str, build: Option<u64>) -> Vec<RegistryDefaultRow> {
    let mut rows = Vec::new();
    for line in tsv.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 4 {
            continue;
        }
        let builds = cols.get(4).copied().unwrap_or("*").trim().to_string();
        if !build_matches(&builds, build) {
            continue;
        }
        rows.push(RegistryDefaultRow {
            path: normalize_reg_path(cols[0]),
            value: normalize_value_name(cols[1].trim()).to_string(),
            kind: cols[2].trim().to_ascii_lowercase(),
            data: cols[3].trim().to_string(),
            builds,
        });
    }
    rows
}

fn is_trackable_path(norm_path: &str) -> bool {
    let upper = norm_path.to_ascii_uppercase();
    if !(upper.starts_with("HKLM\\") || upper.starts_with("HKCU\\")) {
        return false;
    }
    if upper.contains("\\XOSTOOLKIT") || upper.contains("\\OEMINFORMATION") {
        return false;
    }
    true
}

pub fn is_excluded_setting(norm_path: &str, value_name: &str) -> bool {
    let path_upper = normalize_reg_path(norm_path).to_ascii_uppercase();
    if path_upper == r"HKLM\SOFTWARE\MICROSOFT\WINDOWS\CURRENTVERSION\WTDS\COMPONENTS" {
        return true;
    }
    if path_upper == r"HKLM\SOFTWARE\MICROSOFT\WINDOWS SEARCH"
        && value_name.trim().eq_ignore_ascii_case("SetupCompletedSuccessfully")
    {
        return true;
    }
    if path_upper == r"HKLM\SOFTWARE\POLICIES\MICROSOFT\WINDOWS\WINDOWSUPDATE"
        && value_name.trim().eq_ignore_ascii_case("DisableDualScan")
    {
        return true;
    }
    false
}

fn normalize_dword_str(raw: &str) -> String {
    let t = raw.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        if let Ok(n) = u32::from_str_radix(hex, 16) {
            return n.to_string();
        }
    }
    if let Ok(n) = t.parse::<i64>() {
        if n < 0 {
            return (n as i32 as u32).to_string();
        }
        return (n as u32).to_string();
    }
    t.to_string()
}

fn normalize_qword_str(raw: &str) -> String {
    let t = raw.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        if let Ok(n) = u64::from_str_radix(hex, 16) {
            return n.to_string();
        }
    }
    if let Ok(n) = t.parse::<i64>() {
        return (n as u64).to_string();
    }
    if let Ok(n) = t.parse::<u64>() {
        return n.to_string();
    }
    t.to_string()
}

fn normalize_by_type(reg_type: &str, raw: &str) -> String {
    match reg_type {
        "REG_DWORD" => normalize_dword_str(raw),
        "REG_QWORD" => normalize_qword_str(raw),
        _ => raw.to_string(),
    }
}

pub fn extract_managed_settings(
    loaded: &LoadedPlaybook,
    options: &[String],
    build: Option<u64>,
    registry_defaults_tsv: Option<&str>,
) -> Vec<ManagedSetting> {
    let plan = make_plan(&loaded.actions, &loaded.conf, options, build, &[]);
    let defaults_map: HashMap<String, RegistryDefaultRow> = registry_defaults_tsv
        .map(|tsv| {
            parse_registry_defaults(tsv, build)
                .into_iter()
                .map(|row| (canonical_key(&row.path, &row.value), row))
                .collect()
        })
        .unwrap_or_default();

    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, ManagedSetting> = HashMap::new();

    for planned in plan.actions.iter().filter(|a| a.included) {
        let ActionKind::RegistryValue {
            path,
            value,
            value_type,
            data,
            operation,
        } = &planned.action.kind
        else {
            continue;
        };
        if !matches!(operation, RegValueOp::Add | RegValueOp::Set) {
            continue;
        }
        let norm_path = normalize_reg_path(path);
        if !is_trackable_path(&norm_path) {
            continue;
        }
        let Some(rt) = value_type else {
            continue;
        };
        if !matches!(
            rt,
            RegType::Dword | RegType::Qword | RegType::Sz | RegType::ExpandSz
        ) {
            continue;
        }
        let val_name = normalize_value_name(value.trim()).to_string();
        if is_excluded_setting(&norm_path, &val_name) {
            continue;
        }
        let key = canonical_key(&norm_path, &val_name);
        let default_row = defaults_map.get(&key);
        let rtype = reg_type_name(*rt);
        let normalized_data = normalize_by_type(rtype, data);
        let id = if val_name.is_empty() {
            format!("{}\\(Default)", norm_path)
        } else {
            format!("{}\\{}", norm_path, val_name)
        };
        let setting = ManagedSetting {
            id,
            path: norm_path,
            value: val_name,
            reg_type: rtype.to_string(),
            xos_data: normalized_data,
            stock_kind: default_row.map(|r| r.kind.clone()),
            stock_data: default_row.map(|r| {
                if r.kind == "dword" {
                    normalize_dword_str(&r.data)
                } else {
                    r.data.clone()
                }
            }),
            source_file: planned.action.file.clone(),
        };
        if !map.contains_key(&key) {
            order.push(key.clone());
        }
        map.insert(key, setting);
    }

    let mut result: Vec<ManagedSetting> = order
        .into_iter()
        .filter_map(|k| map.remove(&k))
        .collect();
    result.extend(extract_disabled_services(loaded, options, build));
    result
}

pub fn extract_disabled_services(
    loaded: &LoadedPlaybook,
    options: &[String],
    build: Option<u64>,
) -> Vec<ManagedSetting> {
    let plan = make_plan(&loaded.actions, &loaded.conf, options, build, &[]);
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, (String, u32, String)> = HashMap::new();
    for planned in plan.actions.iter().filter(|a| a.included) {
        let ActionKind::Service {
            name,
            operation: ServiceOp::Change,
            startup: Some(start),
        } = &planned.action.kind
        else {
            continue;
        };
        let trimmed = name.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = trimmed.to_ascii_lowercase();
        if !map.contains_key(&key) {
            order.push(key.clone());
        }
        map.insert(key, (trimmed.to_string(), *start, planned.action.file.clone()));
    }
    order
        .into_iter()
        .filter_map(|k| map.remove(&k))
        .filter(|(_, start, _)| *start == 4)
        .map(|(name, _, source_file)| ManagedSetting {
            id: format!(r"SERVICE\{name}"),
            path: "SERVICE".into(),
            value: name,
            reg_type: "SERVICE".into(),
            xos_data: "4".into(),
            stock_kind: Some("service_enabled".into()),
            stock_data: None,
            source_file,
        })
        .collect()
}

pub fn filter_accepted_settings(
    settings: Vec<ManagedSetting>,
    user_sid: &str,
) -> Vec<ManagedSetting> {
    settings
        .into_iter()
        .filter(|s| {
            if is_excluded_setting(&s.path, &s.value) {
                return false;
            }
            match read_live_value(s, user_sid) {
                LiveRead::Value(v) => classify_drift(s, Some(&v)) == DriftStatus::Intact,
                LiveRead::NotFound | LiveRead::AccessDenied => false,
            }
        })
        .collect()
}

pub fn merge_delta_provenance(
    prev: Option<&AppliedProvenance>,
    extracted: &[ManagedSetting],
    accepted_now: Vec<ManagedSetting>,
    new_version: &str,
    applied_utc: &str,
    live_build: u64,
    user_sid: &str,
    options: &[String],
) -> AppliedProvenance {
    let mut seen: std::collections::HashSet<String> =
        accepted_now.iter().map(|s| s.id.clone()).collect();
    let ext_by_id: HashMap<&str, &ManagedSetting> =
        extracted.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut merged = accepted_now;
    if let Some(p) = prev {
        for old in &p.settings {
            if !seen.contains(&old.id) {
                if let Some(ext) = ext_by_id.get(old.id.as_str()) {
                    if ext.xos_data == old.xos_data && !is_excluded_setting(&ext.path, &ext.value) {
                        merged.push((*ext).clone());
                        seen.insert(old.id.clone());
                    }
                }
            }
        }
        if !p.settings.iter().any(|s| s.reg_type == "SERVICE") {
            for ext in extracted {
                if ext.reg_type == "SERVICE"
                    && !seen.contains(&ext.id)
                    && !is_excluded_setting(&ext.path, &ext.value)
                {
                    merged.push(ext.clone());
                    seen.insert(ext.id.clone());
                }
            }
        }
    }
    let applied_build = prev.and_then(|p| p.applied_build).or(Some(live_build));
    AppliedProvenance {
        playbook_version: new_version.to_string(),
        applied_utc: applied_utc.to_string(),
        applied_build,
        user_sid: user_sid.to_string(),
        options: options.to_vec(),
        settings: merged,
    }
}

pub fn provenance_path() -> PathBuf {
    let base = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    base.join("XOS").join("applied-settings.json")
}

pub fn write_provenance(prov: &AppliedProvenance) -> std::io::Result<()> {
    let path = provenance_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(prov)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json.as_bytes())?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn read_provenance() -> Option<AppliedProvenance> {
    let path = provenance_path();
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => return None,
    };
    match serde_json::from_str(&text) {
        Ok(prov) => Some(prov),
        Err(e) => {
            xos_core::log::log(&format!(
                "[WARN] Setup: could not parse provenance {}: {}",
                path.display(),
                e
            ));
            None
        }
    }
}

pub fn delete_provenance() -> std::io::Result<()> {
    let path = provenance_path();
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LiveRead {
    Value(String),
    NotFound,
    AccessDenied,
}

fn read_live_value(setting: &ManagedSetting, user_sid: &str) -> LiveRead {
    if setting.reg_type == "SERVICE" {
        let start = xos_sys::get_service_start_type(&setting.value);
        if start < 0 {
            return LiveRead::AccessDenied;
        }
        return LiveRead::Value(start.to_string());
    }
    let Ok(target) = resolve_reg_target(&setting.path, user_sid) else {
        return LiveRead::NotFound;
    };
    let Some(root) = open_root_hive(target.hive_name) else {
        return LiveRead::NotFound;
    };
    let flags = if target.wow64_64 {
        KEY_READ | KEY_WOW64_64KEY
    } else {
        KEY_READ
    };
    let key = match root.open_subkey_with_flags(&target.sub_key, flags) {
        Ok(k) => k,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return LiveRead::AccessDenied;
        }
        Err(_) => return LiveRead::NotFound,
    };
    let raw: RegValue = match key.get_raw_value(&setting.value) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return LiveRead::AccessDenied;
        }
        Err(_) => return LiveRead::NotFound,
    };
    match raw.vtype {
        REG_DWORD if raw.bytes.len() == 4 => {
            let n = u32::from_le_bytes([raw.bytes[0], raw.bytes[1], raw.bytes[2], raw.bytes[3]]);
            LiveRead::Value(n.to_string())
        }
        REG_QWORD if raw.bytes.len() == 8 => {
            let n = u64::from_le_bytes([
                raw.bytes[0],
                raw.bytes[1],
                raw.bytes[2],
                raw.bytes[3],
                raw.bytes[4],
                raw.bytes[5],
                raw.bytes[6],
                raw.bytes[7],
            ]);
            LiveRead::Value(n.to_string())
        }
        REG_SZ | REG_EXPAND_SZ => {
            let units: Vec<u16> = raw
                .bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let s = String::from_utf16_lossy(&units);
            LiveRead::Value(s.trim_end_matches('\0').to_string())
        }
        _ => LiveRead::NotFound,
    }
}

pub fn classify_drift(setting: &ManagedSetting, live: Option<&str>) -> DriftStatus {
    match live {
        Some(val) => {
            if setting.reg_type == "SERVICE" {
                let live_norm = normalize_dword_str(val);
                if live_norm == normalize_dword_str(&setting.xos_data) {
                    return DriftStatus::Intact;
                }
                if let Ok(n) = live_norm.parse::<u32>() {
                    if n <= 3 {
                        return DriftStatus::RevertedToStock;
                    }
                }
                return DriftStatus::ModifiedByUserOrOther;
            }
            let matches_xos = if matches!(setting.reg_type.as_str(), "REG_DWORD" | "REG_QWORD") {
                normalize_by_type(&setting.reg_type, val)
                    == normalize_by_type(&setting.reg_type, &setting.xos_data)
            } else {
                val.eq_ignore_ascii_case(&setting.xos_data)
            };
            if matches_xos {
                return DriftStatus::Intact;
            }
            if setting.reg_type == "BCD"
                && setting.path.eq_ignore_ascii_case(r"BCD\{current}")
                && setting.value.eq_ignore_ascii_case("description")
                && (val.eq_ignore_ascii_case("Windows 11")
                    || val.eq_ignore_ascii_case("Windows 10"))
            {
                return DriftStatus::RevertedToStock;
            }
            if let (Some(sk), Some(sd)) =
                (setting.stock_kind.as_deref(), setting.stock_data.as_deref())
            {
                if sk == "dword" && normalize_dword_str(val) == normalize_dword_str(sd) {
                    return DriftStatus::RevertedToStock;
                }
                if sk == "sz" && val.eq_ignore_ascii_case(sd) {
                    return DriftStatus::RevertedToStock;
                }
            }
            DriftStatus::ModifiedByUserOrOther
        }
        None => {
            if setting.stock_kind.as_deref() == Some("delete") {
                DriftStatus::RevertedToStock
            } else {
                DriftStatus::Missing
            }
        }
    }
}

pub fn decode_bcd_u64(bytes: &[u8]) -> Option<u64> {
    if bytes.len() < 8 {
        return None;
    }
    Some(u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}

pub fn decode_bcd_bootmenupolicy(bytes: &[u8]) -> Option<String> {
    match decode_bcd_u64(bytes)? {
        0 => Some("Legacy".into()),
        1 => Some("Standard".into()),
        v => Some(v.to_string()),
    }
}

pub fn bcd_managed_settings(playbook_version: &str) -> Vec<ManagedSetting> {
    let default_os_desc = if xos_sys::get_windows_build_number() >= 22000 {
        "Windows 11"
    } else {
        "Windows 10"
    };
    let mut items = vec![ManagedSetting {
        id: r"BCD\{current}\bootmenupolicy".into(),
        path: r"BCD\{current}".into(),
        value: "bootmenupolicy".into(),
        reg_type: "BCD".into(),
        xos_data: "Legacy".into(),
        stock_kind: Some("sz".into()),
        stock_data: Some("Standard".into()),
        source_file: "21-boot.yml".into(),
    }];
    let ver = playbook_version.trim();
    if !ver.is_empty() {
        items.push(ManagedSetting {
            id: r"BCD\{current}\description".into(),
            path: r"BCD\{current}".into(),
            value: "description".into(),
            reg_type: "BCD".into(),
            xos_data: format!("XOS-Playbook-V{ver}"),
            stock_kind: Some("sz".into()),
            stock_data: Some(default_os_desc.into()),
            source_file: "01-setup.yml".into(),
        });
    }
    items.push(ManagedSetting {
        id: r"BCD\{bootmgr}\timeout".into(),
        path: r"BCD\{bootmgr}".into(),
        value: "timeout".into(),
        reg_type: "BCD".into(),
        xos_data: "10".into(),
        stock_kind: Some("sz".into()),
        stock_data: Some("30".into()),
        source_file: "21-boot.yml".into(),
    });
    items
}

pub fn tracked_bcd_count(prov: &AppliedProvenance) -> usize {
    bcd_managed_settings(&prov.playbook_version).len()
}

fn telemetry_restored_for_updates() -> bool {
    xos_sys::reg_get_dword(
        r"HKLM\SOFTWARE\XOSToolkit\UpdateTelemetryRestored",
        "Applied",
    ) == Some(1)
}

pub fn is_update_normal_managed_setting(setting: &ManagedSetting) -> bool {
    if setting.reg_type == "SERVICE" {
        return setting.value.eq_ignore_ascii_case("DiagTrack")
            || setting.value.eq_ignore_ascii_case("InventorySvc");
    }
    let path_upper = normalize_reg_path(&setting.path).to_ascii_uppercase();
    let val = setting.value.trim();
    if path_upper == r"HKLM\SOFTWARE\POLICIES\MICROSOFT\WINDOWS\DATACOLLECTION" {
        return val.eq_ignore_ascii_case("AllowTelemetry")
            || val.eq_ignore_ascii_case("DisableOneSettingsDownloads")
            || val.eq_ignore_ascii_case("AllowWUfBCloudProcessing")
            || val.eq_ignore_ascii_case("AllowUpdateComplianceProcessing");
    }
    if path_upper == r"HKLM\SOFTWARE\MICROSOFT\WINDOWS\CURRENTVERSION\POLICIES\DATACOLLECTION" {
        return val.eq_ignore_ascii_case("AllowTelemetry")
            || val.eq_ignore_ascii_case("MaxTelemetryAllowed");
    }
    if path_upper == r"HKLM\SOFTWARE\POLICIES\MICROSOFT\WINDOWSSTORE" {
        return val.eq_ignore_ascii_case("DisableOSUpgrade");
    }
    if path_upper == r"HKLM\SYSTEM\SETUP\UPGRADENOTIFICATION" {
        return val.eq_ignore_ascii_case("UpgradeAvailable");
    }
    if path_upper == r"HKLM\SOFTWARE\MICROSOFT\WINDOWSUPDATE\UX\SETTINGS" {
        return val.eq_ignore_ascii_case("HideMCTLink");
    }
    if path_upper == r"HKLM\SOFTWARE\POLICIES\MICROSOFT\WINDOWS\WINDOWSUPDATE\AU" {
        return val.eq_ignore_ascii_case("NoAutoUpdate")
            || val.eq_ignore_ascii_case("NoAUShutdownOption")
            || val.eq_ignore_ascii_case("NoAUAsDefaultShutdownOption")
            || val.eq_ignore_ascii_case("AlwaysAutoRebootAtScheduledTime")
            || val.eq_ignore_ascii_case("AutoInstallMinorUpdates")
            || val.eq_ignore_ascii_case("UseWUServer");
    }
    if path_upper == r"HKCU\SOFTWARE\POLICIES\MICROSOFT\WINDOWS\WINDOWSUPDATE\AU" {
        return val.eq_ignore_ascii_case("NoAUShutdownOption")
            || val.eq_ignore_ascii_case("NoAutoUpdate")
            || val.eq_ignore_ascii_case("AUOptions");
    }
    false
}

fn fallback_service_settings(prov: &AppliedProvenance, build: Option<u64>) -> Vec<ManagedSetting> {
    if prov.settings.iter().any(|s| s.reg_type == "SERVICE") {
        return Vec::new();
    }
    let Ok(loaded) = crate::payload::load_embedded() else {
        return Vec::new();
    };
    extract_disabled_services(&loaded, &prov.options, build)
}

pub fn tracked_extra_count(prov: &AppliedProvenance) -> usize {
    let build = Some(xos_sys::get_windows_build_number() as u64);
    tracked_bcd_count(prov) + fallback_service_settings(prov, build).len()
}

fn repair_service_item(setting: &ManagedSetting) -> Result<(), String> {
    let name = &setting.value;
    let _ = xos_sys::config_service_sc(name, "disabled");
    if xos_sys::get_service_start_type(name) != 4 {
        let key = format!(r"HKLM\SYSTEM\CurrentControlSet\Services\{name}");
        let _ = xos_sys::run_as_ti(
            "reg.exe",
            &format!("add \"{key}\" /v \"Start\" /t REG_DWORD /d 4 /f"),
        );
        if xos_sys::get_service_start_type(name) == 4 {
            xos_core::app_state::require_reboot();
        }
    }
    xos_sys::stop_service_best_effort(name);
    if xos_sys::get_service_start_type(name) == 4 {
        Ok(())
    } else {
        Err(format!("{} (could not set Start=4)", setting.id))
    }
}

fn read_bcd_element_string(object_guid: &str, element_id: &str) -> Option<String> {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let sub = format!(r"BCD00000000\Objects\{object_guid}\Elements\{element_id}");
    let key = hklm.open_subkey_with_flags(&sub, KEY_READ | KEY_WOW64_64KEY).ok()?;
    let val: String = key.get_value("Element").ok()?;
    let trimmed = val.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn read_bcd_element_bytes(object_guid: &str, element_id: &str) -> Option<Vec<u8>> {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let sub = format!(r"BCD00000000\Objects\{object_guid}\Elements\{element_id}");
    let key = hklm.open_subkey_with_flags(&sub, KEY_READ | KEY_WOW64_64KEY).ok()?;
    let raw = key.get_raw_value("Element").ok()?;
    Some(raw.bytes.to_vec())
}

fn check_bcd_drift(prov: &AppliedProvenance) -> Vec<DriftItem> {
    const BOOTMGR_GUID: &str = "{9dea862c-5cdd-4e70-acc1-f32b344d4795}";
    let default_guid = read_bcd_element_string(BOOTMGR_GUID, "23000003");
    let mut drifted = Vec::new();
    for setting in bcd_managed_settings(&prov.playbook_version) {
        let live = if setting.path.eq_ignore_ascii_case(r"BCD\{bootmgr}")
            && setting.value.eq_ignore_ascii_case("timeout")
        {
            match read_bcd_element_bytes(BOOTMGR_GUID, "25000004") {
                Some(b) => decode_bcd_u64(&b).map(|v| v.to_string()),
                None => continue,
            }
        } else if setting.path.eq_ignore_ascii_case(r"BCD\{current}") {
            let Some(guid) = default_guid.as_deref() else {
                continue;
            };
            if setting.value.eq_ignore_ascii_case("description") {
                read_bcd_element_string(guid, "12000004")
            } else if setting.value.eq_ignore_ascii_case("bootmenupolicy") {
                match read_bcd_element_bytes(guid, "250000c2") {
                    Some(b) => decode_bcd_bootmenupolicy(&b),
                    None => Some("Standard".into()),
                }
            } else {
                continue;
            }
        } else {
            continue;
        };
        let status = classify_drift(&setting, live.as_deref());
        if status != DriftStatus::Intact {
            drifted.push(DriftItem {
                setting,
                status,
                live_value: live,
            });
        }
    }
    drifted
}

fn repair_bcd_item(setting: &ManagedSetting) -> Result<(), String> {
    let args = if setting.path.eq_ignore_ascii_case(r"BCD\{current}")
        && setting.value.eq_ignore_ascii_case("bootmenupolicy")
    {
        format!("/set {{current}} bootmenupolicy {}", setting.xos_data.to_ascii_lowercase())
    } else if setting.path.eq_ignore_ascii_case(r"BCD\{current}")
        && setting.value.eq_ignore_ascii_case("description")
    {
        format!("/set {{current}} description \"{}\"", setting.xos_data)
    } else if setting.path.eq_ignore_ascii_case(r"BCD\{bootmgr}")
        && setting.value.eq_ignore_ascii_case("timeout")
    {
        format!("/timeout {}", setting.xos_data)
    } else {
        return Err(format!("unsupported BCD setting: {}", setting.id));
    };
    let (ok, err) = xos_sys::run_cmd_with_error_timeout("bcdedit.exe", &args, 15_000);
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{} (bcdedit failed: {})",
            setting.id,
            err.as_deref().unwrap_or("").trim()
        ))
    }
}

fn enrich_setting_stock(
    setting: &ManagedSetting,
    defaults_map: &HashMap<String, RegistryDefaultRow>,
) -> ManagedSetting {
    let key = canonical_key(&setting.path, &setting.value);
    let Some(row) = defaults_map.get(&key) else {
        return setting.clone();
    };
    let mut updated = setting.clone();
    updated.stock_kind = Some(row.kind.clone());
    updated.stock_data = Some(if row.kind == "dword" {
        normalize_dword_str(&row.data)
    } else {
        row.data.clone()
    });
    updated
}

pub fn check_drift(prov: &AppliedProvenance) -> Vec<DriftItem> {
    let build = Some(xos_sys::get_windows_build_number() as u64);
    let update_normal_active = telemetry_restored_for_updates();
    let defaults_map: HashMap<String, RegistryDefaultRow> =
        parse_registry_defaults(EMBEDDED_REGISTRY_DEFAULTS_TSV, build)
            .into_iter()
            .map(|row| (canonical_key(&row.path, &row.value), row))
            .collect();
    let mut drifted = Vec::new();
    for raw_setting in &prov.settings {
        if is_excluded_setting(&raw_setting.path, &raw_setting.value) {
            continue;
        }
        if update_normal_active && is_update_normal_managed_setting(raw_setting) {
            continue;
        }
        let setting = enrich_setting_stock(raw_setting, &defaults_map);
        let live = match read_live_value(&setting, &prov.user_sid) {
            LiveRead::Value(v) => Some(v),
            LiveRead::NotFound => None,
            LiveRead::AccessDenied => continue,
        };
        let status = classify_drift(&setting, live.as_deref());
        if status != DriftStatus::Intact {
            drifted.push(DriftItem {
                setting,
                status,
                live_value: live,
            });
        }
    }
    for svc in fallback_service_settings(prov, build) {
        if update_normal_active && is_update_normal_managed_setting(&svc) {
            continue;
        }
        let live = match read_live_value(&svc, &prov.user_sid) {
            LiveRead::Value(v) => Some(v),
            LiveRead::NotFound => None,
            LiveRead::AccessDenied => continue,
        };
        let status = classify_drift(&svc, live.as_deref());
        if status != DriftStatus::Intact {
            drifted.push(DriftItem {
                setting: svc,
                status,
                live_value: live,
            });
        }
    }
    drifted.extend(check_bcd_drift(prov));
    drifted
}

pub fn update_provenance_in_memory(
    prov: &mut AppliedProvenance,
    path: &str,
    value: &str,
    new_data: &str,
) -> bool {
    let target = canonical_key(path, value);
    let mut changed = false;
    for setting in &mut prov.settings {
        if canonical_key(&setting.path, &setting.value) == target {
            let normalized = normalize_by_type(&setting.reg_type, new_data);
            if setting.xos_data != normalized {
                setting.xos_data = normalized;
                changed = true;
            }
        }
    }
    changed
}

pub fn update_provenance_value(path: &str, value: &str, new_data: &str) {
    let Some(mut prov) = read_provenance() else {
        return;
    };
    if update_provenance_in_memory(&mut prov, path, value, new_data) {
        if let Err(e) = write_provenance(&prov) {
            xos_core::log::log(&format!(
                "[WARN] Setup: could not update provenance for {}\\{}: {}",
                path, value, e
            ));
        }
    }
}

fn write_direct_value(setting: &ManagedSetting, user_sid: &str) -> Result<(), (bool, String)> {
    let target = resolve_reg_target(&setting.path, user_sid).map_err(|e| (false, e))?;
    let root = open_root_hive(target.hive_name)
        .ok_or_else(|| (false, format!("unsupported hive: {}", target.hive_name)))?;
    let flags = if target.wow64_64 {
        KEY_WRITE | KEY_WOW64_64KEY
    } else {
        KEY_WRITE
    };
    let direct = root
        .create_subkey_with_flags(&target.sub_key, flags)
        .and_then(|(key, _)| match setting.reg_type.as_str() {
            "REG_DWORD" => {
                let n: u32 = normalize_dword_str(&setting.xos_data)
                    .parse()
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
                key.set_value(&setting.value, &n)
            }
            "REG_QWORD" => {
                let n: u64 = normalize_qword_str(&setting.xos_data)
                    .parse()
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
                key.set_value(&setting.value, &n)
            }
            "REG_EXPAND_SZ" => {
                let mut units: Vec<u16> = setting.xos_data.encode_utf16().collect();
                units.push(0);
                let bytes: Vec<u8> = units.into_iter().flat_map(|u| u.to_le_bytes()).collect();
                let rv = RegValue {
                    bytes: bytes.into(),
                    vtype: REG_EXPAND_SZ,
                };
                key.set_raw_value(&setting.value, &rv)
            }
            _ => key.set_value(&setting.value, &setting.xos_data),
        });
    match direct {
        Ok(()) => Ok(()),
        Err(e) => Err((target.allow_ti_fallback, e.to_string())),
    }
}

fn ps_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn repair_hklm_batch_as_ti(batch: &[ManagedSetting]) -> (usize, usize, Vec<String>) {
    if batch.is_empty() {
        return (0, 0, Vec::new());
    }
    let mut script = String::from("$failed = 0;\n");
    for s in batch {
        let val_arg = if s.value.is_empty() {
            "'/ve'".to_string()
        } else {
            format!("'/v', {}", ps_single_quote(&s.value))
        };
        script.push_str(&format!(
            "& reg.exe add {} {} '/t' {} '/d' {} '/f' *> $null; if ($LASTEXITCODE -ne 0) {{ $failed++; Write-Output {} }};\n",
            ps_single_quote(&s.path),
            val_arg,
            ps_single_quote(&s.reg_type),
            ps_single_quote(&s.xos_data),
            ps_single_quote(&format!("FAILED:{}", s.id))
        ));
    }
    script.push_str("exit $failed\n");
    let utf16: Vec<u8> = script
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let encoded = base64_encode(&utf16);
    let (code, output) = xos_sys::run_as_ti_output_timeout(
        "powershell.exe",
        &format!("-NoProfile -NonInteractive -EncodedCommand {encoded}"),
        60_000,
    );
    let mut failed_ids = std::collections::HashSet::new();
    for line in output.lines() {
        if let Some(id) = line.trim().strip_prefix("FAILED:") {
            failed_ids.insert(id.to_string());
        }
    }
    if code == 0 && failed_ids.is_empty() {
        return (batch.len(), 0, Vec::new());
    }
    if failed_ids.is_empty() {
        return (
            0,
            batch.len(),
            vec![format!(
                "TI batch repair exited {}: {}",
                code,
                output.trim()
            )],
        );
    }
    let failed = failed_ids.len();
    let repaired = batch.len().saturating_sub(failed);
    let errors = failed_ids
        .into_iter()
        .map(|id| format!("{id} (TI reg.exe failed)"))
        .collect();
    (repaired, failed, errors)
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn repair_drift_items(items: &[DriftItem], user_sid: &str) -> (usize, usize, Vec<String>) {
    let mut repaired = 0usize;
    let mut failed = 0usize;
    let mut errors = Vec::new();
    let mut ti_batch = Vec::new();
    for item in items {
        if !item.status.is_auto_repairable() {
            continue;
        }
        if item.setting.reg_type == "BCD" {
            match repair_bcd_item(&item.setting) {
                Ok(()) => repaired += 1,
                Err(e) => {
                    failed += 1;
                    errors.push(e);
                }
            }
            continue;
        }
        if item.setting.reg_type == "SERVICE" {
            match repair_service_item(&item.setting) {
                Ok(()) => repaired += 1,
                Err(e) => {
                    failed += 1;
                    errors.push(e);
                }
            }
            continue;
        }
        match write_direct_value(&item.setting, user_sid) {
            Ok(()) => repaired += 1,
            Err((true, _)) => ti_batch.push(item.setting.clone()),
            Err((false, e)) => {
                failed += 1;
                errors.push(format!(
                    "{} (direct write failed; TI fallback is forbidden for per-user hives: {})",
                    item.setting.id, e
                ));
            }
        }
    }
    if !ti_batch.is_empty() {
        let (ti_ok, ti_fail, ti_errs) = repair_hklm_batch_as_ti(&ti_batch);
        repaired += ti_ok;
        failed += ti_fail;
        errors.extend(ti_errs);
    }
    (repaired, failed, errors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conf::default_options;
    use crate::payload::load_embedded;

    #[test]
    fn embedded_playbook_managed_settings_are_consistent_with_defaults_tsv() {
        let loaded = load_embedded().expect("embedded playbook");
        let opts = default_options(&loaded.conf);
        let settings = extract_managed_settings(
            &loaded,
            &opts,
            Some(26200),
            Some(EMBEDDED_REGISTRY_DEFAULTS_TSV),
        );
        assert!(
            settings.len() > 150,
            "expected >150 managed settings, got {}",
            settings.len()
        );

        let mut seen = std::collections::HashSet::new();
        for s in &settings {
            let k = canonical_key(&s.path, &s.value);
            assert!(seen.insert(k), "duplicate managed setting: {}", s.id);
            if s.reg_type == "REG_DWORD" {
                assert!(
                    s.xos_data.parse::<u32>().is_ok(),
                    "non-u32 DWORD data '{}' for {}",
                    s.xos_data,
                    s.id
                );
            }
        }

        let matched = settings.iter().filter(|s| s.stock_kind.is_some()).count();
        assert!(
            matched >= 40,
            "expected at least 40 managed settings joined with XOS-RegistryDefaults.tsv, got {}",
            matched
        );

        let all_rows = parse_registry_defaults(EMBEDDED_REGISTRY_DEFAULTS_TSV, None);
        for row in &all_rows {
            assert!(
                matches!(row.kind.as_str(), "dword" | "sz" | "delete"),
                "unknown kind '{}' in XOS-RegistryDefaults.tsv for {}\\{}",
                row.kind,
                row.path,
                row.value
            );
            if row.kind == "dword" {
                assert!(
                    normalize_dword_str(&row.data).parse::<u32>().is_ok(),
                    "invalid dword '{}' in XOS-RegistryDefaults.tsv for {}\\{}",
                    row.data,
                    row.path,
                    row.value
                );
            }
        }
    }

    #[test]
    fn drift_classification_distinguishes_intact_reverted_modified_and_missing() {
        let dword_setting = ManagedSetting {
            id: r"HKLM\SOFTWARE\Test\Val".into(),
            path: r"HKLM\SOFTWARE\Test".into(),
            value: "Val".into(),
            reg_type: "REG_DWORD".into(),
            xos_data: "4294967295".into(),
            stock_kind: Some("dword".into()),
            stock_data: Some("10".into()),
            source_file: "test.yml".into(),
        };
        assert_eq!(
            classify_drift(&dword_setting, Some("4294967295")),
            DriftStatus::Intact
        );
        assert_eq!(
            classify_drift(&dword_setting, Some("0xffffffff")),
            DriftStatus::Intact
        );
        assert_eq!(
            classify_drift(&dword_setting, Some("10")),
            DriftStatus::RevertedToStock
        );
        assert_eq!(
            classify_drift(&dword_setting, Some("99")),
            DriftStatus::ModifiedByUserOrOther
        );
        assert_eq!(classify_drift(&dword_setting, None), DriftStatus::Missing);
        assert!(DriftStatus::RevertedToStock.is_auto_repairable());
        assert!(DriftStatus::Missing.is_auto_repairable());
        assert!(!DriftStatus::ModifiedByUserOrOther.is_auto_repairable());

        let delete_stock = ManagedSetting {
            id: r"HKLM\SOFTWARE\Policies\Test\Disable".into(),
            path: r"HKLM\SOFTWARE\Policies\Test".into(),
            value: "Disable".into(),
            reg_type: "REG_DWORD".into(),
            xos_data: "1".into(),
            stock_kind: Some("delete".into()),
            stock_data: Some(String::new()),
            source_file: "test.yml".into(),
        };
        assert_eq!(
            classify_drift(&delete_stock, Some("1")),
            DriftStatus::Intact
        );
        assert_eq!(
            classify_drift(&delete_stock, None),
            DriftStatus::RevertedToStock
        );
        assert_eq!(
            classify_drift(&delete_stock, Some("0")),
            DriftStatus::ModifiedByUserOrOther
        );
    }

    #[test]
    fn hkcu_maps_to_user_sid_and_forbids_ti_fallback() {
        let sid = "S-1-5-21-100-200-300-1001";
        let hklm = resolve_reg_target(r"HKLM\SOFTWARE\Test", sid).unwrap();
        assert_eq!(hklm.hive_name, "HKLM");
        assert_eq!(hklm.sub_key, r"SOFTWARE\Test");
        assert!(hklm.allow_ti_fallback);
        assert!(hklm.wow64_64);

        let hkcu = resolve_reg_target(r"HKCU\Control Panel\Mouse", sid).unwrap();
        assert_eq!(hkcu.hive_name, "HKU");
        assert_eq!(hkcu.sub_key, format!(r"{sid}\Control Panel\Mouse"));
        assert!(!hkcu.allow_ti_fallback);
        assert!(!hkcu.wow64_64);

        let classes = resolve_reg_target(r"HKCU\Software\Classes\.ps1", sid).unwrap();
        assert_eq!(classes.hive_name, "HKU");
        assert_eq!(classes.sub_key, format!(r"{sid}_Classes\.ps1"));
        assert!(!classes.allow_ti_fallback);

        let fallback = resolve_reg_target(r"HKCU\Control Panel\Mouse", "").unwrap();
        assert_eq!(fallback.hive_name, "HKCU");
        assert!(!fallback.allow_ti_fallback);
    }

    #[test]
    fn excluded_settings_are_omitted_from_extraction_and_drift() {
        assert!(is_excluded_setting(
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\WTDS\Components",
            "ServiceEnabled"
        ));
        assert!(is_excluded_setting(
            r"HKLM\SOFTWARE\Microsoft\Windows Search",
            "SetupCompletedSuccessfully"
        ));
        assert!(!is_excluded_setting(
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WTDS\Components",
            "ServiceEnabled"
        ));

        let loaded = load_embedded().expect("embedded playbook");
        let opts = default_options(&loaded.conf);
        let settings = extract_managed_settings(
            &loaded,
            &opts,
            Some(22631),
            Some(EMBEDDED_REGISTRY_DEFAULTS_TSV),
        );
        assert!(
            !settings.iter().any(|s| is_excluded_setting(&s.path, &s.value)),
            "excluded settings must not appear in extracted managed settings"
        );

        let legacy_prov = AppliedProvenance {
            playbook_version: "0.828".into(),
            applied_utc: "2026-12-15T00:00:00Z".into(),
            applied_build: None,
            user_sid: String::new(),
            options: Vec::new(),
            settings: vec![
                ManagedSetting {
                    id: r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\WTDS\Components\ServiceEnabled".into(),
                    path: r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\WTDS\Components".into(),
                    value: "ServiceEnabled".into(),
                    reg_type: "REG_DWORD".into(),
                    xos_data: "0".into(),
                    stock_kind: None,
                    stock_data: None,
                    source_file: "03-defender.yml".into(),
                },
                ManagedSetting {
                    id: r"HKLM\SOFTWARE\Microsoft\Windows Search\SetupCompletedSuccessfully".into(),
                    path: r"HKLM\SOFTWARE\Microsoft\Windows Search".into(),
                    value: "SetupCompletedSuccessfully".into(),
                    reg_type: "REG_DWORD".into(),
                    xos_data: "0".into(),
                    stock_kind: None,
                    stock_data: None,
                    source_file: "13-search.yml".into(),
                },
            ],
        };
        assert!(
            !check_drift(&legacy_prov)
                .iter()
                .any(|d| !matches!(d.setting.reg_type.as_str(), "BCD" | "SERVICE")),
            "legacy provenance entries for excluded settings must not report drift"
        );
    }

    #[test]
    fn update_provenance_in_memory_syncs_toolkit_toggle() {
        let mut prov = AppliedProvenance {
            settings: vec![ManagedSetting {
                id: r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\NetworkThrottlingIndex".into(),
                path: r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile".into(),
                value: "NetworkThrottlingIndex".into(),
                reg_type: "REG_DWORD".into(),
                xos_data: "10".into(),
                stock_kind: Some("dword".into()),
                stock_data: Some("10".into()),
                source_file: "05-kernel-memory.yml".into(),
            }],
            ..Default::default()
        };
        assert!(update_provenance_in_memory(
            &mut prov,
            r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile",
            "NetworkThrottlingIndex",
            "4294967295"
        ));
        assert_eq!(prov.settings[0].xos_data, "4294967295");
        assert!(!update_provenance_in_memory(
            &mut prov,
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile",
            "NetworkThrottlingIndex",
            "0xFFFFFFFF"
        ));
    }

    #[test]
    fn bcd_decoding_and_classification_work() {
        assert_eq!(decode_bcd_u64(&10u64.to_le_bytes()), Some(10));
        assert_eq!(
            decode_bcd_bootmenupolicy(&0u64.to_le_bytes()).as_deref(),
            Some("Legacy")
        );
        assert_eq!(
            decode_bcd_bootmenupolicy(&1u64.to_le_bytes()).as_deref(),
            Some("Standard")
        );
        assert_eq!(decode_bcd_u64(&[1, 2, 3]), None);
        let items = bcd_managed_settings("0.830");
        assert_eq!(items.len(), 3);
        assert_eq!(
            classify_drift(&items[0], Some("Standard")),
            DriftStatus::RevertedToStock
        );
        assert_eq!(classify_drift(&items[0], Some("Legacy")), DriftStatus::Intact);
        assert_eq!(
            classify_drift(&items[1], Some("Windows 11")),
            DriftStatus::RevertedToStock
        );
        assert_eq!(
            classify_drift(&items[1], Some("Windows 10")),
            DriftStatus::RevertedToStock
        );
        assert_eq!(
            classify_drift(&items[1], Some("XOS-Playbook-V0.830")),
            DriftStatus::Intact
        );
        assert_eq!(
            classify_drift(&items[1], Some("My Custom Boot")),
            DriftStatus::ModifiedByUserOrOther
        );
        assert_eq!(
            classify_drift(&items[2], Some("30")),
            DriftStatus::RevertedToStock
        );
        assert_eq!(classify_drift(&items[2], Some("10")), DriftStatus::Intact);

        let loaded = load_embedded().expect("embedded playbook");
        let expected_desc = format!("XOS-Playbook-V{}", loaded.conf.version);
        let has_matching_bcd = loaded.actions.iter().any(|a| match &a.kind {
            ActionKind::Run { exe, args, .. } => {
                exe.eq_ignore_ascii_case("bcdedit.exe") && args.contains(&expected_desc)
            }
            _ => false,
        });
        assert!(
            has_matching_bcd,
            "embedded playbook 01-setup.yml bcdedit description must match {}",
            expected_desc
        );
    }

    #[test]
    fn update_normal_override_covers_registry_and_services() {
        let cases = [
            (
                r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DataCollection",
                "AllowTelemetry",
                "REG_DWORD",
            ),
            (
                r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DataCollection",
                "DisableOneSettingsDownloads",
                "REG_DWORD",
            ),
            (
                r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DataCollection",
                "AllowWUfBCloudProcessing",
                "REG_DWORD",
            ),
            (
                r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DataCollection",
                "AllowUpdateComplianceProcessing",
                "REG_DWORD",
            ),
            (
                r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\DataCollection",
                "AllowTelemetry",
                "REG_DWORD",
            ),
            (
                r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\DataCollection",
                "MaxTelemetryAllowed",
                "REG_DWORD",
            ),
            (
                r"HKLM\SOFTWARE\Policies\Microsoft\WindowsStore",
                "DisableOSUpgrade",
                "REG_DWORD",
            ),
            (
                r"HKLM\SYSTEM\Setup\UpgradeNotification",
                "UpgradeAvailable",
                "REG_DWORD",
            ),
            (
                r"HKLM\SOFTWARE\Microsoft\WindowsUpdate\UX\Settings",
                "HideMCTLink",
                "REG_DWORD",
            ),
            (
                r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU",
                "NoAutoUpdate",
                "REG_DWORD",
            ),
            (
                r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU",
                "NoAUShutdownOption",
                "REG_DWORD",
            ),
            (
                r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU",
                "NoAUAsDefaultShutdownOption",
                "REG_DWORD",
            ),
            (
                r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU",
                "AlwaysAutoRebootAtScheduledTime",
                "REG_DWORD",
            ),
            (
                r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU",
                "AutoInstallMinorUpdates",
                "REG_DWORD",
            ),
            (
                r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU",
                "UseWUServer",
                "REG_DWORD",
            ),
            (
                r"HKCU\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU",
                "NoAUShutdownOption",
                "REG_DWORD",
            ),
            ("SERVICE", "DiagTrack", "SERVICE"),
            ("SERVICE", "InventorySvc", "SERVICE"),
        ];
        for (path, val, rt) in cases {
            let s = ManagedSetting {
                id: format!(r"{path}\{val}"),
                path: path.into(),
                value: val.into(),
                reg_type: rt.into(),
                xos_data: "0".into(),
                stock_kind: None,
                stock_data: None,
                source_file: "test.yml".into(),
            };
            assert!(
                is_update_normal_managed_setting(&s),
                "expected update-normal override for {}\\{}",
                path,
                val
            );
        }
        let unrelated = ManagedSetting {
            id: r"HKLM\SOFTWARE\Microsoft\FTH\Enabled".into(),
            path: r"HKLM\SOFTWARE\Microsoft\FTH".into(),
            value: "Enabled".into(),
            reg_type: "REG_DWORD".into(),
            xos_data: "0".into(),
            stock_kind: Some("dword".into()),
            stock_data: Some("1".into()),
            source_file: "test.yml".into(),
        };
        assert!(!is_update_normal_managed_setting(&unrelated));
    }

    #[test]
    fn live_tsv_enrichment_classifies_legacy_provenance_reverts() {
        let defaults_map: HashMap<String, RegistryDefaultRow> =
            parse_registry_defaults(EMBEDDED_REGISTRY_DEFAULTS_TSV, Some(26200))
                .into_iter()
                .map(|row| (canonical_key(&row.path, &row.value), row))
                .collect();
        let legacy_sr = ManagedSetting {
            id: r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\SystemResponsiveness".into(),
            path: r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile".into(),
            value: "SystemResponsiveness".into(),
            reg_type: "REG_DWORD".into(),
            xos_data: "10".into(),
            stock_kind: None,
            stock_data: None,
            source_file: "05-kernel-memory.yml".into(),
        };
        let enriched_sr = enrich_setting_stock(&legacy_sr, &defaults_map);
        assert_eq!(
            classify_drift(&enriched_sr, Some("20")),
            DriftStatus::RevertedToStock
        );
        let legacy_hc = ManagedSetting {
            id: r"HKCU\Control Panel\Accessibility\HighContrast\Flags".into(),
            path: r"HKCU\Control Panel\Accessibility\HighContrast".into(),
            value: "Flags".into(),
            reg_type: "REG_SZ".into(),
            xos_data: "4194".into(),
            stock_kind: Some("sz".into()),
            stock_data: Some("126".into()),
            source_file: "06-input.yml".into(),
        };
        let enriched_hc = enrich_setting_stock(&legacy_hc, &defaults_map);
        assert_eq!(
            classify_drift(&enriched_hc, Some("98")),
            DriftStatus::RevertedToStock
        );
        assert!(is_excluded_setting(
            r"HKLM\Software\Policies\Microsoft\Windows\WindowsUpdate",
            "DisableDualScan"
        ));
    }

    #[test]
    fn service_extraction_and_classification_work() {
        let loaded = load_embedded().expect("embedded playbook");
        let with_print = extract_disabled_services(
            &loaded,
            &["disable-printing".to_string()],
            Some(26200),
        );
        assert!(with_print
            .iter()
            .any(|s| s.reg_type == "SERVICE" && s.value.eq_ignore_ascii_case("Spooler")));
        let without_print = extract_disabled_services(&loaded, &[], Some(26200));
        assert!(!without_print
            .iter()
            .any(|s| s.value.eq_ignore_ascii_case("Spooler")));
        assert!(without_print
            .iter()
            .any(|s| s.value.eq_ignore_ascii_case("DiagTrack")));
        assert!(without_print
            .iter()
            .any(|s| s.value.eq_ignore_ascii_case("InventorySvc")));

        let svc = &without_print[0];
        assert_eq!(classify_drift(svc, Some("4")), DriftStatus::Intact);
        assert_eq!(classify_drift(svc, Some("2")), DriftStatus::RevertedToStock);
        assert_eq!(classify_drift(svc, Some("3")), DriftStatus::RevertedToStock);
        assert_eq!(classify_drift(svc, Some("0")), DriftStatus::RevertedToStock);
    }

    #[test]
    fn merge_delta_provenance_preserves_drifted_settings_and_applied_build() {
        let drifted = ManagedSetting {
            id: r"HKLM\SOFTWARE\Test\Drifted".into(),
            path: r"HKLM\SOFTWARE\Test".into(),
            value: "Drifted".into(),
            reg_type: "REG_DWORD".into(),
            xos_data: "0".into(),
            stock_kind: Some("dword".into()),
            stock_data: Some("1".into()),
            source_file: "test.yml".into(),
        };
        let removed = ManagedSetting {
            id: r"HKLM\SOFTWARE\Test\Removed".into(),
            path: r"HKLM\SOFTWARE\Test".into(),
            value: "Removed".into(),
            reg_type: "REG_DWORD".into(),
            xos_data: "1".into(),
            stock_kind: None,
            stock_data: None,
            source_file: "test.yml".into(),
        };
        let newly_accepted = ManagedSetting {
            id: r"HKLM\SOFTWARE\Test\Added".into(),
            path: r"HKLM\SOFTWARE\Test".into(),
            value: "Added".into(),
            reg_type: "REG_DWORD".into(),
            xos_data: "1".into(),
            stock_kind: None,
            stock_data: None,
            source_file: "test.yml".into(),
        };
        let prev = AppliedProvenance {
            playbook_version: "0.830".into(),
            applied_utc: "2026-12-20T00:00:00Z".into(),
            applied_build: Some(22631),
            user_sid: "S-1-5-21-1".into(),
            options: vec!["disable-defender".into()],
            settings: vec![drifted.clone(), removed],
        };
        let extracted = vec![drifted.clone(), newly_accepted.clone()];
        let accepted_now = vec![newly_accepted.clone()];

        let merged = merge_delta_provenance(
            Some(&prev),
            &extracted,
            accepted_now,
            "0.831",
            "2026-12-28T00:00:00Z",
            26200,
            "S-1-5-21-1",
            &["disable-defender".into()],
        );
        assert_eq!(merged.playbook_version, "0.831");
        assert_eq!(merged.applied_build, Some(22631));
        assert_eq!(merged.settings.len(), 2);
        assert!(merged.settings.iter().any(|s| s.id == drifted.id));
        assert!(merged.settings.iter().any(|s| s.id == newly_accepted.id));
        assert!(!merged.settings.iter().any(|s| s.value == "Removed"));
    }

    #[test]
    fn merge_delta_provenance_preserves_services_from_pre_service_provenance() {
        let intact_svc = ManagedSetting {
            id: r"SERVICE\RetailDemo".into(),
            path: "SERVICE".into(),
            value: "RetailDemo".into(),
            reg_type: "SERVICE".into(),
            xos_data: "4".into(),
            stock_kind: Some("service_enabled".into()),
            stock_data: None,
            source_file: "28-services.yml".into(),
        };
        let drifted_svc = ManagedSetting {
            id: r"SERVICE\Spooler".into(),
            path: "SERVICE".into(),
            value: "Spooler".into(),
            reg_type: "SERVICE".into(),
            xos_data: "4".into(),
            stock_kind: Some("service_enabled".into()),
            stock_data: None,
            source_file: "28-services.yml".into(),
        };
        let prev = AppliedProvenance {
            playbook_version: "0.828".into(),
            applied_utc: "2026-12-14T00:00:00Z".into(),
            applied_build: Some(22631),
            user_sid: "S-1-5-21-1".into(),
            options: vec!["disable-printing".into()],
            settings: vec![],
        };
        let extracted = vec![intact_svc.clone(), drifted_svc.clone()];
        let accepted_now = vec![intact_svc.clone()];

        let merged = merge_delta_provenance(
            Some(&prev),
            &extracted,
            accepted_now,
            "0.832",
            "2026-12-29T00:00:00Z",
            26200,
            "S-1-5-21-1",
            &["disable-printing".into()],
        );
        assert!(merged.settings.iter().any(|s| s.id == intact_svc.id));
        assert!(merged.settings.iter().any(|s| s.id == drifted_svc.id));
    }
}
