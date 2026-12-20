
use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybookSource {
    Embedded,
    Apbx(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAccount {
    pub user: String,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkipOobe {
    pub input_locale: String,
    pub user_locale: String,
}

#[derive(Debug, Clone)]
pub struct BuildRequest {
    pub source_iso: PathBuf,
    pub output_iso: PathBuf,
    pub edition_index: Option<u32>,
    pub playbook: PlaybookSource,
    pub options: Vec<String>,
    pub local_account: Option<LocalAccount>,
    pub bypass_hardware: bool,
    pub skip_oobe: Option<SkipOobe>,
    pub drivers_dir: Option<PathBuf>,
    pub updates_dir: Option<PathBuf>,
    pub remove_apps_offline: bool,
    pub remove_components: Vec<String>,
    pub remove_deep: Vec<String>,
    pub add_features: Vec<String>,
    pub keep_editions: Vec<u32>,
    pub reset_base: bool,
    pub block_driver_updates: bool,
    pub computer_name: Option<String>,
    pub time_zone: Option<String>,
    pub owner: Option<String>,
    pub organization: Option<String>,
    pub toolkit_setup: Option<PathBuf>,
    pub lab_auto_disk: bool,
    pub lab_collect: bool,
    pub payload_exe: Option<PathBuf>,
}

impl BuildRequest {
    pub fn new(source_iso: impl Into<PathBuf>, output_iso: impl Into<PathBuf>) -> Self {
        Self {
            source_iso: source_iso.into(),
            output_iso: output_iso.into(),
            edition_index: None,
            playbook: PlaybookSource::Embedded,
            options: Vec::new(),
            local_account: None,
            bypass_hardware: false,
            skip_oobe: None,
            drivers_dir: None,
            updates_dir: None,
            remove_apps_offline: false,
            remove_components: Vec::new(),
            remove_deep: Vec::new(),
            add_features: Vec::new(),
            keep_editions: Vec::new(),
            reset_base: false,
            block_driver_updates: false,
            computer_name: None,
            time_zone: None,
            owner: None,
            organization: None,
            toolkit_setup: None,
            lab_auto_disk: false,
            lab_collect: false,
            payload_exe: None,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !xos_playbook::identity::is_elevated() {
            bail!("Building an ISO needs administrator rights (DISM and the ISO mount). Start XOS as administrator.");
        }
        self.validate_inputs()
    }

    pub(crate) fn validate_inputs(&self) -> Result<()> {
        if self.source_iso.as_os_str().is_empty() {
            bail!("No source ISO was chosen.");
        }
        if !self.source_iso.exists() {
            bail!("The source ISO {} does not exist.", self.source_iso.display());
        }
        if self.source_iso.is_file() && !has_ext(&self.source_iso, "iso") {
            bail!("The source {} is not an .iso file.", self.source_iso.display());
        }
        if self.output_iso.as_os_str().is_empty() {
            bail!("No output ISO path was chosen.");
        }
        if !has_ext(&self.output_iso, "iso") {
            bail!("The output file must end in .iso.");
        }
        if same_path(&self.source_iso, &self.output_iso) {
            bail!("The output ISO must not be the source ISO.");
        }
        let out_dir = self.output_dir();
        if !out_dir.is_dir() {
            bail!("The output folder {} does not exist.", out_dir.display());
        }
        if let PlaybookSource::Apbx(p) = &self.playbook {
            if !p.is_file() {
                bail!("The playbook {} does not exist.", p.display());
            }
        }
        for (label, dir) in [("driver", &self.drivers_dir), ("update", &self.updates_dir)] {
            if let Some(d) = dir {
                if !d.is_dir() {
                    bail!("The {} folder {} does not exist.", label, d.display());
                }
            }
        }
        if let Some(s) = &self.toolkit_setup {
            if !s.is_file() {
                bail!("The XOS installer {} does not exist.", s.display());
            }
        }
        if let Some(a) = &self.local_account {
            check_user_name(&a.user)?;
            check_user_vs_computer(&a.user, self.computer_name.as_deref())?;
            if a.password.chars().any(|c| c.is_control()) {
                bail!("The password contains a control character.");
            }
        }
        if let Some(o) = &self.skip_oobe {
            if o.input_locale.trim().is_empty() || o.user_locale.trim().is_empty() {
                bail!("Skipping the setup screens needs a keyboard layout and a region.");
            }
            for v in [&o.input_locale, &o.user_locale] {
                if v.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | '&' | '"')) {
                    bail!("The region or keyboard value '{}' is not valid.", v);
                }
            }
        }
        let unknown = crate::components::unknown_ids(&self.remove_components);
        if !unknown.is_empty() {
            bail!("Unknown Windows component(s): {}.", unknown.join(", "));
        }
        crate::deep::validate(&self.remove_deep, &self.remove_components, &self.options)?;
        let unknown = crate::features::unknown_ids(&self.add_features);
        if !unknown.is_empty() {
            bail!("Unknown Windows feature(s): {}.", unknown.join(", "));
        }
        if let Some(m) = crate::features::conflict(&self.add_features, &self.options) {
            bail!("{m}");
        }
        if let Some(issue) = self.computer_name.as_deref().and_then(crate::unattend::computer_name_issue) {
            bail!("{issue}");
        }
        if let Some(z) = self.time_zone.as_deref().map(str::trim).filter(|z| !z.is_empty()) {
            if !crate::unattend::time_zone_known(z) {
                bail!("'{z}' is not a Windows time zone id on this PC (see tzutil /l).");
            }
        }
        for (what, v) in [("time zone", &self.time_zone), ("owner", &self.owner), ("organization", &self.organization)] {
            if let Some(v) = v {
                if v.len() > 256 || v.chars().any(|c| c.is_control()) {
                    bail!("The {what} value is not valid.");
                }
            }
        }
        if self.edition_index.is_some() && !self.keep_editions.is_empty() {
            bail!("Choose one edition or several editions to keep, not both.");
        }
        if self.keep_editions.contains(&0) {
            bail!("The edition index starts at 1.");
        }
        if self.edition_index == Some(0) {
            bail!("The edition index starts at 1.");
        }
        if !cfg!(debug_assertions) && (self.lab_auto_disk || self.lab_collect || self.payload_exe.is_some()) {
            bail!("The test options are available in debug builds only.");
        }
        Ok(())
    }

    pub fn output_dir(&self) -> PathBuf {
        match self.output_iso.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        }
    }
}

fn has_ext(p: &Path, ext: &str) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
    }
}

