use crate::FirstBootWindow;
use slint::ComponentHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, KEY_WRITE};
use winreg::RegKey;
use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;
use xos_isobuild::config::{self, IsoSetupConfig};
use xos_playbook::host::{self, ApplyRequest, CheckId, EventKind, Preflight, RunHandle, RunResult};
use xos_playbook::payload::PayloadSource;
use xos_playbook::exec::taskkill;
use xos_playbook::{cli as playbook_cli, identity, runner, tasksched, toolkit_setup};

const RESUME_TASK: &str = "XOS-IsoSetupResume";
const LAB_TASK: &str = "XOS-IsoTestCollect";
const REPORT_TASK: &str = "XOS-IsoSetupReport";
const WINLOGON_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
const MAX_ATTEMPTS: u32 = 2;
const MAX_LAUNCHES: u32 = 6;
const IDLE_ABSENT: Duration = Duration::from_secs(60);
const IDLE_CAP: Duration = Duration::from_secs(15 * 60);
const SILENT_POLLS: u32 = 12;
const RESTART_WAIT: Duration = Duration::from_secs(180);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
const LAB_OUT: &str = r"C:\StockOut";

fn defender_service_names() -> &'static [&'static str] {
    xos_isobuild::deep::CATALOG.iter().find(|c| c.id == "defender").map(|c| c.services).unwrap_or(&[])
}

fn file_sha256(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|b| xos_sys::sha256_hex(&b))
}

static LOG_FILE: OnceLock<PathBuf> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsoState {
    Running,
    Complete,
    CompletedWithErrors,
    Failed,
}

