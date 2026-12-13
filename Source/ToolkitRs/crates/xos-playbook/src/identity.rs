use crate::model::RunAs;
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::fs::File;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, SetHandleInformation, HANDLE, HANDLE_FLAGS, HANDLE_FLAG_INHERIT, LUID, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    AdjustTokenPrivileges, DuplicateTokenEx, GetTokenInformation, LookupAccountNameW, LookupAccountSidW,
    LookupPrivilegeValueW, SecurityImpersonation, SetTokenInformation, TokenLinkedToken, TokenPrimary,
    TokenSessionId, TokenUser, PSID, SECURITY_ATTRIBUTES, SE_PRIVILEGE_ENABLED, SID_NAME_USE, TOKEN_ADJUST_PRIVILEGES, TOKEN_ALL_ACCESS,
    TOKEN_LINKED_TOKEN, TOKEN_PRIVILEGES, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::JobObjects::IsProcessInJob;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSQuerySessionInformationW,
    WTSQueryUserToken, WTSUserName, WTS_CURRENT_SERVER_HANDLE,
};
use windows::Win32::System::Threading::{
    CreateProcessAsUserW, CreateProcessW, GetCurrentProcess, GetCurrentProcessId, GetExitCodeProcess,
    OpenProcessToken, TerminateProcess, WaitForSingleObject, CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW,
    CREATE_UNICODE_ENVIRONMENT, INFINITE, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTF_USESHOWWINDOW,
    STARTF_USESTDHANDLES, STARTUPINFOW,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct UserInfo {
    pub sid: String,
    pub session_id: u32,
    pub profile: String,
    pub name: String,
}

pub struct Handle(pub HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn from_wide_ptr(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    unsafe {
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

pub fn sid_to_string(sid: PSID) -> Option<String> {
    unsafe {
        let mut out = PWSTR::null();
        ConvertSidToStringSidW(sid, &mut out).ok()?;
        let text = from_wide_ptr(out.0);
        windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(out.0 as *mut c_void)));
        Some(text)
    }
}

fn token_user_buffer(token: HANDLE) -> Option<Vec<u8>> {
    unsafe {
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr() as *mut c_void), needed, &mut needed).ok()?;
        Some(buf)
    }
}

pub fn current_process_user_sid() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let token = Handle(token);
        let buf = token_user_buffer(token.0)?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        sid_to_string(user.User.Sid)
    }
}

fn account_name_of_sid(sid_text: &str) -> Option<String> {
    unsafe {
        let mut psid = PSID::default();
        windows::Win32::Security::Authorization::ConvertStringSidToSidW(PCWSTR(wide(sid_text).as_ptr()), &mut psid)
            .ok()?;
        let mut name = vec![0u16; 256];
        let mut domain = vec![0u16; 256];
        let mut nl = name.len() as u32;
        let mut dl = domain.len() as u32;
        let mut use_ = SID_NAME_USE::default();
        let r = LookupAccountSidW(
            PCWSTR::null(),
            psid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut nl,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut dl,
            &mut use_,
        );
        windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(psid.0)));
        r.ok()?;
        Some(String::from_utf16_lossy(&name[..nl as usize]))
    }
}

fn sid_of_account_name(name: &str) -> Option<String> {
    unsafe {
        let wname = wide(name);
        let mut sid_len = 0u32;
        let mut dom_len = 0u32;
        let mut use_ = SID_NAME_USE::default();
        let _ = LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(wname.as_ptr()),
            None,
            &mut sid_len,
            None,
            &mut dom_len,
            &mut use_,
        );
        if sid_len == 0 {
            return None;
        }
        let mut sid = vec![0u8; sid_len as usize];
        let mut dom = vec![0u16; dom_len.max(1) as usize];
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(wname.as_ptr()),
            Some(PSID(sid.as_mut_ptr() as *mut c_void)),
            &mut sid_len,
            Some(PWSTR(dom.as_mut_ptr())),
            &mut dom_len,
            &mut use_,
        )
        .ok()?;
        sid_to_string(PSID(sid.as_mut_ptr() as *mut c_void))
    }
}

fn sid_from_session_token(session: u32) -> Option<String> {
    unsafe {
        let mut raw = HANDLE::default();
        WTSQueryUserToken(session, &mut raw).ok()?;
        let token = Handle(raw);
        let buf = token_user_buffer(token.0)?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        sid_to_string(user.User.Sid)
    }
}