pub fn check_user_name(name: &str) -> Result<()> {
    let n = name.trim();
    if n.is_empty() {
        bail!("The local account needs a user name.");
    }
    if n != name {
        bail!("The user name must not start or end with a space.");
    }
    if name.chars().count() > 20 {
        bail!("The user name is longer than 20 characters.");
    }
    if name.chars().any(|c| c.is_control() || "\"/\\[]:;|=,+*?<>@".contains(c)) {
        bail!("The user name contains a character Windows does not allow: \" / \\ [ ] : ; | = , + * ? < > @");
    }
    if name.chars().all(|c| c == '.' || c == ' ') {
        bail!("The user name cannot be only periods or spaces.");
    }
    if name.ends_with('.') {
        bail!("The user name cannot end with a period.");
    }
    let lower = name.to_ascii_lowercase();
    if ["administrator", "guest", "defaultaccount", "wdagutilityaccount", "system"].contains(&lower.as_str()) {
        bail!("The user name '{}' is reserved by Windows.", name);
    }
    Ok(())
}

pub fn check_user_vs_computer(user: &str, computer_name: Option<&str>) -> Result<()> {
    let u = user.trim();
    if let Some(pc) = computer_name.map(str::trim).filter(|s| !s.is_empty()) {
        if !u.is_empty() && u.eq_ignore_ascii_case(pc) {
            bail!("The user name and computer name cannot be the same.");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_names() {
        assert!(check_user_name("Alex").is_ok());
        assert!(check_user_name("a b").is_ok());
        assert!(check_user_name("").is_err());
        assert!(check_user_name("a/b").is_err());
        assert!(check_user_name("a@b").is_err());
        assert!(check_user_name("...").is_err());
        assert!(check_user_name("alex.").is_err());
        assert!(check_user_name(" x").is_err());
        assert!(check_user_name("Administrator").is_err());
        assert!(check_user_name(&"x".repeat(21)).is_err());
        assert!(check_user_vs_computer("Alex", Some("alex")).is_err());
        assert!(check_user_vs_computer("Alex", Some("XOS-PC")).is_ok());
        assert!(check_user_vs_computer("Alex", None).is_ok());
    }

    #[test]
    fn input_validation() {
        let mut r = BuildRequest::new("C:\\does-not-exist.iso", "C:\\out.iso");
        assert!(r.validate_inputs().is_err());
        r.source_iso = std::env::current_exe().unwrap();
        assert!(r.validate_inputs().is_err(), "an exe is not an iso");
        r.source_iso = std::env::temp_dir();
        r.output_iso = std::env::temp_dir().join("xos-test.txt");
        assert!(r.validate_inputs().is_err());
        r.output_iso = std::env::temp_dir().join("xos-test.iso");
        assert!(r.validate_inputs().is_ok());
        r.local_account = Some(LocalAccount { user: "a|b".into(), password: String::new() });
        assert!(r.validate_inputs().is_err());
        r.local_account = None;
        r.edition_index = Some(0);
        assert!(r.validate_inputs().is_err());
        r.edition_index = None;
        r.payload_exe = Some(PathBuf::from("C:\\payload.exe"));
        assert_eq!(r.validate_inputs().is_ok(), cfg!(debug_assertions));
    }
}
