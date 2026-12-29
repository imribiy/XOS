use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use xos_core::host::{Buttons, FileFilter, Host, Icon, Page};
use xos_core::ui::*;
use xos_core::{app_state, detect, log};
use xos_playbook::host::{
    self, AppliedState, ApplyKind, ApplyRequest, EventKind as RunEventKind, Preflight, ProgressEvent, RunHandle,
    RunResult,
};
use xos_isobuild::job::BuildHandle;
use xos_playbook::{DriftItem, DriftStatus, PayloadSource, PlaybookConf};

use crate::logic;
use crate::playbook_update;

mod iso;
use iso::{IsoReport, IsoUi, Mode};

const TITLE: &str = "XOS Setup";
const PAGE_ID: &str = "Setup";
const SECURITY_URI: &str = "windowsdefender://threatsettings";
const POLL: Duration = Duration::from_millis(400);

#[derive(Clone, Default)]
struct RunView {
    fraction: f32,
    status: String,
    step: String,
    warnings: u32,
    errors: u32,
    cancelling: bool,
}

#[derive(Clone)]
struct State {
    source: PayloadSource,
    file_name: Option<String>,
    conf: Option<PlaybookConf>,
    load_error: Option<String>,
    selection: Vec<String>,
    selection_touched: bool,
    preflight: Option<Preflight>,
    kind: ApplyKind,
    applied: Option<AppliedState>,
    installed: bool,
    restart: bool,
    running: bool,
    view: RunView,
    last_result: Option<RunResult>,
    last_run_newest: bool,
    log_path: Option<PathBuf>,
    busy: Option<String>,
    checking: bool,
    mode: Mode,
    iso: IsoUi,
    report: Option<IsoReport>,
    update_status: Option<(String, Tone)>,
    drift_has_provenance: bool,
    drift_applied_build: Option<u64>,
    drift_user_sid: String,
    drift_total: usize,
    drift_items: Vec<DriftItem>,
    delta_preview: Option<xos_playbook::delta::DeltaPlanResult>,
    force_full: bool,
}

type CachedPayload = (String, xos_playbook::LoadedPlaybook, Option<xos_playbook::delta::DeltaManifest>);

pub struct SetupPage {
    check_updates: fn() -> Result<&'static str, String>,
    state: Mutex<State>,
    payload_cache: Mutex<Option<CachedPayload>>,
    run: Mutex<Option<RunHandle>>,
    build: Mutex<Option<Arc<BuildHandle>>>,
}

impl Default for SetupPage {
    fn default() -> Self {
        Self::new()
    }
}

fn unique_probe_dir() -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("XOS-Setup-Probe-{}-{}", std::process::id(), stamp))
}

fn log_drift_details(items: &[DriftItem]) {
    for item in items.iter().take(25) {
        let live = item.live_value.as_deref().unwrap_or("absent");
        log::log(&format!(
            "[Setup]   drifted: {} | status={} | current={} | xos={}",
            item.setting.id,
            item.status.label(),
            live,
            item.setting.xos_data
        ));
    }
    if items.len() > 25 {
        log::log(&format!(
            "[Setup]   ... and {} more drifted setting(s).",
            items.len() - 25
        ));
    }
}

fn source_cache_key(source: &PayloadSource) -> String {
    match source {
        PayloadSource::Embedded => "embedded".to_string(),
        PayloadSource::Folder(dir) => format!("folder:{}", dir.display()),
        PayloadSource::Apbx(path) => format!("apbx:{}", path.display()),
    }
}

fn load_payload_and_manifest(
    source: &PayloadSource,
) -> anyhow::Result<(xos_playbook::LoadedPlaybook, Option<xos_playbook::delta::DeltaManifest>)> {
    match source {
        PayloadSource::Embedded => Ok((
            xos_playbook::load_embedded()?,
            xos_playbook::delta::load_embedded_delta_manifest(),
        )),
        PayloadSource::Folder(dir) => Ok((
            xos_playbook::load(dir)?,
            xos_playbook::delta::load_delta_manifest(dir),
        )),
        PayloadSource::Apbx(_) => {
            let dir = unique_probe_dir();
            let outcome = xos_playbook::extract_to(source, &dir).and_then(|_| {
                let loaded = xos_playbook::load(&dir)?;
                let manifest = xos_playbook::delta::load_delta_manifest(&dir);
                Ok((loaded, manifest))
            });
            let _ = std::fs::remove_dir_all(&dir);
            outcome
        }
    }
}

pub(crate) fn read_conf(source: &PayloadSource) -> anyhow::Result<PlaybookConf> {
    match source {
        PayloadSource::Embedded => xos_playbook::embedded_conf(),
        other => load_payload_and_manifest(other).map(|(loaded, _)| loaded.conf),
    }
}

fn same_log(a: Option<&std::path::Path>, b: Option<&std::path::Path>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
        _ => false,
    }
}

fn latest_output_log() -> Option<PathBuf> {
    let base = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
        .join("AME")
        .join("Logs");
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(base).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with(" XOS") {
            continue;
        }
        let file = entry.path().join("Output.txt");
        let Ok(meta) = std::fs::metadata(&file) else { continue };
        let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(t, _)| modified > *t) {
            best = Some((modified, file));
        }
    }
    best.map(|(_, p)| p)
}

fn result_tone(result: RunResult) -> Tone {
    match result {
        RunResult::Complete => Tone::Green,
        RunResult::CompletedWithErrors | RunResult::Cancelled => Tone::Orange,
        RunResult::Failed => Tone::Red,
    }
}

impl SetupPage {
    pub fn new() -> Self {
        Self::with_update_check(|| Ok("Stable"))
    }

    pub fn with_update_check(check_updates: fn() -> Result<&'static str, String>) -> Self {
        Self {
            check_updates,
            state: Mutex::new(State {
                source: PayloadSource::Embedded,
                file_name: None,
                conf: None,
                load_error: None,
                selection: Vec::new(),
                selection_touched: false,
                preflight: None,
                kind: ApplyKind::Install,
                applied: None,
                installed: false,
                restart: true,
                running: false,
                view: RunView::default(),
                last_result: None,
                last_run_newest: false,
                log_path: None,
                busy: None,
                checking: false,
                mode: Mode::Install,
                iso: IsoUi::new(),
                report: None,
                update_status: None,
                drift_has_provenance: false,
                drift_applied_build: None,
                drift_user_sid: String::new(),
                drift_total: 0,
                drift_items: Vec::new(),
                delta_preview: None,
                force_full: false,
            }),
            payload_cache: Mutex::new(None),
            run: Mutex::new(None),
            build: Mutex::new(None),
        }
    }

    fn cached_payload(
        &self,
        source: &PayloadSource,
    ) -> anyhow::Result<(xos_playbook::LoadedPlaybook, Option<xos_playbook::delta::DeltaManifest>)> {
        let key = source_cache_key(source);
        {
            let guard = self.payload_cache.lock().unwrap();
            if let Some((k, loaded, manifest)) = guard.as_ref() {
                if k == &key {
                    return Ok((loaded.clone(), manifest.clone()));
                }
            }
        }
        let (loaded, manifest) = load_payload_and_manifest(source)?;
        *self.payload_cache.lock().unwrap() = Some((key, loaded.clone(), manifest.clone()));
        Ok((loaded, manifest))
    }

    pub(super) fn prev_known_options_for(
        &self,
        source: &PayloadSource,
        applied: Option<&AppliedState>,
    ) -> Option<Vec<String>> {
        let from_version = applied.map(|a| a.version.as_str()).filter(|v| !v.is_empty())?;
        let (_, manifest) = self.cached_payload(source).ok()?;
        let manifest = manifest?;
        let entry = manifest.entries.iter().find(|e| {
            xos_playbook::state::compare_versions(&e.from_version, from_version) == std::cmp::Ordering::Equal
        })?;
        if entry.known_options.is_empty() {
            None
        } else {
            Some(entry.known_options.clone())
        }
    }

    fn snapshot(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    fn update(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().unwrap());
    }

    fn set_busy(&self, host: &dyn Host, text: Option<&str>) {
        self.update(|s| s.busy = text.map(|t| t.to_string()));
        host.publish(self.model());
    }

    fn ensure_conf(&self) {
        let needs = {
            let s = self.state.lock().unwrap();
            s.conf.is_none() && s.load_error.is_none()
        };
        if !needs {
            return;
        }
        let source = self.snapshot().source;
        self.apply_loaded(self.cached_payload(&source).map(|(loaded, _)| loaded.conf));
    }

    fn apply_loaded(&self, loaded: anyhow::Result<PlaybookConf>) {
        let snap = self.snapshot();
        let prev_known = if loaded.is_ok() && snap.mode == Mode::Install && snap.kind != ApplyKind::Install {
            self.prev_known_options_for(&snap.source, snap.applied.as_ref())
        } else {
            None
        };
        self.update(|s| match loaded {
            Ok(conf) => {
                s.selection = if s.mode == Mode::Install {
                    logic::initial_selection_from_state(
                        &conf,
                        s.kind,
                        s.applied.as_ref().map(|a| a.options.as_slice()),
                        prev_known.as_deref(),
                    )
                } else {
                    logic::initial_selection(&conf)
                };
                s.selection_touched = false;
                s.conf = Some(conf);
                s.load_error = None;
            }
            Err(e) => {
                s.conf = None;
                s.selection.clear();
                s.selection_touched = false;
                s.load_error = Some(format!("{e:#}"));
            }
        });
    }