fn session_user_name(session: u32) -> Option<String> {
    unsafe {
        let mut buf = PWSTR::null();
        let mut bytes = 0u32;
        WTSQuerySessionInformationW(Some(WTS_CURRENT_SERVER_HANDLE), session, WTSUserName, &mut buf, &mut bytes)
            .ok()?;
        let name = from_wide_ptr(buf.0);
        WTSFreeMemory(buf.0 as *mut c_void);
        if name.is_empty() {
            None
        } else {
            Some(name)
        }
    }
}

pub fn profile_path_for_sid(sid: &str) -> String {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY};
    let key = format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\{}", sid);
    winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(key, KEY_READ | KEY_WOW64_64KEY)
        .ok()
        .and_then(|k| k.get_value::<String, _>("ProfileImagePath").ok())
        .map(|p| xos_sys::expand_environment_variables(&p))
        .unwrap_or_default()
}

pub fn interactive_user() -> Option<UserInfo> {
    let own_session = unsafe {
        let mut s = 0u32;
        if ProcessIdToSessionId(GetCurrentProcessId(), &mut s).is_ok() {
            s
        } else {
            0
        }
    };
    let session = if own_session != 0 {
        own_session
    } else {
        let c = unsafe { WTSGetActiveConsoleSessionId() };
        if c == 0xFFFF_FFFF {
            return None;
        }
        c
    };
    let name = session_user_name(session)?;
    let own_sid = current_process_user_sid().filter(|s| {
        own_session == session
            && account_name_of_sid(s)
                .map(|n| n.eq_ignore_ascii_case(&name))
                .unwrap_or(false)
    });
    let sid = match own_sid {
        Some(s) => s,
        None => match sid_from_session_token(session) {
            Some(s) => s,
            None => sid_of_account_name(&name)?,
        },
    };
    let profile = profile_path_for_sid(&sid);
    Some(UserInfo {
        sid,
        session_id: session,
        profile,
        name,
    })
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let token = Handle(token);
        let mut e = windows::Win32::Security::TOKEN_ELEVATION::default();
        let mut ret = 0u32;
        GetTokenInformation(
            token.0,
            windows::Win32::Security::TokenElevation,
            Some(&mut e as *mut _ as *mut c_void),
            std::mem::size_of::<windows::Win32::Security::TOKEN_ELEVATION>() as u32,
            &mut ret,
        )
        .is_ok()
            && e.TokenIsElevated != 0
    }
}

pub fn enable_privileges(names: &[&str]) {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
            return;
        }
        let token = Handle(token);
        for name in names {
            let mut luid = LUID::default();
            if LookupPrivilegeValueW(PCWSTR::null(), PCWSTR(wide(name).as_ptr()), &mut luid).is_err() {
                continue;
            }
            let mut tp = TOKEN_PRIVILEGES::default();
            tp.PrivilegeCount = 1;
            tp.Privileges[0].Luid = luid;
            tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
            let _ = AdjustTokenPrivileges(token.0, false, Some(&tp), 0, None, None);
        }
    }
}

pub const RUNNER_PRIVILEGES: &[&str] = &[
    "SeAssignPrimaryTokenPrivilege",
    "SeIncreaseQuotaPrivilege",
    "SeTcbPrivilege",
    "SeDebugPrivilege",
    "SeTakeOwnershipPrivilege",
    "SeRestorePrivilege",
    "SeBackupPrivilege",
    "SeImpersonatePrivilege",
];

fn primary_copy(token: HANDLE, session: u32) -> Result<Handle, String> {
    unsafe {
        let mut out = HANDLE::default();
        DuplicateTokenEx(token, TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut out)
            .map_err(|e| format!("DuplicateTokenEx failed for the user token: {e}"))?;
        let copy = Handle(out);
        SetTokenInformation(
            copy.0,
            TokenSessionId,
            &session as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        )
        .map_err(|e| format!("SetTokenInformation(TokenSessionId {session}) failed: {e}"))?;
        Ok(copy)
    }
}

pub fn user_token(session: u32, elevated: bool) -> Result<Handle, String> {
    unsafe {
        let mut raw = HANDLE::default();
        WTSQueryUserToken(session, &mut raw).map_err(|e| format!("WTSQueryUserToken({session}) failed: {e}"))?;
        let base = Handle(raw);
        if elevated {
            let mut linked = TOKEN_LINKED_TOKEN::default();
            let mut ret = 0u32;
            let ok = GetTokenInformation(
                base.0,
                TokenLinkedToken,
                Some(&mut linked as *mut TOKEN_LINKED_TOKEN as *mut c_void),
                std::mem::size_of::<TOKEN_LINKED_TOKEN>() as u32,
                &mut ret,
            )
            .is_ok();
            if ok && !linked.LinkedToken.is_invalid() {
                let linked = Handle(linked.LinkedToken);
                if let Ok(p) = primary_copy(linked.0, session) {
                    return Ok(p);
                }
            }
        }
        primary_copy(base.0, session)
    }
}

