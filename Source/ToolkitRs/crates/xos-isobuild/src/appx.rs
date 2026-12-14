use crate::dism::Provisioned;
use crate::request::PlaybookSource;
use anyhow::{anyhow, Result};
use std::path::Path;
use xos_playbook::model::ActionKind;
use xos_playbook::payload::LoadedPlaybook;

const SCRIPT_NAME: &str = "RemoveAppx.ps1";

pub fn load_embedded() -> Result<LoadedPlaybook> {
    let conf = xos_playbook::payload::embedded_conf()?;
    let (entry, bytes) = ["Configuration/custom.yml", "Configuration/main.yml"]
        .into_iter()
        .find_map(|n| xos_playbook::payload::embedded_file(n).map(|b| (n, b)))
        .ok_or_else(|| anyhow!("the embedded playbook has no Configuration\\custom.yml"))?;
    let parsed = xos_playbook::parse_bytes(&entry.replace('/', "\\"), bytes)?;
    Ok(LoadedPlaybook {
        conf,
        actions: parsed.actions,
        warnings: parsed.warnings,
        entry: entry.replace('/', "\\"),
    })
}

pub fn load_playbook(source: &PlaybookSource, scratch: &Path) -> Result<LoadedPlaybook> {
    match source {
        PlaybookSource::Embedded => load_embedded(),
        PlaybookSource::Apbx(path) => {
            let dir = scratch.join("playbook");
            xos_playbook::payload::extract_to(&xos_playbook::payload::PayloadSource::Apbx(path.clone()), &dir)?;
            xos_playbook::payload::load(&dir)
        }
    }
}

pub fn quoted_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\'' {
            let mut token = String::new();
            i += 1;
            while i < chars.len() {
                if chars[i] == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        token.push('\'');
                        i += 2;
                        continue;
                    }
                    break;
                }
                token.push(chars[i]);
                i += 1;
            }
            out.push(token);
        }
        i += 1;
    }
    out
}

pub fn names_in_command(command: &str) -> Option<Vec<String>> {
    let at = command.find(SCRIPT_NAME)?;
    let rest = &command[at + SCRIPT_NAME.len()..];
    let names = rest.find("-Names")?;
    let after = &rest[names + "-Names".len()..];
    let open = after.find('@')?;
    let body = &after[open + 1..];
    if body.starts_with('(') {
        let close = body.find(')')?;
        Some(quoted_tokens(&body[1..close]))
    } else {
        Some(quoted_tokens(body.lines().next().unwrap_or("")))
    }
}

pub fn removal_patterns(loaded: &LoadedPlaybook, options: &[String], build: u32) -> Vec<String> {
    let plan = xos_playbook::make_plan(&loaded.actions, &loaded.conf, options, Some(u64::from(build)), &[]);
    let mut out: Vec<String> = Vec::new();
    for planned in plan.actions.iter().filter(|a| a.included) {
        if let ActionKind::PowerShell { command, .. } = &planned.action.kind {
            if let Some(names) = names_in_command(command) {
                for n in names {
                    let n = n.trim().to_ascii_lowercase();
                    if !n.is_empty() && !out.contains(&n) {
                        out.push(n);
                    }
                }
            }
        }
    }
    out
}

pub fn wildcard_match(pattern: &[char], text: &[char]) -> bool {
    match pattern.first() {
        None => text.is_empty(),
        Some('*') => (0..=text.len()).any(|i| wildcard_match(&pattern[1..], &text[i..])),
        Some('?') => !text.is_empty() && wildcard_match(&pattern[1..], &text[1..]),
        Some('[') => {
            if let Some(end) = pattern.iter().position(|&c| c == ']').filter(|&e| e > 1) {
                let Some(&c) = text.first() else { return false };
                let set = &pattern[1..end];
                let mut hit = false;
                let mut k = 0;
                while k < set.len() {
                    if k + 2 < set.len() && set[k + 1] == '-' {
                        if set[k] <= c && c <= set[k + 2] {
                            hit = true;
                        }
                        k += 3;
                    } else {
                        if set[k] == c {
                            hit = true;
                        }
                        k += 1;
                    }
                }
                hit && wildcard_match(&pattern[end + 1..], &text[1..])
            } else {
                !text.is_empty() && text[0] == '[' && wildcard_match(&pattern[1..], &text[1..])
            }
        }
        Some(&c) => !text.is_empty() && text[0] == c && wildcard_match(&pattern[1..], &text[1..]),
    }
}

