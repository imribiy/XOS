use xos_playbook::host::{ApplyKind, Check, Preflight, RunResult};
use xos_playbook::{FeaturePage, PageKind, PlaybookConf};

pub fn initial_selection(conf: &PlaybookConf) -> Vec<String> {
    xos_playbook::default_options(conf)
}

pub fn initial_selection_for(conf: &PlaybookConf, kind: ApplyKind) -> Vec<String> {
    let mut out = initial_selection(conf);
    if kind != ApplyKind::Install {
        out.retain(|s| s != "cleanup-taskbar");
    }
    out
}

pub fn initial_selection_from_state(
    conf: &PlaybookConf,
    kind: ApplyKind,
    saved: Option<&[String]>,
    prev_known_options: Option<&[String]>,
) -> Vec<String> {
    let Some(saved) = saved.filter(|s| !s.is_empty()) else {
        return initial_selection_for(conf, kind);
    };
    if kind == ApplyKind::Install {
        return initial_selection_for(conf, kind);
    }
    let known = prev_known_options.filter(|k| !k.is_empty());
    let mut out = initial_selection_for(conf, kind);
    for page in &conf.pages {
        match page.kind {
            PageKind::Checkbox => {
                out.retain(|s| !page.options.iter().any(|o| &o.name == s));
                for opt in &page.options {
                    if opt.name == "cleanup-taskbar" {
                        continue;
                    }
                    let is_new = known.is_some_and(|k| !k.iter().any(|name| name == &opt.name));
                    if is_new {
                        if opt.checked {
                            out.push(opt.name.clone());
                        }
                    } else if is_selected(saved, &opt.name) {
                        out.push(opt.name.clone());
                    }
                }
            }
            _ => {
                if let Some(chosen) = page.options.iter().find(|o| is_selected(saved, &o.name)) {
                    out.retain(|s| !page.options.iter().any(|o| &o.name == s));
                    out.push(chosen.name.clone());
                }
            }
        }
    }
    ordered_options(conf, &out)
}

pub fn is_selected(selection: &[String], name: &str) -> bool {
    selection.iter().any(|s| s == name)
}

pub fn radio_index(page: &FeaturePage, selection: &[String]) -> Option<usize> {
    page.options
        .iter()
        .position(|o| is_selected(selection, &o.name))
        .or_else(|| {
            page.default_option
                .as_ref()
                .and_then(|d| page.options.iter().position(|o| &o.name == d))
        })
        .or(if page.options.is_empty() { None } else { Some(0) })
}

pub fn select_radio(conf: &PlaybookConf, selection: &mut Vec<String>, page: usize, option: usize) {
    let Some(p) = conf.pages.get(page) else { return };
    let Some(chosen) = p.options.get(option) else { return };
    if p.kind == PageKind::Checkbox {
        return;
    }
    selection.retain(|s| !p.options.iter().any(|o| &o.name == s));
    selection.push(chosen.name.clone());
}

pub fn set_checkbox(conf: &PlaybookConf, selection: &mut Vec<String>, page: usize, option: usize, on: bool) {
    let Some(p) = conf.pages.get(page) else { return };
    let Some(opt) = p.options.get(option) else { return };
    if p.kind != PageKind::Checkbox {
        return;
    }
    selection.retain(|s| s != &opt.name);
    if on {
        selection.push(opt.name.clone());
    }
}

pub fn ordered_options(conf: &PlaybookConf, selection: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for page in &conf.pages {
        match page.kind {
            PageKind::Checkbox => {
                out.extend(
                    page.options
                        .iter()
                        .filter(|o| is_selected(selection, &o.name))
                        .map(|o| o.name.clone()),
                );
            }
            _ => {
                if let Some(i) = radio_index(page, selection) {
                    out.push(page.options[i].name.clone());
                }
            }
        }
    }
    out
}

pub fn group_title(index: usize) -> String {
    format!("Option group {}", index + 1)
}

pub fn parse_option_id(id: &str) -> Option<(usize, Option<usize>)> {
    let rest = id.strip_prefix("opt")?;
    match rest.split_once('.') {
        Some((p, o)) => Some((p.parse().ok()?, Some(o.parse().ok()?))),
        None => Some((rest.parse().ok()?, None)),
    }
}

