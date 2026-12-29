use crate::exec::{self, deferred, ExecCtx, Failure};
use crate::host::{AppliedState, EventKind, ProgressEvent, RunResult};
use crate::identity::{self, UserInfo};
use crate::log::{SessionLog, AME_LOG_ROOT};
use crate::model::{Action, ActionKind, ErrorAction, RunAs};
use crate::payload;
use crate::plan::{make_plan, summarize};
use crate::settings::{
    extract_managed_settings, filter_accepted_settings, merge_delta_provenance, write_provenance,
    AppliedProvenance, EMBEDDED_REGISTRY_DEFAULTS_TSV,
};
use crate::toolkit_setup::{self, SetupDecision};
use crate::{state, sysinfo, tasksched};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::time::{Duration, Instant};
use xos_core::log as tlog;

pub const TI_HELPER: &str = "XSudo-TI.exe";
pub const RUN_JSON: &str = "run.json";
pub const PROGRESS: &str = "progress.jsonl";
pub const CANCEL_FLAG: &str = "cancel.flag";
pub const LOCK_FILE: &str = "run.lock";
pub const LOG_DIR_FILE: &str = "log-dir.txt";
pub const RUNNER_EXE: &str = "XOS-PlaybookRunner.exe";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunConfig {
    pub options: Vec<String>,
    pub user: UserInfo,
    pub reboot: bool,
    pub engine_version: String,
    pub source: String,
    pub task_name: String,
    #[serde(default)]
    pub skip_security_gate: bool,
    #[serde(default)]
    pub delta_from: Option<String>,
    #[serde(default)]
    pub prev_options: Vec<String>,
}

pub const SKIP_GATE_TEXT: &str = "Security requirement check skipped (--skip-security-gate)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureOutcome {
    Warn,
    Info,
    Error { halt: bool },
}

pub fn classify(f: &Failure, error_action: ErrorAction) -> FailureOutcome {
    if f.denied {
        return FailureOutcome::Warn;
    }
    let p = policy(error_action);
    if p.as_info {
        FailureOutcome::Info
    } else {
        FailureOutcome::Error { halt: p.halt }
    }
}

pub fn should_write_state(result: RunResult) -> bool {
    matches!(result, RunResult::Complete | RunResult::CompletedWithErrors)
}

