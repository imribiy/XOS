use super::registry::{self, Hive, MappedPath, RegFallback};
use super::ExecCtx;
use crate::identity;
use crate::log::{LogHeader, SessionLog, AME_LOG_ROOT};
use crate::model::RegType;
use crate::runner::{self, LOG_DIR_FILE, LOCK_FILE, RUNNER_EXE, TI_HELPER};
use crate::{state, tasksched};
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::time::Duration;
use xos_core::log as tlog;

pub const DEFERRED_FILE: &str = "deferred-registry.json";
pub const REFUSED_FILE: &str = "deferred-registry-refused.json";
pub const TASK_NAME: &str = "XOS-PlaybookDeferred";
pub const BANNER: &str = "Applying settings Windows refused before the restart";
pub const LOGON_DELAY: &str = "PT30S";
pub const COMPLETE_LABEL: &str = "Playbook complete";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeferredOp {
    AddValue,
    DeleteValue,
    DeleteKey,
    AddKey,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeferredEntry {
    pub op: DeferredOp,
    pub hive: String,
    pub sub_key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_type: Option<String>,
    #[serde(default)]
    pub data: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub line: usize,
}

fn hive_name(h: Hive) -> &'static str {
    match h {
        Hive::LocalMachine => "HKLM",
        Hive::Users => "HKU",
    }
}

fn hive_from_name(name: &str) -> Result<Hive, String> {
    match name.to_ascii_uppercase().as_str() {
        "HKLM" => Ok(Hive::LocalMachine),
        "HKU" => Ok(Hive::Users),
        other => Err(format!("unknown hive '{}'", other)),
    }
}

pub fn reg_type_from_name(name: &str) -> Result<RegType, String> {
    Ok(match name.to_ascii_uppercase().as_str() {
        "REG_SZ" => RegType::Sz,
        "REG_EXPAND_SZ" => RegType::ExpandSz,
        "REG_MULTI_SZ" => RegType::MultiSz,
        "REG_DWORD" => RegType::Dword,
        "REG_QWORD" => RegType::Qword,
        "REG_BINARY" => RegType::Binary,
        "REG_NONE" => RegType::None,
        other => return Err(format!("unknown registry type '{}'", other)),
    })
}

impl DeferredEntry {
    pub fn from_op(mapped: &MappedPath, op: &RegFallback, path: &str, line: usize) -> DeferredEntry {
        let mut e = DeferredEntry {
            op: DeferredOp::AddKey,
            hive: hive_name(mapped.hive).to_string(),
            sub_key: mapped.sub_key.clone(),
            name: String::new(),
            value_type: None,
            data: String::new(),
            path: path.to_string(),
            line,
        };
        match op {
            RegFallback::AddValue { name, kind, data, .. } => {
                e.op = DeferredOp::AddValue;
                e.name = name.clone();
                e.value_type = Some(registry::reg_type_name(*kind).to_string());
                e.data = data.clone();
            }
            RegFallback::DeleteValue { name, .. } => {
                e.op = DeferredOp::DeleteValue;
                e.name = name.clone();
            }
            RegFallback::DeleteKey { .. } => e.op = DeferredOp::DeleteKey,
            RegFallback::AddKey { .. } => e.op = DeferredOp::AddKey,
        }
        e
    }

    pub fn to_op(&self) -> Result<(MappedPath, RegFallback), String> {
        let mapped = MappedPath {
            hive: hive_from_name(&self.hive)?,
            sub_key: self.sub_key.clone(),
        };
        let key = registry::reg_exe_key(&mapped);
        let op = match self.op {
            DeferredOp::AddValue => {
                let t = self.value_type.as_deref().ok_or_else(|| "an add-value entry has no type".to_string())?;
                RegFallback::AddValue {
                    key,
                    name: self.name.clone(),
                    kind: reg_type_from_name(t)?,
                    data: self.data.clone(),
                }
            }
            DeferredOp::DeleteValue => RegFallback::DeleteValue { key, name: self.name.clone() },
            DeferredOp::DeleteKey => RegFallback::DeleteKey { key },
            DeferredOp::AddKey => RegFallback::AddKey { key },
        };
        Ok((mapped, op))
    }

