use crate::conf::default_options;
use crate::host::{self, ApplyRequest, EventKind, RunHandle, RunResult};
use crate::payload::{self, LoadedPlaybook, PayloadSource};
use crate::plan::{make_plan, render_text};
use crate::{runner, sysinfo};
use std::io::Write;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{GetLastError, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Console::{
    AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
};

pub const EXIT_USAGE: i32 = 4;
pub const EXIT_REFUSED: i32 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionSel {
    Default,
    Names(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct CliArgs {
    pub source: PayloadSource,
    pub options: OptionSel,
    pub no_reboot: bool,
    pub skip_security_gate: bool,
    pub wait: bool,
}

pub const USAGE: &str = "usage: XOS-Toolkit.exe --playbook-plan [--options default|<Name>,<Name>...] [--apbx <file> | --folder <dir>]\n       XOS-Toolkit.exe --playbook-apply [--apbx <file> | --folder <dir>] [--options default|<Name>,<Name>...] [--no-reboot] [--skip-security-gate] --wait";

pub fn parse_args(args: &[String]) -> Result<CliArgs, String> {
    let mut source: Option<PayloadSource> = None;
    let mut options = OptionSel::Default;
    let mut no_reboot = false;
    let mut skip = false;
    let mut wait = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let mut value = |name: &str| -> Result<String, String> {
            i += 1;
            args.get(i).cloned().ok_or_else(|| format!("{} needs a value", name))
        };
        match a.to_ascii_lowercase().as_str() {
            "--apbx" => {
                let v = value("--apbx")?;
                if source.is_some() {
                    return Err("--apbx and --folder cannot be combined".to_string());
                }
                source = Some(PayloadSource::Apbx(PathBuf::from(v)));
            }
            "--folder" => {
                let v = value("--folder")?;
                if source.is_some() {
                    return Err("--apbx and --folder cannot be combined".to_string());
                }
                source = Some(PayloadSource::Folder(PathBuf::from(v)));
            }
            "--options" => {
                let v = value("--options")?;
                options = if v.trim().eq_ignore_ascii_case("default") {
                    OptionSel::Default
                } else {
                    OptionSel::Names(
                        v.split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect(),
                    )
                };
            }
            "--no-reboot" => no_reboot = true,
            "--skip-security-gate" => skip = true,
            "--wait" => wait = true,
            other => return Err(format!("unknown argument '{}'", other)),
        }
        i += 1;
    }
    Ok(CliArgs {
        source: source.unwrap_or(PayloadSource::Embedded),
        options,
        no_reboot,
        skip_security_gate: skip,
        wait,
    })
}

pub fn load_source(source: &PayloadSource) -> anyhow::Result<LoadedPlaybook> {
    match source {
        PayloadSource::Embedded => {
            let conf = payload::embedded_conf()?;
            let (entry, bytes) = ["Configuration/custom.yml", "Configuration/main.yml"]
                .iter()
                .find_map(|n| payload::embedded_file(n).map(|b| (*n, b)))
                .ok_or_else(|| anyhow::anyhow!("the embedded playbook has no custom.yml or main.yml"))?;
            let parsed = crate::yaml::parse_bytes(&entry.replace('/', "\\"), bytes)?;
            Ok(LoadedPlaybook {
                conf,
                actions: parsed.actions,
                warnings: parsed.warnings,
                entry: entry.replace('/', "\\"),
            })
        }
        PayloadSource::Folder(dir) => payload::load(dir),
        PayloadSource::Apbx(file) => {
            let tmp = std::env::temp_dir().join(format!("xos-playbook-load-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&tmp);
            let result = payload::extract_to(source, &tmp).and_then(|_| payload::load(&tmp));
            let _ = std::fs::remove_dir_all(&tmp);
            result.map_err(|e| e.context(format!("loading {}", file.display())))
        }
    }
}

pub fn resolve_options(sel: &OptionSel, conf: &crate::conf::PlaybookConf) -> Vec<String> {
    match sel {
        OptionSel::Default => default_options(conf),
        OptionSel::Names(n) => n.clone(),
    }
}

pub fn unknown_options(sel: &OptionSel, conf: &crate::conf::PlaybookConf) -> Vec<String> {
    match sel {
        OptionSel::Default => Vec::new(),
        OptionSel::Names(names) => {
            let known = conf.all_option_names();
            names
                .iter()
                .filter(|n| !known.contains(&n.as_str()))
                .cloned()
                .collect()
        }
    }
}

fn check_options(sel: &OptionSel, conf: &crate::conf::PlaybookConf) -> Result<(), String> {
    let unknown = unknown_options(sel, conf);
    if unknown.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "unknown option name{} for this playbook: {}",
            if unknown.len() == 1 { "" } else { "s" },
            unknown.join(", ")
        ))
    }
}

fn console_handle_valid(h: windows::core::Result<HANDLE>) -> bool {
    matches!(h, Ok(x) if !x.is_invalid() && x != INVALID_HANDLE_VALUE)
}

pub fn ensure_stdout() {
    unsafe {
        if console_handle_valid(GetStdHandle(STD_OUTPUT_HANDLE)) {
            return;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            let _ = GetLastError();
            return;
        }
        let name: Vec<u16> = "CONOUT$".encode_utf16().chain(Some(0)).collect();
        if let Ok(h) = windows::Win32::Storage::FileSystem::CreateFileW(
            windows::core::PCWSTR(name.as_ptr()),
            0xC000_0000,
            windows::Win32::Storage::FileSystem::FILE_SHARE_READ | windows::Win32::Storage::FileSystem::FILE_SHARE_WRITE,
            None,
            windows::Win32::Storage::FileSystem::OPEN_EXISTING,
            windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
            None,
        ) {
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, h);
            if !console_handle_valid(GetStdHandle(STD_ERROR_HANDLE)) {
                let _ = SetStdHandle(STD_ERROR_HANDLE, h);
            }
        }
    }
}