pub fn target_matches(patterns: &[String], display_name: &str) -> bool {
    let name: Vec<char> = display_name.to_lowercase().chars().collect();
    patterns.iter().any(|p| {
        let wrapped: Vec<char> = format!("*{}*", p.to_lowercase()).chars().collect();
        wildcard_match(&wrapped, &name)
    })
}

pub fn select(patterns: &[String], provisioned: &[Provisioned]) -> Vec<Provisioned> {
    provisioned.iter().filter(|p| target_matches(patterns, &p.display_name)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_parsing() {
        assert_eq!(quoted_tokens("'a', 'b''c' ,\n 'D'"), vec!["a", "b'c", "D"]);
        let cmd = ".\\RemoveAppx.ps1 -Names @(\n 'x1',\n 'Y2'\n)";
        assert_eq!(names_in_command(cmd).unwrap(), vec!["x1", "Y2"]);
        assert_eq!(names_in_command(".\\RemoveAppx.ps1 -Names @('onedrive')").unwrap(), vec!["onedrive"]);
        assert!(names_in_command("Write-Host hi").is_none());
    }

    #[test]
    fn matching_is_substring_case_insensitive() {
        let p = vec!["microsoft.bingnews".to_string(), "xbox?pp".to_string()];
        assert!(target_matches(&p, "Microsoft.BingNews"));
        assert!(target_matches(&p, "Foo.XboxApp"));
        assert!(!target_matches(&p, "Microsoft.WindowsStore"));
        assert!(target_matches(&["[a-c]at".to_string()], "the cat"));
        assert!(!target_matches(&["[a-c]at".to_string()], "the dat"));
    }

    #[test]
    fn provisioned_selection_has_no_protection_filter_like_the_script() {
        let prov = |n: &str| Provisioned { display_name: n.to_string(), package_name: format!("{n}_1.0_neutral_~_x") };
        let all = vec![
            prov("Microsoft.Windows.ContentDeliveryManager"),
            prov("Microsoft.XboxGameCallableUI"),
            prov("Microsoft.BingNews"),
            prov("Microsoft.WindowsStore"),
        ];
        let patterns = vec!["contentdeliverymanager".to_string(), "xboxgamecallableui".to_string(), "bingnews".to_string()];
        let picked: Vec<String> = select(&patterns, &all).into_iter().map(|p| p.display_name).collect();
        assert_eq!(
            picked,
            vec!["Microsoft.Windows.ContentDeliveryManager", "Microsoft.XboxGameCallableUI", "Microsoft.BingNews"]
        );
    }

    #[test]
    fn embedded_playbook_list_follows_options() {
        let loaded = load_embedded().expect("embedded playbook");
        let none = removal_patterns(&loaded, &[], 26200);
        assert!(none.len() > 45, "got {}", none.len());
        assert!(none.contains(&"microsoft.bingnews".to_string()));
        assert!(!none.contains(&"msteams".to_string()));
        assert!(!none.contains(&"onedrive".to_string()));
        assert!(!none.contains(&"microsoft.av1videoextension".to_string()));
        assert!(!none.contains(&"microsoft.mspaint".to_string()));
        assert!(!none.contains(&"microsoft.office.onenote".to_string()));
        assert!(!none.contains(&"microsoft.yourphone".to_string()));
        let with = removal_patterns(
            &loaded,
            &[
                "remove-teams".to_string(),
                "remove-onedrive".to_string(),
                "remove-media-codecs".to_string(),
                "remove-utilities".to_string(),
                "remove-productivity".to_string(),
                "remove-phone-link".to_string(),
            ],
            26200,
        );
        assert!(with.contains(&"msteams".to_string()));
        assert!(with.contains(&"onedrive".to_string()));
        assert!(with.contains(&"microsoft.av1videoextension".to_string()));
        assert!(with.contains(&"microsoft.mspaint".to_string()));
        assert!(with.contains(&"microsoft.office.onenote".to_string()));
        assert!(with.contains(&"microsoft.yourphone".to_string()));
        assert!(with.len() > none.len());
    }
}
