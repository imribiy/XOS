use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use xos_core::github::{self, InstallerAsset};
use xos_core::host::{Host, Icon};
use xos_core::log;
use xos_playbook::state::compare_versions;
use xos_playbook::{PayloadSource, PlaybookConf};

pub const OFFER_BUTTONS: [&str; 3] = ["Skip this version", "Later", "Open XOS Setup"];
const TITLE: &str = "XOS playbook update";

#[derive(Clone, Debug, PartialEq)]
pub struct PlaybookRelease {
    pub version: String,
    pub beta: bool,
    pub asset: InstallerAsset,
}

impl PlaybookRelease {
    pub fn label(&self) -> String {
        format!("v{}{}", self.version, if self.beta { " Beta" } else { "" })
    }
}

static NEWEST: Mutex<Option<PlaybookRelease>> = Mutex::new(None);
static TOOLKIT_UPDATE: Mutex<Option<String>> = Mutex::new(None);

pub fn set_toolkit_update(version_text: Option<String>) {
    *TOOLKIT_UPDATE.lock().unwrap() = version_text;
}

pub fn toolkit_update() -> Option<String> {
    TOOLKIT_UPDATE.lock().unwrap().clone()
}

pub fn newest() -> Option<PlaybookRelease> {
    NEWEST.lock().unwrap().clone()
}

pub fn newer_than(version: &str) -> Option<PlaybookRelease> {
    newest().filter(|r| compare_versions(&r.version, version) == Ordering::Greater)
}

pub fn forget() {
    *NEWEST.lock().unwrap() = None;
    set_toolkit_update(None);
}

pub fn pick(releases: &[serde_json::Value], beta_channel: bool) -> Option<PlaybookRelease> {
    let mut best: Option<((u32, u32), PlaybookRelease)> = None;
    for r in releases {
        if r["draft"].as_bool().unwrap_or(true) {
            continue;
        }
        let Some(tag) = r["tag_name"].as_str().and_then(github::parse_playbook_tag) else { continue };
        let beta = r["prerelease"].as_bool().unwrap_or(true) || tag.beta;
        if beta && !beta_channel {
            continue;
        }
        if best.as_ref().is_some_and(|(v, _)| *v >= tag.version) {
            continue;
        }
        let Some(asset) = r["assets"].as_array().and_then(|a| github::playbook_asset(a, &tag, github::REPO)) else { continue };
        best = Some((tag.version, PlaybookRelease { version: tag.text.clone(), beta, asset }));
    }
    best.map(|(_, r)| r)
}