fn out(line: &str) {
    let mut o = std::io::stdout();
    let _ = writeln!(o, "{}", line);
    let _ = o.flush();
}

pub fn event_text(e: &host::ProgressEvent) -> String {
    match e.kind {
        EventKind::Finished => e.text.clone(),
        EventKind::Started => format!("[Started] {} ({} actions)", e.text, e.steps),
        EventKind::Status => format!("[Status] {}/{} {}", e.step, e.steps, e.text),
        EventKind::Step => format!("[Step] {}/{} {}", e.step, e.steps, e.text),
        EventKind::Warning => format!("[Warning] {}", e.text),
        EventKind::Error => format!("[Error] {}", e.text),
    }
}

fn cmd_plan(args: &[String]) -> i32 {
    let parsed = match parse_args(args) {
        Ok(p) => p,
        Err(m) => {
            out(&format!("error: {}", m));
            out(USAGE);
            return EXIT_USAGE;
        }
    };
    let loaded = match load_source(&parsed.source) {
        Ok(l) => l,
        Err(e) => {
            out(&format!("error: {:#}", e));
            return 2;
        }
    };
    if let Err(m) = check_options(&parsed.options, &loaded.conf) {
        out(&format!("error: {}", m));
        out(USAGE);
        return EXIT_USAGE;
    }
    let options = resolve_options(&parsed.options, &loaded.conf);
    let plan = make_plan(&loaded.actions, &loaded.conf, &options, Some(sysinfo::windows_build()), &loaded.warnings);
    out(&format!(
        "playbook: {} {} ({})",
        loaded.conf.name,
        loaded.conf.version,
        match &parsed.source {
            PayloadSource::Embedded => "embedded".to_string(),
            PayloadSource::Folder(p) => format!("folder {}", p.display()),
            PayloadSource::Apbx(p) => format!("apbx {}", p.display()),
        }
    ));
    for line in render_text(&plan).lines() {
        out(line);
    }
    0
}

