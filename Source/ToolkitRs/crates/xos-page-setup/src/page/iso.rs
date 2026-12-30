use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use xos_core::host::{Buttons, FileFilter, Host, Icon, Page, PickItem};
use xos_core::ui::*;
use xos_core::{app_state, log};
use xos_isobuild::components;
use xos_isobuild::deep;
use xos_isobuild::features;
use xos_isobuild::unattend;
use xos_isobuild::config::{self, IsoSetupConfig};
use xos_isobuild::job::{self, BuildSummary};
use xos_isobuild::mount::{self, IsoInfo};
use xos_isobuild::request::{BuildRequest, LocalAccount, PlaybookSource, SkipOobe};
use xos_playbook::PayloadSource;

use super::{read_conf, SetupPage, State, PAGE_ID, POLL, TITLE};
use crate::logic;

const BUILD_TITLE: &str = "Build an XOS ISO";
const LOG_LINES: usize = 6;
const GENERIC_KEY_NOTICE: &str = "Licensing notice: When a specific edition is chosen, XOS writes Microsoft's public generic setup key into autounattend.xml only to select that edition and bypass the Windows Setup product key prompt. Generic keys do not activate Windows. You are required to activate Windows with your own legally owned license or product key.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mode {
    Install,
    Iso,
}

#[derive(Clone)]
pub(super) enum Outcome {
    Done(BuildSummary),
    Failed { message: String, log: Option<PathBuf> },
}

#[derive(Clone)]
pub(super) struct IsoReport {
    pub state: String,
    pub message: String,
    pub log_dir: String,
}

pub(super) fn iso_is_esd(iso: &IsoUi) -> bool {
    iso.info.as_ref().is_some_and(|i| i.image_file.to_ascii_lowercase().ends_with(".esd"))
}

#[derive(Clone)]
pub(super) struct IsoUi {
    pub path: Option<PathBuf>,
    pub size: u64,
    pub info: Option<IsoInfo>,
    pub error: Option<String>,
    pub edition: i32,
    pub local: bool,
    pub user: String,
    pub password: String,
    pub bypass: bool,
    pub oobe: bool,
    pub keyboard: String,
    pub region: String,
    pub drivers: Option<PathBuf>,
    pub updates: Option<PathBuf>,
    pub updates_count: usize,
    pub updates_size: u64,
    pub remove_apps: bool,
    pub components: Vec<String>,
    pub deep: Vec<String>,
    pub features: Vec<String>,
    pub keep: Vec<u32>,
    pub computer_name: String,
    pub owner: String,
    pub organization: String,
    pub time_zone: i32,
    pub zones: Vec<(String, String)>,
    pub reset_base: bool,
    pub block_drivers: bool,
    pub output: Option<PathBuf>,
    pub free: Option<u64>,
    pub elevated: bool,
    pub building: bool,
    pub cancelling: bool,
    pub percent: u32,
    pub stage: String,
    pub tail: Vec<String>,
    pub warnings: Vec<String>,
    pub outcome: Option<Outcome>,
    pub step: usize,
}

impl IsoUi {
    pub fn new() -> Self {
        let locale = xos_isobuild::cli::default_locale();
        Self {
            path: None,
            size: 0,
            info: None,
            error: None,
            edition: 0,
            local: false,
            user: String::new(),
            password: String::new(),
            bypass: false,
            oobe: false,
            keyboard: locale.clone(),
            region: locale,
            drivers: None,
            updates: None,
            updates_count: 0,
            updates_size: 0,
            remove_apps: false,
            components: Vec::new(),
            deep: Vec::new(),
            features: Vec::new(),
            keep: Vec::new(),
            computer_name: String::new(),
            owner: String::new(),
            organization: String::new(),
            time_zone: 0,
            zones: time_zones(),
            reset_base: false,
            block_drivers: false,
            output: None,
            free: None,
            elevated: false,
            building: false,
            cancelling: false,
            percent: 0,
            stage: String::new(),
            tail: Vec::new(),
            warnings: Vec::new(),
            outcome: None,
            step: 0,
        }
    }
}

pub(super) const STEPS: &[&str] = &["Source", "Windows Setup", "Remove", "Add", "Customize", "Build"];
pub(super) const STEP_SOURCE: usize = 0;
pub(super) const STEP_SETUP: usize = 1;
pub(super) const STEP_REMOVE: usize = 2;
pub(super) const STEP_ADD: usize = 3;
pub(super) const STEP_CUSTOMIZE: usize = 4;
pub(super) const STEP_BUILD: usize = 5;

const STEP_TEXT: &[&str] = &[
    "Choose the Windows ISO to build from and the edition the ISO installs.",
    "What Windows Setup asks for on the installed PC: the account, the hardware checks and the first-run screens.",
    "Every app, feature and Windows component XOS removes, offline from the image and on first sign-in.",
    "Drivers and Windows updates to put into the image.",
    "System and behavior preferences XOS applies on the first sign-in.",
    "Size options, the output file and the build.",
];

fn is_removal_option(name: &str) -> bool {
    name.starts_with("remove-")
}

fn is_removal_radio_page(page: &xos_playbook::FeaturePage) -> bool {
    page.kind != xos_playbook::PageKind::Checkbox && page.options.iter().any(|o| is_removal_option(&o.name))
}

pub(super) fn utc_offset_minutes(display: &str) -> i32 {
    let Some(rest) = display.strip_prefix("(UTC") else { return 0 };
    let sign = match rest.chars().next() {
        Some('+') => 1,
        Some('-') => -1,
        _ => return 0,
    };
    let digits: String = rest[1..].chars().take(5).collect();
    let mut parts = digits.split(':');
    let h: i32 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    let m: i32 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    sign * (h * 60 + m)
}

fn time_zones() -> Vec<(String, String)> {
    let root = "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Time Zones";
    let mut zones: Vec<(String, String)> = xos_sys::reg_enum_sub_keys(root)
        .into_iter()
        .map(|id| {
            let display = xos_sys::reg_get_string(&format!("{root}\\{id}"), "Display").unwrap_or_else(|| id.clone());
            (id, display)
        })
        .collect();
    zones.sort_by(|a, b| utc_offset_minutes(&a.1).cmp(&utc_offset_minutes(&b.1)).then_with(|| a.1.cmp(&b.1)));
    zones
}

const COMPONENTS_WARNING: &str = "Removal cannot be undone. XOS cannot bring these components back, and Windows may not be able to either. If you need one later, reinstall Windows from an ISO built without removing it.";

fn component_titles(ids: &[String]) -> String {
    ids.iter().filter_map(|i| components::find(i)).map(|c| c.title).collect::<Vec<_>>().join(", ")
}

const BLOCK_DRIVERS_TITLE: &str = "Do not get drivers from Windows Update";
const BLOCK_DRIVERS_TEXT: &str = "Windows Update and device setup do not download drivers or device apps, from the first start of the installed Windows on, also during setup and the first sign-in. XOS blocks them later anyway; this closes the time before XOS runs. Install your drivers yourself, or put them in the Drivers folder above. The Update page can allow driver updates again.";

const RESET_BASE_TITLE: &str = "Clean up the component store (ResetBase)";
const RESET_BASE_TEXT: &str = "Deletes the older component versions the updates you add above replace, in the ISO and in the installed Windows. Works only together with updates; without them it is skipped, because on a stock image it makes the image larger. Updates added here can no longer be uninstalled; Windows Update keeps working.";

fn components_confirm_text(ids: &[String], deep_ids: &[String]) -> String {
    let mut lines: Vec<String> = ids.iter().filter_map(|i| components::find(i)).map(|c| format!("- {}", c.title)).collect();
    lines.extend(deep_ids.iter().filter_map(|i| deep::find(i)).map(|c| format!("- {} (deep removal)", c.title)));
    let mut text = format!(
        "These Windows parts will be removed from the image permanently:\n\n{}\n\n{}",
        lines.join("\n"),
        COMPONENTS_WARNING
    );
    if !deep_ids.is_empty() {
        text.push_str(&format!("\n\n{DEEP_WARNING}"));
    }
    text.push_str("\n\nRemove them?");
    text
}

const DEEP_WARNING: &str = "Deep removal changes Windows' servicing records, which Microsoft does not support. Cumulative updates may fail or bring removed parts back, and XOS cannot restore them. Use it only if you accept that risk.";