pub fn remember(json: Option<&str>, beta_channel: bool) -> Result<Option<PlaybookRelease>, String> {
    let channel = if beta_channel { "beta" } else { "stable" };
    match github::release_list(json) {
        Ok(list) => {
            let found = pick(&list, beta_channel);
            match &found {
                Some(r) => log::log(&format!("[UPDATE] playbook, {channel} channel: newest published is {}", r.label())),
                None => log::log(&format!("[UPDATE] playbook, {channel} channel: no playbook release published")),
            }
            *NEWEST.lock().unwrap() = found.clone();
            Ok(found)
        }
        Err(e) => {
            log::log(&format!("[UPDATE] playbook, {channel} channel: check failed: {e}"));
            Err(e)
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub version: String,
    pub label: String,
    pub built_in: bool,
    pub beta: bool,
}

pub fn offer_for(installed: &str, built_in: &str, published: Option<&PlaybookRelease>, skipped: Option<&str>) -> Option<Offer> {
    let online = published.filter(|r| compare_versions(&r.version, built_in) == Ordering::Greater);
    let offer = match online {
        Some(r) => Offer { version: r.version.clone(), label: r.label(), built_in: false, beta: r.beta },
        None => Offer { version: built_in.to_string(), label: format!("v{built_in}"), built_in: true, beta: false },
    };
    let newer = compare_versions(&offer.version, installed) == Ordering::Greater;
    (newer && skipped != Some(offer.version.as_str())).then_some(offer)
}

pub fn offer_text(offer: &Offer, installed: &str) -> String {
    let source = if offer.built_in {
        "The new one is built into this XOS version."
    } else {
        "XOS Setup can download the new one from GitHub."
    };
    let beta = if offer.beta {
        "\n\nThis is a developer beta: tested only in virtual machines, so expect bugs."
    } else {
        ""
    };
    format!(
        "XOS playbook {} is available. This PC has v{installed}. {source}{beta}\n\nOpen XOS Setup: choose your options there and start the upgrade yourself. Nothing is applied before that.\nLater: ask again at the next start.\nSkip this version: do not ask about {} again.",
        offer.label, offer.label
    )
}

pub fn current_offer(skipped: Option<&str>) -> Option<(Offer, String)> {
    let installed = xos_playbook::state::installed_version()?;
    let conf = xos_playbook::embedded_conf().ok()?;
    let offer = offer_for(&installed, &conf.version, newest().as_ref(), skipped)?;
    Some((offer, installed))
}

pub fn offer_at_startup(host: &dyn Host, skipped: Option<&str>) -> Option<String> {
    if xos_core::app_state::is_busy() || xos_playbook::host::attach_latest().is_some_and(|h| h.is_running()) {
        return None;
    }
    let (offer, installed) = current_offer(skipped)?;
    log::log(&format!("[UPDATE] playbook {} offered, installed v{installed}", offer.label));
    match host.choose(&offer_text(&offer, &installed), TITLE, &OFFER_BUTTONS, Icon::Question) {
        Some(2) => {
            log::log(&format!("[UPDATE] user opened XOS Setup for playbook {}", offer.label));
            host.navigate("Setup");
            None
        }
        Some(0) => {
            log::log(&format!("[UPDATE] user skipped playbook {}", offer.label));
            Some(offer.version)
        }
        _ => {
            log::log(&format!("[UPDATE] user postponed playbook {}", offer.label));
            None
        }
    }
}

fn download_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(|d| d.join("Playbook"))
}

fn check_identity(conf: &PlaybookConf, version: &str) -> Result<(), String> {
    let own = xos_playbook::embedded_conf().map_err(|e| format!("The built-in playbook could not be read: {e:#}"))?;
    if !conf.unique_id.eq_ignore_ascii_case(&own.unique_id) {
        return Err("The downloaded file is not the XOS playbook, so it was not loaded.".into());
    }
    if compare_versions(&conf.version, version) != Ordering::Equal {
        return Err(format!("The downloaded playbook says it is v{}, not v{version}, so it was not loaded.", conf.version));
    }
    Ok(())
}

fn staging_in(dir: &Path) -> PathBuf {
    dir.join("New")
}

fn stage(dir: &Path, asset: &InstallerAsset, bytes: &[u8]) -> Result<PathBuf, String> {
    let actual = xos_sys::sha256_hex(bytes);
    if !actual.eq_ignore_ascii_case(&asset.sha256) {
        log::log(&format!("[UPDATE] FAILED: {} SHA256 {actual}, GitHub says {}", asset.name, asset.sha256));
        return Err("The downloaded playbook does not match the checksum GitHub published for it, so it was not loaded.".into());
    }
    let staging = staging_in(dir);
    if staging.exists() {
        std::fs::remove_dir_all(&staging).map_err(|e| format!("Could not empty {}: {e}", staging.display()))?;
    }
    std::fs::create_dir_all(&staging).map_err(|e| format!("Could not create {}: {e}", staging.display()))?;
    let path = staging.join(&asset.name);
    std::fs::write(&path, bytes).map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    let written = std::fs::read(&path).map_err(|e| format!("Could not read back {}: {e}", path.display()))?;
    if !xos_sys::sha256_hex(&written).eq_ignore_ascii_case(&asset.sha256) {
        let _ = std::fs::remove_file(&path);
        return Err("The saved playbook changed after the download, so it was not loaded.".into());
    }
    Ok(path)
}

fn keep(dir: &Path, staged: &Path, asset: &InstallerAsset) -> Result<PathBuf, String> {
    let path = dir.join(&asset.name);
    std::fs::rename(staged, &path).map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = entry.path();
        if old != path && old.is_file() {
            let _ = std::fs::remove_file(old);
        }
    }
    log::log(&format!("[UPDATE] downloaded {} (SHA256 verified) to {}", asset.name, path.display()));
    Ok(path)
}

pub fn download_to(
    dir: &Path,
    release: &PlaybookRelease,
    read_conf: impl Fn(&PayloadSource) -> anyhow::Result<PlaybookConf>,
) -> Result<(PathBuf, PlaybookConf), String> {
    let bytes = xos_sys::http_get_bytes_timeout(&release.asset.url, 120000)
        .ok_or_else(|| "The download failed. Check the internet connection and try again.".to_string())?;
    let outcome = stage(dir, &release.asset, &bytes).and_then(|staged| {
        let conf = read_conf(&PayloadSource::Apbx(staged.clone()))
            .map_err(|e| format!("The downloaded playbook could not be read. It may need a newer XOS version.\n\n{e:#}"))?;
        check_identity(&conf, &release.version)?;
        Ok((keep(dir, &staged, &release.asset)?, conf))
    });
    let _ = std::fs::remove_dir_all(staging_in(dir));
    outcome
}