    fn refresh_delta_preview(&self) {
        let snap = self.snapshot();
        if snap.kind != ApplyKind::Upgrade || snap.mode != Mode::Install {
            self.update(|s| s.delta_preview = None);
            return;
        }
        let preview = match (&snap.applied, &snap.conf) {
            (Some(a), Some(conf)) if !a.version.is_empty() && !a.options.is_empty() => {
                let new_options = logic::ordered_options(conf, &snap.selection);
                let build = Some(xos_sys::get_windows_build_number() as u64);
                match self.cached_payload(&snap.source) {
                    Ok((loaded, Some(manifest))) => Some(xos_playbook::delta::make_delta_plan(
                        &loaded,
                        &manifest,
                        &a.version,
                        &a.options,
                        &new_options,
                        build,
                    )),
                    Ok((_, None)) => Some(xos_playbook::delta::DeltaPlanResult::FallbackFull {
                        reason: format!(
                            "playbook has no delta manifest ({})",
                            xos_playbook::delta::DELTA_MANIFEST_REL
                        ),
                    }),
                    Err(e) => Some(xos_playbook::delta::DeltaPlanResult::FallbackFull {
                        reason: e.to_string(),
                    }),
                }
            }
            _ => Some(xos_playbook::delta::DeltaPlanResult::FallbackFull {
                reason: "previous playbook version or options were not recorded".to_string(),
            }),
        };
        self.update(|s| s.delta_preview = preview);
    }

    fn recheck(&self) {
        let snap = self.snapshot();
        let conf = snap.conf;
        let installed = detect::refresh();
        let applied = host::applied_state();
        let (kind, preflight) = match &conf {
            Some(c) => (host::apply_kind(c), Some(host::preflight(c))),
            None => (ApplyKind::Install, None),
        };
        let prev_known = if kind != ApplyKind::Install {
            self.prev_known_options_for(&snap.source, applied.as_ref())
        } else {
            None
        };
        let (drift_has_provenance, drift_applied_build, drift_user_sid, drift_total, drift_items) = if installed {
            match xos_playbook::read_provenance() {
                Some(prov) => {
                    let total = prov
                        .settings
                        .iter()
                        .filter(|s| !xos_playbook::is_excluded_setting(&s.path, &s.value))
                        .count()
                        + xos_playbook::tracked_extra_count(&prov);
                    if total == 0 {
                        (false, None, String::new(), 0, Vec::new())
                    } else {
                        let applied_build = prov.applied_build;
                        let sid = prov.user_sid.clone();
                        let items = xos_playbook::check_drift(&prov);
                        log::log(&format!(
                            "[Setup] Drift check: {} drifted out of {} tracked settings.",
                            items.len(),
                            total
                        ));
                        log_drift_details(&items);
                        (true, applied_build, sid, total, items)
                    }
                }
                _ => (false, None, String::new(), 0, Vec::new()),
            }
        } else {
            (false, None, String::new(), 0, Vec::new())
        };
        self.update(|s| {
            s.installed = installed;
            s.applied = applied;
            s.kind = kind;
            if kind != ApplyKind::Upgrade {
                s.force_full = false;
            }
            if !s.selection_touched && s.mode == Mode::Install {
                if let Some(conf) = &s.conf {
                    s.selection = logic::initial_selection_from_state(
                        conf,
                        kind,
                        s.applied.as_ref().map(|a| a.options.as_slice()),
                        prev_known.as_deref(),
                    );
                }
            }
            s.preflight = preflight;
            s.checking = false;
            s.drift_has_provenance = drift_has_provenance;
            s.drift_applied_build = drift_applied_build;
            s.drift_user_sid = drift_user_sid;
            s.drift_total = drift_total;
            s.drift_items = drift_items;
        });
        self.refresh_delta_preview();
    }

    fn reload(&self, host: &dyn Host) {
        self.update(|s| s.checking = true);
        host.publish(self.model());
        self.ensure_conf();
        self.recheck();
        self.refresh_iso();
        let log_path = {
            let known = self.snapshot().log_path;
            known.or_else(latest_output_log)
        };
        self.update(|s| s.log_path = log_path);
    }

