pub const REPO: &str = "imribiy/XOS";
pub const LEGACY_REPO: &str = "imribiy/xos-toolkit";
pub const RELEASES_API: &str = "https://api.github.com/repos/imribiy/XOS/releases?per_page=100";
pub const RELEASES_PAGE: &str = "https://github.com/imribiy/XOS/releases";
pub const NEW_ISSUE_URL: &str = "https://github.com/imribiy/XOS/issues/new";
pub const KOFI_URL: &str = "https://ko-fi.com/imribiy";

pub const BETA_SUFFIX: &str = "-beta";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tag {
    pub version: (u32, u32, u32),
    pub beta: bool,
}

pub fn parse_tag(text: &str) -> Option<Tag> {
    let t = text.trim();
    let t = t.strip_prefix("xos-toolkit-").unwrap_or(t);
    let t = t.strip_prefix('v').or_else(|| t.strip_prefix('V')).unwrap_or(t);
    let lower = t.to_ascii_lowercase();
    let (core, beta) = match lower.strip_suffix(BETA_SUFFIX) {
        Some(c) => (c, true),
        None => (lower.as_str(), false),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    Some(Tag { version: (parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?), beta })
}

pub fn tag_for(version: &str, beta: bool) -> String {
    format!("v{version}{}", if beta { BETA_SUFFIX } else { "" })
}

pub fn installer_asset_name_matches(name: &str, tag: Tag) -> bool {
    let (a, b, c) = tag.version;
    let n = name.to_ascii_lowercase();
    let v = format!("{a}.{b}.{c}");
    n == format!("xos-installer-{v}.exe")
        || n == format!("xos-toolkit-setup-{v}.exe")
        || (tag.beta && n == format!("xos-installer-{v}{BETA_SUFFIX}.exe"))
}

pub fn is_download_of(url: &str, repo: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix(&format!("https://github.com/{}/releases/download/", repo.to_ascii_lowercase())) else {
        return false;
    };
    let segments: Vec<&str> = rest.split('/').collect();
    segments.len() == 2
        && segments.iter().all(|s| !s.is_empty() && *s != "." && *s != "..")
        && rest.bytes().all(|b| (0x21..=0x7e).contains(&b))
        && !rest.contains(['?', '#', '\\', '%'])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallerAsset {
    pub name: String,
    pub url: String,
    pub sha256: String,
}

pub const PLAYBOOK_TAG_PREFIX: &str = "playbook-v";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaybookTag {
    pub version: (u32, u32),
    pub text: String,
    pub beta: bool,
}

pub fn parse_playbook_tag(text: &str) -> Option<PlaybookTag> {
    let lower = text.trim().to_ascii_lowercase();
    let rest = lower.strip_prefix(PLAYBOOK_TAG_PREFIX)?;
    let (core, beta) = match rest.strip_suffix(BETA_SUFFIX) {
        Some(c) => (c, true),
        None => (rest, false),
    };
    let (major, minor) = core.split_once('.')?;
    if [major, minor].iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    Some(PlaybookTag { version: (major.parse().ok()?, minor.parse().ok()?), text: core.to_string(), beta })
}

pub fn playbook_asset_name_matches(name: &str, tag: &PlaybookTag) -> bool {
    let n = name.to_ascii_lowercase();
    n == format!("xos-playbook-{}.apbx", tag.text) || (tag.beta && n == format!("xos-playbook-{}{BETA_SUFFIX}.apbx", tag.text))
}

pub fn playbook_asset(assets: &[serde_json::Value], tag: &PlaybookTag, repo: &str) -> Option<InstallerAsset> {
    verified_asset(assets, repo, |name| playbook_asset_name_matches(name, tag))
}

pub fn release_list(json: Option<&str>) -> Result<Vec<serde_json::Value>, String> {
    let Some(json) = json else {
        return Err("GitHub could not be reached. Check the internet connection and try again.".into());
    };
    match serde_json::from_str::<serde_json::Value>(json) {
        Ok(serde_json::Value::Array(list)) => Ok(list),
        _ => Err("GitHub sent an unexpected answer. Try again later.".into()),
    }
}

pub fn installer_asset(assets: &[serde_json::Value], tag: Tag, repo: &str) -> Option<InstallerAsset> {
    verified_asset(assets, repo, |name| installer_asset_name_matches(name, tag))
}

fn verified_asset(assets: &[serde_json::Value], repo: &str, name_matches: impl Fn(&str) -> bool) -> Option<InstallerAsset> {
    assets.iter().find_map(|a| {
        let name = a["name"].as_str()?;
        if !name_matches(name) {
            return None;
        }
        let url = a["browser_download_url"].as_str()?;
        let digest = a["digest"].as_str()?.to_ascii_lowercase();
        let sha = digest.strip_prefix("sha256:")?;
        if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) || !is_download_of(url, repo) {
            return None;
        }
        Some(InstallerAsset { name: name.to_string(), url: url.to_string(), sha256: sha.to_string() })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_parse() {
        assert_eq!(parse_tag("v1.1.0"), Some(Tag { version: (1, 1, 0), beta: false }));
        assert_eq!(parse_tag("v1.1.1-beta"), Some(Tag { version: (1, 1, 1), beta: true }));
        assert_eq!(parse_tag("V1.1.1-Beta"), Some(Tag { version: (1, 1, 1), beta: true }));
        assert_eq!(parse_tag("xos-toolkit-v1.0.3"), Some(Tag { version: (1, 0, 3), beta: false }));
        assert_eq!(parse_tag("0.2.178"), Some(Tag { version: (0, 2, 178), beta: false }));
        assert_eq!(parse_tag("0.823"), None);
        assert_eq!(parse_tag("v1.1.0-rc1"), None);
        assert_eq!(parse_tag("v1.1.0.5"), None);
        assert_eq!(parse_tag("-beta"), None);
        assert_eq!(tag_for("1.1.0", false), "v1.1.0");
        assert_eq!(tag_for("1.1.1", true), "v1.1.1-beta");
        assert_eq!(parse_tag(&tag_for("1.1.1", true)), Some(Tag { version: (1, 1, 1), beta: true }));
    }

    #[test]
    fn assets_and_urls() {
        let stable = parse_tag("v1.1.0").unwrap();
        let beta = parse_tag("v1.1.1-beta").unwrap();
        let legacy = parse_tag("xos-toolkit-v1.0.3").unwrap();
        assert!(installer_asset_name_matches("XOS-Installer-1.1.0.exe", stable));
        assert!(installer_asset_name_matches("XOS-Toolkit-Setup-1.1.0.exe", stable));
        assert!(installer_asset_name_matches("XOS-Installer-1.1.1-beta.exe", beta));
        assert!(installer_asset_name_matches("XOS-Installer-1.1.1.exe", beta));
        assert!(installer_asset_name_matches("XOS-Toolkit-Setup-1.0.3.exe", legacy));
        assert!(!installer_asset_name_matches("XOS-Installer-1.1.0-beta.exe", stable), "a -beta installer under a stable tag");
        assert!(!installer_asset_name_matches("XOS-Installer-1.0.9.exe", stable), "another version under the tag");
        assert!(!installer_asset_name_matches("XOS-Installer-1.1.0.1.exe", stable));
        assert!(!installer_asset_name_matches("XOS-Installer-1.1.00.exe", stable));
        assert!(!installer_asset_name_matches("XOS-Installer.exe", stable));
        assert!(!installer_asset_name_matches("XOS-Toolkit-Setup-1.1.1-beta.exe", beta));
        assert!(!installer_asset_name_matches("XOS V0.823.apbx", stable));
        assert!(!installer_asset_name_matches("XOS-Installer-1.1.0.zip", stable));
        assert!(!installer_asset_name_matches("XOS-Installer-1.1.0 .exe", stable));
        assert!(is_download_of("https://github.com/imribiy/XOS/releases/download/v1.1.0/XOS-Installer-1.1.0.exe", REPO));
        assert!(is_download_of("https://github.com/imribiy/xos/releases/download/v1.1.0/x.exe", REPO));
        assert!(is_download_of("https://github.com/imribiy/xos-toolkit/releases/download/xos-toolkit-v1.0.3/x.exe", LEGACY_REPO));
        assert!(!is_download_of("https://github.com/imribiy/xos-toolkit/releases/download/x/x.exe", REPO));
        assert!(!is_download_of("https://github.com/imribiy/XOS-evil/releases/download/x/x.exe", REPO));
        assert!(!is_download_of("https://example.com/imribiy/XOS/releases/download/x.exe", REPO));
        assert!(!is_download_of("https://github.com/imribiy/XOS/releases/download/../../evil/x.exe", REPO));
        assert!(!is_download_of("https://github.com/imribiy/XOS/releases/download/v1.1.0/x.exe?y=1", REPO));
        assert!(!is_download_of("https://github.com/imribiy/XOS/releases/download/v1.1.0/%2e%2e/x.exe", REPO));
        assert!(!is_download_of("https://github.com/imribiy/XOS/releases/download/v1.1.0/sub/x.exe", REPO));
        assert!(!is_download_of("https://github.com/imribiy/XOS/releases/download/v1.1.0/", REPO));
        for bad in [" x.exe", "x .exe", "x\t.exe", "x\r\n.exe", "x\u{0}.exe", "x\u{7f}.exe", "x\u{e9}.exe"] {
            assert!(!is_download_of(&format!("https://github.com/imribiy/XOS/releases/download/v1.1.0/{bad}"), REPO), "{bad:?}");
            assert!(!is_download_of(&format!("https://github.com/imribiy/XOS/releases/download/{bad}/x.exe"), REPO), "tag {bad:?}");
        }
    }

    #[test]
    fn playbook_tags_and_toolkit_tags_never_mix() {
        let stable = parse_playbook_tag("playbook-v0.825").unwrap();
        assert_eq!((stable.version, stable.text.as_str(), stable.beta), ((0, 825), "0.825", false));
        let beta = parse_playbook_tag("Playbook-V0.826-Beta").unwrap();
        assert_eq!((beta.version, beta.text.as_str(), beta.beta), ((0, 826), "0.826", true));
        for bad in ["v1.1.2", "0.825", "playbook-v0.825.1", "playbook-v1", "playbook-v0.825-rc1", "playbook-v", "playbook-v0.", "playbook-v.8"] {
            assert_eq!(parse_playbook_tag(bad), None, "{bad}");
        }
        for playbook in ["playbook-v0.825", "playbook-v0.825-beta", "playbook-v1.0.0"] {
            assert_eq!(parse_tag(playbook), None, "{playbook}");
        }
        assert!(playbook_asset_name_matches("XOS-Playbook-0.825.apbx", &stable));
        assert!(playbook_asset_name_matches("XOS-Playbook-0.826-beta.apbx", &beta));
        assert!(playbook_asset_name_matches("XOS-Playbook-0.826.apbx", &beta));
        assert!(!playbook_asset_name_matches("XOS-Playbook-0.825-beta.apbx", &stable));
        assert!(!playbook_asset_name_matches("XOS-Playbook-0.824.apbx", &stable));
        assert!(!playbook_asset_name_matches("XOS-Installer-0.825.exe", &stable));
    }

    #[test]
    fn release_list_needs_an_array() {
        assert!(release_list(None).is_err());
        assert!(release_list(Some("not json")).is_err());
        assert!(release_list(Some(r#"{"message":"API rate limit exceeded"}"#)).is_err());
        assert_eq!(release_list(Some("[]")), Ok(Vec::new()));
    }

    fn asset(name: &str, url: &str, digest: &str) -> serde_json::Value {
        serde_json::json!({ "name": name, "browser_download_url": url, "digest": digest })
    }

    #[test]
    fn installer_asset_takes_the_first_valid_one() {
        let tag = parse_tag("v1.1.2").unwrap();
        let sha = "a".repeat(64);
        let good_url = "https://github.com/imribiy/XOS/releases/download/v1.1.2/XOS-Installer-1.1.2.exe";
        let good = asset("XOS-Installer-1.1.2.exe", good_url, &format!("sha256:{sha}"));
        let firsts = [
            asset("XOS-Installer-1.1.1.exe", "https://github.com/imribiy/XOS/releases/download/v1.1.2/XOS-Installer-1.1.1.exe", &format!("sha256:{sha}")),
            asset("XOS-Installer-1.1.2.exe", good_url, ""),
            asset("XOS-Installer-1.1.2.exe", good_url, &format!("md5:{sha}")),
            asset("XOS-Installer-1.1.2.exe", good_url, "sha256:abc"),
            asset("XOS-Installer-1.1.2.exe", "https://example.com/x.exe", &format!("sha256:{sha}")),
            asset("XOS-Installer-1.1.2.exe", "https://github.com/imribiy/XOS/releases/download/v1.1.2/XOS Installer.exe", &format!("sha256:{sha}")),
            serde_json::json!({ "name": "notes.txt" }),
        ];
        for bad in firsts {
            assert_eq!(installer_asset(std::slice::from_ref(&bad), tag, REPO), None, "{bad}");
            let found = installer_asset(&[bad.clone(), good.clone()], tag, REPO).expect("second asset used");
            assert_eq!((found.name.as_str(), found.url.as_str(), found.sha256.as_str()), ("XOS-Installer-1.1.2.exe", good_url, sha.as_str()), "{bad}");
        }
        assert_eq!(installer_asset(&[], tag, REPO), None);
    }
}
