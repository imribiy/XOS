use super::wildcard;
use super::{ActionResult, ExecCtx, Failure};
use crate::model::{ActionKind, ServiceOp};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
    StartServiceW, SC_HANDLE, SC_MANAGER_CONNECT, SERVICE_CONTROL_CONTINUE, SERVICE_CONTROL_PAUSE,
    SERVICE_CONTROL_STOP, SERVICE_STATUS, SERVICE_STOPPED,
};
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_ENUMERATE_SUB_KEYS, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY};
use winreg::RegKey;

const SERVICES_KEY: &str = r"SYSTEM\CurrentControlSet\Services";
const DELETE_ACCESS: u32 = 0x0001_0000;
const STOP_ACCESS: u32 = 0x0020;
const START_ACCESS: u32 = 0x0010;
const PAUSE_ACCESS: u32 = 0x0040;
const QUERY_ACCESS: u32 = 0x0004;

pub fn services_key_path(name: &str) -> String {
    format!(r"HKLM\{}\{}", SERVICES_KEY, name)
}

fn services_root() -> Option<RegKey> {
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(SERVICES_KEY, KEY_READ | KEY_ENUMERATE_SUB_KEYS | KEY_WOW64_64KEY)
        .ok()
}

pub fn matching_services(pattern: &str) -> Vec<String> {
    let Some(root) = services_root() else {
        return Vec::new();
    };
    root.enum_keys()
        .filter_map(|k| k.ok())
        .filter(|name| wildcard::matches(pattern, name))
        .collect()
}

struct Scm(SC_HANDLE);

impl Drop for Scm {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn open_service(name: &str, access: u32) -> Result<Option<(Scm, Scm)>, String> {
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT)
            .map_err(|e| format!("OpenSCManager failed: {e}"))?;
        let scm = Scm(scm);
        let wname: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        match OpenServiceW(scm.0, PCWSTR(wname.as_ptr()), access) {
            Ok(h) => Ok(Some((scm, Scm(h)))),
            Err(e) => {
                let code = (e.code().0 as u32) & 0xFFFF;
                if code == 1060 {
                    Ok(None)
                } else {
                    Err(format!("OpenService '{}' failed: {}", name, e))
                }
            }
        }
    }
}

