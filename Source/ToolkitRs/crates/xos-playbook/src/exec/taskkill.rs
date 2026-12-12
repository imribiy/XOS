use super::wildcard;
use super::{ActionResult, ExecCtx, Failure};
use std::time::{Duration, Instant};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};

const SYNCHRONIZE: u32 = 0x0010_0000;

#[derive(Debug, Clone)]
pub struct Found {
    pub name: String,
    pub pid: u32,
}

pub fn image_stem(exe: &str) -> &str {
    exe.strip_suffix(".exe")
        .or_else(|| exe.strip_suffix(".EXE"))
        .unwrap_or(exe)
}

pub fn name_matches(pattern: &str, exe_file: &str) -> bool {
    wildcard::matches(pattern, image_stem(exe_file))
}

pub fn path_matches(contains: Option<&str>, image_path: Option<&str>) -> bool {
    match contains {
        None => true,
        Some(needle) => image_path
            .map(|p| p.to_lowercase().contains(&needle.to_lowercase()))
            .unwrap_or(false),
    }
}

fn image_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 2048];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

pub fn find(pattern: &str, contains: Option<&str>) -> Vec<Found> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut entry).is_ok();
        let own = std::process::id();
        while ok {
            let end = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let file = String::from_utf16_lossy(&entry.szExeFile[..end]);
            if entry.th32ProcessID != own && entry.th32ProcessID != 0 && name_matches(pattern, &file) {
                if contains.is_none() || path_matches(contains, image_path(entry.th32ProcessID).as_deref()) {
                    out.push(Found {
                        name: image_stem(&file).to_string(),
                        pid: entry.th32ProcessID,
                    });
                }
            }
            ok = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

fn kill_all(found: &[Found], wait: Duration) -> bool {
    let mut handles: Vec<HANDLE> = Vec::new();
    let mut all_ok = true;
    unsafe {
        for f in found {
            match OpenProcess(
                windows::Win32::System::Threading::PROCESS_ACCESS_RIGHTS(PROCESS_TERMINATE.0 | SYNCHRONIZE),
                false,
                f.pid,
            ) {
                Ok(h) => {
                    if TerminateProcess(h, 1).is_err() {
                        all_ok = false;
                    }
                    handles.push(h);
                }
                Err(_) => all_ok = false,
            }
        }
        let start = Instant::now();
        for h in &handles {
            let left = wait.saturating_sub(start.elapsed());
            if WaitForSingleObject(*h, left.as_millis() as u32) != WAIT_OBJECT_0 {
                all_ok = false;
            }
            let _ = CloseHandle(*h);
        }
    }
    all_ok
}

pub fn run(ctx: &ExecCtx, name: &str, path_contains: Option<&str>) -> ActionResult {
    for attempt in 0..2 {
        ctx.log.info(&format!("Killing processes matching '{}'...", name));
        let found = find(name, path_contains);
        if !found.is_empty() {
            ctx.log.info("Processes:");
            for f in &found {
                ctx.log.info(&format!("{} - {}", f.name, f.pid));
            }
        }
        if found.is_empty() || kill_all(&found, Duration::from_secs(5)) {
            return Ok(());
        }
        if attempt == 0 {
            ctx.log.warning("Task kill timeout exceeded.");
            ctx.log.warning("Action detected as unsuccessful. Retrying...");
        }
    }
    if find(name, path_contains).is_empty() {
        return Ok(());
    }
    Err(Failure::new(format!("TaskKillAction failed to kill processes matching '{}'.", name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_without_exe() {
        assert!(name_matches("explorer", "explorer.exe"));
        assert!(name_matches("msteams*", "ms-teams.exe") == false);
        assert!(name_matches("msteams*", "MSTeams.exe"));
        assert!(name_matches("setup", "setup.exe"));
        assert!(!name_matches("setup", "setup2.exe"));
    }

    #[test]
    fn path_filter() {
        assert!(path_matches(None, None));
        assert!(path_matches(Some(r"\Edge"), Some(r"C:\Program Files (x86)\Microsoft\Edge\Application\setup.exe")));
        assert!(!path_matches(Some(r"\Edge"), Some(r"C:\Windows\setup.exe")));
        assert!(!path_matches(Some(r"\Edge"), None));
    }
}