impl IsoState {
    pub fn as_str(self) -> &'static str {
        match self {
            IsoState::Running => "running",
            IsoState::Complete => "complete",
            IsoState::CompletedWithErrors => "completed-with-errors",
            IsoState::Failed => "failed",
        }
    }

    pub fn parse(text: &str) -> Option<IsoState> {
        match text.trim().to_ascii_lowercase().as_str() {
            "running" => Some(IsoState::Running),
            "complete" => Some(IsoState::Complete),
            "completed-with-errors" => Some(IsoState::CompletedWithErrors),
            "failed" => Some(IsoState::Failed),
            _ => None,
        }
    }

    pub fn is_terminal(self) -> bool {
        self != IsoState::Running
    }

    pub fn from_result(result: RunResult) -> IsoState {
        match result {
            RunResult::Complete => IsoState::Complete,
            RunResult::CompletedWithErrors => IsoState::CompletedWithErrors,
            RunResult::Failed | RunResult::Cancelled => IsoState::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunFacts {
    pub result: Option<RunResult>,
    pub running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    CleanupOnly,
    Finish(RunResult),
    Attach,
    Start,
    GiveUp(String),
}

pub fn decide(state: Option<IsoState>, attempts: u32, launches: u32, run: Option<RunFacts>) -> Decision {
    if let Some(s) = state {
        if s.is_terminal() {
            return Decision::CleanupOnly;
        }
    }
    if launches > MAX_LAUNCHES {
        return Decision::GiveUp("The first-boot setup was restarted too many times without finishing.".to_string());
    }
    match run {
        Some(f) => {
            if let Some(r) = f.result {
                Decision::Finish(r)
            } else if f.running {
                Decision::Attach
            } else if attempts < MAX_ATTEMPTS {
                Decision::Start
            } else {
                Decision::GiveUp("The XOS run was interrupted twice and did not finish.".to_string())
            }
        }
        None => {
            if attempts < MAX_ATTEMPTS {
                Decision::Start
            } else {
                Decision::GiveUp("The XOS run folder is missing after the earlier attempts.".to_string())
            }
        }
    }
}

pub fn idle_done(absent_for: Duration, elapsed: Duration) -> bool {
    absent_for >= IDLE_ABSENT || elapsed >= IDLE_CAP
}

pub fn short_user(name: &str) -> &str {
    name.rsplit('\\').next().unwrap_or(name)
}

pub fn should_clear_autologon(local_account: bool, default_user: Option<&str>, current_user: &str) -> bool {
    local_account
        && default_user
            .map(|u| !u.trim().is_empty() && short_user(u.trim()).eq_ignore_ascii_case(short_user(current_user.trim())))
            .unwrap_or(false)
}

pub fn preflight_failures(p: &Preflight) -> Vec<String> {
    p.checks
        .iter()
        .filter(|c| !c.ok && !matches!(c.id, CheckId::DefenderToggled | CheckId::NoAntivirus))
        .map(|c| format!("{}: {}", c.label, c.detail))
        .collect()
}

pub fn progress_fraction(done: u64, total: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        (done as f32 / total as f32).clamp(0.0, 1.0)
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub fn task_xml(sid: &str, exe: &str, args: &str, workdir: &str, at_logon: bool, elevated: bool) -> String {
    let level = if elevated { "HighestAvailable" } else { "LeastPrivilege" };
    let sid = xml_escape(sid);
    let trigger = if at_logon {
        format!("<LogonTrigger><Enabled>true</Enabled><UserId>{sid}</UserId></LogonTrigger>")
    } else {
        String::new()
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n<Task version=\"1.4\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\"><RegistrationInfo><Description>XOS ISO setup</Description></RegistrationInfo><Triggers>{trigger}</Triggers><Principals><Principal id=\"Author\"><UserId>{sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>{level}</RunLevel></Principal></Principals><Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><AllowHardTerminate>true</AllowHardTerminate><StartWhenAvailable>true</StartWhenAvailable><RunOnlyIfIdle>false</RunOnlyIfIdle><AllowStartOnDemand>true</AllowStartOnDemand><Enabled>true</Enabled><Hidden>true</Hidden><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>4</Priority></Settings><Actions Context=\"Author\"><Exec><Command>{}</Command><Arguments>{}</Arguments><WorkingDirectory>{}</WorkingDirectory></Exec></Actions></Task>",
        xml_escape(exe),
        xml_escape(args),
        xml_escape(workdir)
    )
}

pub fn fallback_task_xml(exe: &str, args: &str, workdir: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n<Task version=\"1.4\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\"><RegistrationInfo><Description>XOS ISO setup fallback</Description></RegistrationInfo><Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers><Principals><Principal id=\"Author\"><GroupId>S-1-5-32-544</GroupId><RunLevel>HighestAvailable</RunLevel></Principal></Principals><Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><AllowHardTerminate>true</AllowHardTerminate><StartWhenAvailable>true</StartWhenAvailable><RunOnlyIfIdle>false</RunOnlyIfIdle><AllowStartOnDemand>true</AllowStartOnDemand><Enabled>true</Enabled><Hidden>true</Hidden><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>4</Priority></Settings><Actions Context=\"Author\"><Exec><Command>{}</Command><Arguments>{}</Arguments><WorkingDirectory>{}</WorkingDirectory></Exec></Actions></Task>",
        xml_escape(exe),
        xml_escape(args),
        xml_escape(workdir)
    )
}

pub fn unattend_has_xos(windir: &Path) -> bool {
    let path = windir.join("Panther").join("unattend.xml");
    let Ok(bytes) = std::fs::read(&path) else {
        return false;
    };
    let text = if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len() >= 2 {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len() >= 2 {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    text.to_ascii_lowercase().contains(r"xos\isosetup\firstlogon.cmd")
}

pub fn panther_targets(windir: &Path) -> Vec<PathBuf> {
    let p = windir.join("Panther");
    vec![p.join("unattend.xml"), p.join("unattend-original.xml"), p.join("Unattend")]
}

pub fn log_line(text: &str) {
    flog(text);
}

fn flog(text: &str) {
    xos_core::log::log(&format!("[ISOSETUP] {text}"));
    if let Some(path) = LOG_FILE.get() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "[{}] {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), text);
        }
    }
}

fn state_key_read() -> Option<RegKey> {
    RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(config::STATE_KEY, KEY_READ | KEY_WOW64_64KEY).ok()
}

fn state_key_write() -> Option<RegKey> {
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey_with_flags(config::STATE_KEY, KEY_READ | KEY_WRITE | KEY_WOW64_64KEY)
        .ok()
        .map(|(k, _)| k)
}

#[derive(Debug, Clone, Default)]
struct Saved {
    state: Option<IsoState>,
    attempts: u32,
    launches: u32,
    run_dir: Option<PathBuf>,
}

fn read_saved() -> Saved {
    let Some(k) = state_key_read() else {
        return Saved::default();
    };
    Saved {
        state: k.get_value::<String, _>("State").ok().and_then(|s| IsoState::parse(&s)),
        attempts: k.get_value::<u32, _>("Attempts").unwrap_or(0),
        launches: k.get_value::<u32, _>("Launches").unwrap_or(0),
        run_dir: k.get_value::<String, _>("RunDir").ok().filter(|s| !s.trim().is_empty()).map(PathBuf::from),
    }
}

fn write_state(state: IsoState, message: &str) {
    if let Some(k) = state_key_write() {
        let _ = k.set_value("State", &state.as_str());
        let _ = k.set_value("Message", &message);
    }
}

fn write_run(dir: &Path, attempts: u32) {
    if let Some(k) = state_key_write() {
        let _ = k.set_value("Attempts", &attempts);
        let _ = k.set_value("RunDir", &dir.display().to_string());
        let _ = k.set_value("LogDir", &"");
    }
}

fn write_log_dir(log_dir: &str) {
    if let Some(k) = state_key_write() {
        let _ = k.set_value("LogDir", &log_dir);
    }
}

fn bump_launches() -> u32 {
    let n = read_saved().launches + 1;
    if let Some(k) = state_key_write() {
        let _ = k.set_value("Launches", &n);
    }
    n
}

fn hidden(program: &str) -> std::process::Command {
    let mut c = std::process::Command::new(program);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

fn register_task_xml(name: &str, xml: &str) -> Result<(), String> {
    let path = std::env::temp_dir().join(format!("{name}.xml"));
    let mut bytes: Vec<u8> = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    std::fs::write(&path, bytes).map_err(|e| format!("writing {}: {e}", path.display()))?;
    let out = hidden("schtasks.exe").args(["/create", "/tn", name, "/xml"]).arg(&path).arg("/f").output();
    let _ = std::fs::remove_file(&path);
    match out {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(format!(
            "schtasks /create {name} exited {}: {}",
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Err(e) => Err(format!("schtasks /create {name}: {e}")),
    }
}

fn register_task(name: &str, sid: &str, exe: &Path, args: &str, at_logon: bool, elevated: bool) -> Result<(), String> {
    let workdir = exe.parent().map(|p| p.display().to_string()).unwrap_or_default();
    let xml = task_xml(sid, &exe.display().to_string(), args, &workdir, at_logon, elevated);
    register_task_xml(name, &xml)
}

fn windir() -> PathBuf {
    std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn current_user_name() -> String {
    identity::interactive_user()
        .map(|u| u.name)
        .or_else(|| std::env::var("USERNAME").ok())
        .unwrap_or_default()
}

fn winlogon_read(name: &str) -> Option<String> {
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(WINLOGON_KEY, KEY_READ | KEY_WOW64_64KEY)
        .ok()
        .and_then(|k| k.get_value::<String, _>(name).ok())
}

fn clear_autologon(user: &str, local_account: bool) -> bool {
    let name = winlogon_read("DefaultUserName");
    if !should_clear_autologon(local_account, name.as_deref(), user) {
        return false;
    }
    if let Ok(k) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(WINLOGON_KEY, KEY_READ | KEY_WRITE | KEY_WOW64_64KEY) {
        let _ = k.set_value("AutoAdminLogon", &"0");
        let _ = k.delete_value("DefaultPassword");
        let _ = k.delete_value("AutoLogonCount");
        return true;
    }
    false
}

fn rearm_autologon_for_lab(user: &str) {
    if let Ok((k, _)) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey_with_flags(WINLOGON_KEY, KEY_READ | KEY_WRITE | KEY_WOW64_64KEY)
    {
        let _ = k.set_value("AutoAdminLogon", &"1");
        let _ = k.set_value("AutoLogonCount", &1u32);
        let _ = k.set_value("DefaultUserName", &short_user(user));
        if let Ok(pc) = std::env::var("COMPUTERNAME") {
            let _ = k.set_value("DefaultDomainName", &pc);
        }
    }
}

fn remove_panther() -> Vec<String> {
    let mut gone = Vec::new();
    for t in panther_targets(&windir()) {
        if t.is_dir() {
            if std::fs::remove_dir_all(&t).is_ok() {
                gone.push(t.display().to_string());
            }
        } else if t.is_file() && std::fs::remove_file(&t).is_ok() {
            gone.push(t.display().to_string());
        }
    }
    gone
}

fn decode_reg_string(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn is_xos_runonce_entry(name: &str, data: &str) -> bool {
    name.eq_ignore_ascii_case(config::RUNONCE_VALUE) || data.to_ascii_lowercase().contains(r"xos\isosetup\firstlogon.cmd")
}

fn list_xos_runonce_entries() -> Vec<String> {
    let key = format!(r"SOFTWARE\{}", config::RUNONCE_KEY);
    let Ok(k) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(&key, KEY_READ | KEY_WOW64_64KEY) else {
        return Vec::new();
    };
    k.enum_values()
        .flatten()
        .filter_map(|(name, val)| {
            let data = decode_reg_string(&val.bytes);
            is_xos_runonce_entry(&name, &data).then_some(name)
        })
        .collect()
}

fn clear_runonce_fallback() -> Vec<String> {
    let key = format!(r"SOFTWARE\{}", config::RUNONCE_KEY);
    let Ok(k) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(&key, KEY_READ | KEY_WRITE | KEY_WOW64_64KEY) else {
        return Vec::new();
    };
    let names = list_xos_runonce_entries();
    let mut cleared = Vec::new();
    for name in names {
        if k.delete_value(&name).is_ok() {
            cleared.push(name);
        }
    }
    cleared
}

fn cleanup(user: &str, local_account: bool) {
    let gone = remove_panther();
    flog(&format!("Cleanup: removed {} answer file item(s) {}", gone.len(), gone.join("; ")));
    if clear_autologon(user, local_account) {
        flog("Cleanup: cleared AutoAdminLogon and DefaultPassword set by the answer file");
    }
    let cleared_runonce = clear_runonce_fallback();
    if !cleared_runonce.is_empty() {
        flog(&format!("Cleanup: removed RunOnce entry/entries: {}", cleared_runonce.join(", ")));
    }
    if let Err(e) = tasksched::delete_task(RESUME_TASK) {
        flog(&format!("Cleanup: resume task could not be removed: {e:#}"));
    }
    if let Err(e) = tasksched::delete_task(config::FALLBACK_TASK) {
        flog(&format!("Cleanup: fallback task could not be removed: {e:#}"));
    }
}

#[derive(Clone)]
struct UiHandle(Option<slint::Weak<FirstBootWindow>>);

impl UiHandle {
    fn show(&self, step: &str, detail: &str, progress: Option<f32>) {
        let Some(w) = &self.0 else { return };
        let (step, detail) = (step.to_string(), detail.to_string());
        let _ = w.upgrade_in_event_loop(move |ui| {
            ui.set_step_text(step.into());
            ui.set_detail_text(detail.into());
            match progress {
                Some(p) => {
                    ui.set_indeterminate(false);
                    ui.set_progress(p);
                }
                None => ui.set_indeterminate(true),
            }
        });
    }

    fn headline(&self, title: &str, subtitle: &str) {
        let Some(w) = &self.0 else { return };
        let (title, subtitle) = (title.to_string(), subtitle.to_string());
        let _ = w.upgrade_in_event_loop(move |ui| {
            ui.set_title_text(title.into());
            ui.set_subtitle_text(subtitle.into());
        });
    }
}

struct Env {
    cfg: IsoSetupConfig,
    dir: PathBuf,
    exe: PathBuf,
    sid: String,
}

enum End {
    Result { result: RunResult, counts: Option<(u32, u32)>, dir: PathBuf },
    Interrupted,
    Failed(String),
}

fn run_facts(dir: &Path) -> Option<RunFacts> {
    if !dir.is_dir() {
        return None;
    }
    let h = RunHandle::open(dir.to_path_buf());
    let mut result = h.result();
    if result.is_none() {
        if let Some(s) = xos_playbook::state::read_state() {
            if Path::new(&s.run_dir) == dir {
                result = match s.result.as_str() {
                    "Playbook complete" => Some(RunResult::Complete),
                    "Completed with errors" => Some(RunResult::CompletedWithErrors),
                    _ => None,
                };
            }
        }
    }
    Some(RunFacts { result, running: result.is_none() && h.is_running() })
}

fn wait_for_servicing(ui: &UiHandle) {
    ui.show("Waiting for Windows to finish its first sign-in tasks", "", None);
    let started = Instant::now();
    let mut absent_since: Option<Instant> = Some(Instant::now());
    loop {
        let busy = !taskkill::find("TiWorker", None).is_empty();
        if busy {
            absent_since = None;
        } else if absent_since.is_none() {
            absent_since = Some(Instant::now());
        }
        let absent = absent_since.map(|t| t.elapsed()).unwrap_or_default();
        if idle_done(absent, started.elapsed()) {
            flog(&format!("Servicing wait ended after {} s (TiWorker busy: {busy})", started.elapsed().as_secs()));
            return;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn install_toolkit(env: &Env, ui: &UiHandle) -> Option<String> {
    let setup = env.dir.join(config::TOOLKIT_SETUP_EXE);
    if !env.cfg.toolkit_setup || !setup.is_file() {
        flog("Toolkit installer not present; skipped");
        return None;
    }
    let installed = toolkit_setup::file_version(&toolkit_setup::installed_toolkit_exe());
    let bundled = toolkit_setup::file_version(&setup);
    if let (Some(i), Some(b)) = (installed, bundled) {
        if i >= b {
            flog("The installed XOS Toolkit is not older than the bundled installer; skipped");
            return None;
        }
    }
    ui.show("Installing XOS", "", None);
    let mut child = match std::process::Command::new(&setup)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/TASKS=desktopicon,startmenuicon"])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return Some(format!("The XOS installer could not start: {e}")),
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                flog(&format!("Toolkit installer exited {}", status.code().unwrap_or(-1)));
                return if status.success() {
                    None
                } else {
                    Some(format!("The XOS installer exited with code {}", status.code().unwrap_or(-1)))
                };
            }
            Ok(None) => {}
            Err(e) => return Some(format!("The XOS installer could not be waited for: {e}")),
        }
        if started.elapsed() > Duration::from_secs(15 * 60) {
            let _ = child.kill();
            return Some("The XOS installer did not finish in 15 minutes".to_string());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn should_align_toolkit(installed: Option<[u16; 4]>, own: Option<[u16; 4]>, same_bytes: bool) -> bool {
    matches!((installed, own), (Some(i), Some(o)) if xos_core::build_id::same_release(i, o)) && !same_bytes
}

fn align_installed_toolkit(env: &Env) {
    let installed = toolkit_setup::installed_toolkit_exe();
    let payload_copy = env.dir.join(config::TOOLKIT_EXE);
    let own = if payload_copy.is_file() { payload_copy } else { env.exe.clone() };
    if !installed.is_file() || !own.is_file() {
        return;
    }
    let installed_version = toolkit_setup::file_version(&installed);
    let own_version = toolkit_setup::file_version(&own);
    let same_bytes = match (std::fs::read(&installed), std::fs::read(&own)) {
        (Ok(a), Ok(b)) => a == b,
        _ => {
            flog("The installed XOS Toolkit could not be compared with the Toolkit that built this ISO; left as installed");
            return;
        }
    };
    if !should_align_toolkit(installed_version, own_version, same_bytes) {
        if !same_bytes {
            flog(&format!(
                "The installed XOS Toolkit ({}) belongs to another release than the Toolkit that built this ISO ({}); left as installed",
                installed_version.map(xos_core::build_id::dotted).unwrap_or_else(|| "unknown".into()),
                own_version.map(xos_core::build_id::dotted).unwrap_or_else(|| "unknown".into())
            ));
        }
        return;
    }
    let staged = installed.with_extension("exe.iso-new");
    let result = std::fs::copy(&own, &staged).and_then(|_| std::fs::rename(&staged, &installed));
    match result {
        Ok(()) => flog(&format!(
            "The installed XOS Toolkit ({}) is the same release as the Toolkit that built this ISO ({}) but another build; replaced it with the builder's copy",
            installed_version.map(xos_core::build_id::dotted).unwrap_or_else(|| "unknown".into()),
            own_version.map(xos_core::build_id::dotted).unwrap_or_else(|| "unknown".into())
        )),
        Err(e) => {
            let _ = std::fs::remove_file(&staged);
            flog(&format!("The installed XOS Toolkit could not be replaced with the builder's copy: {e}"));
        }
    }
}

fn source_for(env: &Env) -> PayloadSource {
    if env.cfg.uses_embedded_playbook() {
        PayloadSource::Embedded
    } else {
        PayloadSource::Apbx(env.dir.join(config::APBX_FILE))
    }
}

fn start_engine(env: &Env, ui: &UiHandle) -> Result<PathBuf, String> {
    ui.show("Starting XOS setup", "", None);
    let source = source_for(env);
    let loaded = playbook_cli::load_source(&source).map_err(|e| format!("The playbook could not be loaded: {e:#}"))?;
    let known = loaded.conf.all_option_names();
    let unknown: Vec<&String> = env.cfg.options.iter().filter(|o| !known.contains(&o.as_str())).collect();
    if !unknown.is_empty() {
        return Err(format!(
            "The ISO asks for options this playbook does not have: {}",
            unknown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
        ));
    }
    let mut problems = Vec::new();
    for attempt in 0..4 {
        problems = preflight_failures(&host::preflight(&loaded.conf));
        if problems.is_empty() {
            break;
        }
        flog(&format!("Preflight attempt {}: {}", attempt + 1, problems.join(" | ")));
        std::thread::sleep(Duration::from_secs(15));
    }
    if !problems.is_empty() {
        return Err(format!("The XOS engine refused to start: {}", problems.join(" ")));
    }
    let req = ApplyRequest {
        source,
        options: env.cfg.options.clone(),
        reboot: true,
        skip_security_gate: true,
        mode: host::ApplyMode::Full,
    };
    host::start(&req).map(|h| h.run_dir).map_err(|e| format!("The XOS engine could not start: {e:#}"))
}

fn monitor(ui: &UiHandle, dir: &Path) -> End {
    let mut handle = RunHandle::open(dir.to_path_buf());
    let mut silent = 0u32;
    let mut status = "Applying XOS".to_string();
    loop {
        let events = handle.poll();
        let any = !events.is_empty();
        for e in events {
            let frac = progress_fraction(e.done_weight, e.total_weight);
            match e.kind {
                EventKind::Finished => {
                    if let Some(result) = e.result {
                        return End::Result { result, counts: Some((e.errors, e.warnings)), dir: dir.to_path_buf() };
                    }
                }
                EventKind::Status => {
                    status = e.text.clone();
                    ui.show(&status, &format!("Step {} of {}", e.step, e.steps), Some(frac));
                }
                EventKind::Step | EventKind::Started => {
                    let text: String = e.text.chars().take(110).collect();
                    ui.show(&status, &format!("Step {} of {}: {}", e.step, e.steps, text), Some(frac));
                }
                EventKind::Warning | EventKind::Error => {}
            }
        }
        if !any && !handle.is_running() {
            silent += 1;
            if silent > SILENT_POLLS {
                return End::Interrupted;
            }
        } else {
            silent = 0;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn log_dir_of(dir: &Path) -> String {
    std::fs::read_to_string(dir.join(runner::LOG_DIR_FILE)).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn report_exe(env: &Env) -> PathBuf {
    let installed = toolkit_setup::installed_toolkit_exe();
    if installed.is_file() {
        installed
    } else {
        let copy = env.dir.join(config::FIRSTBOOT_EXE);
        if copy.is_file() {
            copy
        } else {
            env.exe.clone()
        }
    }
}

fn launch_report(env: &Env) {
    let exe = report_exe(env);
    let cwd = exe.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32"));
    let spawn = |flags: u32| {
        std::process::Command::new(&exe).args(["--page", "setup"]).current_dir(&cwd).creation_flags(flags).spawn()
    };
    let first = spawn(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
    match first.or_else(|_| spawn(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)) {
        Ok(c) => flog(&format!("Started {} --page setup (pid {})", exe.display(), c.id())),
        Err(e) => flog(&format!("Could not start {}: {e}", exe.display())),
    }
}

fn finalize(env: &Env, ui: &UiHandle, state: IsoState, message: &str, dir: Option<&Path>) -> i32 {
    flog(&format!("Ending: {} ({message})", state.as_str()));
    if let Some(d) = dir {
        let log_dir = log_dir_of(d);
        if !log_dir.is_empty() {
            write_log_dir(&log_dir);
        }
    }
    write_state(state, message);
    let user = current_user_name();
    cleanup(&user, env.cfg.local_account);
    let collect = cfg!(debug_assertions) && env.cfg.lab_collect;
    match state {
        IsoState::Complete | IsoState::CompletedWithErrors => {
            if state == IsoState::CompletedWithErrors {
                let toolkit = report_exe(env);
                let args = format!(
                    "/c schtasks.exe /delete /tn {REPORT_TASK} /f & start \"\" \"{}\" --page setup",
                    toolkit.display()
                );
                let cmd = windir().join("System32").join("cmd.exe");
                if let Err(e) = register_task(REPORT_TASK, &env.sid, &cmd, &args, true, true) {
                    flog(&format!("Report task failed: {e}"));
                }
            }
            if collect {
                let exe = env.dir.join(config::FIRSTBOOT_EXE);
                let exe = if exe.is_file() { exe } else { env.exe.clone() };
                match register_task(LAB_TASK, &env.sid, &exe, "--iso-test-collect", true, true) {
                    Ok(()) => rearm_autologon_for_lab(&user),
                    Err(e) => flog(&format!("Test collection task failed: {e}")),
                }
            }
            ui.headline("XOS is ready", "Windows is restarting.");
            ui.show("Restarting Windows", "", Some(1.0));
            let started = Instant::now();
            while started.elapsed() < RESTART_WAIT {
                std::thread::sleep(Duration::from_secs(1));
            }
            flog("The restart did not arrive within 3 minutes; leaving the setup screen");
            crate::isodesktop::leave();
        }
        IsoState::Failed => {
            ui.headline("XOS setup did not finish", "Opening the report.");
            ui.show(message, "", Some(1.0));
            crate::isodesktop::leave();
            launch_report(env);
            std::thread::sleep(Duration::from_secs(2));
        }
        IsoState::Running => {}
    }
    0
}

fn flow(env: &Env, ui: &UiHandle) -> i32 {
    let mut prelude_done = false;
    let mut toolkit_note: Option<String> = None;
    loop {
        let saved = read_saved();
        let facts = saved.run_dir.as_deref().and_then(run_facts);
        let decision = decide(saved.state, saved.attempts, saved.launches, facts);
        flog(&format!("Decision: {decision:?} (attempts {}, launches {})", saved.attempts, saved.launches));
        let end = match decision {
            Decision::CleanupOnly => {
                cleanup(&current_user_name(), env.cfg.local_account);
                return 0;
            }
            Decision::GiveUp(m) => End::Failed(m),
            Decision::Finish(result) => {
                let dir = saved.run_dir.clone().unwrap_or_default();
                let counts = RunHandle::open(dir.clone()).finished().map(|e| (e.errors, e.warnings));
                End::Result { result, counts, dir }
            }
            Decision::Attach => monitor(ui, saved.run_dir.as_deref().unwrap_or(Path::new(""))),
            Decision::Start => {
                if !prelude_done {
                    driver_block_first_logon(env.cfg.driver_updates_blocked);
                    deep_first_logon(&env.cfg.removed_deep);
                    wait_for_servicing(ui);
                    toolkit_note = install_toolkit(env, ui);
                    if let Some(n) = &toolkit_note {
                        flog(n);
                    }
                    align_installed_toolkit(env);
                    prelude_done = true;
                }
                match start_engine(env, ui) {
                    Ok(dir) => {
                        write_run(&dir, saved.attempts + 1);
                        flog(&format!("Engine started, run folder {}", dir.display()));
                        monitor(ui, &dir)
                    }
                    Err(m) => End::Failed(m),
                }
            }
        };
        match end {
            End::Interrupted => {
                flog("The runner stopped without a result");
                continue;
            }
            End::Failed(m) => return finalize(env, ui, IsoState::Failed, &m, saved.run_dir.as_deref()),
            End::Result { result, counts, dir } => {
                let state = IsoState::from_result(result);
                let mut message = match state {
                    IsoState::Complete => String::new(),
                    IsoState::CompletedWithErrors => completed_with_errors_message(counts),
                    _ => format!("The XOS run ended: {}.", result.label()),
                };
                if let Some(n) = &toolkit_note {
                    if !message.is_empty() {
                        message.push(' ');
                    }
                    message.push_str(n);
                }
                return finalize(env, ui, state, &message, Some(&dir));
            }
        }
    }
}

fn completed_with_errors_message(counts: Option<(u32, u32)>) -> String {
    match counts {
        Some((errors, warnings)) => {
            format!("XOS finished with {errors} error(s) and {warnings} warning(s). Check the log for the failed steps.")
        }
        None => "XOS finished with errors. Check the log for the failed steps.".to_string(),
    }
}

fn relaunch_as_copy(dir: &Path, cfg_path: &Path, exe: &Path) -> Option<i32> {
    let target = dir.join(config::FIRSTBOOT_EXE);
    if let Err(e) = std::fs::copy(exe, &target) {
        if !target.is_file() {
            flog(&format!("Self-copy to {} failed: {e}", target.display()));
            return None;
        }
    }
    match std::process::Command::new(&target).arg("--iso-firstboot").arg(cfg_path).current_dir(dir).spawn() {
        Ok(mut c) => Some(c.wait().ok().and_then(|s| s.code()).unwrap_or(1)),
        Err(e) => {
            flog(&format!("Could not start {}: {e}", target.display()));
            None
        }
    }
}

fn is_isosetup_name(exe: &Path) -> bool {
    exe.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case(config::FIRSTBOOT_EXE)).unwrap_or(false)
}

fn prepare_slint() {
    if std::env::var_os("SLINT_BACKEND").is_none() {
        std::env::set_var("SLINT_BACKEND", "winit-software");
    }
}

fn run_with_window<F>(kiosk: bool, own_desktop: bool, work: F) -> i32
where
    F: FnOnce(UiHandle) -> i32 + Send + 'static,
{
    prepare_slint();
    let _desktop = crate::isodesktop::Guard;
    if own_desktop {
        crate::isodesktop::enter();
    }
    let window = match FirstBootWindow::new() {
        Ok(w) => w,
        Err(e) => {
            flog(&format!("The setup window could not be created: {e}"));
            crate::isodesktop::leave();
            return work(UiHandle(None));
        }
    };
    window.set_kiosk(kiosk);
    window.window().on_close_requested(|| slint::CloseRequestResponse::KeepWindowShown);
    let handle = UiHandle(Some(window.as_weak()));
    let code = Arc::new(AtomicI32::new(UNSET_CODE));
    let worker_code = code.clone();
    let worker = std::thread::spawn(move || {
        let done = WorkerDone(worker_code);
        let c = work(handle);
        done.0.store(c, Ordering::SeqCst);
    });
    if let Err(e) = window.run() {
        flog(&format!("The setup window failed: {e}"));
        crate::isodesktop::leave();
        let _ = worker.join();
    }
    match code.load(Ordering::SeqCst) {
        UNSET_CODE => 1,
        c => c,
    }
}

const UNSET_CODE: i32 = i32::MIN;

struct WorkerDone(Arc<AtomicI32>);

impl Drop for WorkerDone {
    fn drop(&mut self) {
        let _ = self.0.compare_exchange(UNSET_CODE, 1, Ordering::SeqCst, Ordering::SeqCst);
        crate::isodesktop::leave();
        let _ = slint::invoke_from_event_loop(|| {
            let _ = slint::quit_event_loop();
        });
    }
}

fn firstboot_main(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        return 4;
    };
    let cfg_path = std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path));
    let dir = cfg_path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let _ = LOG_FILE.set(dir.join("XOS-IsoSetup.log"));
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(_) => return 2,
    };
    if !is_isosetup_name(&exe) {
        if let Some(code) = relaunch_as_copy(&dir, &cfg_path, &exe) {
            return code;
        }
    }
    xos_core::log::disable_retention();
    xos_core::log::init(&xos_core::build_id::full_version());
    let cfg = match IsoSetupConfig::load(&cfg_path) {
        Ok(c) => c,
        Err(e) => {
            flog(&format!("{} could not be read: {e:#}", cfg_path.display()));
            return 2;
        }
    };
    let mutex = unsafe { CreateMutexW(None, false, w!("Global\\XOS_IsoSetup_Mutex")) };
    if let Ok(h) = mutex {
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            flog("Another first-boot instance is running; exiting");
            return 0;
        }
        let _keep_open = h;
    }
    let cleared_runonce = clear_runonce_fallback();
    if !cleared_runonce.is_empty() {
        flog(&format!("Cleared RunOnce entry/entries on first-boot start: {}", cleared_runonce.join(", ")));
    }
    let launches = bump_launches();
    let saved = read_saved();
    flog(&format!(
        "XOS ISO first boot {} (toolkit {}, playbook {} {}), state {:?}, attempts {}, launches {launches}",
        xos_core::VERSION,
        cfg.toolkit_version,
        cfg.playbook,
        cfg.playbook_version,
        saved.state,
        saved.attempts
    ));
    let user = identity::interactive_user();
    let sid = user.as_ref().map(|u| u.sid.clone()).or_else(identity::current_process_user_sid).unwrap_or_default();
    if saved.state.map(|s| s.is_terminal()).unwrap_or(false) {
        cleanup(&current_user_name(), cfg.local_account);
        return 0;
    }
    if saved.state.is_none() {
        write_state(IsoState::Running, "");
    }
    if !sid.is_empty() {
        let args = format!("--iso-firstboot \"{}\"", cfg_path.display());
        match register_task(RESUME_TASK, &sid, &exe, &args, true, true) {
            Ok(()) => flog("Registered the resume logon task"),
            Err(e) => flog(&format!("The resume task could not be registered: {e}")),
        }
    }
    let env = Env { cfg, dir, exe, sid };
    run_with_window(true, true, move |ui| {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| flow(&env, &ui)));
        match result {
            Ok(c) => c,
            Err(_) => {
                flog("The first-boot flow panicked");
                finalize(&env, &ui, IsoState::Failed, "The first-boot setup stopped unexpectedly.", None)
            }
        }
    })
}

fn preview_main() -> i32 {
    run_with_window(false, std::env::var_os("XOS_PREVIEW_OWN_DESKTOP").is_some(), |ui| {
        for i in 0..=10u32 {
            ui.show(
                if i < 3 { "Waiting for Windows to finish its first sign-in tasks" } else { "Applying XOS" },
                &format!("Step {} of 10 (preview)", i),
                if i < 3 { None } else { Some(i as f32 / 10.0) },
            );
            std::thread::sleep(Duration::from_millis(500));
        }
        0
    })
}

fn copy_tree(src: &Path, dst: &Path) {
    let _ = std::fs::create_dir_all(dst);
    let Ok(rd) = std::fs::read_dir(src) else { return };
    for e in rd.flatten() {
        let to = dst.join(e.file_name());
        if e.path().is_dir() {
            copy_tree(&e.path(), &to);
        } else {
            let _ = std::fs::copy(e.path(), to);
        }
    }
}

fn powershell_to_file(command: &str, out: &Path) {
    let line = format!("{command} | Out-File -LiteralPath '{}' -Encoding utf8", out.display());
    let _ = hidden("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &line])
        .output();
}

fn lab_component_state(payload: &Path, out: &Path) {
    let dism = |args: &[&str]| -> String {
        hidden("dism.exe")
            .args(["/English", "/Online"])
            .args(args)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    let caps_text = dism(&["/Get-Capabilities", "/Format:Table"]);
    let feats_text = dism(&["/Get-Features", "/Format:Table"]);
    let _ = std::fs::write(out.join("capabilities.txt"), &caps_text);
    let _ = std::fs::write(out.join("features.txt"), &feats_text);
    let ids = IsoSetupConfig::load(&payload.join(config::CONFIG_FILE)).map(|c| c.removed_components).unwrap_or_default();
    let caps = xos_isobuild::dism::parse_state_table(&caps_text);
    let feats = xos_isobuild::dism::parse_state_table(&feats_text);
    let mut lines = vec![format!("listed capabilities={} features={}", caps.len(), feats.len())];
    for id in &ids {
        match xos_isobuild::components::find(id) {
            Some(c) => {
                let left = xos_isobuild::components::targets(c, &caps, &feats);
                if left.is_empty() {
                    lines.push(format!("GONE {id}"));
                } else {
                    lines.push(format!("PRESENT {id} {left:?}"));
                }
            }
            None => lines.push(format!("UNKNOWN {id}")),
        }
    }
    let _ = std::fs::write(out.join("components-state.txt"), lines.join("\r\n"));
}

fn driver_block_first_logon(blocked_in_image: bool) {
    if !blocked_in_image {
        return;
    }
    let missing = xos_isobuild::wudrivers::missing(|key, name| xos_sys::reg_get_dword(&format!("HKLM\\{key}"), name).map(|v| v as u32));
    if missing.is_empty() {
        flog(&format!(
            "Windows Update drivers: all {} values from the ISO are in place before XOS runs",
            xos_isobuild::wudrivers::VALUES.len()
        ));
    } else {
        flog(&format!("Windows Update drivers: {} values from the ISO are missing or changed: {}", missing.len(), missing.join(", ")));
    }
}

fn deep_first_logon(ids: &[String]) {
    if !ids.iter().any(|i| i.eq_ignore_ascii_case(xos_isobuild::deep::RECOVERY_ID)) {
        return;
    }
    match hidden("reagentc.exe").arg("/disable").output() {
        Ok(o) => flog(&format!("reagentc /disable: exit {}", o.status.code().unwrap_or(-1))),
        Err(e) => flog(&format!("reagentc /disable could not start: {e}")),
    }
    xos_playbook::identity::enable_privileges(&["SeBackupPrivilege", "SeRestorePrivilege", "SeTakeOwnershipPrivilege"]);
    for rel in xos_isobuild::deep::first_logon_paths(xos_isobuild::deep::RECOVERY_ID) {
        let path = windir().parent().unwrap_or(Path::new("C:\\")).join(rel);
        if std::fs::symlink_metadata(&path).is_err() {
            flog(&format!("Recovery Environment: {} is already gone", path.display()));
            continue;
        }
        match xos_isobuild::deep::force::delete_tree(&path) {
            Ok(_) => flog(&format!("Recovery Environment: deleted {}", path.display())),
            Err(e) => flog(&format!("Recovery Environment: {} could not be deleted: {e}", path.display())),
        }
    }
}

fn lab_deep_state(payload: &Path, out: &Path) {
    let ids = IsoSetupConfig::load(&payload.join(config::CONFIG_FILE)).map(|c| c.removed_deep).unwrap_or_default();
    if ids.is_empty() {
        return;
    }
    let text = hidden("dism.exe")
        .args(["/English", "/Online", "/Get-Packages", "/Format:Table"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let _ = std::fs::write(out.join("packages.txt"), &text);
    let cbs = format!("HKLM\\SOFTWARE\\{}", xos_isobuild::deep::CBS_PACKAGES);
    let packages: Vec<xos_isobuild::dism::NamedState> = xos_sys::reg_enum_sub_keys(&cbs)
        .into_iter()
        .map(|name| {
            let state = xos_sys::reg_get_dword(&format!("{cbs}\\{name}"), "CurrentState").unwrap_or(0) as u32;
            xos_isobuild::dism::NamedState { name, state: xos_isobuild::deep::cbs_state_name(state).to_string() }
        })
        .collect();
    let root = Path::new("C:\\");
    let system_apps = std::fs::read_dir(root.join("Windows").join("SystemApps"))
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_ascii_lowercase()).collect::<Vec<_>>())
        .unwrap_or_default();
    let mut lines = vec![format!("listed packages={}", packages.len())];
    for id in &ids {
        let Some(c) = xos_isobuild::deep::find(id) else {
            lines.push(format!("UNKNOWN {id}"));
            continue;
        };
        let mut left: Vec<String> = xos_isobuild::deep::package_targets(c, &packages);
        left.extend(
            c.paths
                .iter()
                .chain(xos_isobuild::deep::first_logon_paths(c.id))
                .filter(|p| std::fs::symlink_metadata(root.join(p)).is_ok())
                .map(|p| format!("file {p}")),
        );
        if c.id == xos_isobuild::deep::RECOVERY_ID {
            let re = hidden("reagentc.exe").arg("/info").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
            if re.lines().any(|l| l.contains("Windows RE status") && l.to_ascii_lowercase().contains("enabled")) {
                left.push("WinRE enabled".to_string());
            }
        }
        left.extend(
            c.services
                .iter()
                .filter(|s| xos_sys::reg_value_exists(&format!("HKLM\\SYSTEM\\CurrentControlSet\\Services\\{s}"), "ImagePath"))
                .map(|s| format!("service {s}")),
        );
        left.extend(
            c.inbox_apps
                .iter()
                .filter(|a| system_apps.iter().any(|n| n.starts_with(&format!("{}_", a.to_ascii_lowercase()))))
                .map(|a| format!("system app {a}")),
        );
        if left.is_empty() {
            lines.push(format!("GONE {id}"));
        } else {
            lines.push(format!("PRESENT {id} {left:?}"));
        }
    }
    let _ = std::fs::write(out.join("deep-state.txt"), lines.join("\r\n"));
}

fn lab_machine_state(out: &Path) {
    let tz = hidden("tzutil.exe")
        .arg("/g")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let nt = "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
    let lines = [
        format!("computer_name={}", std::env::var("COMPUTERNAME").unwrap_or_default()),
        format!("time_zone={tz}"),
        format!("owner={}", xos_sys::reg_get_string(nt, "RegisteredOwner").unwrap_or_default()),
        format!("organization={}", xos_sys::reg_get_string(nt, "RegisteredOrganization").unwrap_or_default()),
    ];
    let _ = std::fs::write(out.join("machine-state.txt"), lines.join("\r\n"));
}

fn lab_size_state(out: &Path) {
    let text = hidden("fsutil.exe")
        .args(["volume", "diskfree", "C:"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let _ = std::fs::write(out.join("size-state.txt"), text);
}

fn lab_collect_main() -> i32 {
    let out = PathBuf::from(LAB_OUT);
    let _ = std::fs::create_dir_all(&out);
    let payload = config::installed_payload_dir();
    let _ = LOG_FILE.set(payload.join("XOS-IsoSetup.log"));
    let k = state_key_read();
    let get = |n: &str| k.as_ref().and_then(|k| k.get_value::<String, _>(n).ok()).unwrap_or_default();
    let run_dir = get("RunDir");
    let log_dir = {
        let from_run = if run_dir.is_empty() { String::new() } else { log_dir_of(Path::new(&run_dir)) };
        if from_run.is_empty() {
            get("LogDir")
        } else {
            from_run
        }
    };
    let toolkit = toolkit_setup::installed_toolkit_exe();
    let version = toolkit_setup::file_version(&toolkit).map(|v| format!("{}.{}.{}.{}", v[0], v[1], v[2], v[3]));
    let manufacturer = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(xos_playbook::state::OEM_KEY, KEY_READ | KEY_WOW64_64KEY)
        .ok()
        .and_then(|k| k.get_value::<String, _>("Manufacturer").ok())
        .unwrap_or_default();
    let panther: Vec<String> = panther_targets(&windir())
        .into_iter()
        .filter(|p| p.exists())
        .map(|p| p.display().to_string())
        .collect();
    let session = identity::interactive_user();
    let json = serde_json::json!({
        "state": get("State"),
        "attempts": k.as_ref().and_then(|k| k.get_value::<u32, _>("Attempts").ok()),
        "launches": k.as_ref().and_then(|k| k.get_value::<u32, _>("Launches").ok()),
        "run_dir": run_dir,
        "log_dir": get("LogDir"),
        "message": get("Message"),
        "toolkit_installed": toolkit.is_file(),
        "toolkit_version": version,
        "oem_manufacturer": manufacturer,
        "panther_unattend_exists": !panther.is_empty(),
        "panther_unattend_files": panther,
        "engine_log_dir": log_dir,
        "current_user": std::env::var("USERNAME").unwrap_or_default(),
        "session_id": session.as_ref().map(|s| s.session_id),
        "timestamp": chrono::Utc::now().to_rfc3339(),
        "desktop_session": session.as_ref().map(|s| s.session_id != 0).unwrap_or(false),
        "winlogon_default_password_present": RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(WINLOGON_KEY, KEY_READ | KEY_WOW64_64KEY)
            .map(|k| k.get_raw_value("DefaultPassword").is_ok())
            .unwrap_or(false),
        "winlogon_auto_admin_logon": winlogon_read("AutoAdminLogon"),
        "winlogon_default_user": winlogon_read("DefaultUserName"),
        "windefend_start": RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(r"SYSTEM\CurrentControlSet\Services\WinDefend", KEY_READ | KEY_WOW64_64KEY)
            .ok()
            .and_then(|k| k.get_value::<u32, _>("Start").ok()),
        "toolkit_sha256": file_sha256(&toolkit),
        "payload_toolkit_sha256": file_sha256(&payload.join(config::TOOLKIT_EXE)),
        "defender_service_keys": defender_service_names(),
        "runonce_xos_entries": list_xos_runonce_entries()
            .iter()
            .filter(|n| {
                RegKey::predef(HKEY_LOCAL_MACHINE)
                    .open_subkey_with_flags(format!(r"SYSTEM\CurrentControlSet\Services\{n}"), KEY_READ | KEY_WOW64_64KEY)
                    .is_ok()
            })
            .collect::<Vec<_>>(),
        "msmpeng_running": std::process::Command::new("tasklist.exe")
            .args(["/fi", "imagename eq MsMpEng.exe", "/nh"])
            .creation_flags(0x0800_0000)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_ascii_lowercase().contains("msmpeng.exe"))
            .ok(),
    });
    let _ = std::fs::write(out.join("iso-state.json"), serde_json::to_string_pretty(&json).unwrap_or_default());
    if !log_dir.is_empty() {
        copy_tree(Path::new(&log_dir), &out.join("EngineLog"));
    }
    if !run_dir.is_empty() {
        let _ = std::fs::copy(Path::new(&run_dir).join(runner::PROGRESS), out.join("progress.jsonl"));
    }
    let _ = std::fs::copy(payload.join("XOS-IsoSetup.log"), out.join("XOS-IsoSetup.log"));
    lab_component_state(&payload, &out);
    lab_deep_state(&payload, &out);
    lab_machine_state(&out);
    lab_size_state(&out);
    powershell_to_file("Get-AppxProvisionedPackage -Online | ForEach-Object { $_.DisplayName } | Sort-Object", &out.join("appx-provisioned.txt"));
    powershell_to_file("Get-AppxPackage -AllUsers | ForEach-Object { $_.Name } | Sort-Object -Unique", &out.join("appx-allusers.txt"));
    powershell_to_file("pnputil.exe /enum-drivers 2>&1", &out.join("pnputil-drivers.txt"));
    powershell_to_file("dism.exe /Online /Get-Packages /Format:Table 2>&1", &out.join("dism-packages.txt"));
    powershell_to_file(
        r"& { fsutil behavior query disable8dot3 2>&1; fsutil 8dot3name query C: 2>&1; reg save HKCU\Environment C:\xos-t.hiv /y 2>&1; 'save exit ' + $LASTEXITCODE; reg load HKLM\XTEST C:\xos-t.hiv 2>&1; 'load exit ' + $LASTEXITCODE; reg unload HKLM\XTEST 2>&1; 'unload exit ' + $LASTEXITCODE; Remove-Item C:\xos-t.hiv -Force -ErrorAction SilentlyContinue }",
        &out.join("reg-load-probe.txt"),
    );
    powershell_to_file(
        r"& { foreach ($k in 'Policies\Microsoft\Windows\WindowsUpdate', 'Policies\Microsoft\Windows\DriverSearching', 'Policies\Microsoft\Windows\Device Metadata', 'Microsoft\Windows\CurrentVersion\Device Metadata', 'Policies\Microsoft\Windows\System', 'Microsoft\Windows\CurrentVersion\DriverSearching') { try { $r = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey('SOFTWARE\' + $k); if ($r) { $k + ' | ' + $r.GetAccessControl().GetSecurityDescriptorSddlForm('Access') } else { $k + ' | absent' } } catch { $k + ' | error ' + $_.Exception.Message } } }",
        &out.join("wu-driver-keys-acl.txt"),
    );
    let _ = clear_autologon(&current_user_name(), true);
    let _ = tasksched::delete_task(LAB_TASK);
    let _ = hidden("shutdown.exe").args(["/s", "/t", "5", "/c", "XOS ISO test collection finished"]).spawn();
    0
}

fn setup_complete_main(args: &[String]) -> i32 {
    let cfg_path = args
        .first()
        .map(PathBuf::from)
        .unwrap_or_else(|| config::installed_payload_dir().join(config::CONFIG_FILE));
    let dir = cfg_path.parent().map(|p| p.to_path_buf()).unwrap_or_else(config::installed_payload_dir);
    let _ = LOG_FILE.set(dir.join("XOS-IsoSetup.log"));
    let wd = windir();
    if unattend_has_xos(&wd) {
        flog("SetupComplete: Panther unattend.xml contains XOS FirstLogon.cmd; fallback task not needed (RunOnce kept armed)");
        return 0;
    }
    flog("SetupComplete: Panther unattend.xml is missing or lacks XOS FirstLogon.cmd; registering fallback logon task");
    let cmd = wd.join("System32").join("cmd.exe");
    let firstlogon = dir.join(config::FIRSTLOGON_CMD);
    let task_args = format!("/c \"{}\"", firstlogon.display());
    let workdir = dir.display().to_string();
    let xml = fallback_task_xml(&cmd.display().to_string(), &task_args, &workdir);
    match register_task_xml(config::FALLBACK_TASK, &xml) {
        Ok(()) => {
            flog(&format!("SetupComplete: registered fallback task {}", config::FALLBACK_TASK));
            let cleared_runonce = clear_runonce_fallback();
            if !cleared_runonce.is_empty() {
                flog(&format!("SetupComplete: cleared RunOnce entry/entries (scheduled task armed): {}", cleared_runonce.join(", ")));
            }
        }
        Err(e) => flog(&format!("SetupComplete: fallback task registration failed: {e}")),
    }
    0
}

pub fn try_run(argv: &[String]) -> Option<i32> {
    let mode = argv.get(1)?.to_ascii_lowercase();
    let rest = &argv[2..];
    match mode.as_str() {
        "--iso-firstboot" => Some(firstboot_main(rest)),
        "--iso-setup-complete" => Some(setup_complete_main(rest)),
        "--iso-desktop-guard" => Some(crate::isodesktop::guard_main(rest)),
        "--iso-test-collect" => Some(if cfg!(debug_assertions) { lab_collect_main() } else { 4 }),
        "--iso-firstboot-preview" if cfg!(debug_assertions) => Some(preview_main()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xos_playbook::host::Check;

    fn facts(result: Option<RunResult>, running: bool) -> Option<RunFacts> {
        Some(RunFacts { result, running })
    }

    #[test]
    fn resumed_run_reports_its_own_counts() {
        assert!(completed_with_errors_message(Some((3, 2))).contains("3 error(s) and 2 warning(s)"));
        let unknown = completed_with_errors_message(None);
        assert!(!unknown.contains('0'), "{unknown}");
        let dir = std::env::temp_dir().join(format!("xos-fb-counts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ev = |kind: &str, errors: u32, result: &str| {
            format!(
                "{{\"kind\":\"{kind}\",\"text\":\"\",\"step\":1,\"steps\":1,\"done_weight\":1,\"total_weight\":1,\"warnings\":1,\"errors\":{errors},\"result\":{result}}}\n"
            )
        };
        let text = ev("Step", 0, "null") + &ev("Finished", 4, "\"CompletedWithErrors\"");
        std::fs::write(dir.join(xos_playbook::runner::PROGRESS), text).unwrap();
        let fin = RunHandle::open(dir.clone()).finished().expect("Finished event");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((fin.errors, fin.warnings), (4, 1));
        assert_eq!(fin.result, Some(RunResult::CompletedWithErrors));
    }

    #[test]
    fn state_names_round_trip() {
        for s in [IsoState::Running, IsoState::Complete, IsoState::CompletedWithErrors, IsoState::Failed] {
            assert_eq!(IsoState::parse(s.as_str()), Some(s));
        }
        assert_eq!(IsoState::parse("bogus"), None);
        assert_eq!(IsoState::from_result(RunResult::Cancelled), IsoState::Failed);
        assert_eq!(IsoState::from_result(RunResult::CompletedWithErrors), IsoState::CompletedWithErrors);
    }

    #[test]
    fn resume_decisions() {
        assert_eq!(decide(Some(IsoState::Complete), 1, 1, None), Decision::CleanupOnly);
        assert_eq!(decide(Some(IsoState::Failed), 2, 3, facts(None, false)), Decision::CleanupOnly);
        assert_eq!(decide(None, 0, 1, None), Decision::Start);
        assert_eq!(decide(Some(IsoState::Running), 0, 2, None), Decision::Start);
        assert_eq!(decide(Some(IsoState::Running), 1, 2, facts(None, true)), Decision::Attach);
        assert_eq!(
            decide(Some(IsoState::Running), 1, 2, facts(Some(RunResult::Complete), false)),
            Decision::Finish(RunResult::Complete)
        );
        assert_eq!(
            decide(Some(IsoState::Running), 1, 2, facts(Some(RunResult::Failed), false)),
            Decision::Finish(RunResult::Failed)
        );
        assert_eq!(decide(Some(IsoState::Running), 1, 2, facts(None, false)), Decision::Start);
        assert!(matches!(decide(Some(IsoState::Running), 2, 3, facts(None, false)), Decision::GiveUp(_)));
        assert!(matches!(decide(Some(IsoState::Running), 2, 3, None), Decision::GiveUp(_)));
        assert!(matches!(decide(Some(IsoState::Running), 0, 7, None), Decision::GiveUp(_)));
        assert_eq!(decide(Some(IsoState::Running), 2, 3, facts(Some(RunResult::Complete), false)), Decision::Finish(RunResult::Complete));
    }

    #[test]
    fn idle_rule() {
        assert!(!idle_done(Duration::from_secs(59), Duration::from_secs(100)));
        assert!(idle_done(Duration::from_secs(60), Duration::from_secs(100)));
        assert!(idle_done(Duration::ZERO, Duration::from_secs(15 * 60)));
        assert!(!idle_done(Duration::ZERO, Duration::from_secs(15 * 60 - 1)));
    }

    #[test]
    fn installed_toolkit_alignment() {
        let v = Some([1, 0, 3, 0]);
        assert!(should_align_toolkit(v, v, false));
        assert!(!should_align_toolkit(v, v, true));
        assert!(!should_align_toolkit(Some([1, 0, 4, 0]), v, false));
        assert!(should_align_toolkit(Some([1, 0, 3, 0]), Some([1, 0, 3, 8244]), false));
        assert!(should_align_toolkit(Some([1, 0, 3, 8300]), Some([1, 0, 3, 8244]), false));
        assert!(!should_align_toolkit(None, v, false));
        assert!(!should_align_toolkit(v, None, false));
    }

    #[test]
    fn autologon_is_cleared_only_when_ours() {
        assert!(should_clear_autologon(true, Some("alice"), "alice"));
        assert!(should_clear_autologon(true, Some(r"PC\Alice"), "alice"));
        assert!(!should_clear_autologon(false, Some("alice"), "alice"));
        assert!(!should_clear_autologon(true, Some("bob"), "alice"));
        assert!(!should_clear_autologon(true, None, "alice"));
        assert!(!should_clear_autologon(true, Some(""), ""));
    }

    #[test]
    fn preflight_ignores_the_security_gate() {
        let c = |id, ok| Check { id, label: "l".into(), ok, detail: "d".into() };
        let p = Preflight {
            checks: vec![
                c(CheckId::DefenderToggled, false),
                c(CheckId::NoAntivirus, false),
                c(CheckId::Administrator, false),
                c(CheckId::InteractiveUser, true),
            ],
        };
        assert_eq!(preflight_failures(&p), vec!["l: d".to_string()]);
    }

    #[test]
    fn task_xml_is_escaped_and_conditional() {
        let x = task_xml("S-1-5-21-1", r"C:\a&b\x.exe", "--iso-firstboot \"C:\\c.json\"", r"C:\a&b", true, true);
        assert!(x.contains("<LogonTrigger>"));
        assert!(x.contains("C:\\a&amp;b\\x.exe"));
        assert!(x.contains("&quot;C:\\c.json&quot;"));
        assert!(x.contains("HighestAvailable"));
        let y = task_xml("S-1-5-21-1", "x.exe", "", "", false, false);
        assert!(y.contains("LeastPrivilege"));
        assert!(!y.contains("LogonTrigger"));
    }

    #[test]
    fn progress_and_panther() {
        assert_eq!(progress_fraction(0, 0), 0.0);
        assert_eq!(progress_fraction(5, 10), 0.5);
        assert_eq!(progress_fraction(20, 10), 1.0);
        let t = panther_targets(Path::new(r"C:\Windows"));
        assert_eq!(t.len(), 3);
        assert!(t[0].ends_with("unattend.xml"));
        assert!(t[2].ends_with("Unattend"));
    }

    #[test]
    fn fallback_task_and_unattend_detection() {
        let xml = fallback_task_xml(r"C:\Windows\System32\cmd.exe", "/c \"C:\\Windows\\XOS\\IsoSetup\\FirstLogon.cmd\"", r"C:\Windows\XOS\IsoSetup");
        assert!(xml.contains("<GroupId>S-1-5-32-544</GroupId>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(!xml.contains("<LogonType>"));
        assert!(xml.contains("<LogonTrigger><Enabled>true</Enabled></LogonTrigger>"));
        let root = std::env::temp_dir().join(format!("xos-fb-unattend-{}", std::process::id()));
        let panther = root.join("Panther");
        std::fs::create_dir_all(&panther).unwrap();
        assert!(!unattend_has_xos(&root));
        std::fs::write(panther.join("unattend.xml"), "<unattend><FirstLogonCommands>%WINDIR%\\XOS\\IsoSetup\\FirstLogon.cmd</FirstLogonCommands></unattend>").unwrap();
        assert!(unattend_has_xos(&root));
        std::fs::write(panther.join("unattend.xml"), "<unattend><FirstLogonCommands>Other\\FirstLogon.cmd</FirstLogonCommands></unattend>").unwrap();
        assert!(!unattend_has_xos(&root));
        std::fs::write(panther.join("unattend.xml"), "<unattend><BypassNRO/></unattend>").unwrap();
        assert!(!unattend_has_xos(&root));
        let mut utf16 = vec![0xFFu8, 0xFE];
        for u in "<unattend>%WINDIR%\\XOS\\ISOSETUP\\FIRSTLOGON.CMD</unattend>".encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        std::fs::write(panther.join("unattend.xml"), utf16).unwrap();
        assert!(unattend_has_xos(&root));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn runonce_entry_matching() {
        let mut raw = Vec::new();
        for u in "cmd.exe /c \"%WINDIR%\\XOS\\IsoSetup\\FirstLogon.cmd\"\0".encode_utf16() {
            raw.extend_from_slice(&u.to_le_bytes());
        }
        let decoded = decode_reg_string(&raw);
        assert!(is_xos_runonce_entry("Unattend0000000001{guid}", &decoded));
        assert!(is_xos_runonce_entry("XOS-IsoSetup", ""));
        assert!(!is_xos_runonce_entry("OtherApp", r"C:\Windows\System32\cmd.exe"));
    }

    #[test]
    fn try_run_ignores_other_modes() {
        assert!(try_run(&["x".to_string(), "--other".to_string()]).is_none());
        assert!(try_run(&["x".to_string()]).is_none());
    }
}
