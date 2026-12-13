use super::{ActionResult, ExecCtx, Failure};
use crate::identity::{self, SpawnSpec, WaitOutcome};
use crate::log::{SessionLog, Stream};
use crate::model::{ActionKind, ProcessSpec, RunAs};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

pub fn strip_quotes(text: &str) -> String {
    text.replace('"', "")
}

pub fn system_root() -> String {
    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string())
}

pub fn powershell_path() -> String {
    format!(r"{}\System32\WindowsPowerShell\v1.0\powershell.exe", system_root())
}

pub fn powershell_command_line(command: &str) -> String {
    format!(
        "\"{}\" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command {}",
        powershell_path(),
        strip_quotes(command)
    )
}

pub fn cmd_command_line(command: &str) -> String {
    format!("cmd.exe /c \"{}\"", command)
}

pub fn is_batch(exe: &str) -> bool {
    let l = exe.to_ascii_lowercase();
    l.ends_with(".bat") || l.ends_with(".cmd")
}

pub fn quote_if_spaces(text: &str) -> String {
    if text.chars().any(char::is_whitespace) && !(text.starts_with('"') && text.ends_with('"') && text.len() > 1) {
        format!("\"{}\"", text)
    } else {
        text.to_string()
    }
}

pub fn run_command_line(exe: &str, args: &str) -> String {
    let args = args.trim();
    if is_batch(exe) {
        if args.is_empty() {
            format!("cmd.exe /d /c \"\"{}\"\"", exe)
        } else {
            format!("cmd.exe /d /c \"\"{}\" {}\"", exe, args)
        }
    } else if args.is_empty() {
        quote_if_spaces(exe)
    } else {
        format!("{} {}", quote_if_spaces(exe), args)
    }
}

pub const DEFAULT_TIMEOUT_MS: u64 = 40 * 60 * 1000;

pub fn effective_timeout(spec: Option<u64>) -> (u32, bool) {
    match spec {
        Some(t) => (t.min(u32::MAX as u64 - 1) as u32, false),
        None => (DEFAULT_TIMEOUT_MS as u32, true),
    }
}

pub fn is_xsudo_exe(exe: &str) -> bool {
    file_name_of(exe).eq_ignore_ascii_case("xsudo.exe")
}

pub fn xsudo_reason(code: u32) -> Option<&'static str> {
    match code {
        0x5853_0001 => Some("the command line was bad or unrecognized"),
        0x5853_0002 => Some("elevation could not be obtained or was declined"),
        0x5853_0003 => Some("the requested identity token could not be obtained"),
        0x5853_0004 => Some("the child process could not be started"),
        0x5853_0005 => Some("the working directory is invalid"),
        _ => None,
    }
}

pub fn xsudo_failure_text(label: &str, code: u32, reason: &str) -> String {
    format!("{} failed: XSudo reported that {} (exit code 0x{:08X}).", label, reason, code)
}

pub fn timeout_text(label: &str, spec: Option<u64>) -> String {
    match spec {
        Some(t) => format!("{} timed out after {} ms.", label, t),
        None => format!(
            "{} did not finish within {} minutes (default safety limit) and was stopped.",
            label,
            DEFAULT_TIMEOUT_MS / 60_000
        ),
    }
}

pub fn file_name_of(exe: &str) -> String {
    exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_string()
}

pub fn effective_runas(exe: &str, runas: RunAs) -> RunAs {
    if runas == RunAs::TrustedInstaller && file_name_of(exe).eq_ignore_ascii_case("xsudo.exe") {
        RunAs::System
    } else {
        runas
    }
}

pub fn runas_suffix(runas: RunAs) -> &'static str {
    match runas {
        RunAs::TrustedInstaller => "",
        RunAs::System => " as system",
        RunAs::CurrentUser => " as the current user",
        RunAs::CurrentUserElevated => " as the current user elevated",
    }
}

pub fn resolve_exe(exe: &str, exe_dir_flag: bool, exe_dir: &Path) -> String {
    let expanded = xos_sys::expand_environment_variables(exe);
    if exe_dir_flag {
        let candidate = exe_dir.join(&expanded);
        if candidate.is_file() {
            return candidate.display().to_string();
        }
    }
    expanded
}

fn emit(log: &SessionLog, stream: Stream, show: bool, raw: &[u8]) {
    if !show {
        return;
    }
    let text = xos_sys::decode_console_bytes(raw);
    let line = text.trim_end_matches(['\r', '\n']);
    if !line.trim().is_empty() {
        log.process(stream, line);
    }
}

fn spawn_reader(mut file: File, stream: Stream, show: bool, log: Arc<SessionLog>) -> Receiver<()> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut pending: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match file.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    pending.extend_from_slice(&chunk[..n]);
                    while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = pending.drain(..=pos).collect();
                        emit(&log, stream, show, &line);
                    }
                }
            }
        }
        if !pending.is_empty() {
            emit(&log, stream, show, &pending);
        }
        let _ = tx.send(());
    });
    rx
}

