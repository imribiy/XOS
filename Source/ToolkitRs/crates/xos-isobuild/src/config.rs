use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SCHEMA: u32 = 1;
pub const PAYLOAD_DIR: &str = r"XOS\IsoSetup";
pub const CONFIG_FILE: &str = "iso-setup.json";
pub const APBX_FILE: &str = "playbook.apbx";
pub const TOOLKIT_EXE: &str = "XOS-Toolkit.exe";
pub const FIRSTBOOT_EXE: &str = "XOS-IsoSetup.exe";
pub const TOOLKIT_SETUP_EXE: &str = "XOS-Toolkit-Setup.exe";
pub const FIRSTLOGON_CMD: &str = "FirstLogon.cmd";
pub const STATE_KEY: &str = r"SOFTWARE\XOSToolkit\IsoSetup";
pub const RUNONCE_KEY: &str = r"Microsoft\Windows\CurrentVersion\RunOnce";
pub const RUNONCE_VALUE: &str = "XOS-IsoSetup";
pub const FALLBACK_TASK: &str = "XOS-IsoSetupFallback";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsoSetupConfig {
    pub schema: u32,
    pub toolkit_version: String,
    pub playbook: String,
    pub playbook_version: String,
    pub options: Vec<String>,
    pub toolkit_setup: bool,
    pub source_build: u32,
    pub edition: String,
    pub built: String,
    #[serde(default)]
    pub lab_collect: bool,
    #[serde(default)]
    pub local_account: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_components: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_deep: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub driver_updates_blocked: bool,
}

impl IsoSetupConfig {
    pub fn uses_embedded_playbook(&self) -> bool {
        self.playbook.eq_ignore_ascii_case("embedded")
    }

    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let cfg: Self = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
        anyhow::ensure!(cfg.schema == SCHEMA, "unsupported iso-setup.json schema {}", cfg.schema);
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        std::fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

pub fn installed_payload_dir() -> PathBuf {
    let windir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    windir.join(PAYLOAD_DIR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let cfg = IsoSetupConfig {
            schema: SCHEMA,
            toolkit_version: "1.0.3".into(),
            playbook: "embedded".into(),
            playbook_version: "0.822".into(),
            options: vec!["keep-edge".into()],
            toolkit_setup: true,
            source_build: 26200,
            edition: "Windows 11 Pro".into(),
            built: "2026-12-07T12:00:00Z".into(),
            lab_collect: false,
            local_account: true,
            removed_components: vec!["smb1".into()],
            removed_deep: vec!["edge".into()],
            driver_updates_blocked: true,
        };
        let text = serde_json::to_string(&cfg).unwrap();
        assert_eq!(serde_json::from_str::<IsoSetupConfig>(&text).unwrap(), cfg);
        assert!(cfg.uses_embedded_playbook());
    }
}