fn deep_titles(ids: &[String]) -> String {
    ids.iter().filter_map(|i| deep::find(i)).map(|c| c.title).collect::<Vec<_>>().join(", ")
}

fn deep_popup_text(c: &deep::DeepComponent) -> String {
    format!("{}\n\n{}\n\nWhat can break: {}\n\n{}\n\nChoose it anyway?", c.title, c.description, c.breaks, DEEP_WARNING)
}

fn state_key() -> String {
    format!("HKLM\\{}", config::STATE_KEY)
}

pub(super) fn read_report() -> Option<IsoReport> {
    let key = state_key();
    let state = xos_sys::reg_get_string(&key, "State")?;
    let lower = state.trim().to_ascii_lowercase();
    if lower != "failed" && lower != "completed-with-errors" {
        return None;
    }
    Some(IsoReport {
        state: lower,
        message: xos_sys::reg_get_string(&key, "Message").unwrap_or_default(),
        log_dir: xos_sys::reg_get_string(&key, "LogDir").unwrap_or_default(),
    })
}

fn free_bytes(path: &Path) -> Option<u64> {
    let probe: &Path = if path.is_dir() { path } else { path.parent()? };
    let wide: Vec<u16> = probe.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    let mut avail = 0u64;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut avail), None, None).ok()? };
    Some(avail)
}

fn latest_build_log(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("XOS-IsoBuild-") || !name.ends_with(".log") {
            continue;
        }
        let modified = entry.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(t, _)| modified > *t) {
            best = Some((modified, entry.path()));
        }
    }
    best.map(|(_, p)| p)
}

fn open_in_explorer(path: &Path, select: bool) {
    let args = if select {
        format!("/select,\"{}\"", path.display())
    } else {
        format!("\"{}\"", path.display())
    };
    if !xos_sys::shell_start("explorer.exe", &args) {
        log::log(&format!("[WARN] Setup: could not open {}", path.display()));
    }
}

fn iso_filter() -> [FileFilter; 1] {
    [FileFilter::new("ISO image", &["iso"])]
}

fn text_of(kind: &EventKind) -> Option<String> {
    match kind {
        EventKind::Text(t) | EventKind::Submit(t) => Some(t.clone()),
        _ => None,
    }
}

impl SetupPage {
    fn iso_issue(&self, s: &State) -> Option<String> {
        let info = s.iso.info.as_ref()?;
        let conf = s.conf.as_ref()?;
        logic::source_issue(info.build, &info.architecture, &conf.supported_builds, &conf.version)
    }

    pub(super) fn iso_busy(&self, s: &State) -> bool {
        s.running || s.iso.building
    }

    fn iso_block(&self, s: &State) -> Option<String> {
        let issue = self.iso_issue(s);
        logic::iso_block_reason(&logic::IsoReadiness {
            conf_loaded: s.conf.is_some(),
            elevated: s.iso.elevated,
            busy: self.iso_busy(s),
            has_source: s.iso.info.is_some(),
            source_issue: issue.as_deref(),
            has_output: s.iso.output.is_some(),
            local_account: s.iso.local,
            user: s.iso.user.trim(),
            free: s.iso.free,
            needed: logic::needed_bytes(s.iso.size, s.iso.updates_size, iso_is_esd(&s.iso)),
        })
    }

    pub(super) fn model_mode(&self, s: &State) -> Card {
        let selected = if s.mode == Mode::Iso { 1 } else { 0 };
        Card::new(
            "mode",
            "Mode",
            "Install XOS on this PC, or build a Windows installation ISO that sets XOS up on the first sign-in.",
        )
        .not_searchable()
        .controls(vec![Control::combo(
            "mode",
            vec!["Install on this PC".to_string(), "Build an XOS ISO".to_string()],
            selected,
        )
        .width(260.0)
        .enabled(!self.iso_busy(s))])
    }

    pub(super) fn step_issue(&self, s: &State, step: usize) -> Option<String> {
        match step {
            STEP_SOURCE => {
                if s.conf.is_none() {
                    Some("The playbook is not loaded yet.".to_string())
                } else if s.iso.info.is_none() {
                    Some("Choose a Windows ISO first.".to_string())
                } else if let Some(issue) = self.iso_issue(s) {
                    Some(issue)
                } else if s.iso.info.as_ref().is_some_and(|i| {
                    s.iso.edition as usize == i.editions.len() + 1 && !i.editions.iter().any(|e| s.iso.keep.contains(&e.index))
                }) {
                    Some("Choose the editions to keep.".to_string())
                } else {
                    None
                }
            }
            STEP_SETUP => {
                if s.iso.local {
                    let user = s.iso.user.trim();
                    if let Err(e) = xos_isobuild::request::check_user_name(user) {
                        return Some(e.to_string());
                    }
                    if let Err(e) = xos_isobuild::request::check_user_vs_computer(user, Some(&s.iso.computer_name)) {
                        return Some(e.to_string());
                    }
                }
                if !s.iso.computer_name.trim().is_empty() {
                    return unattend::computer_name_issue(&s.iso.computer_name);
                }
                None
            }
            STEP_ADD if features::conflict(&s.iso.features, &s.selection).is_some() => Some(
                "Remove WSL is ticked on the Remove step. Go back to Remove and untick Remove WSL, or untick WSL here.".to_string(),
            ),
            _ => None,
        }
    }

    fn first_blocked_before(&self, s: &State, target: usize) -> Option<(usize, String)> {
        (0..target).find_map(|i| self.step_issue(s, i).map(|r| (i, r)))
    }