pub struct Launch {
    pub line: String,
    pub runas: RunAs,
    pub spec: ProcessSpec,
    pub label: &'static str,
    pub show_out: bool,
    pub show_err: bool,
    pub xsudo: bool,
}

pub fn launch(ctx: &ExecCtx, l: &Launch) -> ActionResult {
    launch_code(ctx, l).map(|_| ())
}

pub fn launch_code(ctx: &ExecCtx, l: &Launch) -> Result<Option<u32>, Failure> {
    let cwd: Option<PathBuf> = if l.spec.exe_dir { Some(ctx.exe_dir.clone()) } else { None };
    let private = ctx.run_dir.join(crate::runner::TI_HELPER);
    let xsudo = if private.is_file() { private } else { ctx.exe_dir.join("XSudo.exe") };
    let spawn_spec = SpawnSpec {
        command_line: l.line.clone(),
        cwd: cwd.clone(),
        runas: l.runas,
        xsudo: if xsudo.is_file() { Some(xsudo) } else { None },
        workdir: cwd,
        breakaway: !l.spec.wait,
    };
    let mut proc = identity::spawn(&spawn_spec, &ctx.user)
        .map_err(|m| Failure::with_detail("Process could not be started.", format!("[Win32Exception] {}", m)))?;
    if let Some(n) = proc.note.take() {
        ctx.log.info(&n);
    }
    let out_rx = proc
        .stdout
        .take()
        .map(|f| spawn_reader(f, Stream::Out, l.show_out, ctx.log.clone()));
    let err_rx = proc
        .stderr
        .take()
        .map(|f| spawn_reader(f, Stream::Err, l.show_err, ctx.log.clone()));
    if !l.spec.wait {
        std::mem::forget(proc);
        return Ok(None);
    }
    let (timeout, _) = effective_timeout(l.spec.timeout_ms);
    let cancel_flag = ctx.run_dir.join(crate::runner::CANCEL_FLAG);
    match proc.wait_cancelable(Some(timeout), &cancel_flag) {
        WaitOutcome::Cancelled => {
            proc.kill_tree();
            Err(Failure::cancelled())
        }
        WaitOutcome::TimedOut => {
            proc.kill_tree();
            Err(Failure::new(timeout_text(l.label, l.spec.timeout_ms)))
        }
        WaitOutcome::Exited(code) => {
            if let Some(rx) = out_rx {
                if rx.recv_timeout(Duration::from_secs(5)).is_err() {
                    ctx.log.warning("Output processing did not finish.");
                }
            }
            if let Some(rx) = err_rx {
                if rx.recv_timeout(Duration::from_secs(5)).is_err() {
                    ctx.log.warning("Error processing did not finish.");
                }
            }
            if l.xsudo {
                if let Some(reason) = xsudo_reason(code) {
                    return Err(Failure::new(xsudo_failure_text(l.label, code, reason)));
                }
            }
            if code != 0 {
                ctx.log.info(&non_zero_text(l.label, code as i32));
            }
            Ok(Some(code))
        }
    }
}

pub fn non_zero_text(label: &str, code: i32) -> String {
    if label == "Process" {
        format!("Process exited with a non-zero exit code: {}", code)
    } else {
        format!("{} exited with non-zero exit code: {}", label, code)
    }
}