fn wait_stopped(h: &Scm, timeout: Duration) -> bool {
    let start = Instant::now();
    loop {
        let mut st = SERVICE_STATUS::default();
        unsafe {
            if QueryServiceStatus(h.0, &mut st).is_err() {
                return false;
            }
        }
        if st.dwCurrentState == SERVICE_STOPPED {
            return true;
        }
        if start.elapsed() > timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn control(name: &str, op: ServiceOp) -> Result<(), String> {
    let access = match op {
        ServiceOp::Stop => STOP_ACCESS | QUERY_ACCESS,
        ServiceOp::Start => START_ACCESS | QUERY_ACCESS,
        _ => PAUSE_ACCESS | QUERY_ACCESS,
    };
    let Some((_scm, svc)) = open_service(name, access)? else {
        return Ok(());
    };
    unsafe {
        match op {
            ServiceOp::Start => StartServiceW(svc.0, None).or_else(|e| {
                if (e.code().0 as u32) & 0xFFFF == 1056 {
                    Ok(())
                } else {
                    Err(e)
                }
            }),
            ServiceOp::Stop => {
                let mut st = SERVICE_STATUS::default();
                let r = ControlService(svc.0, SERVICE_CONTROL_STOP, &mut st).or_else(|e| {
                    if (e.code().0 as u32) & 0xFFFF == 1062 {
                        Ok(())
                    } else {
                        Err(e)
                    }
                });
                if r.is_ok() {
                    wait_stopped(&svc, Duration::from_secs(30));
                }
                r
            }
            ServiceOp::Pause => {
                let mut st = SERVICE_STATUS::default();
                ControlService(svc.0, SERVICE_CONTROL_PAUSE, &mut st)
            }
            _ => {
                let mut st = SERVICE_STATUS::default();
                ControlService(svc.0, SERVICE_CONTROL_CONTINUE, &mut st)
            }
        }
    }
    .map_err(|e| format!("{:?} of '{}' failed: {}", op, name, e))
}

fn delete(name: &str) -> Result<(), String> {
    let Some((_scm, svc)) = open_service(name, DELETE_ACCESS | STOP_ACCESS | QUERY_ACCESS)? else {
        return Ok(());
    };
    unsafe {
        let mut st = SERVICE_STATUS::default();
        if ControlService(svc.0, SERVICE_CONTROL_STOP, &mut st).is_ok() {
            wait_stopped(&svc, Duration::from_secs(30));
        }
        match DeleteService(svc.0) {
            Ok(()) => Ok(()),
            Err(e) if (e.code().0 as u32) & 0xFFFF == 1072 => Ok(()),
            Err(e) => Err(format!("DeleteService '{}' failed: {}", name, e)),
        }
    }
}

pub struct StartError {
    pub denied: bool,
    pub text: String,
}

fn start_error(e: &std::io::Error) -> StartError {
    if super::is_access_denied(e) {
        StartError {
            denied: true,
            text: "[UnauthorizedAccessException] Attempted to perform an unauthorized operation.".to_string(),
        }
    } else {
        StartError {
            denied: false,
            text: format!("[IOException] {}", e),
        }
    }
}

fn set_start(name: &str, startup: u32) -> Result<(), StartError> {
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(format!(r"{}\{}", SERVICES_KEY, name), KEY_SET_VALUE | KEY_WOW64_64KEY)
        .map_err(|e| start_error(&e))?;
    key.set_value("Start", &startup).map_err(|e| start_error(&e))
}

pub fn check_change_args(operation: ServiceOp, startup: Option<u32>) -> Result<(), String> {
    if operation == ServiceOp::Change && startup.is_none() {
        Err("ServiceAction change needs a startup value.".to_string())
    } else {
        Ok(())
    }
}

pub fn run(ctx: &ExecCtx, kind: &ActionKind) -> ActionResult {
    let ActionKind::Service {
        name,
        operation,
        startup,
    } = kind
    else {
        return Err(Failure::new("not a service action"));
    };
    check_change_args(*operation, *startup).map_err(Failure::new)?;
    let matches = matching_services(name);
    let verb = match operation {
        ServiceOp::Change => "Changing",
        ServiceOp::Delete => "Deleting",
        ServiceOp::Start => "Starting",
        ServiceOp::Stop => "Stopping",
        ServiceOp::Continue => "Continuing",
        ServiceOp::Pause => "Pausing",
    };
    ctx.log.info(&format!("{} services matching '{}'...", verb, name));
    if matches.is_empty() {
        ctx.log.info(&format!("No services matching '{}' found.", name));
        return Ok(());
    }
    let mut failures = super::FailureSet::default();
    for svc in matches {
        let summary = format!("ServiceAction failed for service '{}'.", svc);
        let r = match operation {
            ServiceOp::Change => {
                ctx.log
                    .info(&format!("Seting value 'Start' in key '{}'...", services_key_path(&svc)));
                set_start(&svc, startup.unwrap_or(4)).map_err(|e| {
                    if e.denied {
                        Failure::access_denied(summary.clone(), e.text)
                    } else {
                        Failure::with_detail(summary.clone(), e.text)
                    }
                })
            }
            ServiceOp::Delete => delete(&svc).map_err(|m| Failure::with_detail(summary.clone(), m)),
            other => control(&svc, *other).map_err(|m| Failure::with_detail(summary.clone(), m)),
        };
        if let Err(f) = r {
            failures.push(ctx, f);
        }
    }
    failures.finish(ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_path_text() {
        assert_eq!(
            services_key_path("dmwappushservice"),
            r"HKLM\SYSTEM\CurrentControlSet\Services\dmwappushservice"
        );
    }

    #[test]
    fn change_without_startup_is_a_failure() {
        assert!(check_change_args(ServiceOp::Change, None).is_err());
        assert!(check_change_args(ServiceOp::Change, Some(4)).is_ok());
        assert!(check_change_args(ServiceOp::Delete, None).is_ok());
    }

    #[test]
    fn start_write_denied_is_flagged() {
        assert!(start_error(&std::io::Error::from_raw_os_error(5)).denied);
        assert!(!start_error(&std::io::Error::from_raw_os_error(2)).denied);
    }
}