pub fn button_label(kind: ApplyKind) -> &'static str {
    match kind {
        ApplyKind::Install => "Install",
        ApplyKind::Upgrade => "Upgrade",
        ApplyKind::RunAgain => "Run again",
    }
}

pub fn upgrade_button_label(kind: ApplyKind, delta_steps: Option<usize>, force_full: bool) -> String {
    match (kind, delta_steps, force_full) {
        (ApplyKind::Upgrade, Some(n), false) => format!("Apply Update ({n} steps)"),
        (ApplyKind::Upgrade, Some(_), true) => "Upgrade (Full)".to_string(),
        _ => button_label(kind).to_string(),
    }
}

pub fn kind_verb(kind: ApplyKind) -> &'static str {
    match kind {
        ApplyKind::Install => "install XOS",
        ApplyKind::Upgrade => "upgrade XOS to this playbook version",
        ApplyKind::RunAgain => "run the same playbook version again",
    }
}

pub fn failing_check(preflight: &Preflight) -> Option<&Check> {
    preflight.checks.iter().find(|c| !c.ok)
}

pub fn block_reason(preflight: Option<&Preflight>, conf_loaded: bool, running: bool) -> Option<String> {
    if running {
        return Some("A run is in progress.".to_string());
    }
    if !conf_loaded {
        return Some("No playbook is loaded.".to_string());
    }
    let Some(p) = preflight else {
        return Some("Requirements have not been checked yet.".to_string());
    };
    if p.passed(false) {
        return None;
    }
    let first = failing_check(p)?;
    let more = p.checks.iter().filter(|c| !c.ok).count() - 1;
    let mut text = if first.detail.is_empty() {
        first.label.clone()
    } else {
        format!("{}: {}", first.label, first.detail)
    };
    if more > 0 {
        text.push_str(&format!(" (+{} more)", more));
    }
    Some(format!("Install is disabled until the requirements are met. {}", text))
}

pub fn fraction(done: u64, total: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        (done as f64 / total as f64).clamp(0.0, 1.0) as f32
    }
}

pub fn result_line(result: RunResult) -> String {
    format!("XOS Setup: {}", result.label())
}

pub fn incomplete(installed: bool, has_state_record: bool, last: Option<RunResult>, last_run_newest: bool) -> bool {
    installed
        && !has_state_record
        && last_run_newest
        && matches!(last, Some(RunResult::Cancelled) | Some(RunResult::Failed))
}

pub fn source_label(version: &str, file: Option<&str>) -> String {
    match file {
        None => format!("Built-in playbook v{}", version),
        Some(name) => format!("Loaded file: {} (playbook v{})", name, version),
    }
}

#[derive(Clone)]
pub struct IsoReadiness<'a> {
    pub conf_loaded: bool,
    pub elevated: bool,
    pub busy: bool,
    pub has_source: bool,
    pub source_issue: Option<&'a str>,
    pub has_output: bool,
    pub local_account: bool,
    pub user: &'a str,
    pub free: Option<u64>,
    pub needed: u64,
}

pub fn iso_block_reason(r: &IsoReadiness) -> Option<String> {
    if r.busy {
        return Some("Another run is in progress.".to_string());
    }
    if !r.elevated {
        return Some("Building an ISO needs administrator rights. Start XOS as administrator.".to_string());
    }
    if !r.conf_loaded {
        return Some("No playbook is loaded.".to_string());
    }
    if !r.has_source {
        return Some("Choose the source ISO first.".to_string());
    }
    if let Some(issue) = r.source_issue {
        return Some(issue.to_string());
    }
    if r.local_account {
        if let Err(e) = xos_isobuild::request::check_user_name(r.user) {
            return Some(e.to_string());
        }
    }
    if !r.has_output {
        return Some("Choose where to save the ISO.".to_string());
    }
    if let Some(free) = r.free {
        if free < r.needed {
            return Some(format!(
                "Not enough free space on the output drive: {} free, about {} needed.",
                format_size(free),
                format_size(r.needed)
            ));
        }
    }
    None
}

pub fn source_issue(build: u32, architecture: &str, supported: &[String], version: &str) -> Option<String> {
    if !is_x64(architecture) {
        return Some(format!(
            "This ISO is {architecture}. Only 64-bit (x64) Windows images are supported."
        ));
    }
    if !xos_playbook::host::build_supported(supported, build as u64) {
        return Some(format!(
            "Windows build {build} is not supported by playbook v{version} (supported builds: {}).",
            supported.join(", ")
        ));
    }
    None
}