pub fn run(ctx: &ExecCtx, kind: &ActionKind) -> ActionResult {
    match kind {
        ActionKind::Cmd { command, spec } => {
            ctx.log.info(&format!(
                "Running cmd command '{}'{}...",
                command,
                runas_suffix(spec.runas)
            ));
            launch(
                ctx,
                &Launch {
                    line: cmd_command_line(command),
                    runas: spec.runas,
                    spec: spec.clone(),
                    label: "cmd instance",
                    show_out: true,
                    show_err: true,
                    xsudo: spec.runas == RunAs::TrustedInstaller,
                },
            )
        }
        ActionKind::PowerShell { command, spec } => {
            ctx.log.info(&format!(
                "Running PowerShell command '{}'{}...",
                command,
                runas_suffix(spec.runas)
            ));
            launch(
                ctx,
                &Launch {
                    line: powershell_command_line(command),
                    runas: spec.runas,
                    spec: spec.clone(),
                    label: "PowerShell instance",
                    show_out: true,
                    show_err: true,
                    xsudo: spec.runas == RunAs::TrustedInstaller,
                },
            )
        }
        ActionKind::Run {
            exe,
            args,
            spec,
            show_output,
            show_error,
        } => {
            let suffix = runas_suffix(spec.runas);
            if args.trim().is_empty() {
                ctx.log.info(&format!("Running '{}{}'...", exe, suffix));
            } else {
                ctx.log.info(&format!("Running '{}' with arguments '{}'{}...", exe, args, suffix));
            }
            let resolved = resolve_exe(exe, spec.exe_dir, &ctx.exe_dir);
            let runas = effective_runas(&resolved, spec.runas);
            launch(
                ctx,
                &Launch {
                    line: run_command_line(&resolved, args),
                    runas,
                    spec: spec.clone(),
                    label: "Process",
                    show_out: *show_output,
                    show_err: *show_error,
                    xsudo: runas == RunAs::TrustedInstaller || is_xsudo_exe(&resolved),
                },
            )
        }
        _ => Err(Failure::new("not a process action")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_are_stripped_everywhere() {
        assert_eq!(strip_quotes(r#"Write-Output "a 'b' c" ; '"x"'"#), "Write-Output a 'b' c ; 'x'");
    }

    #[test]
    fn powershell_line_shape() {
        let l = powershell_command_line("$a = \"x\"; .\\s.ps1 -P 1");
        assert!(l.starts_with('"'));
        assert!(l.contains(r#"System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "#));
        assert!(l.ends_with("$a = x; .\\s.ps1 -P 1"));
    }

    #[test]
    fn cmd_line_wraps_the_command_verbatim() {
        assert_eq!(cmd_command_line("copy /y \"a b\" \"c\""), "cmd.exe /c \"copy /y \"a b\" \"c\"\"");
        assert_eq!(cmd_command_line("\"network.bat\""), "cmd.exe /c \"\"network.bat\"\"");
    }

    #[test]
    fn run_lines() {
        assert_eq!(
            run_command_line(r"C:\X\XSudo.exe", "--TrustedInstaller --NoLogo reg.exe add \"HKLM\\A\" /f"),
            "C:\\X\\XSudo.exe --TrustedInstaller --NoLogo reg.exe add \"HKLM\\A\" /f"
        );
        assert_eq!(
            run_command_line(r"C:\Program Files\X\a.exe", "/s"),
            "\"C:\\Program Files\\X\\a.exe\" /s"
        );
        assert_eq!(run_command_line("explorer.exe", ""), "explorer.exe");
        assert_eq!(
            run_command_line(r"C:\X\onedrive.bat", ""),
            "cmd.exe /d /c \"\"C:\\X\\onedrive.bat\"\""
        );
        assert_eq!(
            run_command_line(r"C:\X\a.bat", "x y"),
            "cmd.exe /d /c \"\"C:\\X\\a.bat\" x y\""
        );
    }

    #[test]
    fn xsudo_under_ti_runs_as_system() {
        assert_eq!(effective_runas(r"C:\X\XSudo.exe", RunAs::TrustedInstaller), RunAs::System);
        assert_eq!(effective_runas("reg.exe", RunAs::TrustedInstaller), RunAs::TrustedInstaller);
        assert_eq!(effective_runas("XSudo.exe", RunAs::CurrentUser), RunAs::CurrentUser);
    }

    #[test]
    fn ti_wrapped_run_line() {
        let inner = run_command_line("reg.exe", "add HKLM\\A /f");
        let l = identity::ti_command_line(Path::new(r"C:\X\Executables\XSudo.exe"), None, None, &inner);
        assert_eq!(
            l,
            r#""C:\X\Executables\XSudo.exe" --TrustedInstaller --NoLogo reg.exe add HKLM\A /f"#
        );
    }

    #[test]
    fn quoting_only_with_spaces() {
        assert_eq!(quote_if_spaces("a.exe"), "a.exe");
        assert_eq!(quote_if_spaces("a b.exe"), "\"a b.exe\"");
        assert_eq!(quote_if_spaces("\"a b.exe\""), "\"a b.exe\"");
    }

    #[test]
    fn xsudo_reserved_exit_codes() {
        for code in 0x5853_0001u32..=0x5853_0005 {
            assert!(xsudo_reason(code).is_some());
        }
        assert!(xsudo_reason(0).is_none());
        assert!(xsudo_reason(1).is_none());
        assert!(xsudo_reason(0x5853_0006).is_none());
        assert!(xsudo_reason(0x5853_0000).is_none());
        assert!(is_xsudo_exe(r"C:\X\Executables\XSudo.exe"));
        assert!(!is_xsudo_exe("reg.exe"));
        assert_eq!(
            xsudo_failure_text("Process", 0x5853_0004, xsudo_reason(0x5853_0004).unwrap()),
            "Process failed: XSudo reported that the child process could not be started (exit code 0x58530004)."
        );
    }

    #[test]
    fn default_timeout_is_forty_minutes() {
        assert_eq!(effective_timeout(None), (2_400_000, true));
        assert_eq!(effective_timeout(Some(1500)), (1500, false));
        assert_eq!(effective_timeout(Some(u64::MAX)).0, u32::MAX - 1);
        assert!(timeout_text("Process", None).contains("40 minutes"));
        assert_eq!(timeout_text("Process", Some(5)), "Process timed out after 5 ms.");
    }

    #[test]
    fn info_suffixes_and_exit_text() {
        assert_eq!(runas_suffix(RunAs::CurrentUserElevated), " as the current user elevated");
        assert_eq!(runas_suffix(RunAs::TrustedInstaller), "");
        assert_eq!(non_zero_text("Process", 1), "Process exited with a non-zero exit code: 1");
        assert_eq!(non_zero_text("cmd instance", 128), "cmd instance exited with non-zero exit code: 128");
    }
}
