use crate::job;
use crate::mount;
use crate::request::{BuildRequest, LocalAccount, PlaybookSource, SkipOobe};
use std::path::PathBuf;
use windows::Win32::Globalization::GetUserDefaultLocaleName;

pub fn default_locale() -> String {
    let mut buf = [0u16; 85];
    let n = unsafe { GetUserDefaultLocaleName(&mut buf) };
    if n > 1 {
        String::from_utf16_lossy(&buf[..(n as usize - 1)])
    } else {
        "en-US".to_string()
    }
}

fn value_of(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a.eq_ignore_ascii_case(flag)).and_then(|i| args.get(i + 1)).cloned()
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a.eq_ignore_ascii_case(flag))
}

pub fn expand_options(spec: &str, conf: &xos_playbook::PlaybookConf) -> Vec<String> {
    match spec.trim().to_ascii_lowercase().as_str() {
        "default" => xos_playbook::default_options(conf),
        "all" => {
            let mut out = xos_playbook::default_options(conf);
            for page in &conf.pages {
                if page.kind == xos_playbook::PageKind::Checkbox {
                    for o in &page.options {
                        if !out.contains(&o.name) {
                            out.push(o.name.clone());
                        }
                    }
                }
            }
            out
        }
        _ => spec.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
    }
}

pub fn parse_build_args(args: &[String]) -> Result<BuildRequest, String> {
    let source = value_of(args, "--source").ok_or("--source <iso> is required")?;
    let output = value_of(args, "--output").ok_or("--output <iso> is required")?;
    let mut req = BuildRequest::new(source, output);
    req.edition_index = match value_of(args, "--edition") {
        Some(v) => Some(v.parse::<u32>().map_err(|_| format!("--edition '{v}' is not a number"))?),
        None => None,
    };
    let conf = match value_of(args, "--apbx") {
        Some(p) => {
            req.playbook = PlaybookSource::Apbx(PathBuf::from(&p));
            None
        }
        None => Some(xos_playbook::payload::embedded_conf().map_err(|e| e.to_string())?),
    };
    if let Some(spec) = value_of(args, "--options") {
        match &conf {
            Some(c) => req.options = expand_options(&spec, c),
            None => {
                if matches!(spec.to_ascii_lowercase().as_str(), "default" | "all") {
                    return Err("--options default and --options all need the embedded playbook; list the names with --apbx".into());
                }
                req.options = expand_options(&spec, &Default::default());
            }
        }
    }
    if let Some(user) = value_of(args, "--user") {
        req.local_account = Some(LocalAccount { user, password: value_of(args, "--password").unwrap_or_default() });
    }
    req.bypass_hardware = has_flag(args, "--bypass-hardware");
    if has_flag(args, "--skip-oobe") {
        let fallback = default_locale();
        req.skip_oobe = Some(SkipOobe {
            input_locale: value_of(args, "--input-locale").unwrap_or_else(|| fallback.clone()),
            user_locale: value_of(args, "--user-locale").unwrap_or(fallback),
        });
    }
    req.drivers_dir = value_of(args, "--drivers").map(PathBuf::from);
    req.updates_dir = value_of(args, "--updates").map(PathBuf::from);
    req.remove_apps_offline = has_flag(args, "--remove-apps");
    if let Some(spec) = value_of(args, "--remove-components") {
        req.remove_components = spec.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect();
    }
    if let Some(spec) = value_of(args, "--remove-deep") {
        req.remove_deep = spec.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect();
    }
    if let Some(spec) = value_of(args, "--add-features") {
        req.add_features = spec.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect();
    }
    if let Some(spec) = value_of(args, "--keep-editions") {
        req.keep_editions = spec
            .split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.parse().map_err(|_| format!("--keep-editions: '{s}' is not an edition index")))
            .collect::<Result<Vec<u32>, String>>()?;
    }
    req.computer_name = value_of(args, "--computer-name");
    req.time_zone = value_of(args, "--time-zone");
    req.owner = value_of(args, "--owner");
    req.organization = value_of(args, "--organization");
    req.reset_base = has_flag(args, "--reset-base");
    req.block_driver_updates = has_flag(args, "--block-driver-updates");
    req.toolkit_setup = value_of(args, "--toolkit-setup").map(PathBuf::from);
    if cfg!(debug_assertions) {
        req.lab_auto_disk = has_flag(args, "--test-auto-disk");
        req.lab_collect = has_flag(args, "--test-collect");
        req.payload_exe = value_of(args, "--payload-exe").map(PathBuf::from);
    } else if has_flag(args, "--test-auto-disk") || has_flag(args, "--test-collect") || has_flag(args, "--payload-exe") {
        return Err("--test-auto-disk, --test-collect and --payload-exe exist in debug builds only".into());
    }
    Ok(req)
}

