use crate::conf::PlaybookConf;
use crate::payload::{self, PayloadSource};
use crate::{identity, runner, state, sysinfo, tasksched, wmi};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckId {
    SupportedBuild,
    Administrator,
    InteractiveUser,
    NoActiveRun,
    DefenderToggled,
    NoAntivirus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Check {
    pub id: CheckId,
    pub label: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Preflight {
    pub checks: Vec<Check>,
}

impl Preflight {
    pub fn passed(&self, skip_security_gate: bool) -> bool {
        self.checks.iter().all(|c| {
            c.ok || (skip_security_gate && matches!(c.id, CheckId::DefenderToggled | CheckId::NoAntivirus))
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ApplyMode {
    #[default]
    Auto,
    Full,
    Delta {
        from_version: String,
        prev_options: Vec<String>,
    },
}

#[derive(Debug, Clone)]
pub struct ApplyRequest {
    pub source: PayloadSource,
    pub options: Vec<String>,
    pub reboot: bool,
    pub skip_security_gate: bool,
    pub mode: ApplyMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunResult {
    Complete,
    CompletedWithErrors,
    Failed,
    Cancelled,
}

impl RunResult {
    pub fn exit_code(self) -> i32 {
        match self {
            RunResult::Complete => 0,
            RunResult::CompletedWithErrors => 1,
            RunResult::Failed | RunResult::Cancelled => 2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RunResult::Complete => "Playbook complete",
            RunResult::CompletedWithErrors => "Completed with errors",
            RunResult::Failed => "Failed",
            RunResult::Cancelled => "Cancelled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventKind {
    Started,
    Status,
    Step,
    Warning,
    Error,
    Finished,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressEvent {
    pub kind: EventKind,
    pub text: String,
    pub step: usize,
    pub steps: usize,
    pub done_weight: u64,
    pub total_weight: u64,
    pub warnings: u32,
    pub errors: u32,
    pub result: Option<RunResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppliedState {
    pub version: String,
    pub unique_id: String,
    pub options: Vec<String>,
    pub result: String,
    pub applied_utc: String,
    pub engine: String,
    pub run_dir: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyKind {
    Install,
    Upgrade,
    RunAgain,
}

pub struct RunHandle {
    pub run_dir: PathBuf,
    offset: u64,
}

pub const PLAYBOOK_ROOT_NAME: &str = r"XOS\Playbook";

pub fn playbook_root() -> PathBuf {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
        .join(PLAYBOOK_ROOT_NAME)
}

pub fn parse_progress_lines(bytes: &[u8]) -> (Vec<ProgressEvent>, usize) {
    let mut events = Vec::new();
    let mut consumed = 0usize;
    let mut start = 0usize;
    while let Some(pos) = bytes[start..].iter().position(|b| *b == b'\n') {
        let end = start + pos;
        if let Ok(text) = std::str::from_utf8(&bytes[start..end]) {
            if let Some(e) = runner::parse_event_line(text) {
                events.push(e);
            }
        }
        start = end + 1;
        consumed = start;
    }
    (events, consumed)
}

fn read_progress_from(run_dir: &Path, offset: u64) -> (Vec<ProgressEvent>, u64) {
    let Ok(mut f) = File::open(run_dir.join(runner::PROGRESS)) else {
        return (Vec::new(), offset);
    };
    if f.seek(SeekFrom::Start(offset)).is_err() {
        return (Vec::new(), offset);
    }
    let mut bytes = Vec::new();
    if f.read_to_end(&mut bytes).is_err() {
        return (Vec::new(), offset);
    }
    let (events, consumed) = parse_progress_lines(&bytes);
    (events, offset + consumed as u64)
}

pub fn lock_is_held(run_dir: &Path) -> bool {
    let path = run_dir.join(runner::LOCK_FILE);
    if !path.exists() {
        return false;
    }
    match OpenOptions::new().write(true).open(&path) {
        Ok(_) => false,
        Err(e) => e.raw_os_error() == Some(32),
    }
}

impl RunHandle {
    pub fn open(run_dir: PathBuf) -> RunHandle {
        RunHandle { run_dir, offset: 0 }
    }

    pub fn poll(&mut self) -> Vec<ProgressEvent> {
        let (events, next) = read_progress_from(&self.run_dir, self.offset);
        self.offset = next;
        events
    }

    pub fn cancel(&self) -> Result<()> {
        std::fs::write(self.run_dir.join(runner::CANCEL_FLAG), b"cancel")?;
        Ok(())
    }

    pub fn is_running(&self) -> bool {
        if lock_is_held(&self.run_dir) {
            return true;
        }
        if self.result().is_some() {
            return false;
        }
        let young = std::fs::metadata(self.run_dir.join(runner::RUN_JSON))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|d| d.as_secs() < 60)
            .unwrap_or(false);
        young && !self.run_dir.join(runner::LOCK_FILE).exists()
    }

    pub fn result(&self) -> Option<RunResult> {
        self.finished().and_then(|e| e.result)
    }

    pub fn finished(&self) -> Option<ProgressEvent> {
        let (events, _) = read_progress_from(&self.run_dir, 0);
        events.into_iter().rev().find(|e| e.kind == EventKind::Finished)
    }

    pub fn output_log(&self) -> Option<PathBuf> {
        let dir = std::fs::read_to_string(self.run_dir.join(runner::LOG_DIR_FILE)).ok()?;
        let path = PathBuf::from(dir.trim()).join("Output.txt");
        path.is_file().then_some(path)
    }
}

pub fn build_supported(supported: &[String], build: u64) -> bool {
    if supported.is_empty() {
        return true;
    }
    supported.iter().any(|s| {
        s.split('.')
            .next()
            .and_then(|d| d.trim().parse::<u64>().ok())
            .map(|b| b == build)
            .unwrap_or(false)
    })
}

pub fn defender_met(realtime: Option<bool>, tamper: Option<bool>) -> bool {
    realtime != Some(true) && tamper != Some(true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefenderService {
    Absent,
    Disabled,
    Present,
}

pub fn defender_verdict(
    realtime: Option<bool>,
    tamper: Option<bool>,
    service: DefenderService,
) -> (bool, String) {
    if realtime == Some(true) || tamper == Some(true) {
        let text = match (realtime == Some(true), tamper == Some(true)) {
            (true, true) => "Turn off Real-time protection and Tamper Protection in Windows Security.",
            (true, false) => "Turn off Real-time protection in Windows Security.",
            _ => "Turn off Tamper Protection in Windows Security.",
        };
        return (false, text.to_string());
    }
    if realtime == Some(false) && tamper == Some(false) {
        return (
            true,
            "Defender real-time protection and Tamper Protection are off.".to_string(),
        );
    }
    match service {
        DefenderService::Absent => (true, "The Windows Defender service is not installed.".to_string()),
        DefenderService::Disabled => (true, "The Windows Defender service is disabled.".to_string()),
        DefenderService::Present => (
            false,
            "The Defender state could not be read (Windows Management query failed or returned nothing). Turn off Real-time protection and Tamper Protection in Windows Security, then check again."
                .to_string(),
        ),
    }
}

fn defender_service() -> DefenderService {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY};
    match winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(r"SYSTEM\CurrentControlSet\Services\WinDefend", KEY_READ | KEY_WOW64_64KEY)
    {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => DefenderService::Absent,
        Err(_) => DefenderService::Present,
        Ok(k) => match k.get_value::<u32, _>("Start") {
            Ok(4) => DefenderService::Disabled,
            _ => DefenderService::Present,
        },
    }
}

pub fn third_party_antivirus(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|n| {
            let l = n.to_ascii_lowercase();
            !l.trim().is_empty() && !l.contains("windows defender") && !l.contains("microsoft defender")
        })
        .cloned()
        .collect()
}

fn defender_state() -> (Option<bool>, Option<bool>) {
    match wmi::query(
        r"root\Microsoft\Windows\Defender",
        "SELECT RealTimeProtectionEnabled, IsTamperProtected FROM MSFT_MpComputerStatus",
        &["RealTimeProtectionEnabled", "IsTamperProtected"],
    ) {
        Ok(rows) => match rows.first() {
            Some(r) => (
                r[0].as_deref().map(|v| v == "True"),
                r[1].as_deref().map(|v| v == "True"),
            ),
            None => (None, None),
        },
        Err(_) => (None, None),
    }
}

fn antivirus_names() -> Vec<String> {
    wmi::query(r"root\SecurityCenter2", "SELECT displayName FROM AntiVirusProduct", &["displayName"])
        .map(|rows| rows.into_iter().filter_map(|r| r.into_iter().next().flatten()).collect())
        .unwrap_or_default()
}

fn check(id: CheckId, label: &str, ok: bool, ok_text: &str, bad_text: &str) -> Check {
    Check {
        id,
        label: label.to_string(),
        ok,
        detail: if ok { ok_text } else { bad_text }.to_string(),
    }
}

pub fn preflight(conf: &PlaybookConf) -> Preflight {
    let mut checks = Vec::new();
    let build = sysinfo::windows_build();
    checks.push(check(
        CheckId::SupportedBuild,
        "Supported Windows build",
        build_supported(&conf.supported_builds, build),
        &format!("Windows build {} is supported.", build),
        &format!(
            "Windows build {} is not supported. Supported builds: {}.",
            build,
            conf.supported_builds.join(", ")
        ),
    ));
    checks.push(check(
        CheckId::Administrator,
        "Administrator rights",
        identity::is_elevated(),
        "XOS runs elevated.",
        "Start XOS as administrator.",
    ));
    let user = identity::interactive_user();
    checks.push(check(
        CheckId::InteractiveUser,
        "Signed-in user",
        user.is_some(),
        "A user is signed in on this PC.",
        "No signed-in desktop user was found.",
    ));
    let active = attach_latest().map(|h| h.is_running()).unwrap_or(false);
    checks.push(check(
        CheckId::NoActiveRun,
        "No other playbook run",
        !active,
        "No playbook run is active.",
        "A playbook run is already active.",
    ));
    let (realtime, tamper) = defender_state();
    let (defender_ok, defender_text) = defender_verdict(realtime, tamper, defender_service());
    checks.push(Check {
        id: CheckId::DefenderToggled,
        label: "Defender real-time and Tamper Protection off".to_string(),
        ok: defender_ok,
        detail: defender_text,
    });
    let others = third_party_antivirus(&antivirus_names());
    checks.push(check(
        CheckId::NoAntivirus,
        "No third-party antivirus",
        others.is_empty(),
        "No third-party antivirus is registered.",
        &format!("Remove or turn off: {}.", others.join(", ")),
    ));
    Preflight { checks }
}

pub fn applied_state() -> Option<AppliedState> {
    state::read_state()
}

pub fn apply_kind(conf: &PlaybookConf) -> ApplyKind {
    state::kind_for(applied_state().as_ref(), state::oem_is_xos(), &conf.version)
}

pub fn run_stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

fn source_label(source: &PayloadSource) -> String {
    match source {
        PayloadSource::Embedded => "embedded".to_string(),
        PayloadSource::Folder(p) => format!("folder {}", p.display()),
        PayloadSource::Apbx(p) => format!("apbx {}", p.display()),
    }
}

pub fn resolve_apply_mode(
    mode: &ApplyMode,
    installed: Option<&AppliedState>,
    target_version: &str,
) -> (Option<String>, Vec<String>) {
    match mode {
        ApplyMode::Full => (None, Vec::new()),
        ApplyMode::Delta {
            from_version,
            prev_options,
        } => (Some(from_version.clone()), prev_options.clone()),
        ApplyMode::Auto => match installed {
            Some(st)
                if !st.version.is_empty()
                    && !st.options.is_empty()
                    && !target_version.is_empty()
                    && state::compare_versions(&st.version, target_version) == std::cmp::Ordering::Less =>
            {
                (Some(st.version.clone()), st.options.clone())
            }
            _ => (None, Vec::new()),
        },
    }
}

pub fn prepare_run_dir(req: &ApplyRequest, user: identity::UserInfo) -> Result<(PathBuf, String)> {
    let root = playbook_root();
    let mut stamp = run_stamp();
    let mut dir = root.join(format!("Run-{}", stamp));
    let mut n = 2;
    while dir.exists() {
        stamp = format!("{}-{}", run_stamp(), n);
        dir = root.join(format!("Run-{}", stamp));
        n += 1;
    }
    payload::extract_to(&req.source, &dir)?;
    let target_version = std::fs::read(dir.join("playbook.conf"))
        .ok()
        .and_then(|b| crate::conf::parse_conf(&b).ok())
        .map(|c| c.version)
        .unwrap_or_default();
    let (delta_from, prev_options) = resolve_apply_mode(&req.mode, state::read_state().as_ref(), &target_version);
    let exe = std::env::current_exe().context("locating the running XOS")?;
    std::fs::copy(&exe, dir.join(runner::RUNNER_EXE)).context("copying the runner executable")?;
    let task_name = tasksched::task_name_for(&stamp);
    let cfg = runner::RunConfig {
        options: req.options.clone(),
        user,
        reboot: req.reboot,
        engine_version: xos_core::build_id::full_version(),
        source: source_label(&req.source),
        task_name,
        skip_security_gate: req.skip_security_gate,
        delta_from,
        prev_options,
    };
    std::fs::write(dir.join(runner::RUN_JSON), serde_json::to_string_pretty(&cfg)?)?;
    Ok((dir, cfg.task_name))
}

pub fn start(req: &ApplyRequest) -> Result<RunHandle> {
    if let Some(h) = attach_latest() {
        if h.is_running() {
            bail!("A playbook run is already active ({}).", h.run_dir.display());
        }
        for stale in tasksched::stale_task_names() {
            let _ = tasksched::delete_task(&stale);
        }
    }
    let user = identity::interactive_user().ok_or_else(|| anyhow!("No signed-in desktop user was found."))?;
    let (dir, task_name) = prepare_run_dir(req, user)?;
    let runner_exe = dir.join(runner::RUNNER_EXE);
    tasksched::register_and_run(
        &task_name,
        &runner_exe.display().to_string(),
        &format!("--playbook-runner \"{}\"", dir.display()),
        &dir.display().to_string(),
    )?;
    let started = std::time::Instant::now();
    loop {
        if lock_is_held(&dir) || dir.join(runner::PROGRESS).exists() {
            break;
        }
        if started.elapsed() > std::time::Duration::from_secs(45) {
            let _ = tasksched::delete_task(&task_name);
            bail!("The runner did not start within 45 seconds ({}).", dir.display());
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Ok(RunHandle::open(dir))
}

pub fn latest_run_dir() -> Option<PathBuf> {
    let root = playbook_root();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .map(|n| n.to_string_lossy().starts_with("Run-"))
                    .unwrap_or(false)
                && p.join(runner::RUN_JSON).is_file()
        })
        .collect();
    dirs.sort();
    dirs.pop()
}

pub fn attach_latest() -> Option<RunHandle> {
    latest_run_dir().map(RunHandle::open)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_builds() {
        let list = vec!["19045".to_string(), "22631".to_string()];
        assert!(build_supported(&list, 22631));
        assert!(!build_supported(&list, 26100));
        assert!(build_supported(&[], 1));
        assert!(build_supported(&["26300.1".to_string()], 26300));
    }

    #[test]
    fn defender_rules() {
        assert!(defender_met(None, None));
        assert!(defender_met(Some(false), Some(false)));
        assert!(!defender_met(Some(true), Some(false)));
        assert!(!defender_met(Some(false), Some(true)));
    }

    #[test]
    fn defender_verdict_table() {
        use DefenderService::*;
        assert!(defender_verdict(Some(false), Some(false), Present).0);
        assert!(!defender_verdict(Some(true), Some(false), Absent).0);
        assert!(defender_verdict(Some(true), Some(true), Present).1.contains("Real-time protection and Tamper"));
        assert!(defender_verdict(Some(false), Some(true), Present).1.contains("Tamper Protection"));
        assert!(!defender_verdict(None, None, Present).0);
        assert!(!defender_verdict(Some(false), None, Present).0);
        assert!(defender_verdict(None, None, Absent).0);
        assert!(defender_verdict(None, None, Disabled).0);
        assert!(defender_verdict(None, None, Disabled).1.contains("disabled"));
        assert!(defender_verdict(None, None, Present).1.contains("could not be read"));
    }

    #[test]
    fn antivirus_rules() {
        let names = vec!["Windows Defender".to_string(), "Contoso AV".to_string()];
        assert_eq!(third_party_antivirus(&names), vec!["Contoso AV".to_string()]);
        assert!(third_party_antivirus(&["Microsoft Defender Antivirus".to_string()]).is_empty());
    }

    #[test]
    fn progress_parsing_keeps_partial_lines() {
        let e = runner::Tracker {
            steps: 1,
            step: 1,
            total_weight: 1,
            done_weight: 0,
            warnings: 0,
            errors: 0,
        }
        .event(EventKind::Step, "x", None);
        let mut text = runner::event_line(&e);
        text.push('\n');
        text.push_str("{\"kind\":");
        let (events, consumed) = parse_progress_lines(text.as_bytes());
        assert_eq!(events.len(), 1);
        assert_eq!(consumed, runner::event_line(&e).len() + 1);
    }

    #[test]
    fn preflight_passed_respects_the_skip() {
        let p = Preflight {
            checks: vec![
                Check {
                    id: CheckId::DefenderToggled,
                    label: String::new(),
                    ok: false,
                    detail: String::new(),
                },
                Check {
                    id: CheckId::Administrator,
                    label: String::new(),
                    ok: true,
                    detail: String::new(),
                },
            ],
        };
        assert!(!p.passed(false));
        assert!(p.passed(true));
    }

    #[test]
    fn resolve_apply_mode_cases() {
        let installed = AppliedState {
            version: "0.830".into(),
            unique_id: String::new(),
            options: vec!["opt-a".into()],
            result: "Playbook complete".into(),
            applied_utc: String::new(),
            engine: String::new(),
            run_dir: String::new(),
        };
        assert_eq!(
            resolve_apply_mode(&ApplyMode::Auto, Some(&installed), "0.831"),
            (Some("0.830".into()), vec!["opt-a".into()])
        );
        assert_eq!(
            resolve_apply_mode(&ApplyMode::Auto, Some(&installed), "0.830"),
            (None, Vec::new())
        );
        assert_eq!(
            resolve_apply_mode(&ApplyMode::Auto, None, "0.831"),
            (None, Vec::new())
        );
        assert_eq!(
            resolve_apply_mode(&ApplyMode::Full, Some(&installed), "0.831"),
            (None, Vec::new())
        );
        assert_eq!(
            resolve_apply_mode(
                &ApplyMode::Delta {
                    from_version: "0.829".into(),
                    prev_options: vec!["opt-b".into()],
                },
                None,
                "0.831"
            ),
            (Some("0.829".into()), vec!["opt-b".into()])
        );
    }
}