    pub(super) fn model_iso_steps(&self, s: &State, bottom: bool) -> Card {
        let step = s.iso.step.min(STEPS.len() - 1);
        let locked = s.iso.building;
        let id = if bottom { "iso_nav_bottom" } else { "iso_steps" };
        let mut card = Card::new(
            id,
            format!("Step {} of {}: {}", step + 1, STEPS.len(), STEPS[step]),
            if bottom { "" } else { STEP_TEXT[step] },
        )
        .not_searchable()
        .full_width();
        if !bottom {
            let buttons: Vec<Control> = STEPS
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let style = if i == step { BtnStyle::Enable } else { BtnStyle::Action };
                    let reachable = self.first_blocked_before(s, i).is_none();
                    let mut b = Control::button(format!("iso_step.{i}"), format!("{}. {name}", i + 1), style)
                        .enabled(!locked && reachable);
                    if let Some((_, r)) = self.first_blocked_before(s, i) {
                        b = b.tooltip(r);
                    }
                    b
                })
                .collect();
            card = card.row(Row::new(buttons));
        }
        let issue = self.step_issue(s, step);
        if let Some(r) = &issue {
            if step < STEP_BUILD {
                card = card.controls(vec![Control::muted(r.clone())]);
            }
        }
        let mut actions = vec![Control::button("iso_back", "Back", BtnStyle::Action).enabled(!locked && step > 0)];
        if step + 1 < STEPS.len() {
            let mut next = Control::button("iso_next", format!("Next: {}", STEPS[step + 1]), BtnStyle::Enable)
                .enabled(!locked && issue.is_none());
            if let Some(r) = issue {
                next = next.tooltip(r);
            }
            actions.push(next);
        }
        card.actions(actions)
    }

    fn go_to_step(&self, host: &dyn Host, target: usize) {
        let snap = self.snapshot();
        if snap.iso.building || target >= STEPS.len() {
            return;
        }
        if let Some((i, reason)) = self.first_blocked_before(&snap, target) {
            host.set_status(&reason);
            self.update(|s| s.iso.step = i);
        } else {
            self.update(|s| s.iso.step = target);
        }
        host.publish(self.model());
        host.scroll_to_top();
    }

    pub(super) fn model_report(&self, s: &State) -> Option<Card> {
        let report = s.report.as_ref()?;
        let failed = report.state == "failed";
        let (badge, tone, headline) = if failed {
            (
                Badge::new("Failed", Tone::Red),
                Tone::Red,
                "XOS did not finish setting up after the Windows installation.",
            )
        } else {
            (
                Badge::new("Completed with errors", Tone::Orange),
                Tone::Orange,
                "XOS finished setting up after the Windows installation, with errors.",
            )
        };
        let mut card = Card::new(
            "isoreport",
            "ISO install",
            "The XOS setup that ran on the first sign-in after Windows was installed from an XOS ISO.",
        )
        .badge(badge)
        .not_searchable()
        .controls(vec![Control::label(headline).tone(tone)]);
        if !report.message.is_empty() {
            card = card.controls(vec![Control::muted(report.message.clone())]);
        }
        if !report.log_dir.is_empty() {
            card = card.controls(vec![Control::muted(format!("Log folder: {}", report.log_dir))]);
        }
        Some(card.actions(vec![
            Control::button("rep_logs", "Open log folder", BtnStyle::Action).enabled(!report.log_dir.is_empty()),
            Control::button("rep_retry", "Retry", BtnStyle::Warning).enabled(!self.iso_busy(s) && s.conf.is_some()),
            Control::button("rep_dismiss", "Dismiss", BtnStyle::Action).enabled(!self.iso_busy(s)),
        ]))
    }

    pub(super) fn model_iso_source(&self, s: &State) -> Card {
        let iso = &s.iso;
        let mut card = Card::new(
            "iso_source",
            "Source ISO",
            "The Windows 10 or 11 installation ISO the XOS ISO is built from. 64-bit (x64) images only.",
        )
        .not_searchable();
        match (&iso.path, &iso.info) {
            (Some(path), Some(info)) => {
                card = card.controls(vec![Control::label(path.display().to_string())]);
                card = card.controls(vec![
                    Control::stat("Build", info.build.to_string()),
                    Control::stat("Architecture", info.architecture.clone()),
                ]);
                let names: Vec<String> = info.editions.iter().map(|e| e.name.clone()).collect();
                card = card.controls(vec![Control::muted(format!(
                    "{} edition(s): {}. Default language: {}.",
                    names.len(),
                    names.join(", "),
                    info.default_language
                ))]);
                if let Some(issue) = self.iso_issue(s) {
                    card = card.controls(vec![Control::label(issue).tone(Tone::Red)]);
                }
            }
            (Some(path), None) => {
                card = card.controls(vec![Control::label(path.display().to_string())]);
                if let Some(e) = &iso.error {
                    card = card.controls(vec![Control::label("The ISO could not be read.").tone(Tone::Red)]);
                    card = card.controls(vec![Control::muted(e.clone())]);
                }
            }
            _ => {
                card = card.controls(vec![Control::muted("No ISO chosen.")]);
            }
        }
        card.actions(vec![Control::button("iso_choose", "Choose ISO...", BtnStyle::Action).enabled(!self.iso_busy(s))])
    }

    pub(super) fn model_iso_edition(&self, s: &State) -> Card {
        let iso = &s.iso;
        let (options, selected, enabled) = match &iso.info {
            Some(info) => {
                let names: Vec<String> = info.editions.iter().map(|e| e.name.clone()).collect();
                let options = logic::edition_options(&names);
                let selected = iso.edition.clamp(0, options.len() as i32 - 1);
                (options, selected, true)
            }
            None => (vec!["Choose an ISO first".to_string()], 0, false),
        };
        let choosing = iso.info.as_ref().is_some_and(|i| selected as usize == i.editions.len() + 1);
        let mut card = Card::new(
            "iso_edition",
            "Edition",
            "With an edition chosen, the ISO holds only that edition and Windows Setup skips the edition and product key screens. Keeping fewer editions makes the ISO smaller.",
        )
        .not_searchable()
        .controls(vec![
            Control::combo("iso_edition", options, selected)
                .width(360.0)
                .enabled(enabled && !self.iso_busy(s)),
        ])
        .controls(vec![Control::muted(GENERIC_KEY_NOTICE)]);
        if choosing {
            let names: Vec<String> = iso
                .info
                .as_ref()
                .map(|i| i.editions.iter().filter(|e| iso.keep.contains(&e.index)).map(|e| e.name.clone()).collect())
                .unwrap_or_default();
            card = card.controls(vec![if names.is_empty() {
                Control::label("No editions chosen yet.").tone(Tone::Red)
            } else {
                Control::muted(format!("Kept: {}", names.join(", ")))
            }]);
            if names.len() > 1 {
                card = card.controls(vec![Control::label(format!(
                    "All {} kept editions will be serviced one by one, which multiplies the build time.",
                    names.len()
                ))
                .tone(Tone::Orange)]);
            }
            card = card.actions(vec![Control::button("iso_keep", "Choose editions...", BtnStyle::Action).enabled(!self.iso_busy(s))]);
        } else if let Some(info) = &iso.info {
            if info.editions.len() > 1 && selected as usize == info.editions.len() {
                card = card.controls(vec![Control::label(format!(
                    "All {} editions will be serviced one by one, which can take 45 minutes or more. Pick a single edition above for a much faster build.",
                    info.editions.len()
                ))
                .tone(Tone::Orange)]);
            }
        }
        card
    }

    fn choose_editions(&self, host: &dyn Host) {
        let snap = self.snapshot();
        let Some(info) = &snap.iso.info else { return };
        let items: Vec<PickItem> = info
            .editions
            .iter()
            .map(|e| PickItem { id: e.index.to_string(), label: e.name.clone(), tone: Tone::Neutral })
            .collect();
        let picked = host.pick_many("Editions to keep", "The ISO holds only the editions you tick; Windows Setup asks which one to install.", "Filter editions", items, "Keep");
        if picked.is_empty() {
            return;
        }
        let keep: Vec<u32> = picked.iter().filter_map(|p| p.parse().ok()).collect();
        self.update(|s| s.iso.keep = keep);
        host.publish(self.model());
    }

    pub(super) fn model_iso_setup(&self, s: &State) -> Card {
        let iso = &s.iso;
        let editable = !self.iso_busy(s);
        let mut card = Card::new(
            "iso_setup",
            "Windows Setup",
            "What Windows Setup asks for on the installed PC. The disk to install to is always chosen during Setup; the ISO never wipes a disk by itself.",
        )
        .not_searchable()
        .controls(vec![Control::check(
            "iso_local",
            "Local account, no Microsoft account or internet needed",
            iso.local,
        )
        .enabled(editable)])
        .row(Row::new(vec![
            Control::label("User name"),
            Control::text_input("iso_user", iso.user.clone(), "User name")
                .width(220.0)
                .max_len(20)
                .enabled(editable && iso.local),
        ]));
        if iso.local && !iso.user.is_empty() {
            let user_err = xos_isobuild::request::check_user_name(iso.user.trim())
                .and_then(|()| xos_isobuild::request::check_user_vs_computer(iso.user.trim(), Some(&iso.computer_name)))
                .err()
                .map(|e| e.to_string());
            if let Some(issue) = user_err {
                card = card.controls(vec![Control::label(issue).tone(Tone::Red)]);
            }
        }
        card.row(Row::new(vec![
            Control::label("Password"),
            Control::text_input("iso_pass", iso.password.clone(), "Password (can be empty)")
                .width(220.0)
                .enabled(editable && iso.local),
        ]))
        .controls(vec![Control::muted("The password is stored in the ISO; anyone with the ISO can read it.")])
        .controls(vec![Control::check(
            "iso_bypass",
            "Bypass Windows 11 hardware checks (TPM, Secure Boot, RAM, CPU)",
            iso.bypass,
        )
        .enabled(editable)])
        .controls(vec![Control::check("iso_oobe", "Skip the privacy and region screens", iso.oobe).enabled(editable)])
        .row(Row::new(vec![
            Control::label("Keyboard"),
            Control::text_input("iso_kbd", iso.keyboard.clone(), "en-US")
                .width(140.0)
                .enabled(editable && iso.oobe),
            Control::label("Region"),
            Control::text_input("iso_region", iso.region.clone(), "en-US")
                .width(140.0)
                .enabled(editable && iso.oobe),
        ]))
    }

    fn folder_row(&self, label: &str, id: &str, path: &Option<PathBuf>, enabled: bool) -> Row {
        Row::new(vec![
            Control::label(label),
            Control::muted(path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "None".to_string())),
            Control::button(format!("{id}_pick"), "Choose...", BtnStyle::Action).enabled(enabled),
            Control::button(format!("{id}_clear"), "Clear", BtnStyle::Action).enabled(enabled && path.is_some()),
        ])
    }

    pub(super) fn model_iso_extras(&self, s: &State) -> Card {
        let iso = &s.iso;
        let editable = !self.iso_busy(s);
        let mut card = Card::new(
            "iso_extras",
            "Drivers and updates",
            "Drivers are added to the installed image and to Windows Setup, so storage and network drivers work during the installation. Updates are .msu or .cab packages.",
        )
        .not_searchable()
        .row(self.folder_row("Drivers folder", "iso_drivers", &iso.drivers, editable))
        .row(self.folder_row("Updates folder", "iso_updates", &iso.updates, editable))
        .controls(vec![Control::check("iso_block_drivers", BLOCK_DRIVERS_TITLE, iso.block_drivers)
            .tooltip(BLOCK_DRIVERS_TEXT)
            .enabled(editable)]);
        if iso.updates.is_some() {
            card = card.controls(vec![Control::muted(format!(
                "{} update package(s), {}.",
                iso.updates_count,
                logic::format_size(iso.updates_size)
            ))]);
        }
        card
    }

    pub(super) fn model_iso_apps(&self, s: &State) -> Card {
        let iso = &s.iso;
        let editable = !self.iso_busy(s);
        let mut card = Card::new(
            "iso_apps",
            "Apps",
            "Choose which apps and app groups XOS removes (untick any you want to keep), and whether to strip XOS-removed apps from the image offline so they are never installed for any user.",
        )
        .not_searchable()
        .controls(vec![Control::check(
            "iso_remove_apps",
            "Remove XOS-removed apps from the image",
            iso.remove_apps,
        )
        .enabled(editable)]);
        if let Some(conf) = &s.conf {
            for (i, page) in conf.pages.iter().enumerate() {
                if !is_removal_radio_page(page) {
                    continue;
                }
                let lock = page.options.iter().find_map(|o| self.option_lock(s, &o.name));
                let selected = match lock {
                    Some(l) => page.options.iter().position(|o| o.name == l.option),
                    None => logic::radio_index(page, &s.selection),
                };
                let texts: Vec<String> = page.options.iter().map(|o| o.text.clone()).collect();
                card = card.controls(vec![Control::combo(
                    format!("opt{i}"),
                    texts,
                    selected.map(|v| v as i32).unwrap_or(-1),
                )
                .width(360.0)
                .enabled(editable && lock.is_none())]);
                if let Some(l) = lock {
                    card = card.controls(vec![Control::muted(l.reason)]);
                }
                if let Some(d) = selected
                    .and_then(|v| page.options.get(v))
                    .map(|o| o.description.clone())
                    .filter(|d| !d.is_empty())
                {
                    card = card.controls(vec![Control::muted(d)]);
                }
            }
            for (i, page) in conf.pages.iter().enumerate() {
                if page.kind != xos_playbook::PageKind::Checkbox {
                    continue;
                }
                for (j, opt) in page.options.iter().enumerate() {
                    if !is_removal_option(&opt.name) {
                        continue;
                    }
                    let lock = self.option_lock(s, &opt.name);
                    let mut check = Control::check(
                        format!("opt{i}.{j}"),
                        opt.text.clone(),
                        lock.is_some() || logic::is_selected(&s.selection, &opt.name),
                    )
                    .enabled(editable && lock.is_none());
                    if !opt.description.is_empty() {
                        check = check.tooltip(opt.description.clone());
                    }
                    card = card.controls(vec![check]);
                    if let Some(l) = lock {
                        card = card.controls(vec![Control::muted(l.reason)]);
                    } else if !opt.description.is_empty() {
                        card = card.controls(vec![Control::muted(opt.description.clone())]);
                    }
                }
            }
        }
        card
    }

    pub(super) fn model_iso_components(&self, s: &State) -> Card {
        let iso = &s.iso;
        let editable = !self.iso_busy(s);
        let mut card = Card::new(
            "iso_components",
            "Remove Windows components",
            "Removes Windows components from the image with Windows' own servicing tool (DISM), so they are never installed. Components the chosen Windows build does not have are skipped.",
        )
        .not_searchable()
        .controls(vec![Control::label(COMPONENTS_WARNING).tone(Tone::Orange)]);
        for c in components::CATALOG {
            card = card
                .controls(vec![Control::check(
                    format!("iso_comp.{}", c.id),
                    c.title,
                    iso.components.iter().any(|x| x == c.id),
                )
                .tooltip(c.description)
                .enabled(editable)])
                .controls(vec![Control::muted(c.description)]);
        }
        card
    }

    pub(super) fn model_iso_setup_cards(&self, s: &State) -> Vec<Card> {
        vec![self.model_iso_setup(s), self.model_iso_machine(s)]
    }

    pub(super) fn model_iso_machine(&self, s: &State) -> Card {
        let iso = &s.iso;
        let editable = !self.iso_busy(s);
        let mut zones = vec!["Let Windows choose (from the region)".to_string()];
        zones.extend(iso.zones.iter().map(|(_, d)| d.clone()));
        let mut card = Card::new(
            "iso_machine",
            "This PC",
            "The computer name, time zone and registration details the installed Windows starts with. Leave a field empty to let Windows decide. The time zone list is this PC's; an older Windows ISO may lack a zone added later.",
        )
        .not_searchable()
        .row(Row::new(vec![
            Control::label("Computer name"),
            Control::text_input("iso_pcname", iso.computer_name.clone(), "Windows picks one").width(220.0).max_len(15).enabled(editable),
        ]));
        if let Some(issue) = (!iso.computer_name.trim().is_empty()).then(|| unattend::computer_name_issue(&iso.computer_name)).flatten() {
            card = card.controls(vec![Control::label(issue).tone(Tone::Red)]);
        }
        card.row(Row::new(vec![
            Control::label("Time zone"),
            Control::combo("iso_tz", zones.clone(), iso.time_zone.clamp(0, zones.len() as i32 - 1)).width(420.0).enabled(editable),
        ]))
        .row(Row::new(vec![
            Control::label("Registered owner"),
            Control::text_input("iso_owner", iso.owner.clone(), "Optional").width(220.0).enabled(editable),
        ]))
        .row(Row::new(vec![
            Control::label("Organization"),
            Control::text_input("iso_org", iso.organization.clone(), "Optional").width(220.0).enabled(editable),
        ]))
    }

    pub(super) fn model_iso_features(&self, s: &State) -> Card {
        let iso = &s.iso;
        let editable = !self.iso_busy(s);
        let mut card = Card::new(
            "iso_features",
            "Windows features",
            "Optional Windows features to turn on in the image, so they are ready on the first start. Features the chosen edition does not have are skipped with a warning.",
        )
        .not_searchable();
        for f in features::CATALOG {
            card = card
                .controls(vec![Control::check(format!("iso_feat.{}", f.id), f.title, iso.features.iter().any(|x| x == f.id))
                    .tooltip(f.description)
                    .enabled(editable)])
                .controls(vec![Control::muted(f.description)]);
        }
        card
    }

    pub(super) fn model_iso_remove_cards(&self, s: &State) -> Vec<Card> {
        vec![self.model_iso_apps(s), self.model_iso_components(s), self.model_iso_deep(s)]
    }

    pub(super) fn model_iso_deep(&self, s: &State) -> Card {
        let iso = &s.iso;
        let editable = !self.iso_busy(s);
        let mut card = Card::new(
            "iso_deep",
            "Deep removal (risky)",
            "Removes parts Windows does not let you remove, by changing its servicing records first, like NTLite or MSMG Toolkit. Each choice asks you to confirm what can break.",
        )
        .not_searchable()
        .badge_opt((!iso.deep.is_empty()).then(|| Badge::new(format!("{} chosen", iso.deep.len()), Tone::Red)))
        .controls(vec![Control::label(DEEP_WARNING).tone(Tone::Red)]);
        for c in deep::CATALOG {
            card = card
                .controls(vec![Control::check(format!("iso_deep.{}", c.id), c.title, iso.deep.iter().any(|x| x == c.id))
                    .tooltip(c.description)
                    .enabled(editable)])
                .controls(vec![Control::muted(c.description)])
                .controls(vec![Control::muted(format!("Can break: {}", c.breaks)).tone(Tone::Orange)]);
        }
        card
    }

    pub(super) fn model_iso_add_cards(&self, s: &State) -> Vec<Card> {
        vec![self.model_iso_extras(s), self.model_iso_features(s)]
    }

    pub(super) fn model_iso_customize_cards(&self, s: &State) -> Vec<Card> {
        let Some(conf) = &s.conf else { return Vec::new() };
        let editable = !self.iso_busy(s);
        let mut cards = Vec::new();
        for (i, page) in conf.pages.iter().enumerate() {
            if is_removal_radio_page(page) {
                continue;
            }
            match page.kind {
                xos_playbook::PageKind::Checkbox => {
                    let kept: Vec<(usize, &xos_playbook::FeatureOption)> = page
                        .options
                        .iter()
                        .enumerate()
                        .filter(|(_, o)| !is_removal_option(&o.name))
                        .collect();
                    if kept.is_empty() {
                        continue;
                    }
                    let mut card = Card::new(format!("opt{i}"), logic::group_title(i), page.description.clone()).not_searchable();
                    for (j, opt) in kept {
                        let lock = self.option_lock(s, &opt.name);
                        let mut check = Control::check(
                            format!("opt{i}.{j}"),
                            opt.text.clone(),
                            lock.is_some() || logic::is_selected(&s.selection, &opt.name),
                        )
                        .enabled(editable && lock.is_none());
                        if !opt.description.is_empty() {
                            check = check.tooltip(opt.description.clone());
                        }
                        card = card.controls(vec![check]);
                        if let Some(l) = lock {
                            card = card.controls(vec![Control::muted(l.reason)]);
                        } else if !opt.description.is_empty() {
                            card = card.controls(vec![Control::muted(opt.description.clone())]);
                        }
                    }
                    cards.push(card);
                }
                _ => {
                    let mut card = Card::new(format!("opt{i}"), logic::group_title(i), page.description.clone()).not_searchable();
                    let lock = page.options.iter().find_map(|o| self.option_lock(s, &o.name));
                    let selected = match lock {
                        Some(l) => page.options.iter().position(|o| o.name == l.option),
                        None => logic::radio_index(page, &s.selection),
                    };
                    let texts: Vec<String> = page.options.iter().map(|o| o.text.clone()).collect();
                    card = card.controls(vec![Control::combo(
                        format!("opt{i}"),
                        texts,
                        selected.map(|v| v as i32).unwrap_or(-1),
                    )
                    .width(360.0)
                    .enabled(editable && lock.is_none())]);
                    if let Some(l) = lock {
                        card = card.controls(vec![Control::muted(l.reason)]);
                    }
                    if let Some(d) = selected
                        .and_then(|v| page.options.get(v))
                        .map(|o| o.description.clone())
                        .filter(|d| !d.is_empty())
                    {
                        card = card.controls(vec![Control::muted(d)]);
                    }
                    cards.push(card);
                }
            }
        }
        cards
    }

    pub(super) fn model_iso_size(&self, s: &State) -> Card {
        let iso = &s.iso;
        let editable = !self.iso_busy(s);
        Card::new(
            "iso_size",
            "Make Windows smaller",
            "Makes the ISO and the installed Windows smaller with Windows' own servicing tool (DISM).",
        )
        .not_searchable()
        .controls(vec![Control::check("iso_reset_base", RESET_BASE_TITLE, iso.reset_base).tooltip(RESET_BASE_TEXT).enabled(editable)])
        .controls(vec![Control::muted(RESET_BASE_TEXT)])
    }

    pub(super) fn model_iso_output(&self, s: &State) -> Card {
        let iso = &s.iso;
        let mut card = Card::new(
            "iso_output",
            "Output",
            "The ISO file to write. XOS never writes to a USB drive; use a tool such as Rufus to put the ISO on one. In Rufus, uncheck all options in its Windows User Experience popup so it does not replace XOS's setup answer file.",
        )
        .not_searchable();
        card = card.controls(vec![match &iso.output {
            Some(p) => Control::label(p.display().to_string()),
            None => Control::muted("No output file chosen."),
        }]);
        let needed = logic::needed_bytes(iso.size, iso.updates_size, iso_is_esd(iso));
        if let (Some(out), Some(free)) = (&iso.output, iso.free) {
            let line = format!(
                "Free space on {}: {}. Needed: about {} (about 3 times the source ISO size, 4.5 times when it holds an install.esd, plus the updates).",
                logic::drive_of(out),
                logic::format_size(free),
                logic::format_size(needed)
            );
            card = card.controls(vec![if free < needed {
                Control::label(line).tone(Tone::Red)
            } else {
                Control::muted(line)
            }]);
        } else if iso.size > 0 {
            card = card.controls(vec![Control::muted(format!(
                "Needed on the output drive: about {} (3 times the source ISO size, plus the updates).",
                logic::format_size(needed)
            ))]);
        }
        card.actions(vec![Control::button("iso_save", "Save as...", BtnStyle::Action).enabled(!self.iso_busy(s))])
    }

    pub(super) fn model_iso_build(&self, s: &State) -> Card {
        let iso = &s.iso;
        let reason = self.iso_block(s);
        let badge = if iso.building {
            Some(Badge::new("Building", Tone::Blue))
        } else {
            match &iso.outcome {
                Some(Outcome::Done(_)) => Some(Badge::new("Done", Tone::Green)),
                Some(Outcome::Failed { .. }) => Some(Badge::new("Failed", Tone::Red)),
                None => None,
            }
        };
        let mut card = Card::new(
            "iso_build",
            BUILD_TITLE,
            "Writes the ISO with the choices of the earlier steps. Keep XOS open until the build finishes; it can take a long time.",
        )
        .badge_opt(badge)
        .not_searchable()
        .full_width()
        .controls(vec![Control::muted(GENERIC_KEY_NOTICE)]);
        if iso.building {
            let text = if iso.cancelling {
                "Cancelling...".to_string()
            } else if iso.stage.is_empty() {
                "Starting...".to_string()
            } else {
                iso.stage.clone()
            };
            card = card.controls(vec![Control::progress("iso_progress", iso.percent as f32 / 100.0, text)]);
        }
        if iso.building || iso.outcome.is_some() {
            let skip = iso.tail.len().saturating_sub(LOG_LINES);
            for line in iso.tail.iter().skip(skip) {
                card = card.controls(vec![Control::muted(line.clone())]);
            }
        }
        for w in &iso.warnings {
            card = card.controls(vec![Control::label(format!("Warning: {w}")).tone(Tone::Orange)]);
        }
        let mut show = false;
        if !iso.building {
            match &iso.outcome {
                Some(Outcome::Done(sum)) => {
                    show = true;
                    card = card.controls(vec![
                        Control::label(format!("ISO written: {}", sum.output_iso.display())).tone(Tone::Green)
                    ]);
                    card = card.controls(vec![
                        Control::stat("Size", logic::format_size(sum.size_bytes)),
                        Control::stat("Time", logic::format_duration(sum.elapsed_secs)),
                        Control::stat("Edition", sum.edition.clone()),
                        Control::stat("Apps removed", sum.removed_apps.to_string()),
                        Control::stat("Components removed", sum.removed_components.to_string()),
                        Control::stat("Deep removal", sum.removed_deep.to_string()),
                    ]);
                    card = card.controls(vec![Control::muted(format!("Build log: {}", sum.log_file.display()))]);
                }
                Some(Outcome::Failed { message, log }) => {
                    card = card.controls(vec![Control::label(message.clone()).tone(Tone::Red)]);
                    if let Some(l) = log {
                        card = card.controls(vec![Control::muted(format!("Build log: {}", l.display()))]);
                    }
                }
                None => {}
            }
            if let Some(r) = &reason {
                card = card.controls(vec![Control::muted(r.clone())]);
            }
        }
        let mut build = Control::button("iso_go", BUILD_TITLE, BtnStyle::Warning).enabled(reason.is_none());
        if let Some(r) = reason {
            build = build.tooltip(r);
        }
        let cancel = Control::button("iso_cancel", "Cancel", BtnStyle::Action)
            .enabled(iso.building && !iso.cancelling)
            .always_enabled();
        let mut actions = vec![build, cancel];
        if show {
            actions.push(Control::button("iso_show", "Show in folder", BtnStyle::Action));
        }
        card.actions(actions)
    }

    pub(super) fn refresh_iso(&self) {
        let report = read_report();
        let elevated = xos_playbook::identity::is_elevated();
        self.update(|s| {
            s.report = report;
            s.iso.elevated = elevated;
        });
    }

    fn choose_iso(&self, host: &dyn Host) {
        if !xos_playbook::identity::is_elevated() {
            self.update(|s| s.iso.elevated = false);
            host.set_status("Reading an ISO needs administrator rights. Start XOS as administrator.");
            host.publish(self.model());
            return;
        }
        let initial = self.snapshot().iso.path.and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let Some(path) = host.open_file("Choose the Windows ISO", &iso_filter(), initial) else {
            return;
        };
        log::op(&format!("Setup/ISO: reading {}", path.display()));
        self.set_busy(host, Some("Reading the ISO. This can take a minute..."));
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let read = mount::read_iso_info(&path);
        self.set_busy(host, None);
        match read {
            Ok(info) => {
                log::result(true, "Setup/ISO read", &format!("build {} {}", info.build, info.architecture));
                self.update(|s| {
                    s.iso.edition = info.editions.len() as i32;
                    s.iso.keep.clear();
                    s.iso.step = STEP_SOURCE;
                    s.iso.path = Some(path.clone());
                    s.iso.size = size;
                    s.iso.info = Some(info);
                    s.iso.error = None;
                    s.iso.outcome = None;
                });
                let status = self.iso_issue(&self.snapshot()).unwrap_or_else(|| "ISO read.".to_string());
                host.set_status(&status);
            }
            Err(e) => {
                log::result(false, "Setup/ISO read", &format!("{e:#}"));
                self.update(|s| {
                    s.iso.path = Some(path.clone());
                    s.iso.size = size;
                    s.iso.info = None;
                    s.iso.keep.clear();
                    s.iso.step = STEP_SOURCE;
                    s.iso.error = Some(format!("{e:#}"));
                });
                host.set_status("The ISO could not be read.");
            }
        }
        host.publish(self.model());
    }

    fn save_as(&self, host: &dyn Host) {
        let snap = self.snapshot();
        let name = match (&snap.iso.info, &snap.conf) {
            (Some(info), Some(conf)) => logic::default_output_name(info.build, &conf.version),
            _ => "XOS.iso".to_string(),
        };
        let initial = snap
            .iso
            .output
            .as_ref()
            .and_then(|p| p.parent())
            .or_else(|| snap.iso.path.as_ref().and_then(|p| p.parent()))
            .map(|d| d.to_path_buf());
        let Some(path) = host.save_file("Save the XOS ISO", &iso_filter(), &name, initial) else {
            return;
        };
        let path = logic::with_iso_extension(path);
        let free = free_bytes(&path);
        self.update(|s| {
            s.iso.output = Some(path);
            s.iso.free = free;
        });
        host.publish(self.model());
    }

    fn pick_drivers(&self, host: &dyn Host) {
        let initial = self.snapshot().iso.drivers;
        if let Some(dir) = host.pick_folder("Choose the drivers folder", initial) {
            self.update(|s| s.iso.drivers = Some(dir));
        }
        host.publish(self.model());
    }

    fn pick_updates(&self, host: &dyn Host) {
        let initial = self.snapshot().iso.updates;
        let Some(dir) = host.pick_folder("Choose the updates folder", initial) else {
            return;
        };
        let packages = job::update_packages(&dir);
        if packages.is_empty() {
            host.warn("This folder holds no .msu or .cab update packages.", TITLE);
            return;
        }
        let size: u64 = packages.iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum();
        self.update(|s| {
            s.iso.updates = Some(dir);
            s.iso.updates_count = packages.len();
            s.iso.updates_size = size;
        });
        host.publish(self.model());
    }

    fn summary_lines(&self, s: &State, req: &BuildRequest) -> Vec<String> {
        let edition = match (&s.iso.info, req.edition_index) {
            (Some(info), Some(i)) => info
                .editions
                .iter()
                .find(|e| e.index == i)
                .map(|e| e.name.clone())
                .unwrap_or_default(),
            (Some(info), None) if info.editions.len() > 1 => {
                format!("All {} editions (Windows Setup asks; servicing every edition takes much longer)", info.editions.len())
            }
            _ => "Windows Setup asks".to_string(),
        };
        let yes = |on: bool| if on { "yes" } else { "no" };
        let dir = |d: &Option<PathBuf>| d.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "none".to_string());
        let lines = [
            format!("Source: {}", req.source_iso.display()),
            if req.keep_editions.is_empty() {
                format!("Edition: {edition}")
            } else {
                format!(
                    "Editions kept (Windows Setup asks): {}",
                    s.iso
                        .info
                        .as_ref()
                        .map(|i| i.editions.iter().filter(|e| req.keep_editions.contains(&e.index)).map(|e| e.name.clone()).collect::<Vec<_>>().join(", "))
                        .unwrap_or_default()
                )
            },
            format!("Output: {}", req.output_iso.display()),
            format!(
                "Playbook: v{} with {} option(s)",
                s.conf.as_ref().map(|c| c.version.as_str()).unwrap_or("?"),
                req.options.len()
            ),
            match &req.local_account {
                Some(a) => format!("Local account: {}", a.user),
                None => "Local account: no".to_string(),
            },
            format!("Bypass hardware checks: {}", yes(req.bypass_hardware)),
            format!("Computer name: {}", req.computer_name.as_deref().unwrap_or("Windows picks one")),
            format!(
                "Time zone: {}",
                req.time_zone
                    .as_ref()
                    .and_then(|z| s.iso.zones.iter().find(|(id, _)| id == z).map(|(_, d)| d.clone()))
                    .unwrap_or_else(|| "from the region".to_string())
            ),
            match &req.skip_oobe {
                Some(o) => format!(
                    "Skip privacy and region screens: keyboard {}, region {}",
                    o.input_locale, o.user_locale
                ),
                None => "Skip privacy and region screens: no".to_string(),
            },
            format!("Drivers: {}", dir(&req.drivers_dir)),
            format!("Updates: {}", dir(&req.updates_dir)),
            format!("Do not get drivers from Windows Update: {}", yes(req.block_driver_updates)),
            if req.add_features.is_empty() {
                "Windows features to turn on: none".to_string()
            } else {
                format!(
                    "Windows features to turn on: {}",
                    req.add_features.iter().filter_map(|i| features::find(i)).map(|f| f.title).collect::<Vec<_>>().join(", ")
                )
            },
            format!("Remove XOS-removed apps: {}", yes(req.remove_apps_offline)),
            if req.remove_components.is_empty() {
                "Remove Windows components: none".to_string()
            } else {
                format!("Remove Windows components ({}, permanent): {}", req.remove_components.len(), component_titles(&req.remove_components))
            },
            if req.remove_deep.is_empty() {
                "Deep removal: none".to_string()
            } else {
                format!("Deep removal ({}, risky): {}", req.remove_deep.len(), deep_titles(&req.remove_deep))
            },
            format!("Clean up the component store (ResetBase): {}", yes(req.reset_base)),
        ];
        lines.to_vec()
    }

    fn confirm_text(&self, s: &State, req: &BuildRequest) -> String {
        let mut lines = self.summary_lines(s, req);
        lines.push(String::new());
        lines.push("The build can take a long time and needs the free space shown on the page. Continue?".to_string());
        lines.join("\n")
    }

    pub(super) fn model_iso_summary(&self, s: &State) -> Option<Card> {
        let mut preview = s.clone();
        if preview.iso.output.is_none() {
            preview.iso.output = Some(PathBuf::from("not chosen yet"));
        }
        let req = self.build_request(&preview)?;
        let mut card = Card::new("iso_summary", "Summary", "What the ISO will contain. Go back to a step to change it.")
            .not_searchable()
            .full_width();
        for line in self.summary_lines(&preview, &req) {
            card = card.controls(vec![Control::muted(line)]);
        }
        Some(card)
    }

    pub(super) fn build_request(&self, s: &State) -> Option<BuildRequest> {
        let iso = &s.iso;
        let info = iso.info.as_ref()?;
        let conf = s.conf.as_ref()?;
        let mut req = BuildRequest::new(iso.path.clone()?, iso.output.clone()?);
        req.edition_index = info.editions.get(iso.edition.max(0) as usize).map(|e| e.index);
        req.playbook = match &s.source {
            PayloadSource::Apbx(p) => PlaybookSource::Apbx(p.clone()),
            _ => PlaybookSource::Embedded,
        };
        req.options = logic::ordered_options(conf, &s.selection);
        req.local_account = iso
            .local
            .then(|| LocalAccount { user: iso.user.trim().to_string(), password: iso.password.clone() });
        req.bypass_hardware = iso.bypass;
        req.skip_oobe = iso.oobe.then(|| SkipOobe {
            input_locale: iso.keyboard.trim().to_string(),
            user_locale: iso.region.trim().to_string(),
        });
        req.drivers_dir = iso.drivers.clone();
        req.updates_dir = iso.updates.clone();
        req.remove_apps_offline = iso.remove_apps;
        req.remove_components = components::CATALOG
            .iter()
            .filter(|c| iso.components.iter().any(|x| x == c.id))
            .map(|c| c.id.to_string())
            .collect();
        req.remove_deep = deep::CATALOG
            .iter()
            .filter(|c| iso.deep.iter().any(|x| x == c.id))
            .map(|c| c.id.to_string())
            .collect();
        deep::apply_locks(&req.remove_deep, &req.remove_components, &mut req.options);
        req.options = logic::ordered_options(conf, &req.options);
        if req.edition_index.is_none() && iso.edition as usize == info.editions.len() + 1 {
            req.keep_editions = info.editions.iter().map(|e| e.index).filter(|i| iso.keep.contains(i)).collect();
        }
        req.add_features = features::CATALOG
            .iter()
            .filter(|f| iso.features.iter().any(|x| x == f.id))
            .map(|f| f.id.to_string())
            .collect();
        let text = |v: &str| Some(v.trim().to_string()).filter(|v| !v.is_empty());
        req.computer_name = text(&iso.computer_name);
        req.owner = text(&iso.owner);
        req.organization = text(&iso.organization);
        req.time_zone = (iso.time_zone > 0).then(|| iso.zones.get(iso.time_zone as usize - 1).map(|(id, _)| id.clone())).flatten();
        req.reset_base = iso.reset_base;
        req.block_driver_updates = iso.block_drivers;
        Some(req)
    }

    fn start_build(&self, host: &dyn Host) {
        let snap = self.snapshot();
        if let Some(reason) = self.iso_block(&snap) {
            host.warn(&reason, BUILD_TITLE);
            return;
        }
        if let Some((step, reason)) = self.first_blocked_before(&snap, STEP_BUILD) {
            host.warn(&format!("Step {} ({}): {reason}", step + 1, STEPS[step]), BUILD_TITLE);
            return;
        }
        let Some(req) = self.build_request(&snap) else {
            host.error("The build settings are incomplete.", BUILD_TITLE);
            return;
        };
        if let Err(e) = req.validate() {
            host.warn(&format!("{e:#}"), BUILD_TITLE);
            return;
        }
        if !(req.remove_components.is_empty() && req.remove_deep.is_empty())
            && !host.confirm(&components_confirm_text(&req.remove_components, &req.remove_deep), BUILD_TITLE, Icon::Warning)
        {
            return;
        }
        if !host.confirm(&self.confirm_text(&snap, &req), BUILD_TITLE, Icon::Question) {
            return;
        }
        let _op = app_state::operation();
        let started = Instant::now();
        let out_dir = req.output_dir();
        log::op(&format!(
            "Setup/ISO: building {} from {} with {} option(s)",
            req.output_iso.display(),
            req.source_iso.display(),
            req.options.len()
        ));
        let handle = Arc::new(job::start(req));
        *self.build.lock().unwrap() = Some(handle.clone());
        self.update(|s| {
            s.iso.building = true;
            s.iso.cancelling = false;
            s.iso.percent = 0;
            s.iso.stage.clear();
            s.iso.tail.clear();
            s.iso.warnings.clear();
            s.iso.outcome = None;
        });
        host.set_status("Building the XOS ISO.");
        host.publish(self.model());
        let mut shown = (String::new(), 0u32, 0usize);
        let (done, tail, warnings) = loop {
            let snap = handle.snapshot();
            let key = (snap.stage.clone(), snap.percent, snap.log_total);
            if key != shown {
                shown = key;
                if !snap.stage.is_empty() {
                    host.set_status(&format!("XOS ISO: {}", snap.stage));
                }
                self.update(|s| {
                    s.iso.stage = snap.stage.clone();
                    s.iso.percent = snap.percent;
                    s.iso.tail = snap.log_tail.clone();
                    s.iso.warnings = snap.warnings.clone();
                });
                host.publish(self.model());
            }
            if let Some(done) = snap.finished {
                break (done, snap.log_tail, snap.warnings);
            }
            std::thread::sleep(POLL);
        };
        *self.build.lock().unwrap() = None;
        let ok = done.is_ok();
        let partial = ok && !warnings.is_empty();
        let outcome = match done {
            Ok(summary) => Outcome::Done(summary),
            Err(message) => Outcome::Failed { message, log: latest_build_log(&out_dir) },
        };
        let detail = match &outcome {
            Outcome::Done(s) => format!("{} | {} warning(s)", s.output_iso.display(), warnings.len()),
            Outcome::Failed { message, .. } => message.clone(),
        };
        log::result(ok, "Setup/ISO build", &detail);
        log::action_done(PAGE_ID, !ok, partial, Some(&detail));
        log::perf("Setup/ISO build", started.elapsed().as_millis());
        let (text, icon) = match &outcome {
            Outcome::Done(s) => {
                let mut t = format!(
                    "The XOS ISO was written.\n\n{}\n{}, built in {}.\n\nIf you write this ISO to USB with Rufus, uncheck all options in Rufus's Windows User Experience popup so it does not replace XOS's setup answer file.",
                    s.output_iso.display(),
                    logic::format_size(s.size_bytes),
                    logic::format_duration(s.elapsed_secs)
                );
                for w in &warnings {
                    t.push_str(&format!("\n\nWarning: {w}"));
                }
                (t, if partial { Icon::Warning } else { Icon::Information })
            }
            Outcome::Failed { message, log } => {
                let mut t = format!("The ISO was not built.\n\n{message}");
                if let Some(l) = log {
                    t.push_str(&format!("\n\nBuild log:\n{}", l.display()));
                }
                (t, Icon::Error)
            }
        };
        self.update(|s| {
            s.iso.building = false;
            s.iso.cancelling = false;
            s.iso.tail = tail;
            s.iso.warnings = warnings;
            s.iso.outcome = Some(outcome);
            s.iso.free = s.iso.output.as_deref().and_then(free_bytes);
        });
        host.set_status(if ok { "XOS ISO: done." } else { "XOS ISO: the build did not finish." });
        host.publish(self.model());
        host.dialog(&text, BUILD_TITLE, Buttons::Ok, icon);
    }

    fn cancel_build(&self, host: &dyn Host) {
        if !host.confirm("Stop the build? The partly written files are deleted.", BUILD_TITLE, Icon::Warning) {
            return;
        }
        let handle = self.build.lock().unwrap().clone();
        if let Some(h) = handle {
            h.cancel();
            self.update(|s| s.iso.cancelling = true);
            log::op("Setup/ISO: cancel requested");
            host.set_status("XOS ISO: cancelling.");
            host.publish(self.model());
        }
    }

    fn report_logs(&self) {
        if let Some(r) = self.snapshot().report {
            if !r.log_dir.is_empty() {
                open_in_explorer(Path::new(&r.log_dir), false);
            }
        }
    }

    fn dismiss_report(&self, host: &dyn Host) {
        xos_sys::reg_set_string(&state_key(), "State", "dismissed");
        self.update(|s| s.report = None);
        host.publish(self.model());
    }

    fn retry_report(&self, host: &dyn Host) {
        let dir = config::installed_payload_dir();
        let cfg = match IsoSetupConfig::load(&dir.join(config::CONFIG_FILE)) {
            Ok(c) => c,
            Err(e) => {
                host.error(&format!("The saved XOS ISO setup could not be read.\n\n{e:#}"), TITLE);
                return;
            }
        };
        let (source, file_name) = if cfg.uses_embedded_playbook() {
            (PayloadSource::Embedded, None)
        } else {
            (PayloadSource::Apbx(dir.join(config::APBX_FILE)), Some(config::APBX_FILE.to_string()))
        };
        self.set_busy(host, Some("Reading the playbook..."));
        let loaded = read_conf(&source);
        self.set_busy(host, None);
        match loaded {
            Ok(conf) => {
                *self.payload_cache.lock().unwrap() = None;
                self.update(|s| {
                    s.source = source;
                    s.file_name = file_name;
                    s.conf = Some(conf);
                    s.load_error = None;
                    s.selection = cfg.options.clone();
                    s.selection_touched = true;
                    s.mode = Mode::Install;
                });
                self.recheck();
                host.publish(self.model());
            }
            Err(e) => {
                host.error(&format!("The playbook of the XOS ISO could not be read.\n\n{e:#}"), TITLE);
                return;
            }
        }
        self.install(host);
        if matches!(self.snapshot().last_result, Some(xos_playbook::host::RunResult::Complete)) {
            self.dismiss_report(host);
        }
    }

    pub(super) fn handle_iso(&self, host: &dyn Host, event: &Event) -> bool {
        match (event.control.as_str(), &event.kind) {
            ("mode", EventKind::Select(i)) => {
                let iso = *i == 1;
                let snap = self.snapshot();
                let prev_known = if !iso && !snap.selection_touched && snap.kind != xos_playbook::host::ApplyKind::Install {
                    self.prev_known_options_for(&snap.source, snap.applied.as_ref())
                } else {
                    None
                };
                self.update(|s| {
                    s.mode = if iso { Mode::Iso } else { Mode::Install };
                    if !s.selection_touched {
                        if let Some(conf) = &s.conf {
                            s.selection = if iso {
                                logic::initial_selection(conf)
                            } else {
                                logic::initial_selection_from_state(
                                    conf,
                                    s.kind,
                                    s.applied.as_ref().map(|a| a.options.as_slice()),
                                    prev_known.as_deref(),
                                )
                            };
                        }
                    }
                });
                self.refresh_delta_preview();
                host.publish(self.model());
            }
            ("iso_back", EventKind::Click) => {
                let step = self.snapshot().iso.step;
                self.go_to_step(host, step.saturating_sub(1));
            }
            ("iso_next", EventKind::Click) => {
                let step = self.snapshot().iso.step;
                self.go_to_step(host, step + 1);
            }
            (id, EventKind::Click) if id.starts_with("iso_step.") => {
                if let Ok(i) = id["iso_step.".len()..].parse::<usize>() {
                    self.go_to_step(host, i);
                }
            }
            ("iso_choose", EventKind::Click) => self.choose_iso(host),
            ("iso_keep", EventKind::Click) => self.choose_editions(host),
            ("iso_edition", EventKind::Select(i)) => {
                let i = *i;
                self.update(|s| s.iso.edition = i);
                host.publish(self.model());
            }
            ("iso_local", EventKind::Check(on)) => {
                let on = *on;
                self.update(|s| s.iso.local = on);
                host.publish(self.model());
            }
            ("iso_bypass", EventKind::Check(on)) => {
                let on = *on;
                self.update(|s| s.iso.bypass = on);
            }
            ("iso_oobe", EventKind::Check(on)) => {
                let on = *on;
                self.update(|s| s.iso.oobe = on);
                host.publish(self.model());
            }
            ("iso_remove_apps", EventKind::Check(on)) => {
                let on = *on;
                self.update(|s| s.iso.remove_apps = on);
            }
            ("iso_block_drivers", EventKind::Check(on)) => {
                let on = *on;
                self.update(|s| s.iso.block_drivers = on);
            }
            ("iso_reset_base", EventKind::Check(on)) => {
                let on = *on;
                self.update(|s| s.iso.reset_base = on);
            }
            (id, EventKind::Check(on)) if id.starts_with("iso_deep.") => {
                let on = *on;
                let Some(c) = deep::find(&id["iso_deep.".len()..]) else { return true };
                if on && !host.confirm(&deep_popup_text(c), "Deep removal", Icon::Warning) {
                    host.publish(self.model());
                    return true;
                }
                self.update(|s| {
                    s.iso.deep.retain(|x| x != c.id);
                    if on {
                        s.iso.deep.push(c.id.to_string());
                    }
                });
                host.publish(self.model());
            }
            (id, EventKind::Check(on)) if id.starts_with("iso_comp.") => {
                let on = *on;
                let Some(c) = components::find(&id["iso_comp.".len()..]) else { return true };
                self.update(|s| {
                    s.iso.components.retain(|x| x != c.id);
                    if on {
                        s.iso.components.push(c.id.to_string());
                    }
                });
                host.publish(self.model());
            }
            ("iso_user", k) => {
                if let Some(t) = text_of(k) {
                    self.update(|s| s.iso.user = t);
                    host.publish(self.model());
                }
            }
            ("iso_pass", k) => {
                if let Some(t) = text_of(k) {
                    self.update(|s| s.iso.password = t);
                }
            }
            ("iso_pcname", k) => {
                if let Some(t) = text_of(k) {
                    self.update(|s| s.iso.computer_name = t);
                    host.publish(self.model());
                }
            }
            ("iso_owner", k) => {
                if let Some(t) = text_of(k) {
                    self.update(|s| s.iso.owner = t);
                }
            }
            ("iso_org", k) => {
                if let Some(t) = text_of(k) {
                    self.update(|s| s.iso.organization = t);
                }
            }
            ("iso_tz", EventKind::Select(i)) => {
                let i = *i;
                self.update(|s| s.iso.time_zone = i);
            }
            (id, EventKind::Check(on)) if id.starts_with("iso_feat.") => {
                let on = *on;
                let Some(f) = features::find(&id["iso_feat.".len()..]) else { return true };
                let conflicts = on && f.id == features::WSL_ID && logic::is_selected(&self.snapshot().selection, features::REMOVE_WSL_OPTION);
                if conflicts
                    && !host.confirm(
                        "The XOS option \"Remove WSL\" (Customize step) would turn WSL off again after Windows installs. Untick that option and turn WSL on?",
                        "Windows features",
                        Icon::Question,
                    )
                {
                    host.publish(self.model());
                    return true;
                }
                self.update(|s| {
                    s.iso.features.retain(|x| x != f.id);
                    if on {
                        s.iso.features.push(f.id.to_string());
                    }
                    if conflicts {
                        s.selection.retain(|x| x != features::REMOVE_WSL_OPTION);
                        s.selection_touched = true;
                    }
                });
                host.publish(self.model());
            }
            ("iso_kbd", k) => {
                if let Some(t) = text_of(k) {
                    self.update(|s| s.iso.keyboard = t);
                }
            }
            ("iso_region", k) => {
                if let Some(t) = text_of(k) {
                    self.update(|s| s.iso.region = t);
                }
            }
            ("iso_drivers_pick", EventKind::Click) => self.pick_drivers(host),
            ("iso_drivers_clear", EventKind::Click) => {
                self.update(|s| s.iso.drivers = None);
                host.publish(self.model());
            }
            ("iso_updates_pick", EventKind::Click) => self.pick_updates(host),
            ("iso_updates_clear", EventKind::Click) => {
                self.update(|s| {
                    s.iso.updates = None;
                    s.iso.updates_count = 0;
                    s.iso.updates_size = 0;
                });
                host.publish(self.model());
            }
            ("iso_save", EventKind::Click) => self.save_as(host),
            ("iso_go", EventKind::Click) => self.start_build(host),
            ("iso_cancel", EventKind::Click) => self.cancel_build(host),
            ("iso_show", EventKind::Click) => {
                if let Some(Outcome::Done(sum)) = self.snapshot().iso.outcome {
                    open_in_explorer(&sum.output_iso, true);
                }
            }
            ("rep_logs", EventKind::Click) => self.report_logs(),
            ("rep_retry", EventKind::Click) => self.retry_report(host),
            ("rep_dismiss", EventKind::Click) => self.dismiss_report(host),
            _ => return false,
        }
        true
    }
}
