use crate::config::{self, IsoSetupConfig};
use crate::hive::OfflineHive;
use crate::job::Ctx;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

use xos_core::github;

pub struct PayloadInput<'a> {
    pub mount_dir: &'a Path,
    pub toolkit_exe: &'a Path,
    pub config: &'a IsoSetupConfig,
    pub apbx: Option<&'a Path>,
    pub toolkit_setup: Option<&'a Path>,
}

pub fn firstlogon_cmd() -> String {
    format!(
        "@echo off\r\nif not exist \"%~dp0{}\" copy /y \"%~dp0{}\" \"%~dp0{}\" >nul 2>nul\r\nstart \"\" /wait \"%~dp0{}\" --iso-firstboot \"%~dp0{}\"\r\n",
        config::FIRSTBOOT_EXE,
        config::TOOLKIT_EXE,
        config::FIRSTBOOT_EXE,
        config::FIRSTBOOT_EXE,
        config::CONFIG_FILE
    )
}

pub fn setupcomplete_line() -> String {
    format!(
        "\"%WINDIR%\\{}\\{}\" --iso-setup-complete \"%WINDIR%\\{}\\{}\"",
        config::PAYLOAD_DIR,
        config::TOOLKIT_EXE,
        config::PAYLOAD_DIR,
        config::CONFIG_FILE
    )
}

pub fn runonce_command() -> String {
    format!("cmd.exe /c \"%WINDIR%\\{}\\{}\"", config::PAYLOAD_DIR, config::FIRSTLOGON_CMD)
}

pub fn write_setupcomplete(mount_dir: &Path) -> Result<()> {
    let dir = mount_dir.join("Windows").join("Setup").join("Scripts");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join("SetupComplete.cmd");
    let line = setupcomplete_line();
    let content = if path.is_file() {
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        if existing.to_ascii_lowercase().contains("--iso-setup-complete") {
            return Ok(());
        }
        let mut out = existing;
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str("\r\n");
        }
        out.push_str(&line);
        out.push_str("\r\n");
        out
    } else {
        format!("@echo off\r\n{line}\r\n")
    };
    std::fs::write(&path, content).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

pub fn write_runonce_fallback(mount_dir: &Path) -> Result<()> {
    let hive_path = mount_dir.join("Windows").join("System32").join("config").join("SOFTWARE");
    let mut hive = OfflineHive::open(&hive_path)?;
    hive.set_string_create(config::RUNONCE_KEY, config::RUNONCE_VALUE, &runonce_command(), true)?;
    hive.save()?;
    Ok(())
}