    fn model_status(&self, s: &State) -> Card {
        let running = s.running;
        let incomplete = logic::incomplete(s.installed, s.applied.is_some(), s.last_result, s.last_run_newest);
        let badge = if running {
            Badge::new("Running", Tone::Blue)
        } else if incomplete {
            Badge::new("Incomplete", Tone::Orange)
        } else if s.installed {
            Badge::new("Installed", Tone::Green)
        } else {
            Badge::new("Not installed", Tone::Neutral)
        };
        let mut card = Card::new(
            "status",
            "Status",
            "Whether XOS is applied on this PC and how the last XOS Setup run ended.",
        )
        .badge(badge)
        .not_searchable();
        let installed_line = if incomplete {
            "The last XOS Setup run did not finish, so XOS is only partly applied. Install again to finish it.".to_string()
        } else if s.installed {
            match &s.applied {
                Some(a) if !a.version.is_empty() => format!("XOS is installed, playbook version {}.", a.version),
                _ => "XOS is installed (the playbook version was not recorded).".to_string(),
            }
        } else {
            "XOS is not installed on this PC.".to_string()
        };
        card = card.controls(vec![Control::label(installed_line)]);
        let last = match (&s.last_result, &s.applied) {
            (Some(r), _) => Some(format!("Last result: {}", r.label())),
            (None, Some(a)) if !a.result.is_empty() => {
                let when = if a.applied_utc.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", a.applied_utc)
                };
                Some(format!("Last result: {}{}", a.result, when))
            }
            _ => None,
        };
        card = card.controls(vec![Control::muted(
            last.unwrap_or_else(|| "No XOS Setup run has been recorded.".to_string()),
        )]);
        card.actions(vec![
            Control::button("open_log", "Open Output.txt", BtnStyle::Action)
                .enabled(s.log_path.is_some())
                .tooltip("Opens the session log of the last run in Notepad."),
        ])
    }

    fn model_drift(&self, s: &State) -> Card {
        let count = s.drift_items.len();
        let repairable = s
            .drift_items
            .iter()
            .filter(|d| d.status.is_auto_repairable())
            .count();
        let badge = if !s.drift_has_provenance || s.drift_total == 0 {
            Badge::new("No baseline", Tone::Neutral)
        } else if count == 0 {
            Badge::new("Intact", Tone::Green)
        } else {
            Badge::new(format!("{count} drifted"), Tone::Orange)
        };
        let mut card = Card::new(
            "drift",
            "Settings Drift",
            "Checks whether Windows Update or other changes altered your applied XOS registry, boot or service settings, and repairs reverted or missing items without re-running the full playbook.",
        )
        .badge(badge)
        .not_searchable()
        .full_width();
        let live_build = xos_sys::get_windows_build_number() as u64;
        if let Some(applied_build) = s.drift_applied_build {
            if live_build > applied_build {
                card = card.controls(vec![Control::label(format!(
                    "Windows upgraded from build {applied_build} to {live_build}. Feature upgrades also reset scheduled tasks and reinstall inbox apps; re-run XOS Setup below to restore everything cleanly, or use Repair Drifted for registry, boot and service settings."
                ))
                .tone(Tone::Orange)]);
            }
        }
        if !s.drift_has_provenance || s.drift_total == 0 {
            card = card.controls(vec![Control::muted(
                "No per-setting baseline is recorded for this install yet. Use the Toolkit pages for individual settings, or re-apply the playbook below to record a baseline.",
            )]);
        } else if count == 0 {
            card = card.controls(vec![Control::label(format!(
                "All {} tracked XOS settings match their applied values.",
                s.drift_total
            ))]);
        } else {
            let reverted = s
                .drift_items
                .iter()
                .filter(|d| d.status == DriftStatus::RevertedToStock)
                .count();
            let missing = s
                .drift_items
                .iter()
                .filter(|d| d.status == DriftStatus::Missing)
                .count();
            let modified = count - reverted - missing;
            card = card.controls(vec![Control::label(format!(
                "{} of {} tracked XOS setting(s) drifted ({} reverted to Windows defaults, {} missing, {} changed to custom values).",
                count, s.drift_total, reverted, missing, modified
            ))]);
            for item in s.drift_items.iter().take(5) {
                let live = item.live_value.as_deref().unwrap_or("absent");
                card = card.controls(vec![Control::muted(format!(
                    "{} ({}; current: {}, XOS: {})",
                    item.setting.id,
                    item.status.label(),
                    live,
                    item.setting.xos_data
                ))]);
            }
            if count > 5 {
                card = card.controls(vec![Control::muted(format!("... and {} more.", count - 5))]);
            }
        }
        card.actions(vec![
            Control::button("drift_check", "Check Drift", BtnStyle::Action)
                .enabled(!s.running)
                .tooltip("Re-scans tracked XOS settings against the live registry."),
            Control::button("drift_repair", "Repair Drifted", BtnStyle::Warning)
                .enabled(!s.running && s.drift_has_provenance && repairable > 0)
                .tooltip("Re-applies only reverted or missing XOS registry values, leaving custom user values untouched."),
        ])
    }

    fn model_playbook(&self, s: &State) -> Card {
        let mut card = Card::new(
            "playbook",
            "Playbook",
            "XOS Setup applies the playbook built into XOS, a newer one it downloads, or an .apbx archive you load.",
        )
        .not_searchable();
        match (&s.conf, &s.load_error) {
            (Some(c), _) => {
                card = card.controls(vec![Control::label(logic::source_label(&c.version, s.file_name.as_deref()))]);
                if !c.description.is_empty() {
                    card = card.controls(vec![Control::muted(c.description.clone())]);
                }
            }
            (None, Some(e)) => {
                card = card.controls(vec![Control::label("The playbook could not be read.").tone(Tone::Red)]);
                card = card.controls(vec![Control::muted(e.clone())]);
            }
            (None, None) => {
                card = card.controls(vec![Control::muted("Reading the playbook...")]);
            }
        }
        let idle = !self.iso_busy(s);
        let newer = s.conf.as_ref().and_then(|c| playbook_update::newer_than(&c.version));
        let mut actions = Vec::new();
        if let Some(r) = &newer {
            let beta = if r.beta { " It is a developer beta, tested only in virtual machines." } else { "" };
            card = card.controls(vec![Control::label(format!("Playbook {} is available.{beta}", r.label())).tone(Tone::Blue)]);
            if let Some(v) = playbook_update::toolkit_update() {
                card = card.controls(vec![Control::label(format!("XOS {v} is available too. Install it first, from Settings.")).tone(Tone::Orange)]);
            }
            actions.push(Control::button("playbook_get", format!("Download {}", r.label()), BtnStyle::Enable).enabled(idle));
        } else if let Some((text, tone)) = &s.update_status {
            card = card.controls(vec![Control::label(text.clone()).tone(*tone)]);
        }
        actions.push(Control::button("playbook_check", "Check for updates", BtnStyle::Action).enabled(idle && s.conf.is_some()));
        actions.push(Control::button("load", "Load .apbx...", BtnStyle::Action).enabled(idle));
        actions.push(
            Control::button("builtin", "Use built-in", BtnStyle::Action).enabled(idle && !matches!(s.source, PayloadSource::Embedded)),
        );
        card.actions(actions)
    }

    fn model_requirements(&self, s: &State) -> Card {
        let badge = if s.checking {
            Badge::checking()
        } else {
            match &s.preflight {
                Some(p) if p.passed(false) => Badge::new("Met", Tone::Green),
                Some(_) => Badge::new("Not met", Tone::Red),
                None => Badge::new("Unknown", Tone::Neutral),
            }
        };
        let mut card = Card::new(
            "requirements",
            "Requirements",
            "Install stays disabled until every requirement is met. Windows Defender real-time protection and Tamper Protection must be off, and no other antivirus may be registered.",
        )
        .badge(badge)
        .not_searchable();
        if let Some(p) = &s.preflight {
            for check in &p.checks {
                let chip = if check.ok {
                    Control::chip("OK", Tone::Green)
                } else {
                    Control::chip("Blocked", Tone::Red)
                };
                card = card.controls(vec![chip, Control::label(check.label.clone())]);
                if !check.detail.is_empty() {
                    card = card.controls(vec![Control::muted(check.detail.clone())]);
                }
            }
        }
        card.actions(vec![
            Control::button("security", "Open Windows Security", BtnStyle::Action),
            Control::button("recheck", "Re-check", BtnStyle::Action).enabled(!self.iso_busy(s)),
        ])
    }

    fn is_delta_active(s: &State) -> bool {
        s.mode == Mode::Install
            && s.kind == ApplyKind::Upgrade
            && !s.force_full
            && matches!(
                s.delta_preview,
                Some(xos_playbook::delta::DeltaPlanResult::Delta { .. })
            )
    }

    fn model_options(&self, s: &State) -> Vec<Card> {
        let Some(conf) = &s.conf else { return Vec::new() };
        let delta_locked = Self::is_delta_active(s);
        let editable = !self.iso_busy(s) && !delta_locked;
        conf.pages
            .iter()
            .enumerate()
            .map(|(i, page)| {
                let mut card = Card::new(format!("opt{i}"), logic::group_title(i), page.description.clone()).not_searchable();
                match page.kind {
                    xos_playbook::PageKind::Checkbox => {
                        for (j, opt) in page.options.iter().enumerate() {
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
                    _ => {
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
                }
                card
            })
            .collect()
    }

    fn model_install(&self, s: &State) -> Card {
        let reason = logic::block_reason(s.preflight.as_ref(), s.conf.is_some(), self.iso_busy(s));
        let delta_steps = match &s.delta_preview {
            Some(xos_playbook::delta::DeltaPlanResult::Delta { summary, .. }) => Some(summary.delta_actions),
            _ => None,
        };
        let label = logic::upgrade_button_label(s.kind, delta_steps, s.force_full);
        let badge = s.last_result.map(|r| Badge::new(r.label(), result_tone(r)));
        let delta_active = Self::is_delta_active(s);
        let desc = if delta_active {
            "Applies only the changes between your installed playbook and the new version. Option groups below are preserved from your current XOS install and locked while incremental update is selected."
        } else if s.installed {
            "Secondary action for settled PCs: re-applies the full playbook with the options below. Use Settings Drift to repair individual changes without re-running everything."
        } else {
            "Applies the playbook with the options below. The run continues if you close XOS."
        };
        let mut card = Card::new("install", "Install", desc)
        .badge_opt(badge)
        .not_searchable()
        .full_width();
        if s.kind == ApplyKind::Upgrade {
            match &s.delta_preview {
                Some(xos_playbook::delta::DeltaPlanResult::Delta { summary, .. }) => {
                    card = card.controls(vec![Control::label(format!(
                        "Incremental update from v{} to v{}: {} of {} actions will run (only changes since v{}).",
                        summary.from_version,
                        summary.to_version,
                        summary.delta_actions,
                        summary.full_actions,
                        summary.from_version
                    ))
                    .tone(Tone::Blue)]);
                    card = card.controls(vec![Control::check(
                        "force_full",
                        "Re-apply full playbook instead",
                        s.force_full,
                    )
                    .enabled(!s.running)]);
                }
                Some(xos_playbook::delta::DeltaPlanResult::FallbackFull { reason }) => {
                    card = card.controls(vec![Control::muted(format!(
                        "Incremental update is not available ({reason}); the full playbook will be applied."
                    ))]);
                }
                None => {}
            }
        }
        card = card.controls(vec![Control::check(
            "restart",
            "Restart automatically when finished",
            s.restart,
        )
        .enabled(!s.running)]);
        if s.running || s.view.fraction > 0.0 || !s.view.status.is_empty() {
            let text = if s.view.cancelling {
                "Stopping installation...".to_string()
            } else if s.view.status.is_empty() {
                "Starting...".to_string()
            } else {
                s.view.status.clone()
            };
            card = card.controls(vec![Control::progress("progress", s.view.fraction, text)]);
            if !s.view.step.is_empty() {
                card = card.controls(vec![Control::muted(s.view.step.clone())]);
            }
            card = card.controls(vec![
                Control::stat("Warnings", s.view.warnings.to_string()),
                Control::stat("Errors", s.view.errors.to_string()),
            ]);
        }
        if let Some(r) = &reason {
            if !s.running {
                card = card.controls(vec![Control::muted(r.clone())]);
            }
        }
        let mut install = Control::button("install", label, BtnStyle::Warning).enabled(reason.is_none());
        if let Some(r) = reason {
            install = install.tooltip(r);
        }
        let cancel = Control::button("cancel", "Cancel", BtnStyle::Action)
            .enabled(s.running && !s.view.cancelling)
            .always_enabled();
        card.actions(vec![install, cancel])
    }

    fn open_log(&self) {
        let path = self.snapshot().log_path.or_else(latest_output_log);
        if let Some(p) = path {
            if !xos_sys::shell_start("notepad.exe", &format!("\"{}\"", p.display())) {
                log::log(&format!("[WARN] Setup: could not open {}", p.display()));
            }
        }
    }

    fn check_drift_click(&self, host: &dyn Host) {
        let Some(prov) = xos_playbook::read_provenance() else {
            self.update(|s| {
                s.drift_has_provenance = false;
                s.drift_applied_build = None;
                s.drift_user_sid.clear();
                s.drift_total = 0;
                s.drift_items.clear();
            });
            host.set_status("Settings Drift: no per-setting baseline recorded.");
            host.publish(self.model());
            return;
        };
        let total = prov
            .settings
            .iter()
            .filter(|s| !xos_playbook::is_excluded_setting(&s.path, &s.value))
            .count()
            + xos_playbook::tracked_extra_count(&prov);
        if total == 0 {
            self.update(|s| {
                s.drift_has_provenance = false;
                s.drift_applied_build = None;
                s.drift_user_sid.clear();
                s.drift_total = 0;
                s.drift_items.clear();
            });
            host.set_status("Settings Drift: no per-setting baseline recorded.");
            host.publish(self.model());
            return;
        }
        let applied_build = prov.applied_build;
        let sid = prov.user_sid.clone();
        let items = xos_playbook::check_drift(&prov);
        let count = items.len();
        log::log(&format!("[Setup] Drift check: {count} drifted out of {total} tracked settings."));
        log_drift_details(&items);
        self.update(|s| {
            s.drift_has_provenance = true;
            s.drift_applied_build = applied_build;
            s.drift_user_sid = sid;
            s.drift_total = total;
            s.drift_items = items;
        });
        if count == 0 {
            host.set_status(&format!("Settings Drift: all {total} tracked settings are intact."));
        } else {
            host.set_status(&format!("Settings Drift: {count} of {total} tracked setting(s) drifted."));
        }
        host.publish(self.model());
    }

    fn repair_drift_click(&self, host: &dyn Host) {
        let snap = self.snapshot();
        let repairable: Vec<DriftItem> = snap
            .drift_items
            .iter()
            .filter(|d| d.status.is_auto_repairable())
            .cloned()
            .collect();
        if repairable.is_empty() {
            host.set_status("Settings Drift: no reverted or missing settings to repair.");
            return;
        }
        let count = repairable.len();
        let skipped_custom = snap.drift_items.len() - count;
        let custom_note = if skipped_custom > 0 {
            format!(" ({skipped_custom} custom-modified setting(s) will be left untouched)")
        } else {
            String::new()
        };
        let msg = format!(
            "Repair {count} reverted or missing XOS registry setting(s){custom_note}?\n\nThis re-applies only the {count} reverted or missing value(s) recorded at install time and does not re-run the full playbook or remove any apps.\n\nContinue?"
        );
        if !host.confirm(&msg, TITLE, Icon::Warning) {
            return;
        }
        let _op = app_state::operation();
        self.set_busy(host, Some("Repairing drifted XOS settings..."));
        let sid = snap.drift_user_sid.clone();
        let (repaired, failed, errors) = std::thread::spawn(move || {
            xos_playbook::repair_drift_items(&repairable, &sid)
        })
        .join()
        .unwrap_or_else(|_| (0, count, vec!["repair worker panicked".to_string()]));
        self.set_busy(host, None);
        for err in &errors {
            log::log(&format!("[ERROR] Setup/Drift repair: {err}"));
        }
        self.check_drift_click(host);
        let remaining_repairable = self
            .snapshot()
            .drift_items
            .iter()
            .filter(|d| d.status.is_auto_repairable())
            .count();
        log::result(
            failed == 0 && remaining_repairable == 0,
            "Setup/Drift repair",
            &format!("repaired={repaired} failed={failed} remaining={remaining_repairable}"),
        );
        if failed == 0 && remaining_repairable == 0 {
            host.dialog(
                &format!("Repaired {repaired} drifted XOS setting(s). Verified: 0 reverted or missing settings remain."),
                TITLE,
                Buttons::Ok,
                Icon::Information,
            );
        } else {
            host.dialog(
                &format!("Repaired {repaired} setting(s), {failed} failed, {remaining_repairable} still drifted after read-back. Check the Toolkit log for details."),
                TITLE,
                Buttons::Ok,
                Icon::Warning,
            );
        }
    }

    fn load_archive(&self, host: &dyn Host) {
        let filters = [FileFilter::new("XOS playbook archive", &["apbx"])];
        let Some(path) = host.open_file("Load playbook archive", &filters, None) else {
            return;
        };
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        log::op(&format!("Setup: reading playbook archive {name}"));
        self.set_busy(host, Some("Reading the playbook archive..."));
        let source = PayloadSource::Apbx(path);
        let loaded = read_conf(&source);
        self.set_busy(host, None);
        match loaded {
            Ok(conf) => {
                self.use_archive(host, source, name, conf);
            }
            Err(e) => {
                log::result(false, "Setup/Load playbook", &format!("{name}: {e:#}"));
                host.set_status("The playbook archive could not be loaded.");
                host.error(&format!("The archive could not be loaded.\n\n{e:#}"), TITLE);
            }
        }
    }

    fn use_archive(&self, host: &dyn Host, source: PayloadSource, name: String, conf: PlaybookConf) {
        let version = conf.version.clone();
        *self.payload_cache.lock().unwrap() = None;
        let snap = self.snapshot();
        let prev_known = if snap.mode == Mode::Install && snap.kind != ApplyKind::Install {
            self.prev_known_options_for(&source, snap.applied.as_ref())
        } else {
            None
        };
        self.update(|s| {
            s.source = source;
            s.file_name = Some(name.clone());
            s.selection = if s.mode == Mode::Install {
                logic::initial_selection_from_state(
                    &conf,
                    s.kind,
                    s.applied.as_ref().map(|a| a.options.as_slice()),
                    prev_known.as_deref(),
                )
            } else {
                logic::initial_selection(&conf)
            };
            s.selection_touched = false;
            s.force_full = false;
            s.conf = Some(conf);
            s.load_error = None;
            s.update_status = None;
        });
        log::result(true, "Setup/Load playbook", &format!("{name} v{version}"));
        host.set_status(&format!("Playbook loaded: {name} (v{version})."));
        self.reload(host);
    }

    fn check_playbook(&self, host: &dyn Host) {
        let snap = self.snapshot();
        if self.iso_busy(&snap) {
            return;
        }
        let Some(current) = snap.conf.map(|c| c.version) else {
            return;
        };
        self.set_busy(host, Some("Checking GitHub for a newer playbook..."));
        let found = (self.check_updates)();
        self.update(|s| {
            s.update_status = match found {
                Ok(_) if playbook_update::newer_than(&current).is_some() => None,
                Ok(channel) => Some((format!("No newer playbook is published on the {channel} channel."), Tone::Green)),
                Err(e) => Some((e, Tone::Red)),
            };
        });
        self.set_busy(host, None);
    }

    fn download_playbook(&self, host: &dyn Host) {
        let snap = self.snapshot();
        if self.iso_busy(&snap) {
            return;
        }
        let Some(release) = snap.conf.as_ref().and_then(|c| playbook_update::newer_than(&c.version)) else {
            return;
        };
        log::op(&format!("Setup: downloading playbook {}", release.label()));
        self.set_busy(host, Some(&format!("Downloading playbook {}...", release.label())));
        let outcome = playbook_update::download(&release, read_conf);
        self.set_busy(host, None);
        match outcome {
            Ok((path, conf)) => self.use_archive(host, PayloadSource::Apbx(path), release.asset.name.clone(), conf),
            Err(e) => {
                log::result(false, "Setup/Download playbook", &format!("{}: {e}", release.label()));
                host.set_status("The playbook could not be downloaded.");
                host.error(&format!("Playbook {} could not be loaded.\n\n{e}", release.label()), TITLE);
            }
        }
    }

    fn use_builtin(&self, host: &dyn Host) {
        *self.payload_cache.lock().unwrap() = None;
        self.update(|s| {
            s.update_status = None;
            s.source = PayloadSource::Embedded;
            s.file_name = None;
            s.conf = None;
            s.load_error = None;
            s.force_full = false;
        });
        self.ensure_conf();
        host.set_status("Using the built-in playbook.");
        self.reload(host);
    }

    fn option_lock(&self, s: &State, name: &str) -> Option<&'static xos_isobuild::deep::OptionLock> {
        if s.mode != Mode::Iso {
            return None;
        }
        xos_isobuild::deep::lock_for(&s.iso.deep, &s.iso.components, name)
    }

    fn handle_option(&self, event: &Event) {
        let Some((page, option)) = logic::parse_option_id(&event.control) else {
            return;
        };
        self.update(|s| {
            if Self::is_delta_active(s) {
                return;
            }
            let Some(conf) = s.conf.clone() else { return };
            match (&event.kind, option) {
                (EventKind::Select(i), None) if *i >= 0 => {
                    logic::select_radio(&conf, &mut s.selection, page, *i as usize);
                    s.selection_touched = true;
                }
                (EventKind::Check(on), Some(j)) => {
                    logic::set_checkbox(&conf, &mut s.selection, page, j, *on);
                    s.selection_touched = true;
                }
                _ => {}
            }
        });
        self.refresh_delta_preview();
    }

    fn apply_events(&self, host: &dyn Host, events: &[ProgressEvent]) -> Option<RunResult> {
        let mut finished = None;
        let mut last_status: Option<String> = None;
        self.update(|s| {
            for ev in events {
                s.view.fraction = logic::fraction(ev.done_weight, ev.total_weight).max(s.view.fraction);
                s.view.warnings = s.view.warnings.max(ev.warnings);
                s.view.errors = s.view.errors.max(ev.errors);
                match ev.kind {
                    RunEventKind::Started => {
                        s.view.status = if ev.text.is_empty() { "Started".to_string() } else { ev.text.clone() };
                    }
                    RunEventKind::Status => {
                        s.view.status = ev.text.clone();
                        last_status = Some(ev.text.clone());
                    }
                    RunEventKind::Step => {
                        s.view.step = format!("Step {} of {}: {}", ev.step, ev.steps, ev.text);
                    }
                    RunEventKind::Warning => log::log(&format!("[WARN] Setup: {}", ev.text)),
                    RunEventKind::Error => log::log(&format!("[ERROR] Setup: {}", ev.text)),
                    RunEventKind::Finished => {
                        finished = ev.result;
                        s.view.fraction = if ev.result == Some(RunResult::Complete) { 1.0 } else { s.view.fraction };
                    }
                }
            }
        });
        if let Some(text) = last_status.filter(|t| !t.is_empty()) {
            host.set_status(&text);
        }
        finished
    }

    fn monitor(&self, host: &dyn Host) -> (Option<RunResult>, Option<PathBuf>) {
        let mut finished: Option<RunResult> = None;
        let mut log_path: Option<PathBuf> = None;
        loop {
            let (running, events, result, out) = {
                let mut guard = self.run.lock().unwrap();
                let Some(handle) = guard.as_mut() else { break };
                let running = handle.is_running();
                let events = handle.poll();
                (running, events, handle.result(), handle.output_log())
            };
            if out.is_some() {
                log_path = out;
            }
            if !events.is_empty() {
                if let Some(r) = self.apply_events(host, &events) {
                    finished = Some(r);
                }
                host.publish(self.model());
            }
            if !running {
                if finished.is_none() {
                    finished = result;
                }
                break;
            }
            std::thread::sleep(POLL);
        }
        *self.run.lock().unwrap() = None;
        (finished, log_path)
    }

    fn run_and_finish(&self, host: &dyn Host, started: Instant) {
        let (result, out) = self.monitor(host);
        let snap = self.snapshot();
        let ended_without_result = result.is_none();
        let result = result.unwrap_or(RunResult::Failed);
        let restart = snap.restart;
        self.update(|s| {
            s.running = false;
            s.last_result = Some(result);
            s.last_run_newest = true;
            s.view.cancelling = false;
            if out.is_some() {
                s.log_path = out.clone();
            }
        });
        let log_path = out.or_else(latest_output_log);
        self.update(|s| s.log_path = log_path.clone());
        detect::refresh();
        self.recheck();
        let failed = result == RunResult::Failed;
        let partial = result == RunResult::CompletedWithErrors || snap.view.errors > 0;
        let detail = format!(
            "{} | {} warning(s), {} error(s)",
            result.label(),
            snap.view.warnings,
            snap.view.errors
        );
        log::result(!failed && !partial, "Setup/Playbook run", &detail);
        log::action_done(PAGE_ID, failed, partial, Some(&detail));
        log::perf("Setup/Playbook run", started.elapsed().as_millis());
        let line = logic::result_line(result);
        host.set_status(&line);
        host.publish(self.model());
        let reboot_pending = matches!(result, RunResult::Complete | RunResult::CompletedWithErrors);
        if reboot_pending && !restart {
            app_state::require_reboot();
        }
        let mut text = match result {
            RunResult::Complete => "XOS setup finished.".to_string(),
            RunResult::CompletedWithErrors => {
                "XOS setup finished with errors. Check the log for the failed steps.".to_string()
            }
            RunResult::Failed => {
                if ended_without_result {
                    "XOS setup stopped without reporting a result. Check the log.".to_string()
                } else {
                    "XOS setup failed. Check the log for the reason.".to_string()
                }
            }
            RunResult::Cancelled => "XOS setup was cancelled before it finished. Some steps may already be applied.".to_string(),
        };
        if reboot_pending {
            if restart {
                text.push_str("\n\nWindows is restarting to finish the changes.");
            } else {
                text.push_str("\n\nRestart Windows to finish applying everything.");
            }
        }
        if let Some(p) = &log_path {
            text.push_str(&format!("\n\nLog:\n{}", p.display()));
        }
        let icon = if result == RunResult::Complete { Icon::Information } else { Icon::Warning };
        host.dialog(&text, TITLE, Buttons::Ok, icon);
    }

    fn install(&self, host: &dyn Host) {
        let snap = self.snapshot();
        let Some(conf) = snap.conf.clone() else {
            host.error("No playbook is loaded.", TITLE);
            return;
        };
        if snap.iso.building {
            host.warn("An ISO build is in progress.", TITLE);
            return;
        }
        let fresh = host::preflight(&conf);
        let reason = logic::block_reason(Some(&fresh), true, false);
        self.update(|s| s.preflight = Some(fresh));
        if let Some(r) = reason {
            host.publish(self.model());
            host.warn(&r, TITLE);
            return;
        }
        let kind = host::apply_kind(&conf);
        self.update(|s| s.kind = kind);
        let delta_info = if kind == ApplyKind::Upgrade && !snap.force_full {
            match (&snap.delta_preview, &snap.applied) {
                (Some(xos_playbook::delta::DeltaPlanResult::Delta { summary, .. }), Some(applied)) => {
                    Some((summary.clone(), applied.clone()))
                }
                _ => None,
            }
        } else {
            None
        };
        let restart_note = if snap.restart {
            "Windows restarts automatically when the run finishes."
        } else {
            "Windows does not restart by itself; restart it when the run finishes."
        };
        let (message, mode) = if let Some((summary, applied)) = delta_info {
            let msg = format!(
                "Apply incremental update from v{} to v{} ({} of {} actions)?\n\nSave any work you have open and close all running applications. The run should not be interrupted.\n\n{}\n\nContinue?",
                summary.from_version,
                summary.to_version,
                summary.delta_actions,
                summary.full_actions,
                restart_note
            );
            (
                msg,
                host::ApplyMode::Delta {
                    from_version: applied.version,
                    prev_options: applied.options,
                },
            )
        } else {
            let settled_warning = if !snap.installed && kind == ApplyKind::Install {
                ""
            } else {
                "\n\nWarning: this PC already has XOS installed. Re-applying the full playbook overwrites all XOS settings and may undo choices you changed later. To fix only settings reverted by Windows Update, cancel and use Settings Drift -> Repair Drifted instead."
            };
            let msg = format!(
                "This will {} on this PC with the options you chose. Save any work you have open and close all running applications. The run can take a long time and should not be interrupted.{}\n\n{}\n\nContinue?",
                logic::kind_verb(kind),
                settled_warning,
                restart_note
            );
            (msg, host::ApplyMode::Full)
        };
        if !host.confirm(&message, TITLE, Icon::Warning) {
            return;
        }
        let _op = app_state::operation();
        let started = Instant::now();
        let effective_options = match &mode {
            host::ApplyMode::Delta { prev_options, .. } => {
                let prev_known = self.prev_known_options_for(&snap.source, snap.applied.as_ref());
                logic::initial_selection_from_state(
                    &conf,
                    kind,
                    Some(prev_options.as_slice()),
                    prev_known.as_deref(),
                )
            }
            _ => logic::ordered_options(&conf, &snap.selection),
        };
        let request = ApplyRequest {
            source: snap.source.clone(),
            options: effective_options,
            reboot: snap.restart,
            skip_security_gate: false,
            mode,
        };
        log::op(&format!(
            "Setup: {} playbook v{} with {} option(s), restart={}",
            logic::button_label(kind),
            conf.version,
            request.options.len(),
            request.reboot
        ));
        self.update(|s| {
            s.running = true;
            s.last_result = None;
            s.view = RunView::default();
        });
        host.publish(self.model());
        match host::start(&request) {
            Ok(handle) => {
                *self.run.lock().unwrap() = Some(handle);
                host.set_status("XOS Setup: started.");
                self.run_and_finish(host, started);
            }
            Err(e) => {
                self.update(|s| s.running = false);
                log::result(false, "Setup/Playbook run", &format!("could not start: {e:#}"));
                log::action_done(PAGE_ID, true, false, Some("could not start"));
                host.set_status("XOS Setup could not start.");
                host.publish(self.model());
                host.error(&format!("XOS Setup could not start.\n\n{e:#}"), TITLE);
            }
        }
    }

    fn cancel(&self, host: &dyn Host) {
        if !host.confirm(
            "Cancel XOS Setup now?\n\nStopping the playbook in the middle of an install can break your system or leave Windows in an inconsistent state, and is strongly not recommended. Steps already applied will stay applied, and the current step will be terminated immediately.\n\nAre you sure you want to stop the installation?",
            TITLE,
            Icon::Warning,
        ) {
            return;
        }
        let outcome = {
            let guard = self.run.lock().unwrap();
            guard.as_ref().map(|h| h.cancel())
        };
        match outcome {
            Some(Ok(())) => {
                self.update(|s| s.view.cancelling = true);
                log::op("Setup: cancel requested");
                host.set_status("XOS Setup: stopping the current step...");
                host.publish(self.model());
            }
            Some(Err(e)) => {
                log::result(false, "Setup/Cancel", &format!("{e:#}"));
                host.error(&format!("The run could not be cancelled.\n\n{e:#}"), TITLE);
            }
            None => {}
        }
    }

    fn reattach(&self, host: &dyn Host) -> bool {
        let Some(handle) = host::attach_latest() else {
            return false;
        };
        if !handle.is_running() {
            let result = handle.result();
            let out = handle.output_log();
            let newest = same_log(out.as_deref(), latest_output_log().as_deref());
            self.update(|s| {
                if s.last_result.is_none() {
                    s.last_result = result;
                }
                s.last_run_newest = newest;
                if out.is_some() {
                    s.log_path = out;
                }
            });
            return false;
        }
        let _op = app_state::operation();
        log::op("Setup: reattached to a running playbook run");
        *self.run.lock().unwrap() = Some(handle);
        self.update(|s| {
            s.running = true;
            s.last_result = None;
            s.view = RunView::default();
        });
        host.set_status("XOS Setup: a run is in progress.");
        host.publish(self.model());
        self.run_and_finish(host, Instant::now());
        true
    }
}

impl Page for SetupPage {
    fn id(&self) -> &'static str {
        PAGE_ID
    }

    fn label(&self) -> &'static str {
        TITLE
    }

    fn model(&self) -> PageModel {
        let s = self.snapshot();
        let mut model = PageModel::new(
            PAGE_ID,
            TITLE,
            "Install, upgrade or re-run the XOS playbook from here.",
        )
        .overlay(s.busy.clone());
        model = model.card(self.model_mode(&s));
        if s.mode == Mode::Iso {
            model = model.card(self.model_iso_steps(&s, false));
            let mut cards = Vec::new();
            match s.iso.step.min(iso::STEP_BUILD) {
                iso::STEP_SOURCE => {
                    cards.push(self.model_iso_source(&s));
                    cards.push(self.model_iso_edition(&s));
                    cards.push(self.model_playbook(&s));
                }
                iso::STEP_SETUP => cards.extend(self.model_iso_setup_cards(&s)),
                iso::STEP_REMOVE => cards.extend(self.model_iso_remove_cards(&s)),
                iso::STEP_ADD => cards.extend(self.model_iso_add_cards(&s)),
                iso::STEP_CUSTOMIZE => cards.extend(self.model_iso_customize_cards(&s)),
                _ => {
                    cards.extend(self.model_iso_summary(&s));
                    cards.push(self.model_iso_size(&s));
                    cards.push(self.model_iso_output(&s));
                    cards.push(self.model_iso_build(&s));
                }
            }
            for card in cards {
                model = model.card(card);
            }
            return model.card(self.model_iso_steps(&s, true));
        }
        if let Some(card) = self.model_report(&s) {
            model = model.card(card);
        }
        model = model.card(self.model_status(&s));
        model = model.card(self.model_install(&s));
        if s.installed {
            model = model.card(self.model_drift(&s));
        }
        model = model.card(self.model_playbook(&s));
        model = model.card(self.model_requirements(&s));
        for card in self.model_options(&s) {
            model = model.card(card);
        }
        model
    }

    fn refresh(&self, host: &dyn Host) {
        if self.snapshot().running {
            return;
        }
        if self.reattach(host) {
            return;
        }
        self.reload(host);
    }

    fn handle(&self, host: &dyn Host, event: &Event) {
        if event.control.starts_with("opt") {
            self.handle_option(event);
            return;
        }
        if self.handle_iso(host, event) {
            return;
        }
        match (event.control.as_str(), &event.kind) {
            ("restart", EventKind::Check(on)) => {
                let on = *on;
                self.update(|s| s.restart = on);
            }
            ("force_full", EventKind::Check(on)) => {
                let on = *on;
                let snap = self.snapshot();
                let prev_known = if !on && snap.mode == Mode::Install && snap.kind != ApplyKind::Install {
                    self.prev_known_options_for(&snap.source, snap.applied.as_ref())
                } else {
                    None
                };
                self.update(|s| {
                    s.force_full = on;
                    if !on && s.mode == Mode::Install {
                        if let Some(conf) = &s.conf {
                            s.selection = logic::initial_selection_from_state(
                                conf,
                                s.kind,
                                s.applied.as_ref().map(|a| a.options.as_slice()),
                                prev_known.as_deref(),
                            );
                            s.selection_touched = false;
                        }
                    }
                });
                self.refresh_delta_preview();
            }
            ("install", EventKind::Click) => self.install(host),
            ("cancel", EventKind::Click) => self.cancel(host),
            ("load", EventKind::Click) => self.load_archive(host),
            ("builtin", EventKind::Click) => self.use_builtin(host),
            ("playbook_check", EventKind::Click) => self.check_playbook(host),
            ("playbook_get", EventKind::Click) => self.download_playbook(host),
            ("open_log", EventKind::Click) => self.open_log(),
            ("drift_check", EventKind::Click) => self.check_drift_click(host),
            ("drift_repair", EventKind::Click) => self.repair_drift_click(host),
            ("security", EventKind::Click) => {
                if !xos_sys::shell_start(SECURITY_URI, "") {
                    host.warn("Windows Security could not be opened. Open it from the Start menu.", TITLE);
                }
            }
            ("recheck", EventKind::Click) => {
                self.update(|s| s.checking = true);
                host.publish(self.model());
                self.recheck();
                host.set_status("Requirements checked.");
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_model_has_core_cards() {
        let page = SetupPage::new();
        let model = page.model();
        assert_eq!(model.id, "Setup");
        let ids: Vec<&str> = model.cards.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["mode", "status", "install", "playbook", "requirements"]);
        assert_eq!(page.label(), "XOS Setup");
    }

    #[test]
    fn delta_upgrade_greys_out_option_groups_until_force_full_is_checked() {
        let page = SetupPage::new();
        page.ensure_conf();
        page.update(|s| {
            s.installed = true;
            s.kind = ApplyKind::Upgrade;
            s.applied = Some(AppliedState {
                version: "0.828".into(),
                unique_id: String::new(),
                options: vec!["disable-defender".into(), "disable-uac".into(), "remove-edge".into()],
                result: "Playbook complete".into(),
                applied_utc: String::new(),
                engine: String::new(),
                run_dir: String::new(),
            });
            if let Some(conf) = &s.conf {
                s.selection = logic::initial_selection_from_state(
                    conf,
                    s.kind,
                    s.applied.as_ref().map(|a| a.options.as_slice()),
                    None,
                );
            }
        });
        page.refresh_delta_preview();
        let m1 = page.model();
        let opt_controls: Vec<_> = m1
            .cards
            .iter()
            .filter(|c| c.id.starts_with("opt"))
            .flat_map(|c| c.rows.iter().flat_map(|r| r.controls.iter()))
            .filter(|ctrl| matches!(ctrl.kind, Kind::Check | Kind::Combo))
            .collect();
        assert!(!opt_controls.is_empty());
        assert!(opt_controls.iter().all(|ctrl| !ctrl.enabled));

        let host = xos_core::host::NullHost;
        page.handle(
            &host,
            &Event {
                card: "opt1".into(),
                control: "opt1".into(),
                kind: EventKind::Select(0),
            },
        );
        assert!(logic::is_selected(&page.snapshot().selection, "disable-uac"));

        page.handle(
            &host,
            &Event {
                card: "install".into(),
                control: "force_full".into(),
                kind: EventKind::Check(true),
            },
        );
        let m2 = page.model();
        let opt_controls_full: Vec<_> = m2
            .cards
            .iter()
            .filter(|c| c.id.starts_with("opt"))
            .flat_map(|c| c.rows.iter().flat_map(|r| r.controls.iter()))
            .filter(|ctrl| matches!(ctrl.kind, Kind::Check | Kind::Combo))
            .collect();
        assert!(opt_controls_full.iter().all(|ctrl| ctrl.enabled));

        page.handle(
            &host,
            &Event {
                card: "opt1".into(),
                control: "opt1".into(),
                kind: EventKind::Select(0),
            },
        );
        assert!(logic::is_selected(&page.snapshot().selection, "enable-uac"));

        page.handle(
            &host,
            &Event {
                card: "install".into(),
                control: "force_full".into(),
                kind: EventKind::Check(false),
            },
        );
        assert!(logic::is_selected(&page.snapshot().selection, "disable-uac"));
        assert!(!page.snapshot().selection_touched);
    }

    #[test]
    fn options_cards_follow_conf() {
        let page = SetupPage::new();
        page.ensure_conf();
        let model = page.model();
        let opt_cards: Vec<&Card> = model.cards.iter().filter(|c| c.id.starts_with("opt")).collect();
        assert_eq!(opt_cards.len(), 7);
        let combos = opt_cards
            .iter()
            .filter(|c| c.rows.iter().any(|r| r.controls.iter().any(|x| x.kind == Kind::Combo)))
            .count();
        assert_eq!(combos, 5);
        let checks: usize = opt_cards
            .iter()
            .map(|c| c.rows.iter().flat_map(|r| r.controls.iter()).filter(|x| x.kind == Kind::Check).count())
            .sum();
        assert_eq!(checks, 11);
    }

    #[test]
    fn option_events_change_selection() {
        let page = SetupPage::new();
        page.ensure_conf();
        let host = xos_core::host::NullHost;
        page.handle(
            &host,
            &Event { card: "opt0".into(), control: "opt0".into(), kind: EventKind::Select(1) },
        );
        page.handle(
            &host,
            &Event { card: "opt6".into(), control: "opt6.1".into(), kind: EventKind::Check(true) },
        );
        page.handle(
            &host,
            &Event { card: "install".into(), control: "restart".into(), kind: EventKind::Check(false) },
        );
        let s = page.snapshot();
        assert!(logic::is_selected(&s.selection, "enable-defender"));
        assert!(logic::is_selected(&s.selection, "remove-xbox"));
        assert!(!s.restart);
    }

    #[test]
    fn iso_removals_lock_their_options() {
        let page = SetupPage::new();
        page.ensure_conf();
        let host = xos_core::host::NullHost;
        let conf = page.snapshot().conf.unwrap();
        let at = |name: &str| {
            conf.pages
                .iter()
                .enumerate()
                .find_map(|(i, p)| p.options.iter().position(|o| o.name == name).map(|j| (i, j, p.kind == xos_playbook::PageKind::Checkbox)))
                .unwrap()
        };
        let id_of = |name: &str| {
            let (i, j, check) = at(name);
            (format!("opt{i}"), if check { format!("opt{i}.{j}") } else { format!("opt{i}") })
        };
        let pick = |name: &str, on: bool| {
            let (_, j, check) = at(name);
            let (card, control) = id_of(name);
            let kind = if check { EventKind::Check(on) } else { EventKind::Select(j as i32) };
            page.handle(&host, &Event { card, control, kind });
        };
        let control = |name: &str| {
            let (_, id) = id_of(name);
            page.model()
                .cards
                .iter()
                .flat_map(|c| c.rows.iter().flat_map(|r| r.controls.iter()))
                .find(|x| x.id == id)
                .cloned()
                .unwrap()
        };
        page.handle(&host, &Event { card: "mode".into(), control: "mode".into(), kind: EventKind::Select(1) });
        pick("enable-defender", true);
        pick("keep-edge", true);
        pick("remove-onedrive", false);
        page.update(|s| {
            s.iso.deep = vec!["defender".into(), "edge".into(), "onedrive".into()];
            s.iso.step = iso::STEP_CUSTOMIZE;
        });
        pick("enable-defender", true);
        let defender = control("disable-defender");
        assert!(!defender.enabled);
        assert_eq!(defender.selected as usize, at("disable-defender").1);
        assert!(control("enable-uac").enabled);
        assert!(control("cleanup-taskbar").enabled);
        page.update(|s| s.iso.step = iso::STEP_REMOVE);
        let edge = control("remove-edge");
        assert!(!edge.enabled);
        assert_eq!(edge.selected as usize, at("remove-edge").1);
        let onedrive = control("remove-onedrive");
        assert!(!onedrive.enabled && onedrive.checked);
        let ai = || control("remove-ai");
        page.update(|s| s.iso.deep.push("copilot".into()));
        assert!(ai().enabled);
        page.update(|s| s.iso.components.push("recall".into()));
        assert!(!ai().enabled && ai().checked);
        page.update(|s| {
            s.iso.deep.clear();
            s.iso.components.clear();
        });
        let s = page.snapshot();
        assert!(logic::is_selected(&s.selection, "enable-defender"));
        assert!(logic::is_selected(&s.selection, "keep-edge"));
        assert!(!logic::is_selected(&s.selection, "remove-onedrive"));
        assert_eq!(control("keep-edge").selected as usize, at("keep-edge").1);
        page.update(|s| s.iso.step = iso::STEP_CUSTOMIZE);
        assert!(control("enable-defender").enabled);
        page.update(|s| {
            s.iso.deep = vec!["defender".into()];
            s.mode = Mode::Install;
        });
        assert!(control("enable-defender").enabled);
    }

    #[test]
    fn iso_mode_swaps_the_cards() {
        let page = SetupPage::new();
        page.ensure_conf();
        let host = xos_core::host::NullHost;
        page.handle(
            &host,
            &Event { card: "mode".into(), control: "mode".into(), kind: EventKind::Select(1) },
        );
        let ids_of = |m: &PageModel| m.cards.iter().map(|c| c.id.clone()).collect::<Vec<String>>();
        let model = page.model();
        let ids = ids_of(&model);
        assert_eq!(ids, ["mode", "iso_steps", "iso_source", "iso_edition", "playbook", "iso_nav_bottom"]);
        let control = |m: &PageModel, card: &str, id: &str| {
            m.cards
                .iter()
                .find(|c| c.id == card)
                .and_then(|c| c.rows.iter().flat_map(|r| r.controls.iter()).find(|x| x.id == id).cloned())
                .unwrap()
        };
        assert!(!control(&model, "iso_steps", "iso_next").enabled);
        assert!(!control(&model, "iso_steps", "iso_step.5").enabled);
        page.handle(&host, &Event { card: "iso_steps".into(), control: "iso_step.5".into(), kind: EventKind::Click });
        assert_eq!(page.snapshot().iso.step, iso::STEP_SOURCE);

        let expected: [(usize, &[&str]); 5] = [
            (iso::STEP_SETUP, &["iso_setup"]),
            (iso::STEP_REMOVE, &["iso_apps", "iso_components", "iso_deep"]),
            (iso::STEP_ADD, &["iso_extras"]),
            (iso::STEP_CUSTOMIZE, &[]),
            (iso::STEP_BUILD, &["iso_size", "iso_output", "iso_build"]),
        ];
        for (step, cards) in expected {
            page.update(|s| s.iso.step = step);
            let ids = ids_of(&page.model());
            assert_eq!(ids[..2], ["mode", "iso_steps"]);
            assert_eq!(ids.last().unwrap(), "iso_nav_bottom");
            for c in cards {
                assert!(ids.iter().any(|i| i == c), "step {step}: {c} in {ids:?}");
            }
            if step == iso::STEP_CUSTOMIZE {
                assert_eq!(ids.iter().filter(|i| i.starts_with("opt")).count(), 5);
            } else {
                assert!(!ids.iter().any(|i| i.starts_with("opt")));
            }
            assert!(!ids.iter().any(|i| i == "requirements" || i == "install"));
        }
        let model = page.model();
        assert!(!control(&model, "iso_build", "iso_go").enabled);
        assert!(control(&model, "iso_steps", "iso_back").enabled);
        page.handle(&host, &Event { card: "iso_steps".into(), control: "iso_back".into(), kind: EventKind::Click });
        assert_eq!(page.snapshot().iso.step, iso::STEP_SOURCE);
    }

    #[test]
    fn machine_and_feature_fields() {
        let page = SetupPage::new();
        let host = xos_core::host::NullHost;
        let send = |control: &str, kind: EventKind| {
            page.handle(&host, &Event { card: String::new(), control: control.into(), kind });
        };
        send("iso_pcname", EventKind::Text("XOS PC".into()));
        let s = page.snapshot();
        assert!(page.step_issue(&s, iso::STEP_SETUP).is_some());
        send("iso_pcname", EventKind::Text("XOS-PC".into()));
        send("iso_owner", EventKind::Text("Alex".into()));
        send("iso_feat.netfx3", EventKind::Check(true));
        send("iso_feat.nope", EventKind::Check(true));
        send("iso_tz", EventKind::Select(1));
        let s = page.snapshot();
        assert!(page.step_issue(&s, iso::STEP_SETUP).is_none());
        assert_eq!(s.iso.features, vec!["netfx3".to_string()]);
        assert_eq!(s.iso.owner, "Alex");
        assert_eq!(s.iso.time_zone, 1);
        assert!(!s.iso.zones.is_empty());
        let offsets: Vec<i32> = s.iso.zones.iter().map(|(_, d)| iso::utc_offset_minutes(d)).collect();
        assert!(offsets.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(iso::utc_offset_minutes("(UTC-03:30) Newfoundland"), -210);
        assert_eq!(iso::utc_offset_minutes("(UTC) Coordinated Universal Time"), 0);
        assert_eq!(iso::utc_offset_minutes("(UTC+05:45) Kathmandu"), 345);
    }

    #[test]
    fn stale_kept_editions_block_the_source_step() {
        let page = SetupPage::new();
        page.ensure_conf();
        let edition = |index: u32, name: &str| xos_isobuild::mount::EditionInfo { index, name: name.into() };
        let info = xos_isobuild::mount::IsoInfo {
            build: 26200,
            architecture: "x64".into(),
            editions: vec![edition(1, "Windows 11 Home"), edition(2, "Windows 11 Pro")],
            default_language: "en-US".into(),
            languages: vec!["en-US".into()],
            image_file: "sources\\install.wim".into(),
        };
        page.update(|s| {
            s.iso.info = Some(info);
            s.iso.edition = 3;
            s.iso.keep = vec![5];
        });
        let s = page.snapshot();
        assert_eq!(page.step_issue(&s, iso::STEP_SOURCE).as_deref(), Some("Choose the editions to keep."));
        page.update(|s| s.iso.keep = vec![2, 5]);
        let s = page.snapshot();
        assert!(page.step_issue(&s, iso::STEP_SOURCE).is_none());
        page.update(|s| s.iso.output = Some(std::path::PathBuf::from("D:\\out.iso")));
        page.update(|s| s.iso.path = Some(std::path::PathBuf::from("D:\\in.iso")));
        let req = page.build_request(&page.snapshot()).unwrap();
        assert_eq!(req.edition_index, None);
        assert_eq!(req.keep_editions, vec![2]);
    }

    #[test]
    fn deep_removal_needs_the_popup() {
        let page = SetupPage::new();
        let host = xos_core::host::NullHost;
        page.handle(&host, &Event { card: String::new(), control: "iso_deep.edge".into(), kind: EventKind::Check(true) });
        assert!(page.snapshot().iso.deep.is_empty());
        page.update(|s| s.iso.deep = vec!["edge".into()]);
        page.handle(&host, &Event { card: String::new(), control: "iso_deep.edge".into(), kind: EventKind::Check(false) });
        assert!(page.snapshot().iso.deep.is_empty());
    }

    #[test]
    fn iso_fields_follow_events() {
        let page = SetupPage::new();
        let host = xos_core::host::NullHost;
        let send = |control: &str, kind: EventKind| {
            page.handle(&host, &Event { card: String::new(), control: control.into(), kind });
        };
        send("iso_local", EventKind::Check(true));
        send("iso_user", EventKind::Text("Alex".into()));
        send("iso_oobe", EventKind::Check(true));
        send("iso_kbd", EventKind::Text("de-DE".into()));
        send("iso_remove_apps", EventKind::Check(true));
        send("iso_comp.speech", EventKind::Check(true));
        send("iso_comp.recall", EventKind::Check(true));
        send("iso_comp.recall", EventKind::Check(false));
        send("iso_comp.unknown", EventKind::Check(true));
        send("iso_reset_base", EventKind::Check(true));
        send("iso_block_drivers", EventKind::Check(true));
        let s = page.snapshot();
        assert!(s.iso.local && s.iso.oobe && s.iso.remove_apps);
        assert_eq!(s.iso.components, vec!["speech".to_string()]);
        assert!(s.iso.reset_base && s.iso.block_drivers);
        assert_eq!(s.iso.user, "Alex");
        assert_eq!(s.iso.keyboard, "de-DE");
        assert!(!s.iso.region.is_empty());
    }

    #[test]
    fn install_button_disabled_without_preflight() {
        let page = SetupPage::new();
        page.ensure_conf();
        let model = page.model();
        let install = model.cards.iter().find(|c| c.id == "install").unwrap();
        let button = install
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find(|c| c.id == "install")
            .unwrap();
        assert!(!button.enabled);
        assert_eq!(button.text, "Install");
    }

    #[test]
    fn playbook_check_names_the_channel() {
        playbook_update::forget();
        let host = xos_core::host::NullHost;
        let stable = SetupPage::with_update_check(|| Ok("Stable"));
        stable.ensure_conf();
        stable.handle(&host, &Event { card: String::new(), control: "playbook_check".into(), kind: EventKind::Click });
        assert_eq!(
            stable.snapshot().update_status,
            Some(("No newer playbook is published on the Stable channel.".to_string(), Tone::Green))
        );
        let beta = SetupPage::with_update_check(|| Ok("Beta"));
        beta.ensure_conf();
        beta.handle(&host, &Event { card: String::new(), control: "playbook_check".into(), kind: EventKind::Click });
        assert_eq!(
            beta.snapshot().update_status,
            Some(("No newer playbook is published on the Beta channel.".to_string(), Tone::Green))
        );
    }

    #[test]
    fn iso_apps_card_exposes_and_syncs_optional_app_removals() {
        let page = SetupPage::new();
        page.ensure_conf();
        let host = xos_core::host::NullHost;
        page.handle(&host, &Event { card: "mode".into(), control: "mode".into(), kind: EventKind::Select(1) });
        page.update(|s| s.iso.step = iso::STEP_REMOVE);
        let model = page.model();
        let apps = model.cards.iter().find(|c| c.id == "iso_apps").unwrap();
        let controls: Vec<&Control> = apps.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let find_ctrl = |id: &str| controls.iter().find(|c| c.id == id).copied();
        assert!(find_ctrl("iso_remove_apps").is_some());
        assert!(find_ctrl("opt2").is_some());
        assert!(find_ctrl("opt5.1").is_some_and(|c| c.checked && c.text == "Remove Microsoft OneDrive"));
        assert!(find_ctrl("opt5.2").is_some_and(|c| c.checked && c.text == "Remove Microsoft Teams"));
        assert!(find_ctrl("opt5.3").is_some_and(|c| c.checked && c.text == "Remove WSL (Windows Subsystem for Linux)"));
        let codecs = find_ctrl("opt6.3").expect("media codecs checkbox in iso_apps");
        assert!(codecs.checked);
        assert_eq!(codecs.text, "Remove Built-in Media Codecs");
        assert!(find_ctrl("opt6.4").is_some_and(|c| c.checked && c.text == "Remove Built-in Utilities"));
        assert!(find_ctrl("opt6.5").is_some_and(|c| c.checked && c.text == "Remove Productivity and Mail Apps"));
        assert!(find_ctrl("opt6.6").is_some_and(|c| c.checked && c.text == "Remove Phone Link and Cross-Device"));
        page.handle(&host, &Event { card: "iso_apps".into(), control: "opt6.3".into(), kind: EventKind::Check(false) });
        assert!(!logic::is_selected(&page.snapshot().selection, "remove-media-codecs"));
        page.update(|s| s.iso.step = iso::STEP_CUSTOMIZE);
        let cust_controls: Vec<String> = page
            .model()
            .cards
            .iter()
            .flat_map(|c| c.rows.iter().flat_map(|r| r.controls.iter().map(|x| x.id.clone())))
            .collect();
        assert!(cust_controls.contains(&"opt5.0".to_string()));
        assert!(!cust_controls.contains(&"opt2".to_string()));
        assert!(!cust_controls.contains(&"opt5.1".to_string()));
        assert!(!cust_controls.iter().any(|id| id.starts_with("opt6.")));
        page.update(|s| {
            s.iso.step = iso::STEP_REMOVE;
            s.iso.deep.push("copilot".into());
            s.iso.components.push("recall".into());
        });
        let updated = page.model();
        let ai = updated
            .cards
            .iter()
            .find(|c| c.id == "iso_apps")
            .unwrap()
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find(|c| c.id == "opt6.2")
            .unwrap();
        assert!(!ai.enabled && ai.checked);
    }

    #[test]
    fn drift_card_shows_for_settled_installs_and_tracks_drifted_items() {
        let page = SetupPage::new();
        assert!(!page.model().cards.iter().any(|c| c.id == "drift"));

        page.update(|s| {
            s.installed = true;
            s.drift_has_provenance = false;
            s.drift_total = 0;
        });
        let m0 = page.model();
        let drift0 = m0.cards.iter().find(|c| c.id == "drift").expect("drift card");
        assert_eq!(drift0.badge.as_ref().unwrap().text, "No baseline");
        let repair0 = drift0
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find(|a| a.id == "drift_repair")
            .unwrap();
        assert!(!repair0.enabled);

        page.update(|s| {
            s.drift_has_provenance = true;
            s.drift_total = 180;
            s.drift_items.clear();
        });
        let m1 = page.model();
        let drift1 = m1.cards.iter().find(|c| c.id == "drift").expect("drift card");
        assert_eq!(drift1.badge.as_ref().unwrap().text, "Intact");
        let repair1 = drift1
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find(|a| a.id == "drift_repair")
            .unwrap();
        assert!(!repair1.enabled);

        page.update(|s| {
            s.drift_items.push(DriftItem {
                setting: xos_playbook::ManagedSetting {
                    id: r"HKLM\SOFTWARE\Test\Custom".into(),
                    path: r"HKLM\SOFTWARE\Test".into(),
                    value: "Custom".into(),
                    reg_type: "REG_DWORD".into(),
                    xos_data: "0".into(),
                    stock_kind: Some("dword".into()),
                    stock_data: Some("1".into()),
                    source_file: "test.yml".into(),
                },
                status: DriftStatus::ModifiedByUserOrOther,
                live_value: Some("99".into()),
            });
        });
        let m_custom = page.model();
        let drift_custom = m_custom.cards.iter().find(|c| c.id == "drift").expect("drift card");
        assert_eq!(drift_custom.badge.as_ref().unwrap().text, "1 drifted");
        let repair_custom = drift_custom
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find(|a| a.id == "drift_repair")
            .unwrap();
        assert!(!repair_custom.enabled);

        page.update(|s| {
            s.drift_items.push(DriftItem {
                setting: xos_playbook::ManagedSetting {
                    id: r"HKLM\SOFTWARE\Test\Val".into(),
                    path: r"HKLM\SOFTWARE\Test".into(),
                    value: "Val".into(),
                    reg_type: "REG_DWORD".into(),
                    xos_data: "0".into(),
                    stock_kind: Some("dword".into()),
                    stock_data: Some("1".into()),
                    source_file: "test.yml".into(),
                },
                status: DriftStatus::RevertedToStock,
                live_value: Some("1".into()),
            });
        });
        let m2 = page.model();
        let drift2 = m2.cards.iter().find(|c| c.id == "drift").expect("drift card");
        assert_eq!(drift2.badge.as_ref().unwrap().text, "2 drifted");
        let repair2 = drift2
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find(|a| a.id == "drift_repair")
            .unwrap();
        assert!(repair2.enabled);
    }

    #[test]
    fn upgrade_mode_defaults_cleanup_taskbar_off_and_preserves_user_toggle() {
        let page = SetupPage::new();
        page.ensure_conf();
        let host = xos_core::host::NullHost;
        page.update(|s| {
            s.kind = ApplyKind::Upgrade;
            if let Some(conf) = &s.conf {
                s.selection = logic::initial_selection_for(conf, s.kind);
            }
        });
        assert!(!logic::is_selected(&page.snapshot().selection, "cleanup-taskbar"));
        page.handle(
            &host,
            &Event { card: "mode".into(), control: "mode".into(), kind: EventKind::Select(1) },
        );
        assert!(logic::is_selected(&page.snapshot().selection, "cleanup-taskbar"));
        page.handle(
            &host,
            &Event { card: "mode".into(), control: "mode".into(), kind: EventKind::Select(0) },
        );
        assert!(!logic::is_selected(&page.snapshot().selection, "cleanup-taskbar"));

        let conf = page.snapshot().conf.unwrap();
        let (i, j) = conf
            .pages
            .iter()
            .enumerate()
            .find_map(|(i, p)| {
                p.options.iter().position(|o| o.name == "cleanup-taskbar").map(|j| (i, j))
            })
            .unwrap();
        page.handle(
            &host,
            &Event {
                card: format!("opt{i}"),
                control: format!("opt{i}.{j}"),
                kind: EventKind::Check(true),
            },
        );
        assert!(page.snapshot().selection_touched);
        assert!(logic::is_selected(&page.snapshot().selection, "cleanup-taskbar"));
        page.handle(
            &host,
            &Event { card: "mode".into(), control: "mode".into(), kind: EventKind::Select(1) },
        );
        page.handle(
            &host,
            &Event { card: "mode".into(), control: "mode".into(), kind: EventKind::Select(0) },
        );
        assert!(logic::is_selected(&page.snapshot().selection, "cleanup-taskbar"));
    }

    #[test]
    fn iso_builder_shows_generic_key_licensing_notice() {
        let page = SetupPage::new();
        page.ensure_conf();
        page.update(|s| {
            s.mode = iso::Mode::Iso;
            s.iso.step = iso::STEP_SOURCE;
        });
        let m1 = page.model();
        let edition = m1.cards.iter().find(|c| c.id == "iso_edition").expect("iso_edition");
        let has_notice = |c: &Card| {
            c.rows
                .iter()
                .flat_map(|r| r.controls.iter())
                .any(|ctrl| ctrl.text.contains("Licensing notice:") && ctrl.text.contains("do not activate Windows"))
        };
        assert!(has_notice(edition));
        let combo_row = edition
            .rows
            .iter()
            .position(|r| r.controls.iter().any(|ctrl| ctrl.id == "iso_edition"))
            .expect("iso_edition combo row");
        let notice_row = edition
            .rows
            .iter()
            .position(|r| {
                r.controls.len() == 1
                    && r.controls[0].text.contains("Licensing notice:")
                    && r.controls[0].text.contains("do not activate Windows")
            })
            .expect("standalone licensing notice row");
        assert!(notice_row > combo_row);
        page.update(|s| s.iso.step = iso::STEP_BUILD);
        let m2 = page.model();
        let build = m2.cards.iter().find(|c| c.id == "iso_build").expect("iso_build");
        assert!(has_notice(build));
    }

    #[test]
    fn upgrade_delta_preview_updates_install_card_and_force_full_toggle() {
        let page = SetupPage::new();
        page.ensure_conf();
        let host = xos_core::host::NullHost;
        let defaults = xos_playbook::default_options(page.snapshot().conf.as_ref().unwrap());
        page.update(|s| {
            s.installed = true;
            s.kind = ApplyKind::Upgrade;
            s.applied = Some(AppliedState {
                version: "0.830".to_string(),
                unique_id: String::new(),
                options: defaults.clone(),
                result: "Playbook complete".to_string(),
                applied_utc: String::new(),
                engine: String::new(),
                run_dir: String::new(),
            });
            s.selection = defaults;
        });
        page.refresh_delta_preview();

        let snap = page.snapshot();
        let Some(xos_playbook::delta::DeltaPlanResult::Delta { summary, .. }) = snap.delta_preview else {
            panic!("expected Delta preview for 0.830 -> embedded");
        };
        assert!(summary.delta_actions > 0 && summary.delta_actions < summary.full_actions);

        let m1 = page.model();
        let install1 = m1.cards.iter().find(|c| c.id == "install").unwrap();
        let btn1 = install1
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find(|c| c.id == "install")
            .unwrap();
        assert_eq!(btn1.text, format!("Apply Update ({} steps)", summary.delta_actions));
        assert!(install1
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .any(|c| c.id == "force_full" && !c.checked));
        assert!(install1
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .any(|c| c.text.contains("Incremental update from v0.830")));

        page.handle(
            &host,
            &Event { card: "install".into(), control: "force_full".into(), kind: EventKind::Check(true) },
        );
        let m2 = page.model();
        let install2 = m2.cards.iter().find(|c| c.id == "install").unwrap();
        let btn2 = install2
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find(|c| c.id == "install")
            .unwrap();
        assert_eq!(btn2.text, "Upgrade (Full)");

        page.update(|s| {
            s.force_full = false;
            s.applied = None;
        });
        page.refresh_delta_preview();
        let m3 = page.model();
        let install3 = m3.cards.iter().find(|c| c.id == "install").unwrap();
        let btn3 = install3
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find(|c| c.id == "install")
            .unwrap();
        assert_eq!(btn3.text, "Upgrade");
        assert!(install3
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .any(|c| c.text.contains("Incremental update is not available")));
    }
}