pub fn is_x64(architecture: &str) -> bool {
    matches!(architecture.trim().to_ascii_lowercase().as_str(), "x64" | "amd64")
}

pub fn default_output_name(build: u32, version: &str) -> String {
    format!("XOS-{build}-{version}.iso")
}

pub fn needed_bytes(source: u64, updates: u64, esd: bool) -> u64 {
    let doubled = if esd { 9 } else { 6 };
    (source.saturating_mul(doubled) / 2).saturating_add(updates)
}

pub fn format_size(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else {
        format!("{:.0} MB", b / MB)
    }
}

pub fn format_duration(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        format!("{h} h {m} min")
    } else if m > 0 {
        format!("{m} min {s} s")
    } else {
        format!("{s} s")
    }
}

pub fn with_iso_extension(path: std::path::PathBuf) -> std::path::PathBuf {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("iso")) {
        path
    } else {
        let mut name = path.as_os_str().to_os_string();
        name.push(".iso");
        std::path::PathBuf::from(name)
    }
}

pub fn drive_of(path: &std::path::Path) -> String {
    match path.components().next() {
        Some(std::path::Component::Prefix(p)) => p.as_os_str().to_string_lossy().to_string(),
        _ => path.display().to_string(),
    }
}

pub fn edition_options(names: &[String]) -> Vec<String> {
    let mut out = names.to_vec();
    out.push("Let Windows Setup ask".to_string());
    out.push("Let Windows Setup ask, from editions I choose".to_string());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use xos_playbook::host::CheckId;

    fn conf() -> PlaybookConf {
        xos_playbook::embedded_conf().expect("embedded playbook.conf")
    }

    fn check(id: CheckId, ok: bool, detail: &str) -> Check {
        Check { id, label: "Requirement".to_string(), ok, detail: detail.to_string() }
    }

    #[test]
    fn shipped_conf_has_seven_groups() {
        assert_eq!(conf().pages.len(), 7);
    }

    #[test]
    fn default_selection_matches_engine_defaults() {
        let c = conf();
        let sel = initial_selection(&c);
        assert_eq!(sel, xos_playbook::default_options(&c));
        assert_eq!(ordered_options(&c, &sel), xos_playbook::default_options(&c));
    }

    #[test]
    fn upgrade_and_run_again_untick_cleanup_taskbar_by_default() {
        let c = conf();
        assert!(is_selected(&initial_selection_for(&c, ApplyKind::Install), "cleanup-taskbar"));
        assert!(!is_selected(&initial_selection_for(&c, ApplyKind::Upgrade), "cleanup-taskbar"));
        assert!(!is_selected(&initial_selection_for(&c, ApplyKind::RunAgain), "cleanup-taskbar"));
    }

    #[test]
    fn radio_selection_replaces_group_member() {
        let c = conf();
        let mut sel = initial_selection(&c);
        assert_eq!(radio_index(&c.pages[0], &sel), Some(0));
        select_radio(&c, &mut sel, 0, 1);
        assert_eq!(radio_index(&c.pages[0], &sel), Some(1));
        assert!(is_selected(&sel, "enable-defender"));
        assert!(!is_selected(&sel, "disable-defender"));
        let ordered = ordered_options(&c, &sel);
        assert_eq!(ordered[0], "enable-defender");
        assert_eq!(ordered.len(), xos_playbook::default_options(&c).len());
    }

    #[test]
    fn checkbox_toggle_keeps_page_order() {
        let c = conf();
        let mut sel = initial_selection(&c);
        set_checkbox(&c, &mut sel, 6, 1, true);
        assert!(is_selected(&sel, "remove-xbox"));
        let ordered = ordered_options(&c, &sel);
        let photos = ordered.iter().position(|n| n == "remove-photos").unwrap();
        let xbox = ordered.iter().position(|n| n == "remove-xbox").unwrap();
        let ai = ordered.iter().position(|n| n == "remove-ai").unwrap();
        assert!(photos < xbox && xbox < ai);
        set_checkbox(&c, &mut sel, 6, 1, false);
        assert!(!is_selected(&sel, "remove-xbox"));
        assert_eq!(ordered_options(&c, &sel), xos_playbook::default_options(&c));
    }

    #[test]
    fn wrong_kind_events_are_ignored() {
        let c = conf();
        let mut sel = initial_selection(&c);
        set_checkbox(&c, &mut sel, 0, 1, true);
        select_radio(&c, &mut sel, 6, 0);
        assert_eq!(sel, xos_playbook::default_options(&c));
    }

    #[test]
    fn option_ids_round_trip() {
        assert_eq!(parse_option_id("opt3"), Some((3, None)));
        assert_eq!(parse_option_id("opt6.2"), Some((6, Some(2))));
        assert_eq!(parse_option_id("restart"), None);
        assert_eq!(parse_option_id("optx"), None);
    }

    #[test]
    fn incomplete_only_after_an_unfinished_run() {
        assert!(incomplete(true, false, Some(RunResult::Cancelled), true));
        assert!(incomplete(true, false, Some(RunResult::Failed), true));
        assert!(!incomplete(true, true, Some(RunResult::Cancelled), true));
        assert!(!incomplete(true, false, None, true));
        assert!(!incomplete(true, false, Some(RunResult::Complete), true));
        assert!(!incomplete(false, false, Some(RunResult::Cancelled), true));
        assert!(!incomplete(true, false, Some(RunResult::Cancelled), false));
    }

    #[test]
    fn button_labels() {
        assert_eq!(button_label(ApplyKind::Install), "Install");
        assert_eq!(button_label(ApplyKind::Upgrade), "Upgrade");
        assert_eq!(button_label(ApplyKind::RunAgain), "Run again");
        assert_eq!(upgrade_button_label(ApplyKind::Upgrade, Some(12), false), "Apply Update (12 steps)");
        assert_eq!(upgrade_button_label(ApplyKind::Upgrade, Some(12), true), "Upgrade (Full)");
        assert_eq!(upgrade_button_label(ApplyKind::Upgrade, None, false), "Upgrade");
        assert_eq!(upgrade_button_label(ApplyKind::Upgrade, None, true), "Upgrade");
        assert_eq!(upgrade_button_label(ApplyKind::Install, Some(12), false), "Install");
        assert_eq!(upgrade_button_label(ApplyKind::RunAgain, Some(12), true), "Run again");
    }

    #[test]
    fn initial_selection_from_state_restores_saved_options_on_upgrade() {
        let c = conf();
        let saved = vec![
            "enable-defender".to_string(),
            "remove-xbox".to_string(),
            "cleanup-taskbar".to_string(),
        ];
        assert_eq!(
            initial_selection_from_state(&c, ApplyKind::Install, Some(&saved), None),
            initial_selection_for(&c, ApplyKind::Install)
        );
        assert_eq!(
            initial_selection_from_state(&c, ApplyKind::Upgrade, None, None),
            initial_selection_for(&c, ApplyKind::Upgrade)
        );
        assert_eq!(
            initial_selection_from_state(&c, ApplyKind::Upgrade, Some(&[]), None),
            initial_selection_for(&c, ApplyKind::Upgrade)
        );
        let restored = initial_selection_from_state(&c, ApplyKind::Upgrade, Some(&saved), None);
        assert!(is_selected(&restored, "enable-defender"));
        assert!(!is_selected(&restored, "disable-defender"));
        assert!(is_selected(&restored, "remove-xbox"));
        assert!(!is_selected(&restored, "cleanup-taskbar"));
        assert!(!is_selected(&restored, "remove-photos"));
    }

    #[test]
    fn initial_selection_from_state_respects_prev_known_options() {
        let c = conf();
        let saved = vec!["enable-defender".to_string()];
        let prev_known = vec![
            "enable-defender".to_string(),
            "disable-defender".to_string(),
            "remove-photos".to_string(),
        ];
        let restored = initial_selection_from_state(&c, ApplyKind::Upgrade, Some(&saved), Some(&prev_known));
        assert!(!is_selected(&restored, "remove-photos"));
        assert!(is_selected(&restored, "remove-ai"));
        assert!(!is_selected(&restored, "remove-xbox"));
        assert!(!is_selected(&restored, "cleanup-taskbar"));
    }

    #[test]
    fn install_block_reasons() {
        let ok = Preflight { checks: vec![check(CheckId::Administrator, true, "")] };
        assert_eq!(block_reason(Some(&ok), true, false), None);
        assert!(block_reason(Some(&ok), true, true).is_some());
        assert!(block_reason(Some(&ok), false, false).is_some());
        assert!(block_reason(None, true, false).is_some());
        let bad = Preflight {
            checks: vec![
                check(CheckId::DefenderToggled, false, "Real-time protection is on"),
                check(CheckId::NoAntivirus, false, "Another antivirus"),
            ],
        };
        let reason = block_reason(Some(&bad), true, false).unwrap();
        assert!(reason.contains("Real-time protection is on"));
        assert!(reason.contains("+1 more"));
    }

    #[test]
    fn progress_fraction() {
        assert_eq!(fraction(0, 0), 0.0);
        assert_eq!(fraction(5, 10), 0.5);
        assert_eq!(fraction(20, 10), 1.0);
    }

    #[test]
    fn labels() {
        assert_eq!(source_label("0.819", None), "Built-in playbook v0.819");
        assert_eq!(
            source_label("0.820", Some("x.apbx")),
            "Loaded file: x.apbx (playbook v0.820)"
        );
        assert_eq!(result_line(RunResult::Complete), "XOS Setup: Playbook complete");
    }

    #[test]
    fn iso_helpers() {
        assert_eq!(default_output_name(26200, "0.822"), "XOS-26200-0.822.iso");
        assert!(is_x64("x64") && is_x64("AMD64") && !is_x64("arm64") && !is_x64("x86"));
        assert_eq!(format_size(5 * 1024 * 1024 * 1024), "5.0 GB");
        assert_eq!(format_size(300 * 1024 * 1024), "300 MB");
        assert_eq!(needed_bytes(10, 5, false), 35);
        assert_eq!(needed_bytes(10, 5, true), 50);
        assert_eq!(format_duration(75), "1 min 15 s");
        assert_eq!(format_duration(3700), "1 h 1 min");
        assert_eq!(
            with_iso_extension(std::path::PathBuf::from(r"D:\x\a")),
            std::path::PathBuf::from(r"D:\x\a.iso")
        );
        assert_eq!(
            with_iso_extension(std::path::PathBuf::from(r"D:\x\a.ISO")),
            std::path::PathBuf::from(r"D:\x\a.ISO")
        );
        assert_eq!(
            edition_options(&["Pro".to_string()]),
            ["Pro", "Let Windows Setup ask", "Let Windows Setup ask, from editions I choose"]
        );
    }

    #[test]
    fn iso_source_rules() {
        let supported = vec!["19045".to_string(), "26200.0".to_string()];
        assert_eq!(source_issue(26200, "x64", &supported, "0.822"), None);
        assert!(source_issue(22631, "x64", &supported, "0.822").unwrap().contains("22631"));
        assert!(source_issue(26200, "arm64", &supported, "0.822").unwrap().contains("x64"));
    }

    #[test]
    fn iso_block_reasons() {
        let ok = IsoReadiness {
            conf_loaded: true,
            elevated: true,
            busy: false,
            has_source: true,
            source_issue: None,
            has_output: true,
            local_account: true,
            user: "Alex",
            free: Some(100),
            needed: 50,
        };
        assert_eq!(iso_block_reason(&ok), None);
        assert!(iso_block_reason(&IsoReadiness { busy: true, ..ok.clone() }).is_some());
        assert!(iso_block_reason(&IsoReadiness { elevated: false, ..ok.clone() }).unwrap().contains("administrator"));
        assert!(iso_block_reason(&IsoReadiness { has_source: false, ..ok.clone() }).unwrap().contains("source"));
        assert!(iso_block_reason(&IsoReadiness { user: "", ..ok.clone() }).unwrap().contains("user name"));
        assert!(iso_block_reason(&IsoReadiness { has_output: false, ..ok.clone() }).is_some());
        assert!(iso_block_reason(&IsoReadiness { free: Some(10), ..ok.clone() }).unwrap().contains("free space"));
        assert!(iso_block_reason(&IsoReadiness { source_issue: Some("bad"), ..ok.clone() }).unwrap() == "bad");
    }
}