pub fn download(
    release: &PlaybookRelease,
    read_conf: impl Fn(&PayloadSource) -> anyhow::Result<PlaybookConf>,
) -> Result<(PathBuf, PlaybookConf), String> {
    let dir = download_dir().ok_or_else(|| "The XOS folder could not be found.".to_string())?;
    download_to(&dir, release, read_conf)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "3db775cce4a2c4aa68fbe80714c41c1f0e369f517bc6acefd6fd6d8c7cc6bfcb";

    fn rel(tag: &str, pre: bool, draft: bool, asset: &str) -> serde_json::Value {
        serde_json::json!({
            "tag_name": tag, "prerelease": pre, "draft": draft,
            "assets": [{
                "name": asset,
                "browser_download_url": format!("https://github.com/imribiy/XOS/releases/download/{tag}/{asset}"),
                "digest": format!("sha256:{SHA}")
            }]
        })
    }

    fn published(version: &str, beta: bool) -> PlaybookRelease {
        PlaybookRelease {
            version: version.into(),
            beta,
            asset: InstallerAsset { name: format!("XOS-Playbook-{version}.apbx"), url: String::new(), sha256: String::new() },
        }
    }

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("xos-playbook-update-{name}-{}", std::process::id()))
    }

    #[test]
    fn channels_and_toolkit_releases() {
        let list = [
            rel("v1.2.0", false, false, "XOS-Installer-1.2.0.exe"),
            rel("playbook-v0.827", false, true, "XOS-Playbook-0.827.apbx"),
            rel("playbook-v0.826-beta", true, false, "XOS-Playbook-0.826-beta.apbx"),
            rel("playbook-v0.825", false, false, "XOS-Playbook-0.825.apbx"),
            rel("playbook-v0.820", false, false, "XOS-Playbook-0.820.apbx"),
        ];
        assert_eq!(pick(&list, false).unwrap().label(), "v0.825");
        assert_eq!(pick(&list, true).unwrap().label(), "v0.826 Beta");
        assert_eq!(pick(&list[..1], true), None);
        let flagged = [rel("playbook-v0.826-beta", false, false, "XOS-Playbook-0.826-beta.apbx")];
        assert_eq!(pick(&flagged, false), None, "a -beta tag is a beta without the flag");
        let wrong = [
            rel("playbook-v0.828", false, false, "XOS-Playbook-0.825.apbx"),
            rel("playbook-v0.825", false, false, "XOS-Playbook-0.825.apbx"),
        ];
        assert_eq!(pick(&wrong, false).unwrap().version, "0.825", "an archive of another version is not offered");
    }

    #[test]
    fn offers_the_newest_of_built_in_and_published() {
        let r = published("0.826", true);
        let o = offer_for("0.824", "0.825", Some(&r), None).unwrap();
        assert_eq!((o.label.as_str(), o.built_in, o.beta), ("v0.826 Beta", false, true));
        assert!(offer_for("0.824", "0.826", Some(&r), None).unwrap().built_in);
        assert_eq!(offer_for("0.826", "0.825", Some(&r), None), None);
        assert_eq!(offer_for("0.830", "0.825", Some(&r), None), None);
        assert_eq!(offer_for("0.824", "0.824", None, None), None);
        assert_eq!(offer_for("0.824", "0.825", Some(&r), Some("0.826")), None);
        assert!(offer_for("0.824", "0.825", Some(&r), Some("0.825")).is_some());
        let text = offer_text(&offer_for("0.824", "0.825", Some(&r), None).unwrap(), "0.824");
        assert!(text.contains("v0.826 Beta is available") && text.contains("This PC has v0.824") && text.contains("developer beta"));
    }

    #[test]
    fn stored_file_must_match_the_digest() {
        let dir = scratch("store");
        let bytes = b"playbook";
        let mut asset = InstallerAsset { name: "XOS-Playbook-0.825.apbx".into(), url: String::new(), sha256: xos_sys::sha256_hex(bytes) };
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.apbx"), b"old").unwrap();
        let staged = stage(&dir, &asset, bytes).unwrap();
        assert!(dir.join("old.apbx").exists(), "the loaded archive stays until the new one is accepted");
        let path = keep(&dir, &staged, &asset).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(!dir.join("old.apbx").exists());
        let again = stage(&dir, &asset, bytes).unwrap();
        assert_eq!(keep(&dir, &again, &asset).unwrap(), path, "the same version can be downloaded again");
        asset.sha256 = SHA.into();
        assert!(stage(&dir, &asset, bytes).is_err());
        assert!(path.exists(), "a bad download leaves the earlier file alone");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn identity_is_checked() {
        let mut conf = xos_playbook::embedded_conf().unwrap();
        let version = conf.version.clone();
        assert!(check_identity(&conf, &version).is_ok());
        assert!(check_identity(&conf, "0.1").is_err());
        conf.unique_id = "00000000-0000-0000-0000-000000000000".into();
        assert!(check_identity(&conf, &version).is_err());
    }

    #[test]
    #[ignore]
    fn live_download_of_a_published_archive() {
        let mut release = published("0.824", true);
        release.asset.url = "https://github.com/imribiy/xos-beta/releases/download/0.824/XOS.V0.824.apbx".into();
        release.asset.sha256 = "1a5e4f27fbc12527edbf1cb1fc97f210e91849cec579da73c6f019070447f991".into();
        let dir = scratch("live");
        let (path, conf) = download_to(&dir, &release, crate::page::read_conf).unwrap();
        assert!(path.is_file());
        assert_eq!(conf.version, "0.824");
        release.version = "0.825".into();
        assert!(download_to(&dir, &release, crate::page::read_conf).unwrap_err().contains("not v0.825"));
        assert!(path.is_file(), "the loaded archive survives a later download that fails its check");
        assert!(!staging_in(&dir).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