#[derive(Debug, Clone)]
pub struct SpawnSpec {
    pub command_line: String,
    pub cwd: Option<PathBuf>,
    pub runas: RunAs,
    pub xsudo: Option<PathBuf>,
    pub workdir: Option<PathBuf>,
    pub breakaway: bool,
}

fn normalized_dir(p: &Path) -> String {
    p.display().to_string().trim_end_matches('\\').to_ascii_lowercase()
}

pub fn work_dir_option(dir: &Path) -> String {
    let text = dir.display().to_string();
    let trimmed = if text.len() > 3 { text.trim_end_matches('\\') } else { text.as_str() };
    if trimmed.chars().any(char::is_whitespace) {
        format!("--WorkDir=\"{}\"", trimmed)
    } else {
        format!("--WorkDir={}", trimmed)
    }
}

pub fn ti_command_line(xsudo: &Path, workdir: Option<&Path>, process_cwd: Option<&Path>, inner: &str) -> String {
    let mut out = format!("\"{}\" --TrustedInstaller --NoLogo", xsudo.display());
    if let Some(w) = workdir {
        let redundant = process_cwd.map(|c| normalized_dir(c) == normalized_dir(w)).unwrap_or(false);
        if !redundant {
            out.push(' ');
            out.push_str(&work_dir_option(w));
        }
    }
    out.push(' ');
    out.push_str(inner);
    out
}

pub fn creation_flags(have_env: bool, breakaway: bool) -> PROCESS_CREATION_FLAGS {
    let mut flags = CREATE_NO_WINDOW.0;
    if have_env {
        flags |= CREATE_UNICODE_ENVIRONMENT.0;
    }
    if breakaway {
        flags |= CREATE_BREAKAWAY_FROM_JOB.0;
    }
    PROCESS_CREATION_FLAGS(flags)
}

pub fn in_job() -> bool {
    unsafe {
        let mut result = windows::core::BOOL::default();
        IsProcessInJob(GetCurrentProcess(), None, &mut result).is_ok() && result.as_bool()
    }
}

pub fn final_command_line(spec: &SpawnSpec) -> Result<String, String> {
    match spec.runas {
        RunAs::TrustedInstaller => {
            let x = spec
                .xsudo
                .as_deref()
                .ok_or_else(|| "XSudo.exe is not part of the playbook payload, so TrustedInstaller steps cannot run".to_string())?;
            Ok(ti_command_line(
                x,
                spec.workdir.as_deref(),
                spec.cwd.as_deref(),
                &spec.command_line,
            ))
        }
        _ => Ok(spec.command_line.clone()),
    }
}

pub struct Proc {
    pub process: Handle,
    pub pid: u32,
    pub stdout: Option<File>,
    pub stderr: Option<File>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitOutcome {
    Exited(u32),
    TimedOut,
    Cancelled,
}

impl Proc {
    pub fn wait(&self, timeout_ms: Option<u32>) -> WaitOutcome {
        unsafe {
            let r = WaitForSingleObject(self.process.0, timeout_ms.unwrap_or(INFINITE));
            if r == WAIT_OBJECT_0 {
                let mut code = 0u32;
                let _ = GetExitCodeProcess(self.process.0, &mut code);
                WaitOutcome::Exited(code)
            } else {
                WaitOutcome::TimedOut
            }
        }
    }

    pub fn wait_cancelable(&self, timeout_ms: Option<u32>, cancel_flag: &Path) -> WaitOutcome {
        let start = std::time::Instant::now();
        let limit = timeout_ms.map(|ms| std::time::Duration::from_millis(u64::from(ms)));
        loop {
            if cancel_flag.exists() {
                return WaitOutcome::Cancelled;
            }
            let slice_ms = match limit {
                Some(total) => {
                    let Some(rem) = total.checked_sub(start.elapsed()) else {
                        return WaitOutcome::TimedOut;
                    };
                    if rem.is_zero() {
                        return WaitOutcome::TimedOut;
                    }
                    (rem.as_millis().min(250) as u32).max(1)
                }
                None => 250,
            };
            unsafe {
                let r = WaitForSingleObject(self.process.0, slice_ms);
                if r == WAIT_OBJECT_0 {
                    let mut code = 0u32;
                    let _ = GetExitCodeProcess(self.process.0, &mut code);
                    return WaitOutcome::Exited(code);
                }
            }
        }
    }

