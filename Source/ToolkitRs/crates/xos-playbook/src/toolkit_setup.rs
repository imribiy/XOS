use std::path::{Path, PathBuf};

pub const SETUP_EXE: &str = "XOS-Toolkit-Setup.exe";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupDecision {
    NotApplicable,
    SkipHost,
    SkipInstalledIsNewer,
    Run,
}

pub fn is_setup_step(exe: &str) -> bool {
    exe.rsplit(['\\', '/'])
        .next()
        .map(|n| n.eq_ignore_ascii_case(SETUP_EXE))
        .unwrap_or(false)
}

pub fn decide(
    exe: &str,
    present_in_payload: bool,
    installed: Option<[u16; 4]>,
    bundled: Option<[u16; 4]>,
) -> SetupDecision {
    if !is_setup_step(exe) {
        return SetupDecision::NotApplicable;
    }
    if !present_in_payload {
        return SetupDecision::SkipHost;
    }
    match (installed, bundled) {
        (Some(i), Some(b)) if i >= b => SetupDecision::SkipInstalledIsNewer,
        _ => SetupDecision::Run,
    }
}

pub fn skip_text(d: SetupDecision) -> Option<&'static str> {
    match d {
        SetupDecision::SkipHost => Some("XOS Toolkit is the host of this run; installer step skipped"),
        SetupDecision::SkipInstalledIsNewer => {
            Some("The installed XOS Toolkit is not older than the bundled installer; installer step skipped")
        }
        _ => None,
    }
}

pub fn file_version(path: &Path) -> Option<[u16; 4]> {
    xos_core::build_id::file_version(path)
}

pub fn installed_toolkit_exe() -> PathBuf {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
    PathBuf::from(pf).join("XOS Toolkit").join("XOS-Toolkit.exe")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_table() {
        assert_eq!(decide("reg.exe", true, None, None), SetupDecision::NotApplicable);
        assert_eq!(decide(SETUP_EXE, false, None, None), SetupDecision::SkipHost);
        assert_eq!(decide("xos-toolkit-setup.EXE", false, Some([1, 0, 0, 0]), None), SetupDecision::SkipHost);
        assert_eq!(
            decide(SETUP_EXE, true, Some([1, 0, 1, 0]), Some([1, 0, 0, 0])),
            SetupDecision::SkipInstalledIsNewer
        );
        assert_eq!(
            decide(SETUP_EXE, true, Some([1, 0, 0, 0]), Some([1, 0, 0, 0])),
            SetupDecision::SkipInstalledIsNewer
        );
        assert_eq!(decide(SETUP_EXE, true, Some([0, 9, 0, 0]), Some([1, 0, 0, 0])), SetupDecision::Run);
        assert_eq!(decide(SETUP_EXE, true, None, Some([1, 0, 0, 0])), SetupDecision::Run);
        assert_eq!(decide(SETUP_EXE, true, Some([1, 0, 0, 0]), None), SetupDecision::Run);
        assert!(skip_text(SetupDecision::SkipHost).unwrap().contains("host of this run"));
        assert!(skip_text(SetupDecision::Run).is_none());
    }

    #[test]
    fn step_detection_ignores_directories() {
        assert!(is_setup_step(r"C:\x\XOS-Toolkit-Setup.exe"));
        assert!(!is_setup_step("XOS-Toolkit.exe"));
    }
}
