use anyhow::Result;
use std::path::Path;

use crate::dism::{self, NamedState};
use crate::job::Ctx;

#[derive(Debug, Clone, Copy)]
pub struct WindowsFeature {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub features: &'static [&'static str],
}

pub const WSL_ID: &str = "wsl";

pub const REMOVE_WSL_OPTION: &str = "remove-wsl";

pub fn conflict(ids: &[String], options: &[String]) -> Option<String> {
    if ids.iter().any(|i| i.eq_ignore_ascii_case(WSL_ID)) && options.iter().any(|o| o == REMOVE_WSL_OPTION) {
        Some("Turning on WSL cannot be combined with the XOS option that removes WSL; the playbook would turn it off again.".to_string())
    } else {
        None
    }
}

pub const CATALOG: &[WindowsFeature] = &[
    WindowsFeature {
        id: "netfx3",
        title: ".NET Framework 3.5",
        description: "Needed by older programs and games. Installed from the ISO's own files, so no internet is needed.",
        features: &["NetFx3"],
    },
    WindowsFeature {
        id: "directplay",
        title: "DirectPlay (legacy games)",
        description: "Network play for games from the 2000s.",
        features: &["DirectPlay"],
    },
    WindowsFeature {
        id: "wsl",
        title: "Windows Subsystem for Linux",
        description: "Run Linux distributions. Also turns on the Virtual Machine Platform that WSL 2 uses.",
        features: &["Microsoft-Windows-Subsystem-Linux", "VirtualMachinePlatform"],
    },
    WindowsFeature {
        id: "hyper-v",
        title: "Hyper-V",
        description: "Microsoft's virtual machine manager (Pro, Education and Enterprise editions only).",
        features: &["Microsoft-Hyper-V-All"],
    },
    WindowsFeature {
        id: "sandbox",
        title: "Windows Sandbox",
        description: "A disposable desktop for running untrusted programs (Pro, Education and Enterprise editions only).",
        features: &["Containers-DisposableClientVM"],
    },
    WindowsFeature {
        id: "telnet",
        title: "Telnet Client",
        description: "The telnet command-line client.",
        features: &["TelnetClient"],
    },
    WindowsFeature {
        id: "tftp",
        title: "TFTP Client",
        description: "The tftp command-line client.",
        features: &["TFTP"],
    },
    WindowsFeature {
        id: "nfs-client",
        title: "Client for NFS",
        description: "Connect to NFS shares from Linux and NAS servers (Pro, Education and Enterprise editions only).",
        features: &["ServicesForNFS-ClientOnly", "ClientForNFS-Infrastructure"],
    },
];

pub fn find(id: &str) -> Option<&'static WindowsFeature> {
    CATALOG.iter().find(|c| c.id.eq_ignore_ascii_case(id))
}

pub fn unknown_ids(ids: &[String]) -> Vec<String> {
    ids.iter().filter(|i| find(i).is_none()).cloned().collect()
}

fn enabled(state: &str) -> bool {
    let s = state.to_ascii_lowercase();
    s == "enabled" || s == "enable pending"
}

pub fn plan<'a>(feature: &WindowsFeature, list: &'a [NamedState]) -> (Vec<&'a str>, Vec<&'static str>) {
    let mut todo = Vec::new();
    let mut missing = Vec::new();
    for name in feature.features {
        match list.iter().find(|f| f.name.eq_ignore_ascii_case(name)) {
            Some(f) if enabled(&f.state) => {}
            Some(f) => todo.push(f.name.as_str()),
            None => missing.push(*name),
        }
    }
    (todo, missing)
}

pub fn enable(ctx: &Ctx, mount_dir: &Path, ids: &[String], sxs: Option<&Path>, image: &str) -> Result<usize> {
    let chosen: Vec<&WindowsFeature> = CATALOG.iter().filter(|c| ids.iter().any(|i| i.eq_ignore_ascii_case(c.id))).collect();
    if chosen.is_empty() {
        return Ok(0);
    }
    let list = dism::list_features(ctx, mount_dir)?;
    let mut done = 0usize;
    for f in chosen {
        ctx.check_cancel()?;
        let (todo, missing) = plan(f, &list);
        if !missing.is_empty() && todo.is_empty() {
            ctx.warn(&format!("{} is not available in {image} and was skipped.", f.title));
            continue;
        }
        let mut ok = true;
        for name in &todo {
            match dism::enable_feature(ctx, mount_dir, name, sxs) {
                Ok(()) => ctx.log(&format!("{}: turned on {name}", f.title)),
                Err(e) if dism::is_cancelled(&e) => return Err(e),
                Err(e) => {
                    ok = false;
                    ctx.warn(&format!("{} could not be turned on in {image}: {e}", f.title));
                    break;
                }
            }
        }
        if ok && !missing.is_empty() {
            ctx.warn(&format!("{} is only partly available in {image}: {} missing.", f.title, missing.join(", ")));
        }
        if ok {
            if todo.is_empty() {
                ctx.log(&format!("{}: already on", f.title));
            }
            done += 1;
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wsl_conflicts_with_the_removal_option() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(conflict(&s(&["wsl"]), &s(&["remove-wsl"])).is_some());
        assert!(conflict(&s(&["wsl"]), &s(&["remove-xbox"])).is_none());
        assert!(conflict(&s(&["netfx3"]), &s(&["remove-wsl"])).is_none());
    }

    fn ns(name: &str, state: &str) -> NamedState {
        NamedState { name: name.into(), state: state.into() }
    }

    #[test]
    fn ids_unique() {
        let mut seen = std::collections::HashSet::new();
        for c in CATALOG {
            assert!(seen.insert(c.id));
            assert_eq!(c.id, c.id.to_ascii_lowercase());
            assert!(!c.features.is_empty());
        }
    }

    #[test]
    fn planning() {
        let list = vec![
            ns("NetFx3", "Disabled with Payload Removed"),
            ns("Microsoft-Windows-Subsystem-Linux", "Disabled"),
            ns("VirtualMachinePlatform", "Enabled"),
        ];
        let (todo, missing) = plan(find("netfx3").unwrap(), &list);
        assert_eq!(todo, vec!["NetFx3"]);
        assert!(missing.is_empty());
        let (todo, _) = plan(find("wsl").unwrap(), &list);
        assert_eq!(todo, vec!["Microsoft-Windows-Subsystem-Linux"]);
        let (todo, missing) = plan(find("hyper-v").unwrap(), &list);
        assert!(todo.is_empty());
        assert_eq!(missing, vec!["Microsoft-Hyper-V-All"]);
    }

    #[test]
    fn unknown() {
        assert_eq!(unknown_ids(&["netfx3".into(), "x".into()]), vec!["x".to_string()]);
    }
}