    pub fn kill_tree(&self) {
        let _ = std::process::Command::new("taskkill.exe")
            .args(["/PID", &self.pid.to_string(), "/T", "/F"])
            .creation_flags_hidden()
            .output();
        unsafe {
            let _ = TerminateProcess(self.process.0, 1);
        }
    }
}

trait HiddenCommand {
    fn creation_flags_hidden(&mut self) -> &mut Self;
}

impl HiddenCommand for std::process::Command {
    fn creation_flags_hidden(&mut self) -> &mut Self {
        use std::os::windows::process::CommandExt;
        self.creation_flags(0x0800_0000)
    }
}

fn make_pipe() -> Result<(File, Handle), String> {
    unsafe {
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: true.into(),
        };
        let mut r = HANDLE::default();
        let mut w = HANDLE::default();
        CreatePipe(&mut r, &mut w, Some(&sa), 0).map_err(|e| format!("CreatePipe failed: {e}"))?;
        let _ = SetHandleInformation(r, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
        Ok((File::from_raw_handle(r.0), Handle(w)))
    }
}

fn open_nul() -> Result<Handle, String> {
    unsafe {
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: true.into(),
        };
        CreateFileW(
            PCWSTR(wide("NUL").as_ptr()),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            Some(&sa),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .map(Handle)
        .map_err(|e| format!("opening NUL failed: {e}"))
    }
}

pub fn spawn(spec: &SpawnSpec, user: &UserInfo) -> Result<Proc, String> {
    let line = final_command_line(spec)?;
    let (out_r, out_w) = make_pipe()?;
    let (err_r, err_w) = make_pipe()?;
    let nul = open_nul()?;
    let cwd_w = spec.cwd.as_ref().map(|c| wide(&c.display().to_string()));
    let cwd_ptr = cwd_w.as_ref().map(|c| PCWSTR(c.as_ptr())).unwrap_or(PCWSTR::null());
    let mut desktop = wide(r"winsta0\default");
    let as_user = matches!(spec.runas, RunAs::CurrentUser | RunAs::CurrentUserElevated);
    let try_breakaway = spec.breakaway && in_job();
    let mut note = None;
    let pi = unsafe {
        let token = if as_user {
            Some(user_token(user.session_id, spec.runas == RunAs::CurrentUserElevated)?)
        } else {
            None
        };
        let mut env: *mut c_void = std::ptr::null_mut();
        let have_env = match &token {
            Some(t) => CreateEnvironmentBlock(&mut env, Some(t.0), false).is_ok(),
            None => false,
        };
        let mut attempt = |breakaway: bool| -> windows::core::Result<PROCESS_INFORMATION> {
            let mut cmd = wide(&line);
            let mut si = STARTUPINFOW::default();
            si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
            si.dwFlags = STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW;
            si.wShowWindow = 0;
            si.hStdInput = nul.0;
            si.hStdOutput = out_w.0;
            si.hStdError = err_w.0;
            let mut pi = PROCESS_INFORMATION::default();
            match &token {
                None => CreateProcessW(
                    PCWSTR::null(),
                    Some(PWSTR(cmd.as_mut_ptr())),
                    None,
                    None,
                    true,
                    creation_flags(false, breakaway),
                    None,
                    cwd_ptr,
                    &si,
                    &mut pi,
                )?,
                Some(t) => {
                    si.lpDesktop = PWSTR(desktop.as_mut_ptr());
                    CreateProcessAsUserW(
                        Some(t.0),
                        PCWSTR::null(),
                        Some(PWSTR(cmd.as_mut_ptr())),
                        None,
                        None,
                        true,
                        creation_flags(have_env, breakaway),
                        if have_env { Some(env as *const c_void) } else { None },
                        cwd_ptr,
                        &si,
                        &mut pi,
                    )?
                }
            }
            Ok(pi)
        };
        let mut result = attempt(try_breakaway);
        if try_breakaway {
            if let Err(e) = &result {
                if e.code() == windows::core::HRESULT::from_win32(ERROR_ACCESS_DENIED_CODE) {
                    note = Some(
                        "The job of the runner forbids breakaway; the process was started inside that job.".to_string(),
                    );
                    result = attempt(false);
                }
            }
        }
        if have_env {
            let _ = DestroyEnvironmentBlock(env);
        }
        let pi = result.map_err(|e| {
            if as_user {
                format!("CreateProcessAsUser failed: {e}")
            } else {
                format!("CreateProcess failed: {e}")
            }
        })?;
        let _ = CloseHandle(pi.hThread);
        pi
    };
    drop(out_w);
    drop(err_w);
    drop(nul);
    Ok(Proc {
        process: Handle(pi.hProcess),
        pid: pi.dwProcessId,
        stdout: Some(out_r),
        stderr: Some(err_r),
        note,
    })
}

const ERROR_ACCESS_DENIED_CODE: u32 = 5;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ti_wrapper_line() {
        let x = Path::new(r"C:\X\Executables\XSudo.exe");
        let l = ti_command_line(x, None, None, "cmd.exe /c \"ver\"");
        assert_eq!(l, r#""C:\X\Executables\XSudo.exe" --TrustedInstaller --NoLogo cmd.exe /c "ver""#);
        let l = ti_command_line(Path::new(r"C:\XSudo.exe"), None, None, "a");
        assert_eq!(l, r#""C:\XSudo.exe" --TrustedInstaller --NoLogo a"#);
    }

    #[test]
    fn work_dir_only_when_it_differs_from_the_process_cwd() {
        let x = Path::new(r"C:\XSudo.exe");
        let same = Path::new(r"C:\X\Executables");
        assert_eq!(
            ti_command_line(x, Some(same), Some(Path::new(r"c:\x\executables\")), "reg.exe"),
            r#""C:\XSudo.exe" --TrustedInstaller --NoLogo reg.exe"#
        );
        assert_eq!(
            ti_command_line(x, Some(same), Some(Path::new(r"C:\Windows\System32")), "reg.exe"),
            r#""C:\XSudo.exe" --TrustedInstaller --NoLogo --WorkDir=C:\X\Executables reg.exe"#
        );
        assert_eq!(
            ti_command_line(x, Some(same), None, "reg.exe"),
            r#""C:\XSudo.exe" --TrustedInstaller --NoLogo --WorkDir=C:\X\Executables reg.exe"#
        );
        assert_eq!(
            ti_command_line(x, Some(Path::new(r"C:\Program Files\X")), None, "reg.exe"),
            r#""C:\XSudo.exe" --TrustedInstaller --NoLogo --WorkDir="C:\Program Files\X" reg.exe"#
        );
        assert_eq!(work_dir_option(Path::new(r"C:\")), r"--WorkDir=C:\");
        assert_eq!(work_dir_option(Path::new(r"C:\a b\")), r#"--WorkDir="C:\a b""#);
    }

    #[test]
    fn creation_flag_combinations() {
        assert_eq!(creation_flags(false, false).0, CREATE_NO_WINDOW.0);
        assert_eq!(
            creation_flags(true, true).0,
            CREATE_NO_WINDOW.0 | CREATE_UNICODE_ENVIRONMENT.0 | CREATE_BREAKAWAY_FROM_JOB.0
        );
        assert_eq!(creation_flags(false, true).0 & CREATE_BREAKAWAY_FROM_JOB.0, CREATE_BREAKAWAY_FROM_JOB.0);
    }

    #[test]
    fn ti_without_xsudo_is_an_error() {
        let spec = SpawnSpec {
            command_line: "a".into(),
            cwd: None,
            runas: RunAs::TrustedInstaller,
            xsudo: None,
            workdir: None,
            breakaway: false,
        };
        assert!(final_command_line(&spec).is_err());
        let spec = SpawnSpec {
            runas: RunAs::System,
            ..spec
        };
        assert_eq!(final_command_line(&spec).unwrap(), "a");
    }

    #[test]
    fn wait_cancelable_interrupts_running_process() {
        let flag = std::env::temp_dir().join(format!(
            "xos-cancel-test-{}.flag",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&flag);
        let spec = SpawnSpec {
            command_line: "cmd.exe /c ping -n 30 127.0.0.1 >nul".into(),
            cwd: None,
            runas: RunAs::System,
            xsudo: None,
            workdir: None,
            breakaway: false,
        };
        let proc = spawn(&spec, &UserInfo::default()).expect("spawn");
        let flag_writer = flag.clone();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            let _ = std::fs::write(&flag_writer, b"cancel");
        });
        let started = std::time::Instant::now();
        let outcome = proc.wait_cancelable(Some(10_000), &flag);
        proc.kill_tree();
        let _ = writer.join();
        let _ = std::fs::remove_file(&flag);
        assert_eq!(outcome, WaitOutcome::Cancelled);
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
    }
}