fn run_build(args: &[String]) -> i32 {
    let req = match parse_build_args(args) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let handle = job::start(req);
    let mut seen = 0usize;
    let mut last_stage = String::new();
    let mut last_percent = u32::MAX;
    loop {
        let (lines, total) = handle.log_since(seen);
        seen = total;
        for l in lines {
            println!("{l}");
        }
        let snap = handle.snapshot();
        if snap.stage != last_stage || snap.percent != last_percent {
            println!("PROGRESS {}% {}", snap.percent, snap.stage);
            last_stage = snap.stage.clone();
            last_percent = snap.percent;
        }
        if let Some(done) = snap.finished {
            let (lines, _) = handle.log_since(seen);
            for l in lines {
                println!("{l}");
            }
            return match done {
                Ok(s) => {
                    println!("RESULT OK {} bytes={} seconds={} apps_removed={} components_removed={} deep_removed={}", s.output_iso.display(), s.size_bytes, s.elapsed_secs, s.removed_apps, s.removed_components, s.removed_deep);
                    for w in &s.warnings {
                        println!("WARNING {w}");
                    }
                    0
                }
                Err(e) => {
                    println!("RESULT FAILED {e}");
                    1
                }
            };
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
}

fn run_info(iso: &str) -> i32 {
    match mount::read_iso_info(std::path::Path::new(iso)) {
        Ok(info) => {
            println!("{}", serde_json::to_string_pretty(&info).unwrap_or_default());
            0
        }
        Err(e) => {
            eprintln!("{e:#}");
            1
        }
    }
}

pub fn try_run(argv: &[String]) -> Option<i32> {
    if let Some(i) = argv.iter().position(|a| a.eq_ignore_ascii_case("--iso-info")) {
        return Some(match argv.get(i + 1) {
            Some(iso) => run_info(iso),
            None => {
                eprintln!("--iso-info <iso>");
                2
            }
        });
    }
    if argv.iter().any(|a| a.eq_ignore_ascii_case("--iso-build")) {
        return Some(run_build(argv));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn parses_flags() {
        let r = parse_build_args(&args(
            "x.exe --iso-build --source a.iso --output b.iso --edition 6 --options remove-edge,remove-ai --user bob --password p --bypass-hardware --skip-oobe --input-locale 0409:00000409 --user-locale en-US --remove-apps --remove-components Speech,recall --remove-deep Edge,onedrive --add-features NetFx3,wsl --computer-name XOS-PC --reset-base --block-driver-updates",
        ))
        .unwrap();
        assert_eq!(r.edition_index, Some(6));
        assert_eq!(r.options, vec!["remove-edge", "remove-ai"]);
        assert_eq!(r.local_account.unwrap().user, "bob");
        assert!(r.bypass_hardware && r.remove_apps_offline);
        assert_eq!(r.remove_components, vec!["speech", "recall"]);
        assert_eq!(r.remove_deep, vec!["edge", "onedrive"]);
        assert_eq!(r.add_features, vec!["netfx3", "wsl"]);
        assert_eq!(r.computer_name.as_deref(), Some("XOS-PC"));
        assert!(r.reset_base && r.block_driver_updates);
        assert_eq!(r.skip_oobe.unwrap().input_locale, "0409:00000409");
    }

    #[test]
    fn requires_paths() {
        assert!(parse_build_args(&args("--iso-build --output b.iso")).is_err());
    }

    #[test]
    fn all_options_cover_defaults_and_checkboxes() {
        let conf = xos_playbook::payload::embedded_conf().unwrap();
        let d = expand_options("default", &conf);
        let a = expand_options("all", &conf);
        assert!(a.len() >= d.len());
        assert!(d.iter().all(|o| a.contains(o)));
    }

    #[test]
    fn no_command_returns_none() {
        assert!(try_run(&args("x.exe --other")).is_none());
    }
}