pub fn write_panther_unattend(mount_dir: &Path, xml: &str) -> Result<()> {
    let dir = mount_dir.join("Windows").join("Panther");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join("unattend.xml");
    std::fs::write(&path, xml).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

pub fn payload_dir_in(mount_dir: &Path) -> PathBuf {
    mount_dir.join("Windows").join(config::PAYLOAD_DIR)
}

pub fn write_payload(input: &PayloadInput) -> Result<()> {
    let dir = payload_dir_in(input.mount_dir);
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    std::fs::copy(input.toolkit_exe, dir.join(config::TOOLKIT_EXE))
        .with_context(|| format!("copying {}", input.toolkit_exe.display()))?;
    std::fs::copy(input.toolkit_exe, dir.join(config::FIRSTBOOT_EXE))
        .with_context(|| format!("copying {} to {}", input.toolkit_exe.display(), config::FIRSTBOOT_EXE))?;
    input.config.save(&dir.join(config::CONFIG_FILE))?;
    if let Some(a) = input.apbx {
        std::fs::copy(a, dir.join(config::APBX_FILE)).with_context(|| format!("copying {}", a.display()))?;
    }
    if let Some(s) = input.toolkit_setup {
        std::fs::copy(s, dir.join(config::TOOLKIT_SETUP_EXE)).with_context(|| format!("copying {}", s.display()))?;
    }
    std::fs::write(dir.join(config::FIRSTLOGON_CMD), firstlogon_cmd())?;
    write_setupcomplete(input.mount_dir)?;
    Ok(())
}

pub type ReleaseAsset = github::InstallerAsset;

pub fn release_lookups(version: &str, beta_build: bool, test_build: bool) -> Vec<(&'static str, String)> {
    let mut out = vec![(github::REPO, github::tag_for(version, beta_build))];
    if test_build {
        out.push((github::REPO, github::tag_for(version, !beta_build)));
    }
    out.push((github::LEGACY_REPO, format!("xos-toolkit-v{version}")));
    out
}

pub fn parse_release_asset(json: &str, repo: &str, tag: &str) -> Option<ReleaseAsset> {
    let tag = github::parse_tag(tag)?;
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    github::installer_asset(v["assets"].as_array()?, tag, repo)
}

fn download_installer(ctx: &Ctx, scratch: &Path) -> Result<PathBuf> {
    let version = xos_core::VERSION;
    ctx.log(&format!("Looking up the XOS {version} installer on GitHub"));
    let mut reached = false;
    let mut found = None;
    let lookups = release_lookups(version, xos_core::build_id::is_beta_build(), xos_core::build_id::build_number() != 0);
    for (repo, tag) in lookups {
        let api = format!("https://api.github.com/repos/{repo}/releases/tags/{tag}");
        let Some(json) = xos_sys::http_get_string_timeout(&api, 30000) else { continue };
        reached = true;
        if let Some(asset) = parse_release_asset(&json, repo, &tag) {
            ctx.log(&format!("Found {} in {repo} release {tag}", asset.name));
            found = Some(asset);
            break;
        }
    }
    let asset = match found {
        Some(a) => a,
        None if reached => anyhow::bail!("GitHub has no verified installer asset for XOS {version}"),
        None => anyhow::bail!("the GitHub release for XOS {version} could not be reached"),
    };
    let bytes = xos_sys::http_get_bytes_timeout(&asset.url, 300000)
        .ok_or_else(|| anyhow::anyhow!("the installer download failed"))?;
    let actual = xos_sys::sha256_hex(&bytes);
    if !actual.eq_ignore_ascii_case(&asset.sha256) {
        anyhow::bail!("the downloaded installer does not match the checksum GitHub published for it");
    }
    let dest = scratch.join(config::TOOLKIT_SETUP_EXE);
    std::fs::create_dir_all(scratch)?;
    std::fs::write(&dest, &bytes)?;
    ctx.log(&format!("Downloaded {} ({} bytes, SHA256 verified)", asset.name, bytes.len()));
    Ok(dest)
}

fn log_installer(ctx: &Ctx, source: &str, path: &Path) {
    let version = xos_playbook::toolkit_setup::file_version(path)
        .map(|v| format!("{}.{}.{}.{}", v[0], v[1], v[2], v[3]))
        .unwrap_or_else(|| "unknown".to_string());
    let sha = std::fs::read(path).map(|b| xos_sys::sha256_hex(&b)).unwrap_or_else(|_| "unreadable".to_string());
    ctx.log(&format!("Toolkit installer from {source}: {} (file version {version}, SHA256 {sha})", path.display()));
}

pub fn find_toolkit_setup(
    ctx: &Ctx,
    explicit: Option<&Path>,
    playbook_dir: Option<&Path>,
    scratch: &Path,
) -> Option<PathBuf> {
    if let Some(p) = explicit {
        if p.is_file() {
            log_installer(ctx, "--toolkit-setup", p);
            return Some(p.to_path_buf());
        }
        ctx.warn(&format!("--toolkit-setup {} does not exist; looking for another installer.", p.display()));
    }
    if let Some(dir) = playbook_dir {
        let p = dir.join("Executables").join(config::TOOLKIT_SETUP_EXE);
        if p.is_file() {
            log_installer(ctx, "the playbook", &p);
            return Some(p);
        }
    }
    match download_installer(ctx, scratch) {
        Ok(p) => {
            log_installer(ctx, "GitHub", &p);
            if xos_core::build_id::build_number() != 0 {
                ctx.log(&format!(
                    "This XOS is build {}, which GitHub does not have; the new system installs release {} first and its first sign-in replaces it with this build.",
                    xos_core::build_id::full_version(),
                    xos_core::VERSION
                ));
            }
            Some(p)
        }
        Err(e) => {
            ctx.warn(&format!("XOS will not be installed on the new system: {e}."));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firstlogon_script() {
        let s = firstlogon_cmd();
        assert!(s.contains("--iso-firstboot \"%~dp0iso-setup.json\""));
        assert!(s.contains("start \"\" /wait \"%~dp0XOS-IsoSetup.exe\""));
        assert!(s.contains("\r\n"));
    }

    #[test]
    fn explicit_installer_wins_over_the_playbook_copy() {
        let root = std::env::temp_dir().join(format!("xos-setup-pick-{}", std::process::id()));
        let exes = root.join("pb").join("Executables");
        std::fs::create_dir_all(&exes).unwrap();
        let in_playbook = exes.join(config::TOOLKIT_SETUP_EXE);
        let explicit = root.join("explicit.exe");
        std::fs::write(&in_playbook, b"playbook").unwrap();
        std::fs::write(&explicit, b"explicit").unwrap();
        let ctx = Ctx::detached();
        let pb = root.join("pb");
        let scratch = root.join("dl");
        let picked = find_toolkit_setup(&ctx, Some(&explicit), Some(&pb), &scratch);
        let fallback = find_toolkit_setup(&ctx, Some(&root.join("missing.exe")), Some(&pb), &scratch);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(picked.as_deref(), Some(explicit.as_path()));
        assert_eq!(fallback.as_deref(), Some(in_playbook.as_path()));
    }

    #[test]
    fn release_asset_parsing() {
        let sha = "a".repeat(64);
        let json = format!(
            "{{\"assets\":[{{\"name\":\"notes.txt\"}},{{\"name\":\"XOS-Toolkit-Setup-1.0.3.exe\",\"browser_download_url\":\"https://github.com/imribiy/xos-toolkit/releases/download/xos-toolkit-v1.0.3/XOS-Toolkit-Setup-1.0.3.exe\",\"digest\":\"sha256:{sha}\"}}]}}"
        );
        let legacy_tag = "xos-toolkit-v1.0.3";
        let a = parse_release_asset(&json, github::LEGACY_REPO, legacy_tag).unwrap();
        assert_eq!(a.name, "XOS-Toolkit-Setup-1.0.3.exe");
        assert_eq!(a.sha256, sha);
        assert!(parse_release_asset(&json, github::REPO, legacy_tag).is_none());
        assert!(parse_release_asset(&json, github::LEGACY_REPO, "xos-toolkit-v1.0.2").is_none(), "an installer of another version");
        assert!(parse_release_asset(&json, github::LEGACY_REPO, "not a tag").is_none());
        assert!(parse_release_asset(&json.replace("sha256:", "md5:"), github::LEGACY_REPO, legacy_tag).is_none());
        assert!(parse_release_asset(&json.replace("github.com/imribiy", "example.com/x"), github::LEGACY_REPO, legacy_tag).is_none());
        assert!(parse_release_asset(&json.replace("releases/download/xos-toolkit-v1.0.3/", "releases/download/xos-toolkit-v1.0.3/ "), github::LEGACY_REPO, legacy_tag).is_none(), "a space in the URL");
        assert!(parse_release_asset(&json.replace("releases/download/xos-toolkit-v1.0.3/", "releases/download/xos-toolkit-v1.0.3/\\r\\n"), github::LEGACY_REPO, legacy_tag).is_none(), "CR/LF in the URL");
        assert!(parse_release_asset("{}", github::LEGACY_REPO, legacy_tag).is_none());
        let new = json
            .replace("xos-toolkit/releases/download/xos-toolkit-v1.0.3/XOS-Toolkit-Setup-1.0.3.exe", "XOS/releases/download/v1.1.1-beta/XOS-Installer-1.1.1-beta.exe")
            .replace("\"XOS-Toolkit-Setup-1.0.3.exe\"", "\"XOS-Installer-1.1.1-beta.exe\"");
        assert_eq!(parse_release_asset(&new, github::REPO, "v1.1.1-beta").unwrap().name, "XOS-Installer-1.1.1-beta.exe");
        assert!(parse_release_asset(&new, github::REPO, "v1.1.1").is_none(), "a beta installer under a stable tag");
    }

    #[test]
    fn a_bad_first_installer_asset_does_not_hide_the_release() {
        let sha = "b".repeat(64);
        let url = "https://github.com/imribiy/XOS/releases/download/v1.1.0/XOS-Installer-1.1.0.exe";
        let json = format!(
            "{{\"assets\":[{{\"name\":\"XOS-Installer-1.1.0.exe\",\"browser_download_url\":\"{url}\"}},{{\"name\":\"XOS-Installer-1.1.0.exe\",\"browser_download_url\":\"{url}\",\"digest\":\"sha256:{sha}\"}}]}}"
        );
        let a = parse_release_asset(&json, github::REPO, "v1.1.0").expect("the second asset is used");
        assert_eq!((a.name.as_str(), a.url.as_str(), a.sha256.as_str()), ("XOS-Installer-1.1.0.exe", url, sha.as_str()));
    }

    #[test]
    fn installer_lookups_follow_the_build_kind() {
        let legacy = (github::LEGACY_REPO, "xos-toolkit-v1.1.0".to_string());
        let stable = (github::REPO, "v1.1.0".to_string());
        let beta = (github::REPO, "v1.1.0-beta".to_string());
        assert_eq!(release_lookups("1.1.0", false, false), vec![stable.clone(), legacy.clone()], "stable release build: never a beta installer");
        assert_eq!(release_lookups("1.1.0", true, false), vec![beta.clone(), legacy.clone()], "beta release build: never a stable installer");
        assert_eq!(release_lookups("1.1.0", false, true), vec![stable.clone(), beta.clone(), legacy.clone()], "stable test build");
        assert_eq!(release_lookups("1.1.0", true, true), vec![beta, stable, legacy], "beta test build");
    }

    #[test]
    fn payload_files_are_written() {
        let tmp = std::env::temp_dir().join(format!("xos-isobuild-payload-test-{}", std::process::id()));
        let mount = tmp.join("mnt");
        std::fs::create_dir_all(&mount).unwrap();
        let exe = tmp.join("fake.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let cfg = IsoSetupConfig {
            schema: config::SCHEMA,
            toolkit_version: "1".into(),
            playbook: "embedded".into(),
            playbook_version: "0".into(),
            options: vec![],
            toolkit_setup: false,
            source_build: 1,
            edition: "x".into(),
            built: "t".into(),
            lab_collect: false,
            local_account: false,
            removed_components: vec![],
            removed_deep: vec![],
            driver_updates_blocked: false,
        };
        write_payload(&PayloadInput { mount_dir: &mount, toolkit_exe: &exe, config: &cfg, apbx: None, toolkit_setup: None })
            .unwrap();
        let dir = payload_dir_in(&mount);
        assert!(dir.join("XOS-Toolkit.exe").is_file());
        assert!(dir.join("XOS-IsoSetup.exe").is_file());
        assert!(dir.join("FirstLogon.cmd").is_file());
        assert_eq!(IsoSetupConfig::load(&dir.join("iso-setup.json")).unwrap(), cfg);
        let cmd = std::fs::read_to_string(dir.join("FirstLogon.cmd")).unwrap();
        assert!(cmd.contains("if not exist \"%~dp0XOS-IsoSetup.exe\" copy /y \"%~dp0XOS-Toolkit.exe\" \"%~dp0XOS-IsoSetup.exe\""));
        assert!(cmd.contains("start \"\" /wait \"%~dp0XOS-IsoSetup.exe\" --iso-firstboot"));
        let sc = mount.join("Windows").join("Setup").join("Scripts").join("SetupComplete.cmd");
        let sc_text = std::fs::read_to_string(&sc).unwrap();
        assert!(sc_text.contains("--iso-setup-complete"));
        write_setupcomplete(&mount).unwrap();
        assert_eq!(std::fs::read_to_string(&sc).unwrap(), sc_text, "idempotent");
        std::fs::write(&sc, "@echo off\r\necho existing").unwrap();
        write_setupcomplete(&mount).unwrap();
        let merged = std::fs::read_to_string(&sc).unwrap();
        assert!(merged.contains("echo existing\r\n") && merged.contains("--iso-setup-complete"));
        assert!(runonce_command().contains("FirstLogon.cmd"));
        write_panther_unattend(&mount, "<unattend/>").unwrap();
        assert_eq!(
            std::fs::read_to_string(mount.join("Windows").join("Panther").join("unattend.xml")).unwrap(),
            "<unattend/>"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