fn cmd_apply(args: &[String]) -> i32 {
    let parsed = match parse_args(args) {
        Ok(p) => p,
        Err(m) => {
            out(&format!("error: {}", m));
            out(USAGE);
            return EXIT_USAGE;
        }
    };
    xos_core::log::disable_retention();
    xos_core::log::init(&xos_core::build_id::full_version());
    let loaded = match load_source(&parsed.source) {
        Ok(l) => l,
        Err(e) => {
            out(&format!("error: {:#}", e));
            return 2;
        }
    };
    if let Err(m) = check_options(&parsed.options, &loaded.conf) {
        out(&format!("error: {}", m));
        out(USAGE);
        return EXIT_USAGE;
    }
    let options = resolve_options(&parsed.options, &loaded.conf);
    let pre = host::preflight(&loaded.conf);
    for c in &pre.checks {
        out(&format!("[Preflight] {} {}: {}", if c.ok { "OK" } else { "FAIL" }, c.label, c.detail));
    }
    if parsed.skip_security_gate {
        out("[Preflight] WARNING: --skip-security-gate skips the Defender and antivirus checks");
    }
    if !pre.passed(parsed.skip_security_gate) {
        out("Preflight refused");
        return EXIT_REFUSED;
    }
    let req = ApplyRequest {
        source: parsed.source.clone(),
        options,
        reboot: !parsed.no_reboot,
        skip_security_gate: parsed.skip_security_gate,
    };
    let mut handle: RunHandle = match host::start(&req) {
        Ok(h) => h,
        Err(e) => {
            out(&format!("error: {:#}", e));
            return 2;
        }
    };
    out(&format!("[Run] {}", handle.run_dir.display()));
    if !parsed.wait {
        return 0;
    }
    let mut silent_polls = 0;
    loop {
        let events = handle.poll();
        for e in &events {
            out(&event_text(e));
            if e.kind == EventKind::Finished {
                let r = e.result.unwrap_or(RunResult::Failed);
                xos_core::log::result(
                    matches!(r, RunResult::Complete | RunResult::Cancelled),
                    "Playbook/apply",
                    &format!("{} (run {})", r.label(), handle.run_dir.display()),
                );
                return r.exit_code();
            }
        }
        if events.is_empty() && !handle.is_running() {
            silent_polls += 1;
            if silent_polls > 6 {
                out("Failed: the runner stopped without a result");
                return 2;
            }
        } else {
            silent_polls = 0;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

fn cmd_runner(args: &[String]) -> i32 {
    let Some(dir) = args.first() else {
        return EXIT_USAGE;
    };
    runner::run_main(Path::new(dir)).exit_code()
}

fn cmd_deferred(args: &[String]) -> i32 {
    let Some(dir) = args.first() else {
        return EXIT_USAGE;
    };
    crate::exec::deferred::run_main(Path::new(dir))
}

pub fn try_run(argv: &[String]) -> Option<i32> {
    let mode = argv.get(1)?.to_ascii_lowercase();
    let rest = &argv[2..];
    match mode.as_str() {
        "--playbook-runner" => Some(cmd_runner(rest)),
        "--playbook-deferred" => Some(cmd_deferred(rest)),
        "--playbook-plan" => {
            ensure_stdout();
            Some(cmd_plan(rest))
        }
        "--playbook-apply" => {
            ensure_stdout();
            Some(cmd_apply(rest))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn defaults() {
        let a = parse_args(&s(&[])).unwrap();
        assert!(matches!(a.source, PayloadSource::Embedded));
        assert_eq!(a.options, OptionSel::Default);
        assert!(!a.wait && !a.no_reboot && !a.skip_security_gate);
    }

    #[test]
    fn full_apply_line() {
        let a = parse_args(&s(&[
            "--apbx",
            r"C:\x\XOS V0.819.apbx",
            "--options",
            "disable-defender,remove-edge",
            "--no-reboot",
            "--skip-security-gate",
            "--wait",
        ]))
        .unwrap();
        assert!(matches!(a.source, PayloadSource::Apbx(_)));
        assert_eq!(
            a.options,
            OptionSel::Names(vec!["disable-defender".into(), "remove-edge".into()])
        );
        assert!(a.wait && a.no_reboot && a.skip_security_gate);
    }

    #[test]
    fn default_word_and_errors() {
        assert_eq!(parse_args(&s(&["--options", "Default"])).unwrap().options, OptionSel::Default);
        assert!(parse_args(&s(&["--bogus"])).is_err());
        assert!(parse_args(&s(&["--options"])).is_err());
        assert!(parse_args(&s(&["--apbx", "a", "--folder", "b"])).is_err());
    }

    #[test]
    fn unknown_option_names_are_reported() {
        use crate::conf::{FeatureOption, FeaturePage, PageKind, PlaybookConf};
        let opt = |n: &str| FeatureOption {
            name: n.to_string(),
            text: String::new(),
            description: String::new(),
            checked: false,
        };
        let conf = PlaybookConf {
            pages: vec![FeaturePage {
                kind: PageKind::Checkbox,
                description: String::new(),
                default_option: None,
                is_required: false,
                options: vec![opt("a"), opt("b")],
            }],
            ..Default::default()
        };
        assert!(unknown_options(&OptionSel::Default, &conf).is_empty());
        assert!(unknown_options(&OptionSel::Names(vec!["a".into(), "b".into()]), &conf).is_empty());
        assert_eq!(
            unknown_options(&OptionSel::Names(vec!["a".into(), "zzz".into()]), &conf),
            vec!["zzz".to_string()]
        );
        let err = check_options(&OptionSel::Names(vec!["zzz".into()]), &conf).unwrap_err();
        assert!(err.contains("zzz"));
    }

    #[test]
    fn event_lines() {
        let t = runner::Tracker {
            steps: 5,
            step: 2,
            total_weight: 10,
            done_weight: 3,
            warnings: 0,
            errors: 0,
        };
        assert_eq!(
            event_text(&t.event(EventKind::Step, "registryValue x", None)),
            "[Step] 2/5 registryValue x"
        );
        assert_eq!(
            event_text(&t.event(EventKind::Finished, "Playbook complete", Some(RunResult::Complete))),
            "Playbook complete"
        );
    }
}