pub fn open_lock(path: &Path, max_wait: Duration) -> std::io::Result<File> {
    let started = Instant::now();
    loop {
        match OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .share_mode(1)
            .open(path)
        {
            Ok(f) => return Ok(f),
            Err(e) if e.raw_os_error() == Some(32) && started.elapsed() < max_wait => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(e),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FailurePolicy {
    pub counted: bool,
    pub halt: bool,
    pub as_info: bool,
}

pub fn policy(e: ErrorAction) -> FailurePolicy {
    match e {
        ErrorAction::Ignore => FailurePolicy {
            counted: false,
            halt: false,
            as_info: true,
        },
        ErrorAction::Log | ErrorAction::Notify => FailurePolicy {
            counted: true,
            halt: false,
            as_info: false,
        },
        ErrorAction::Halt => FailurePolicy {
            counted: true,
            halt: true,
            as_info: false,
        },
    }
}

pub fn final_result(errors: u32, halted: bool, cancelled: bool) -> RunResult {
    if halted {
        RunResult::Failed
    } else if cancelled {
        RunResult::Cancelled
    } else if errors > 0 {
        RunResult::CompletedWithErrors
    } else {
        RunResult::Complete
    }
}

pub fn should_reboot(reboot: bool, result: RunResult) -> bool {
    reboot && matches!(result, RunResult::Complete | RunResult::CompletedWithErrors)
}

pub struct Tracker {
    pub steps: usize,
    pub step: usize,
    pub total_weight: u64,
    pub done_weight: u64,
    pub warnings: u32,
    pub errors: u32,
}

impl Tracker {
    pub fn event(&self, kind: EventKind, text: &str, result: Option<RunResult>) -> ProgressEvent {
        ProgressEvent {
            kind,
            text: text.to_string(),
            step: self.step,
            steps: self.steps,
            done_weight: self.done_weight,
            total_weight: self.total_weight,
            warnings: self.warnings,
            errors: self.errors,
            result,
        }
    }
}

pub fn event_line(e: &ProgressEvent) -> String {
    serde_json::to_string(e).unwrap_or_default()
}

pub fn parse_event_line(line: &str) -> Option<ProgressEvent> {
    serde_json::from_str(line.trim()).ok()
}

struct ProgressWriter {
    file: Option<File>,
}

impl ProgressWriter {
    fn open(run_dir: &Path) -> ProgressWriter {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(run_dir.join(PROGRESS))
            .ok()
            .or_else(|| File::create(run_dir.join("progress-fallback.jsonl")).ok());
        ProgressWriter { file }
    }

    fn emit(&mut self, e: &ProgressEvent) {
        if let Some(f) = self.file.as_mut() {
            let _ = writeln!(f, "{}", event_line(e));
            let _ = f.flush();
        }
    }
}

fn register_deferred(log: &SessionLog, run_dir: &Path, user: &UserInfo, count: usize) {
    let exe = run_dir.join(RUNNER_EXE);
    let arguments = format!("--playbook-deferred \"{}\"", run_dir.display());
    match tasksched::register_at_logon(
        deferred::TASK_NAME,
        &exe.display().to_string(),
        &arguments,
        &run_dir.display().to_string(),
        &user.name,
        deferred::LOGON_DELAY,
    ) {
        Ok(()) => log.info(&format!(
            "{} setting{} refused in this boot; the scheduled task '{}' applies {} again after the next sign-in.",
            count,
            if count == 1 { "" } else { "s" },
            deferred::TASK_NAME,
            if count == 1 { "it" } else { "them" }
        )),
        Err(e) => log.warning(&format!(
            "The task '{}' could not be registered; {} refused setting{} stay in {}: {:#}",
            deferred::TASK_NAME,
            count,
            if count == 1 { "" } else { "s" },
            deferred::DEFERRED_FILE,
            e
        )),
    }
}

pub(crate) fn user_env(user: &UserInfo) {
    if user.profile.is_empty() {
        return;
    }
    let profile = PathBuf::from(&user.profile);
    let local = profile.join(r"AppData\Local");
    std::env::set_var("USERPROFILE", &profile);
    std::env::set_var("APPDATA", profile.join(r"AppData\Roaming"));
    std::env::set_var("LOCALAPPDATA", &local);
    std::env::set_var("TEMP", local.join("Temp"));
    std::env::set_var("TMP", local.join("Temp"));
    let short = user.name.rsplit('\\').next().unwrap_or(&user.name).to_string();
    std::env::set_var("USERNAME", short);
    let text = user.profile.clone();
    if text.len() > 2 && text.as_bytes()[1] == b':' {
        std::env::set_var("HOMEDRIVE", &text[..2]);
        std::env::set_var("HOMEPATH", &text[2..]);
    }
}

pub fn read_config(run_dir: &Path) -> Result<RunConfig> {
    let text = fs::read_to_string(run_dir.join(RUN_JSON)).with_context(|| format!("reading {}", RUN_JSON))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).context("parsing run.json")
}

fn finish_early(run_dir: &Path, message: &str) -> RunResult {
    let mut w = ProgressWriter::open(run_dir);
    let t = Tracker {
        steps: 0,
        step: 0,
        total_weight: 0,
        done_weight: 0,
        warnings: 0,
        errors: 1,
    };
    w.emit(&t.event(EventKind::Error, message, None));
    w.emit(&t.event(EventKind::Finished, message, Some(RunResult::Failed)));
    let _ = fs::write(run_dir.join("runner-error.txt"), message);
    RunResult::Failed
}

fn setup_decision(ctx_exe_dir: &Path, exe: &str) -> SetupDecision {
    let present = ctx_exe_dir.join(toolkit_setup::SETUP_EXE).is_file();
    let installed = toolkit_setup::file_version(&toolkit_setup::installed_toolkit_exe());
    let bundled = if present {
        xos_core::build_id::installer_version(&ctx_exe_dir.join(toolkit_setup::SETUP_EXE))
    } else {
        None
    };
    toolkit_setup::decide(exe, present, installed, bundled)
}

fn relaunch_toolkit(user: &UserInfo) -> Vec<String> {
    let mut notes = Vec::new();
    let exe = toolkit_setup::installed_toolkit_exe();
    if !exe.is_file() {
        notes.push(format!("Toolkit relaunch skipped: {} not found", exe.display()));
        return notes;
    }
    let cwd = exe.parent().map(|p| p.to_path_buf());
    let spec = identity::SpawnSpec {
        command_line: format!("\"{}\"", exe.display()),
        cwd: cwd.clone(),
        runas: RunAs::CurrentUserElevated,
        xsudo: None,
        workdir: cwd,
        breakaway: true,
    };
    match identity::spawn(&spec, user) {
        Ok(mut p) => {
            if let Some(n) = p.note.take() {
                notes.push(n);
            }
            notes.push(format!("Toolkit relaunched (pid {})", p.pid));
            std::mem::forget(p);
        }
        Err(e) => notes.push(format!("Toolkit relaunch failed: {}", e)),
    }
    notes
}

fn restart_cpu_service(log: &SessionLog) {
    match tasksched::run_task_if_exists(tasksched::CPU_SERVICE_TASK) {
        Ok(true) => log.info(&format!(
            "Started the scheduled task '{}' again (an earlier playbook step stopped its process).",
            tasksched::CPU_SERVICE_TASK
        )),
        Ok(false) => log.info(&format!(
            "Scheduled task '{}' does not exist; nothing to start.",
            tasksched::CPU_SERVICE_TASK
        )),
        Err(e) => log.warning(&format!(
            "Scheduled task '{}' could not be started: {:#}",
            tasksched::CPU_SERVICE_TASK,
            e
        )),
    }
}

pub fn run_main(run_dir: &Path) -> RunResult {
    let lock = match open_lock(&run_dir.join(LOCK_FILE), Duration::from_secs(5)) {
        Ok(f) => f,
        Err(e) => return finish_early(run_dir, &format!("another runner holds this run: {}", e)),
    };
    let result = run_locked(run_dir);
    drop(lock);
    result
}

fn run_locked(run_dir: &Path) -> RunResult {
    tlog::disable_retention();
    tlog::init(&xos_core::build_id::full_version());
    identity::enable_privileges(identity::RUNNER_PRIVILEGES);
    let _ = std::env::set_current_dir(format!("{}\\System32", std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())));
    let cfg = match read_config(run_dir) {
        Ok(c) => c,
        Err(e) => return finish_early(run_dir, &format!("{:#}", e)),
    };
    user_env(&cfg.user);
    let loaded = match payload::load(run_dir) {
        Ok(l) => l,
        Err(e) => return finish_early(run_dir, &format!("{:#}", e)),
    };
    let build = sysinfo::windows_build();
    let mut is_delta_run = false;
    let mut delta_summary = None;
    let mut delta_fallback_reason = None;
    let plan = if let Some(ref from_ver) = cfg.delta_from {
        if let Some(manifest) = crate::delta::load_delta_manifest(run_dir) {
            match crate::delta::make_delta_plan(
                &loaded,
                &manifest,
                from_ver,
                &cfg.prev_options,
                &cfg.options,
                Some(build),
            ) {
                crate::delta::DeltaPlanResult::Delta { plan, summary } => {
                    is_delta_run = true;
                    delta_summary = Some(summary);
                    plan
                }
                crate::delta::DeltaPlanResult::FallbackFull { reason } => {
                    delta_fallback_reason = Some(reason);
                    make_plan(&loaded.actions, &loaded.conf, &cfg.options, Some(build), &loaded.warnings)
                }
            }
        } else {
            delta_fallback_reason = Some(format!("delta manifest {} not found", crate::delta::DELTA_MANIFEST_REL));
            make_plan(&loaded.actions, &loaded.conf, &cfg.options, Some(build), &loaded.warnings)
        }
    } else {
        make_plan(&loaded.actions, &loaded.conf, &cfg.options, Some(build), &loaded.warnings)
    };
    let name = if loaded.conf.name.is_empty() {
        "XOS".to_string()
    } else {
        loaded.conf.name.clone()
    };
    let header = sysinfo::header(&name, &loaded.conf.version, &cfg.options);
    let log = match SessionLog::create(Path::new(AME_LOG_ROOT), &name, &header) {
        Ok(l) => Arc::new(l),
        Err(e) => return finish_early(run_dir, &format!("cannot create the session log: {:#}", e)),
    };
    let _ = fs::write(run_dir.join(LOG_DIR_FILE), log.dir().display().to_string());
    if let Some(ref summary) = delta_summary {
        tlog::op(&format!(
            "Playbook delta run {} {} -> {} started ({} of {} actions planned, source {})",
            name,
            summary.from_version,
            summary.to_version,
            summary.delta_actions,
            summary.full_actions,
            cfg.source
        ));
        log.info(&format!(
            "XOS Toolkit playbook engine {} running delta update from {} to {} ({} of {} actions planned)",
            header.engine,
            summary.from_version,
            summary.to_version,
            summary.delta_actions,
            summary.full_actions
        ));
    } else {
        if let Some(ref reason) = delta_fallback_reason {
            log.info(&format!("Delta update fell back to full apply: {}", reason));
        }
        tlog::op(&format!(
            "Playbook run {} {} started ({} actions planned, source {})",
            name,
            loaded.conf.version,
            plan.included_count(),
            cfg.source
        ));
        log.info(&format!(
            "XOS Toolkit playbook engine {} running playbook {} {} with {} planned actions",
            header.engine,
            name,
            loaded.conf.version,
            plan.included_count()
        ));
    }
    for w in &plan.warnings {
        log.warning(w);
    }
    if cfg.skip_security_gate {
        log.warning(SKIP_GATE_TEXT);
        tlog::op(&format!("Playbook run: {}", SKIP_GATE_TEXT));
    }

    let mut progress = ProgressWriter::open(run_dir);
    let mut t = Tracker {
        steps: plan.included_count(),
        step: 0,
        total_weight: plan.total_weight,
        done_weight: 0,
        warnings: 0,
        errors: 0,
    };
    progress.emit(&t.event(EventKind::Started, &format!("{} {}", name, loaded.conf.version), None));

    let payload_xsudo = run_dir.join("Executables").join("XSudo.exe");
    if payload_xsudo.is_file() {
        if let Err(e) = fs::copy(&payload_xsudo, run_dir.join(TI_HELPER)) {
            log.warning(&format!("Could not copy XSudo.exe for TrustedInstaller steps: {}", e));
        }
    }
    let ctx = ExecCtx {
        run_dir: run_dir.to_path_buf(),
        exe_dir: run_dir.join("Executables"),
        user: cfg.user.clone(),
        log: log.clone(),
        defer_refused: true,
        line: AtomicUsize::new(0),
    };
    let mut halted = false;
    let mut cancelled = false;
    let mut setup_ran = false;
    let mut executed = 0usize;

    for planned in plan.actions.iter().filter(|p| p.included) {
        if run_dir.join(CANCEL_FLAG).exists() {
            log.info("Run cancelled by the user.");
            cancelled = true;
            break;
        }
        t.step += 1;
        let action: &Action = &planned.action;
        log.separator();
        let summary = summarize(action);
        match &action.kind {
            ActionKind::WriteStatus { status } => progress.emit(&t.event(EventKind::Status, status, None)),
            _ => progress.emit(&t.event(EventKind::Step, &format!("{} {}", action.kind.tag(), summary), None)),
        }
        let mut skip = false;
        if let ActionKind::Run { exe, .. } = &action.kind {
            let d = setup_decision(&ctx.exe_dir, exe);
            if let Some(text) = toolkit_setup::skip_text(d) {
                log.info(text);
                skip = true;
                restart_cpu_service(&log);
            } else if d == SetupDecision::Run {
                setup_ran = !crate::exec::taskkill::find("XOS-Toolkit", None).is_empty();
                if !setup_ran {
                    log.info("No XOS Toolkit window is open, so the Toolkit is not started again after its installer.");
                }
            }
        }
        if !skip {
            executed += 1;
            let started = std::time::Instant::now();
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exec::execute(&ctx, action)))
                .unwrap_or_else(|_| Err(Failure::new("The action panicked inside the engine.")));
            if let Err(f) = outcome {
                if f.cancelled {
                    log.info("Run cancelled by the user.");
                    cancelled = true;
                    break;
                }
                match classify(&f, action.error_action) {
                    FailureOutcome::Warn => {
                        let text = f.warning_text();
                        log.warning_entry(&text, "");
                        t.warnings += 1;
                        progress.emit(&t.event(EventKind::Warning, &text, None));
                    }
                    FailureOutcome::Info => {
                        if let Some(d) = &f.detail {
                            log.info(d);
                        }
                        log.info(&f.summary);
                    }
                    FailureOutcome::Error { halt } => {
                        if let Some(d) = &f.detail {
                            log.warning_entry(d, "");
                            t.warnings += 1;
                            progress.emit(&t.event(EventKind::Warning, d, None));
                        }
                        log.error_entry(&f.summary, "");
                        t.errors += 1;
                        progress.emit(&t.event(EventKind::Error, &f.summary, None));
                        if halt {
                            halted = true;
                        }
                    }
                }
            }
            if started.elapsed().as_secs() >= 1 {
                tlog::perf(&format!("Playbook {}", action.kind.tag()), started.elapsed().as_millis());
            }
        }
        t.done_weight += u64::from(action.weight);
        if halted {
            log.info("Playbook halted by errorAction Halt.");
            break;
        }
    }

    let result = final_result(t.errors, halted, cancelled);
    log.info(&format!("Result: {}", result.label()));
    if !should_write_state(result) {
        log.info(&format!("State record not written (result: {}).", result.label()));
    } else if executed == 0 && !is_delta_run {
        log.info("State record not written (no action ran).");
    } else {
        let rec = AppliedState {
            version: loaded.conf.version.clone(),
            unique_id: loaded.conf.unique_id.clone(),
            options: cfg.options.clone(),
            result: result.label().to_string(),
            applied_utc: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            engine: format!("XOS Toolkit {}", xos_core::build_id::full_version()),
            run_dir: run_dir.display().to_string(),
        };
        if let Err(e) = state::write_state(&rec) {
            log.warning_entry(&format!("[IOException] State record could not be written: {}", e), "");
        }
        let extracted = extract_managed_settings(
            &loaded,
            &cfg.options,
            Some(build),
            Some(EMBEDDED_REGISTRY_DEFAULTS_TSV),
        );
        let total_extracted = extracted.len();
        let accepted = filter_accepted_settings(extracted.clone(), &cfg.user.sid);
        let prov = if is_delta_run {
            let prev_prov = crate::settings::read_provenance();
            merge_delta_provenance(
                prev_prov.as_ref(),
                &extracted,
                accepted,
                &loaded.conf.version,
                &rec.applied_utc,
                build,
                &cfg.user.sid,
                &cfg.options,
            )
        } else {
            AppliedProvenance {
                playbook_version: loaded.conf.version.clone(),
                applied_utc: rec.applied_utc.clone(),
                applied_build: Some(build),
                user_sid: cfg.user.sid.clone(),
                options: cfg.options.clone(),
                settings: accepted,
            }
        };
        if let Err(e) = write_provenance(&prov) {
            log.warning_entry(&format!("[IOException] Provenance record could not be written: {}", e), "");
        } else {
            log.info(&format!(
                "Provenance recorded: {} of {} managed settings verified (SID {}).",
                prov.settings.len(),
                total_extracted,
                prov.user_sid
            ));
        }
    }
    tlog::result(
        matches!(result, RunResult::Complete | RunResult::Cancelled),
        &format!("Playbook/{} {}", name, loaded.conf.version),
        &format!(
            "{}; {} warnings, {} errors; log {}",
            result.label(),
            t.warnings,
            t.errors,
            log.dir().display()
        ),
    );
    let deferred = deferred::count(run_dir);
    if deferred > 0 {
        register_deferred(&log, run_dir, &cfg.user, deferred);
    }
    let reboot = should_reboot(cfg.reboot, result);
    if reboot {
        log.info("Restarting Windows in 10 seconds.");
    }
    if result == RunResult::Complete {
        let exe_dir = run_dir.join("Executables");
        let mut removed = false;
        for _ in 0..30 {
            if fs::remove_dir_all(&exe_dir).is_ok() || !exe_dir.exists() {
                removed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        if !removed {
            log.info("The extracted Executables folder is still in use by a running step and was left in the run folder.");
        }
    }
    progress.emit(&t.event(EventKind::Finished, result.label(), Some(result)));
    log.close();
    if setup_ran {
        for n in relaunch_toolkit(&cfg.user) {
            tlog::op(&format!("Playbook run: {}", n));
        }
    }
    if reboot {
        let _ = std::process::Command::new("shutdown.exe")
            .args(["/r", "/t", "10", "/c", "XOS playbook finished"])
            .spawn();
    }
    tlog::session_end("playbook runner");
    if !cfg.task_name.is_empty() {
        let _ = tasksched::delete_task(&cfg.task_name);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_action_table() {
        assert_eq!(
            policy(ErrorAction::Ignore),
            FailurePolicy {
                counted: false,
                halt: false,
                as_info: true
            }
        );
        assert!(policy(ErrorAction::Log).counted && !policy(ErrorAction::Log).halt);
        assert_eq!(policy(ErrorAction::Notify), policy(ErrorAction::Log));
        assert!(policy(ErrorAction::Halt).halt && policy(ErrorAction::Halt).counted);
    }

    #[test]
    fn result_table() {
        assert_eq!(final_result(0, false, false), RunResult::Complete);
        assert_eq!(final_result(2, false, false), RunResult::CompletedWithErrors);
        assert_eq!(final_result(2, true, false), RunResult::Failed);
        assert_eq!(final_result(0, false, true), RunResult::Cancelled);
        assert!(should_reboot(true, RunResult::CompletedWithErrors));
        assert!(!should_reboot(true, RunResult::Failed));
        assert!(!should_reboot(false, RunResult::Complete));
    }

    #[test]
    fn event_json_round_trip() {
        let t = Tracker {
            steps: 3,
            step: 2,
            total_weight: 9,
            done_weight: 4,
            warnings: 1,
            errors: 0,
        };
        let e = t.event(EventKind::Finished, "Playbook complete", Some(RunResult::Complete));
        let line = event_line(&e);
        assert!(!line.contains('\n'));
        let back = parse_event_line(&line).unwrap();
        assert_eq!(back.kind, EventKind::Finished);
        assert_eq!(back.result, Some(RunResult::Complete));
        assert_eq!(back.done_weight, 4);
        assert_eq!(back.text, "Playbook complete");
        assert!(parse_event_line("not json").is_none());
    }

    #[test]
    fn run_config_round_trip() {
        let c = RunConfig {
            options: vec!["a".into()],
            user: UserInfo {
                sid: "S-1".into(),
                session_id: 2,
                profile: r"C:\Users\x".into(),
                name: "x".into(),
            },
            reboot: false,
            engine_version: "1".into(),
            source: "embedded".into(),
            task_name: "t".into(),
            skip_security_gate: true,
            delta_from: Some("0.830".into()),
            prev_options: vec!["a".into()],
        };
        let s = serde_json::to_string(&c).unwrap();
        let back: RunConfig = serde_json::from_str(&s).unwrap();
        assert_eq!(back.user.session_id, 2);
        assert!(back.skip_security_gate);
        assert_eq!(back.delta_from.as_deref(), Some("0.830"));
        assert_eq!(back.prev_options, vec!["a".to_string()]);
        let old = s
            .replace(",\"skip_security_gate\":true", "")
            .replace(",\"delta_from\":\"0.830\"", "")
            .replace(",\"prev_options\":[\"a\"]", "");
        assert!(!old.contains("skip_security_gate"));
        let back: RunConfig = serde_json::from_str(&old).unwrap();
        assert!(!back.skip_security_gate);
        assert_eq!(back.delta_from, None);
        assert!(back.prev_options.is_empty());
        assert!(SKIP_GATE_TEXT.contains("--skip-security-gate"));
    }

    #[test]
    fn access_denied_is_a_warning_regardless_of_error_action() {
        let denied = Failure::access_denied("RegistryValueAction failed", "[UnauthorizedAccessException] x");
        for e in [ErrorAction::Log, ErrorAction::Ignore, ErrorAction::Notify, ErrorAction::Halt] {
            assert_eq!(classify(&denied, e), FailureOutcome::Warn);
        }
        assert_eq!(denied.warning_text(), "[UnauthorizedAccessException] x");
        let plain = Failure::new("boom");
        assert_eq!(classify(&plain, ErrorAction::Log), FailureOutcome::Error { halt: false });
        assert_eq!(classify(&plain, ErrorAction::Halt), FailureOutcome::Error { halt: true });
        assert_eq!(classify(&plain, ErrorAction::Ignore), FailureOutcome::Info);
        assert_eq!(plain.warning_text(), "boom");
    }

    #[test]
    fn state_record_only_for_finished_results() {
        assert!(should_write_state(RunResult::Complete));
        assert!(should_write_state(RunResult::CompletedWithErrors));
        assert!(!should_write_state(RunResult::Failed));
        assert!(!should_write_state(RunResult::Cancelled));
    }

    #[test]
    fn lock_open_retries_a_sharing_violation() {
        let dir = std::env::temp_dir().join(format!("xos-lock-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("run.lock");
        let holder = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let err = open_lock(&path, Duration::from_millis(250)).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(32));
        let p2 = path.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(holder);
        });
        assert!(open_lock(&p2, Duration::from_secs(5)).is_ok());
        t.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