    pub fn describe(&self) -> String {
        let place = if self.path.is_empty() {
            format!("{}\\{}", self.hive, self.sub_key)
        } else {
            self.path.clone()
        };
        let what = match self.op {
            DeferredOp::AddValue => format!("add value '{}' in key '{}'", self.name, place),
            DeferredOp::DeleteValue => format!("delete value '{}' in key '{}'", self.name, place),
            DeferredOp::DeleteKey => format!("delete key '{}'", place),
            DeferredOp::AddKey => format!("add key '{}'", place),
        };
        if self.line > 0 {
            format!("{} (playbook line {})", what, self.line)
        } else {
            what
        }
    }
}

pub fn parse_entries(text: &str) -> Result<Vec<DeferredEntry>, String> {
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())
}

pub fn render_entries(entries: &[DeferredEntry]) -> String {
    serde_json::to_string_pretty(entries).unwrap_or_else(|_| "[]".to_string())
}

pub fn read_entries(run_dir: &Path, file: &str) -> Result<Vec<DeferredEntry>, String> {
    match fs::read_to_string(run_dir.join(file)) {
        Ok(text) => parse_entries(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
}

pub fn append(run_dir: &Path, entry: &DeferredEntry) -> Result<(), String> {
    let mut all = read_entries(run_dir, DEFERRED_FILE)?;
    all.push(entry.clone());
    fs::write(run_dir.join(DEFERRED_FILE), render_entries(&all)).map_err(|e| e.to_string())
}

pub fn count(run_dir: &Path) -> usize {
    read_entries(run_dir, DEFERRED_FILE).map(|v| v.len()).unwrap_or(0)
}

pub fn split_refused(results: Vec<(DeferredEntry, Result<(), String>)>) -> (usize, Vec<(DeferredEntry, String)>) {
    let mut applied = 0usize;
    let mut refused = Vec::new();
    for (entry, result) in results {
        match result {
            Ok(()) => applied += 1,
            Err(message) => refused.push((entry, message)),
        }
    }
    (applied, refused)
}

pub fn state_result_after(current: &str, refused: usize) -> Option<String> {
    if current != COMPLETE_LABEL {
        return None;
    }
    if refused == 0 {
        Some(COMPLETE_LABEL.to_string())
    } else {
        Some(format!("{} ({} settings Windows still refused)", COMPLETE_LABEL, refused))
    }
}

pub fn summary_text(applied: usize, refused: usize) -> String {
    format!("Settings applied again after the restart: {} applied, {} still refused.", applied, refused)
}

fn apply_one(ctx: &ExecCtx, entry: &DeferredEntry) -> Result<(), String> {
    let (mapped, op) = entry.to_op()?;
    registry::apply_entry(ctx, &mapped, op).map_err(|f| f.warning_text())
}

fn open_log(run_dir: &Path) -> Option<Arc<SessionLog>> {
    let dir = fs::read_to_string(run_dir.join(LOG_DIR_FILE)).ok()?;
    let dir = dir.trim();
    if !dir.is_empty() {
        if let Ok(l) = SessionLog::open_append(Path::new(dir)) {
            return Some(Arc::new(l));
        }
    }
    let header = LogHeader {
        engine: xos_core::build_id::full_version(),
        ..Default::default()
    };
    SessionLog::create(Path::new(AME_LOG_ROOT), "XOS", &header).ok().map(Arc::new)
}

fn remove_helper_copies(run_dir: &Path) {
    let _ = fs::remove_file(run_dir.join(TI_HELPER));
    let exe = run_dir.join(RUNNER_EXE);
    let _ = std::process::Command::new("cmd.exe")
        .arg("/c")
        .raw_arg(format!("ping -n 6 127.0.0.1 >nul & del /f /q \"{}\"", exe.display()))
        .creation_flags(0x0800_0008)
        .spawn();
}

pub fn run_main(run_dir: &Path) -> i32 {
    let lock = match runner::open_lock(&run_dir.join(LOCK_FILE), Duration::from_secs(5)) {
        Ok(f) => f,
        Err(_) => return 2,
    };
    let code = run_locked(run_dir);
    drop(lock);
    code
}

fn run_locked(run_dir: &Path) -> i32 {
    tlog::disable_retention();
    tlog::init(&xos_core::build_id::full_version());
    identity::enable_privileges(identity::RUNNER_PRIVILEGES);
    let _ = std::env::set_current_dir(format!(
        "{}\\System32",
        std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())
    ));
    let entries = match read_entries(run_dir, DEFERRED_FILE) {
        Ok(e) => e,
        Err(m) => {
            tlog::op(&format!("Playbook deferred settings: {} could not be read: {}", DEFERRED_FILE, m));
            let _ = tasksched::delete_task(TASK_NAME);
            return 2;
        }
    };
    if entries.is_empty() {
        let _ = tasksched::delete_task(TASK_NAME);
        return 0;
    }
    let cfg = match runner::read_config(run_dir) {
        Ok(c) => c,
        Err(e) => {
            tlog::op(&format!("Playbook deferred settings: {:#}", e));
            let _ = tasksched::delete_task(TASK_NAME);
            return 2;
        }
    };
    runner::user_env(&cfg.user);
    let Some(log) = open_log(run_dir) else {
        tlog::op("Playbook deferred settings: no session log could be opened");
        let _ = tasksched::delete_task(TASK_NAME);
        return 2;
    };
    log.separator();
    log.status(BANNER);
    let ctx = ExecCtx {
        run_dir: run_dir.to_path_buf(),
        exe_dir: run_dir.join("Executables"),
        user: cfg.user.clone(),
        log: log.clone(),
        defer_refused: false,
        line: AtomicUsize::new(0),
    };
    let mut results = Vec::new();
    for entry in entries {
        log.info(&format!("Applying again: {}", entry.describe()));
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| apply_one(&ctx, &entry)))
            .unwrap_or_else(|_| Err("The action panicked inside the engine.".to_string()));
        match &outcome {
            Ok(()) => log.info("Applied."),
            Err(m) => log.warning_entry(&format!("Still refused after the restart: {}: {}", entry.describe(), m), ""),
        }
        results.push((entry, outcome));
    }
    let (applied, refused) = split_refused(results);
    log.info(&summary_text(applied, refused.len()));
    if let Some(mut s) = state::read_state() {
        if s.run_dir.eq_ignore_ascii_case(&run_dir.display().to_string()) {
            if let Some(r) = state_result_after(&s.result, refused.len()) {
                if r != s.result {
                    s.result = r;
                    if let Err(e) = state::write_state(&s) {
                        log.info(&format!("State record could not be updated: {}", e));
                    }
                }
            }
        }
    }
    let _ = fs::remove_file(run_dir.join(DEFERRED_FILE));
    if !refused.is_empty() {
        let kept: Vec<DeferredEntry> = refused.iter().map(|(e, _)| e.clone()).collect();
        if let Err(e) = fs::write(run_dir.join(REFUSED_FILE), render_entries(&kept)) {
            log.info(&format!("{} could not be written: {}", REFUSED_FILE, e));
        }
    }
    tlog::result(
        refused.is_empty(),
        "Playbook/deferred settings",
        &format!("{} applied, {} still refused; log {}", applied, refused.len(), log.dir().display()),
    );
    log.close();
    let _ = tasksched::delete_task(TASK_NAME);
    if refused.is_empty() {
        remove_helper_copies(run_dir);
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapped() -> MappedPath {
        MappedPath {
            hive: Hive::Users,
            sub_key: r"S-1-5-21-1-2-3-1001\Software\Microsoft\Windows\CurrentVersion\Search".into(),
        }
    }

    fn add(kind: RegType, data: &str) -> RegFallback {
        RegFallback::AddValue {
            key: registry::reg_exe_key(&mapped()),
            name: "SearchboxTaskbarMode".into(),
            kind,
            data: data.into(),
        }
    }

    fn all_ops() -> Vec<RegFallback> {
        let key = registry::reg_exe_key(&mapped());
        vec![
            add(RegType::Dword, "-1"),
            add(RegType::MultiSz, "a\nb"),
            add(RegType::Binary, "01 ff"),
            add(RegType::Sz, "caf\u{e9} \"x\""),
            RegFallback::DeleteValue { key: key.clone(), name: "V".into() },
            RegFallback::DeleteKey { key: key.clone() },
            RegFallback::AddKey { key },
        ]
    }

    #[test]
    fn json_round_trip_keeps_every_operation() {
        let entries: Vec<DeferredEntry> = all_ops()
            .iter()
            .enumerate()
            .map(|(i, op)| DeferredEntry::from_op(&mapped(), op, r"HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Search", 100 + i))
            .collect();
        let text = render_entries(&entries);
        assert!(text.contains("\"add-value\"") && text.contains("\"delete-key\""));
        assert!(!text.contains('\r'));
        let back = parse_entries(&text).unwrap();
        assert_eq!(back, entries);
        for (e, op) in back.iter().zip(all_ops()) {
            let (m, rebuilt) = e.to_op().unwrap();
            assert_eq!(m, mapped());
            assert_eq!(rebuilt, op);
        }
        assert_eq!(back[0].line, 100);
        assert!(parse_entries("not json").is_err());
        assert!(parse_entries("[]").unwrap().is_empty());
    }

    #[test]
    fn bad_entries_are_rejected_not_applied() {
        let mut e = DeferredEntry::from_op(&mapped(), &add(RegType::Sz, "x"), "p", 1);
        e.hive = "HKCU".into();
        assert!(e.to_op().is_err());
        let mut e = DeferredEntry::from_op(&mapped(), &add(RegType::Sz, "x"), "p", 1);
        e.value_type = None;
        assert!(e.to_op().is_err());
        e.value_type = Some("REG_FOO".into());
        assert!(e.to_op().is_err());
        for t in ["REG_SZ", "reg_expand_sz", "REG_MULTI_SZ", "REG_DWORD", "REG_QWORD", "REG_BINARY", "REG_NONE"] {
            assert!(reg_type_from_name(t).is_ok());
        }
    }

    #[test]
    fn append_accumulates_entries_in_the_run_dir() {
        let dir = std::env::temp_dir().join(format!("xos-deferred-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(count(&dir), 0);
        assert!(read_entries(&dir, DEFERRED_FILE).unwrap().is_empty());
        let a = DeferredEntry::from_op(&mapped(), &add(RegType::Dword, "1"), "p1", 5);
        let b = DeferredEntry::from_op(&mapped(), &RegFallback::DeleteKey { key: "k".into() }, "p2", 6);
        append(&dir, &a).unwrap();
        append(&dir, &b).unwrap();
        assert_eq!(count(&dir), 2);
        assert_eq!(read_entries(&dir, DEFERRED_FILE).unwrap(), vec![a, b]);
        fs::write(dir.join(DEFERRED_FILE), "garbage").unwrap();
        assert!(read_entries(&dir, DEFERRED_FILE).is_err());
        assert!(append(&dir, &DeferredEntry::from_op(&mapped(), &add(RegType::Sz, "x"), "p", 1)).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refused_entries_are_kept_and_applied_ones_dropped() {
        let e = |n: usize| DeferredEntry::from_op(&mapped(), &add(RegType::Dword, "0"), "p", n);
        let (applied, refused) = split_refused(vec![
            (e(1), Ok(())),
            (e(2), Err("denied".to_string())),
            (e(3), Ok(())),
        ]);
        assert_eq!(applied, 2);
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].0.line, 2);
        assert_eq!(refused[0].1, "denied");
        let (applied, refused) = split_refused(Vec::new());
        assert_eq!((applied, refused.len()), (0, 0));
    }

    #[test]
    fn state_result_changes_only_after_a_complete_run() {
        assert_eq!(state_result_after("Playbook complete", 0), Some("Playbook complete".to_string()));
        assert_eq!(
            state_result_after("Playbook complete", 3),
            Some("Playbook complete (3 settings Windows still refused)".to_string())
        );
        assert_eq!(state_result_after("Completed with errors", 0), None);
        assert_eq!(state_result_after("Completed with errors", 2), None);
        assert_eq!(state_result_after("", 1), None);
    }

    #[test]
    fn texts_name_the_entry_and_the_counts() {
        let e = DeferredEntry::from_op(&mapped(), &add(RegType::Dword, "0"), r"HKCU\X\Search", 42);
        assert_eq!(
            e.describe(),
            r"add value 'SearchboxTaskbarMode' in key 'HKCU\X\Search' (playbook line 42)"
        );
        assert_eq!(
            summary_text(2, 1),
            "Settings applied again after the restart: 2 applied, 1 still refused."
        );
    }
}
