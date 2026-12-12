use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::Mutex;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, CreateDesktopW, OpenDesktopW, OpenInputDesktop, SetThreadDesktop, SwitchDesktop, DESKTOP_CONTROL_FLAGS,
    DESKTOP_ACCESS_FLAGS, HDESK,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE,
};

const GENERIC_ALL: u32 = 0x1000_0000;
const DESKTOP_NAME: PCWSTR = w!("XOS-IsoSetup");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
const GUARD_EXE: &str = "XOS-IsoDesktopGuard.exe";

struct Held {
    original: isize,
    ours: isize,
    guard: Child,
}

static HELD: Mutex<Option<Held>> = Mutex::new(None);

fn lock() -> std::sync::MutexGuard<'static, Option<Held>> {
    HELD.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn enter() -> bool {
    let mut held = lock();
    if held.is_some() {
        return true;
    }
    unsafe {
        let original = match OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(GENERIC_ALL)) {
            Ok(d) => d,
            Err(e) => {
                crate::firstboot::log_line(&format!("Own desktop skipped: OpenInputDesktop failed: {e}"));
                return false;
            }
        };
        let ours = match CreateDesktopW(DESKTOP_NAME, PCWSTR::null(), None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL, None) {
            Ok(d) => d,
            Err(e) => {
                crate::firstboot::log_line(&format!("Own desktop skipped: CreateDesktop failed: {e}"));
                let _ = CloseDesktop(original);
                return false;
            }
        };
        if let Err(e) = SetThreadDesktop(ours) {
            crate::firstboot::log_line(&format!("Own desktop skipped: SetThreadDesktop failed: {e}"));
            let _ = CloseDesktop(ours);
            let _ = CloseDesktop(original);
            return false;
        }
        let Some(mut guard) = spawn_guard() else {
            crate::firstboot::log_line("Own desktop skipped: the desktop guard could not be started");
            let _ = SetThreadDesktop(original);
            let _ = CloseDesktop(ours);
            let _ = CloseDesktop(original);
            return false;
        };
        if let Err(e) = SwitchDesktop(ours) {
            crate::firstboot::log_line(&format!("Own desktop skipped: SwitchDesktop failed: {e}"));
            let _ = guard.kill();
            let _ = guard.wait();
            let _ = SetThreadDesktop(original);
            let _ = CloseDesktop(ours);
            let _ = CloseDesktop(original);
            return false;
        }
        *held = Some(Held { original: original.0 as isize, ours: ours.0 as isize, guard });
    }
    crate::firstboot::log_line("Showing the setup screen on its own desktop");
    true
}

pub fn leave() {
    let Some(h) = lock().take() else { return };
    let mut guard = h.guard;
    unsafe {
        let original = HDESK(h.original as *mut core::ffi::c_void);
        let ours = HDESK(h.ours as *mut core::ffi::c_void);
        let switched = SwitchDesktop(original);
        let _ = CloseDesktop(ours);
        match switched {
            Ok(()) => crate::firstboot::log_line("Back on the default desktop"),
            Err(e) => {
                crate::firstboot::log_line(&format!("Switching back to the input desktop failed: {e}"));
                switch_default();
            }
        }
    }
    let _ = guard.kill();
    let _ = guard.wait();
}

fn switch_default() {
    unsafe {
        if let Ok(d) = OpenDesktopW(w!("Default"), DESKTOP_CONTROL_FLAGS(0), false, GENERIC_ALL) {
            let _ = SwitchDesktop(d);
            let _ = CloseDesktop(d);
        }
    }
}

pub struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        leave();
    }
}

fn filetime_u64(t: FILETIME) -> u64 {
    ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64
}

fn process_creation_time(h: windows::Win32::Foundation::HANDLE) -> Option<u64> {
    let (mut created, mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetProcessTimes(h, &mut created, &mut exited, &mut kernel, &mut user).ok()? };
    Some(filetime_u64(created))
}

fn guard_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = match exe.parent() {
        Some(d) if exe.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case(xos_isobuild::config::FIRSTBOOT_EXE)).unwrap_or(false) => d.to_path_buf(),
        _ => std::env::temp_dir(),
    };
    let target = dir.join(GUARD_EXE);
    match std::fs::copy(&exe, &target) {
        Ok(_) => Some(target),
        Err(e) if target.is_file() => {
            crate::firstboot::log_line(&format!("Desktop guard copy not refreshed ({e}); using the existing one"));
            Some(target)
        }
        Err(e) => {
            crate::firstboot::log_line(&format!("Desktop guard copy failed: {e}"));
            None
        }
    }
}

fn spawn_guard() -> Option<Child> {
    use std::os::windows::process::CommandExt;
    let exe = guard_exe()?;
    let pid = std::process::id().to_string();
    let created = unsafe { process_creation_time(GetCurrentProcess()) }?.to_string();
    let go = |flags: u32| {
        std::process::Command::new(&exe)
            .arg("--iso-desktop-guard")
            .arg(&pid)
            .arg(&created)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    match go(DETACHED_PROCESS | CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB) {
        Ok(c) => Some(c),
        Err(e) => {
            crate::firstboot::log_line(&format!("Desktop guard could not break away from the job ({e}); starting it inside the job"));
            match go(DETACHED_PROCESS | CREATE_NO_WINDOW) {
                Ok(c) => Some(c),
                Err(e) => {
                    crate::firstboot::log_line(&format!("Desktop guard could not be started: {e}"));
                    None
                }
            }
        }
    }
}

pub fn guard_main(args: &[String]) -> i32 {
    let Some(pid) = args.first().and_then(|p| p.parse::<u32>().ok()) else { return 4 };
    let Some(created) = args.get(1).and_then(|p| p.parse::<u64>().ok()) else { return 4 };
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            if process_creation_time(h) == Some(created) {
                WaitForSingleObject(h, INFINITE);
            }
            let _ = CloseHandle(h);
        }
    }
    switch_default();
    0
}
