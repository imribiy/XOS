use crate::appx;
use crate::components;
use crate::deep;
use crate::features;
use crate::config::{self, IsoSetupConfig};
use crate::defender;
use crate::wudrivers;
use crate::dism::{self, DismError};
use crate::isowrite;
use crate::mount::{self, OpenMode, Source};
use crate::payload::{self, PayloadInput};
use crate::request::{BuildRequest, PlaybookSource};
use crate::unattend::{self, UnattendParams};
use crate::wiminfo;
use anyhow::{anyhow, bail, Context, Result};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetVolumeInformationW};

const LOG_TAIL: usize = 12;
const LOG_CAP: usize = 5000;

#[derive(Debug, Clone)]
pub struct BuildSummary {
    pub output_iso: PathBuf,
    pub size_bytes: u64,
    pub elapsed_secs: u64,
    pub edition: String,
    pub source_build: u32,
    pub removed_apps: usize,
    pub removed_components: usize,
    pub removed_deep: usize,
    pub added_features: usize,
    pub warnings: Vec<String>,
    pub log_file: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub stage: String,
    pub percent: u32,
    pub log_tail: Vec<String>,
    pub log_total: usize,
    pub warnings: Vec<String>,
    pub finished: Option<Result<BuildSummary, String>>,
}

struct Inner {
    stage: String,
    lo: f32,
    hi: f32,
    percent: f32,
    log: Vec<String>,
    log_dropped: usize,
    warnings: Vec<String>,
    finished: Option<Result<BuildSummary, String>>,
    log_file: Option<PathBuf>,
    scratch: Option<PathBuf>,
}

#[derive(Clone)]
pub struct Ctx {
    inner: Arc<Mutex<Inner>>,
    pub cancel: Arc<AtomicBool>,
}

impl Ctx {
    pub fn detached() -> Ctx {
        Ctx {
            inner: Arc::new(Mutex::new(Inner {
                stage: String::new(),
                lo: 0.0,
                hi: 100.0,
                percent: 0.0,
                log: Vec::new(),
                log_dropped: 0,
                warnings: Vec::new(),
                finished: None,
                log_file: None,
                scratch: None,
            })),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn log(&self, line: &str) {
        xos_core::log::log(&format!("[ISO] {line}"));
        let mut g = self.lock();
        if let Some(path) = &g.log_file {
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(f, "{} {}", chrono::Local::now().format("%H:%M:%S"), line);
            }
        }
        g.log.push(line.to_string());
        if g.log.len() > LOG_CAP {
            g.log.remove(0);
            g.log_dropped += 1;
        }
    }

    pub fn warn(&self, line: &str) {
        self.log(&format!("WARNING: {line}"));
        let mut g = self.lock();
        if !g.warnings.iter().any(|w| w == line) {
            g.warnings.push(line.to_string());
        }
    }

    pub fn stage(&self, name: &str, lo: u32, hi: u32) {
        self.log(&format!("== {name}"));
        let mut g = self.lock();
        g.stage = name.to_string();
        g.lo = lo as f32;
        g.hi = hi as f32;
        g.percent = lo as f32;
    }

    pub fn set_stage_text(&self, name: &str) {
        let mut g = self.lock();
        g.stage = name.to_string();
    }

    pub fn range(&self, lo: f32, hi: f32) {
        let mut g = self.lock();
        g.lo = lo;
        g.hi = hi;
        g.percent = lo;
    }

    pub fn sub_progress(&self, pct: f32) {
        let mut g = self.lock();
        let frac = (pct / 100.0).clamp(0.0, 1.0);
        g.percent = g.lo + (g.hi - g.lo) * frac;
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    pub fn check_cancel(&self) -> Result<()> {
        if self.is_cancelled() {
            return Err(dism::Cancelled.into());
        }
        Ok(())
    }

    fn set_log_file(&self, path: PathBuf) {
        self.lock().log_file = Some(path);
    }

    fn set_scratch(&self, path: Option<PathBuf>) {
        self.lock().scratch = path;
    }

    pub fn scratch(&self) -> Option<PathBuf> {
        self.lock().scratch.clone()
    }

    fn finish(&self, result: Result<BuildSummary, String>) {
        let mut g = self.lock();
        if result.is_ok() {
            g.percent = 100.0;
        }
        g.finished = Some(result);
    }

    pub fn snapshot(&self) -> Snapshot {
        let g = self.lock();
        let start = g.log.len().saturating_sub(LOG_TAIL);
        Snapshot {
            stage: g.stage.clone(),
            percent: (g.percent.round() as u32).min(100),
            log_tail: g.log[start..].to_vec(),
            log_total: g.log_dropped + g.log.len(),
            warnings: g.warnings.clone(),
            finished: g.finished.clone(),
        }
    }

    pub fn log_since(&self, seen: usize) -> (Vec<String>, usize) {
        let g = self.lock();
        let total = g.log_dropped + g.log.len();
        let from = seen.saturating_sub(g.log_dropped).min(g.log.len());
        (g.log[from..].to_vec(), total)
    }
}

pub struct BuildHandle {
    ctx: Ctx,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl BuildHandle {
    pub fn snapshot(&self) -> Snapshot {
        self.ctx.snapshot()
    }

    pub fn log_since(&self, seen: usize) -> (Vec<String>, usize) {
        self.ctx.log_since(seen)
    }

    pub fn cancel(&self) {
        self.ctx.log("Cancel requested");
        self.ctx.cancel.store(true, Ordering::SeqCst);
    }

    pub fn is_finished(&self) -> bool {
        self.ctx.snapshot().finished.is_some()
    }

    pub fn wait(&self) -> Result<BuildSummary, String> {
        let handle = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = handle {
            let _ = h.join();
        }
        self.ctx.snapshot().finished.unwrap_or_else(|| Err("The build ended without a result.".into()))
    }
}

pub fn start(req: BuildRequest) -> BuildHandle {
    let ctx = Ctx::detached();
    let worker_ctx = ctx.clone();
    let thread = std::thread::Builder::new().name("xos-isobuild".into()).spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&req, &worker_ctx)));
        let result = match outcome {
            Ok(Ok(s)) => Ok(s),
            Ok(Err(e)) => {
                if dism::is_cancelled(&e) || worker_ctx.is_cancelled() {
                    Err("The build was cancelled.".to_string())
                } else {
                    Err(format!("{e:#}"))
                }
            }
            Err(_) => Err("The ISO build stopped unexpectedly.".to_string()),
        };
        if let Err(e) = &result {
            worker_ctx.log(&format!("FAILED: {e}"));
        }
        worker_ctx.finish(result);
    });
    let thread = match thread {
        Ok(t) => Some(t),
        Err(e) => {
            ctx.finish(Err(format!("The build thread could not be started: {e}")));
            None
        }
    };
    BuildHandle { ctx, thread: Mutex::new(thread) }
}

pub fn run(req: &BuildRequest, ctx: &Ctx) -> Result<BuildSummary> {
    let started = Instant::now();
    ctx.stage("Checking the request", 0, 2);
    req.validate()?;
    let mut locked = req.clone();
    deep::apply_locks(&req.remove_deep, &req.remove_components, &mut locked.options);
    let req = &locked;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let out_dir = req.output_dir();
    let work = out_dir.join(format!("XOS-IsoBuild-{stamp}"));
    let log_file = out_dir.join(format!("XOS-IsoBuild-{stamp}.log"));
    ctx.set_log_file(log_file.clone());
    ctx.log(&format!("Source {}", req.source_iso.display()));
    ctx.log(&format!("Output {}", req.output_iso.display()));
    std::fs::create_dir_all(&work).with_context(|| format!("creating {}", work.display()))?;
    if !is_ntfs(&out_dir) {
        let _ = std::fs::remove_dir_all(&work);
        bail!("The output drive is not formatted as NTFS. Windows image servicing needs an NTFS drive; choose another output location.");
    }
    let scratch = work.join("scratch");
    std::fs::create_dir_all(&scratch).with_context(|| format!("creating {}", scratch.display()))?;
    ctx.set_scratch(Some(scratch));
    let mut mounted: Option<PathBuf> = None;
    let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build(req, ctx, &work, &mut mounted))) {
        Ok(r) => r,
        Err(_) => Err(anyhow!("The ISO build stopped unexpectedly.")),
    };
    let failed = result.is_err();
    ctx.stage("Cleaning up", 98, 100);
    let was_cancelled = ctx.cancel.swap(false, Ordering::SeqCst);
    let mut mount_may_be_live = false;
    if let Some(dir) = mounted.take() {
        ctx.log(&format!("Discarding the mounted image at {}", dir.display()));
        if let Err(e) = dism::unmount(ctx, &dir, false) {
            ctx.log(&format!("Unmount /Discard: {e}"));
            mount_may_be_live = true;
        }
    }
    if failed {
        let cleaned = dism::cleanup_mountpoints(ctx);
        if mount_may_be_live && !cleaned {
            ctx.warn(&format!(
                "The image could not be unmounted. Restart Windows, then delete {} yourself.",
                work.display()
            ));
        } else {
            remove_tree(ctx, &work);
        }
        let mut tmp = req.output_iso.as_os_str().to_owned();
        tmp.push(".tmp");
        let _ = std::fs::remove_file(PathBuf::from(tmp));
    } else {
        remove_tree(ctx, &work);
    }
    ctx.cancel.store(was_cancelled, Ordering::SeqCst);
    let mut summary = result?;
    summary.elapsed_secs = started.elapsed().as_secs();
    summary.log_file = log_file;
    Ok(summary)
}

pub fn setup_boot_index(images: &[crate::mount::EditionInfo]) -> u32 {
    images
        .iter()
        .find(|e| e.name.to_ascii_lowercase().contains("setup"))
        .or(images.last())
        .map(|e| e.index)
        .unwrap_or(2)
}

pub fn should_compact_wim(req: &BuildRequest) -> bool {
    req.remove_apps_offline
        || !req.remove_components.is_empty()
        || !req.remove_deep.is_empty()
        || (req.reset_base && req.updates_dir.is_some())
}

fn compact_wim(ctx: &Ctx, wim: &Path, images: &[mount::EditionInfo], compact: &Path, fast_compress: bool) -> Result<()> {
    let before = std::fs::metadata(wim).map(|m| m.len()).unwrap_or(0);
    let _ = std::fs::remove_file(compact);
    for (n, img) in images.iter().enumerate() {
        ctx.check_cancel()?;
        let span = 8.0 / images.len() as f32;
        ctx.range(64.0 + span * n as f32, 64.0 + span * (n + 1) as f32);
        if images.len() > 1 {
            ctx.set_stage_text(&format!("Compacting Windows image ({} of {}: {})", n + 1, images.len(), img.name));
        }
        dism::export_image(ctx, wim, img.index, compact, fast_compress)?;
    }
    let after = std::fs::metadata(compact).map(|m| m.len()).unwrap_or(0);
    std::fs::remove_file(wim).context("replacing install.wim with the compacted copy")?;
    std::fs::rename(compact, wim).context("moving the compacted install.wim into place")?;
    ctx.log(&format!("install.wim compacted: {} MB -> {} MB", before / 1_048_576, after / 1_048_576));
    Ok(())
}

fn remove_components(ctx: &Ctx, mount_dir: &Path, ids: &[String], image: &str) -> Result<usize> {
    let listed = dism::list_capabilities(ctx, mount_dir).and_then(|c| Ok((c, dism::list_features(ctx, mount_dir)?)));
    let (capabilities, features) = match listed {
        Ok(v) => v,
        Err(e) if dism::is_cancelled(&e) => return Err(e),
        Err(e) => {
            ctx.warn(&format!("Windows components were not removed from {image}: listing them failed ({e})."));
            return Ok(0);
        }
    };
    ctx.log(&format!(
        "Removing {} Windows component(s); the image lists {} capabilities and {} features",
        ids.len(),
        capabilities.len(),
        features.len()
    ));
    let mut attempted = Vec::new();
    for id in ids {
        ctx.check_cancel()?;
        let Some(component) = components::find(id) else { continue };
        let targets = components::targets(component, &capabilities, &features);
        if targets.is_empty() {
            ctx.log(&format!("{}: not in {image}, nothing to remove", component.title));
            continue;
        }
        let mut failed = Vec::new();
        for t in &targets {
            ctx.check_cancel()?;
            let (name, result) = match t {
                components::Target::Capability(n) => (n, dism::remove_capability(ctx, mount_dir, n)),
                components::Target::Feature(n) => (n, dism::remove_feature(ctx, mount_dir, n)),
            };
            match result {
                Ok(()) => {}
                Err(e) if dism::is_cancelled(&e) => return Err(e),
                Err(e) => {
                    if still_present(ctx, mount_dir, t)? {
                        ctx.log(&format!("Could not remove {name}: {e}"));
                        failed.push(name.clone());
                    } else {
                        ctx.log(&format!("{name} is already gone (removed with another part)"));
                    }
                }
            }
        }
        if failed.is_empty() {
            attempted.push((component, targets));
        } else {
            ctx.warn(&format!("{} was not fully removed from {image} ({} failed).", component.title, failed.join(", ")));
        }
    }
    if attempted.is_empty() {
        return Ok(0);
    }
    let after = dism::list_capabilities(ctx, mount_dir).and_then(|c| Ok((c, dism::list_features(ctx, mount_dir)?)));
    let (caps_after, feats_after) = match after {
        Ok(v) => v,
        Err(e) if dism::is_cancelled(&e) => return Err(e),
        Err(e) => {
            ctx.warn(&format!("The removal of Windows components from {image} could not be checked: {e}."));
            return Ok(attempted.len());
        }
    };
    let mut removed = 0usize;
    for (component, targets) in attempted {
        let kept_targets: Vec<&components::Target> = targets
            .iter()
            .filter(|t| match t {
                components::Target::Capability(_) => components::is_present(t, &caps_after),
                components::Target::Feature(_) => components::is_present(t, &feats_after),
            })
            .collect();
        let kept: Vec<String> = kept_targets
            .iter()
            .map(|t| match t {
                components::Target::Capability(n) | components::Target::Feature(n) => n.clone(),
            })
            .collect();
        if kept.is_empty() {
            removed += 1;
            ctx.log(&format!("{}: removed", component.title));
        } else if kept_targets.iter().all(|t| components::is_only_turned_off(t, &feats_after)) {
            ctx.warn(&format!(
                "{} is turned off in {image}, but Windows kept its files ({}).",
                component.title,
                kept.join(", ")
            ));
        } else {
            ctx.warn(&format!(
                "Windows reported {} as removed from {image}, but it is still there ({}).",
                component.title,
                kept.join(", ")
            ));
        }
    }
    Ok(removed)
}

fn still_present(ctx: &Ctx, mount_dir: &Path, target: &components::Target) -> Result<bool> {
    let listed = match target {
        components::Target::Capability(_) => dism::list_capabilities(ctx, mount_dir),
        components::Target::Feature(_) => dism::list_features(ctx, mount_dir),
    };
    match listed {
        Ok(list) => Ok(components::is_present(target, &list)),
        Err(e) if dism::is_cancelled(&e) => Err(e),
        Err(_) => Ok(true),
    }
}

fn remove_tree(ctx: &Ctx, dir: &Path) {
    for attempt in 0..5 {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(e) if !dir.exists() => {
                let _ = e;
                return;
            }
            Err(e) => {
                ctx.log(&format!("Removing {} (attempt {}): {e}", dir.display(), attempt + 1));
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
    ctx.warn(&format!("The work folder {} could not be deleted; delete it yourself.", dir.display()));
}

pub fn needed_bytes(source_size: u64, updates_size: u64, esd: bool) -> u64 {
    let factor_x2 = if esd { 9 } else { 6 };
    source_size * factor_x2 / 2 + updates_size
}

fn check_space(work: &Path, source_size: u64, updates_size: u64, already_used: u64, esd: bool) -> Result<()> {
    let need = needed_bytes(source_size, updates_size, esd);
    if let Some(free) = free_bytes(work) {
        let usable = free + already_used;
        if usable < need {
            bail!(
                "Not enough free space on the output drive: {} GB free, about {} GB needed.",
                usable / (1 << 30),
                need.div_ceil(1 << 30)
            );
        }
    }
    Ok(())
}

pub fn drive_root(dir: &Path) -> Option<String> {
    let abs = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let text = abs.to_string_lossy().into_owned();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let mut chars = text.chars();
    let letter = chars.next()?;
    (letter.is_ascii_alphabetic() && chars.next() == Some(':')).then(|| format!("{letter}:\\"))
}

pub fn is_ntfs(dir: &Path) -> bool {
    let Some(root) = drive_root(dir) else { return true };
    let w: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    let mut fs = [0u16; 32];
    let ok = unsafe { GetVolumeInformationW(PCWSTR(w.as_ptr()), None, None, None, None, Some(&mut fs)).is_ok() };
    if !ok {
        return true;
    }
    let len = fs.iter().position(|&c| c == 0).unwrap_or(fs.len());
    String::from_utf16_lossy(&fs[..len]).eq_ignore_ascii_case("NTFS")
}

fn free_bytes(dir: &Path) -> Option<u64> {
    let w: Vec<u16> = dir.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    let mut avail = 0u64;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut avail), None, None).ok()? };
    Some(avail)
}

pub fn tree_size(dir: &Path) -> u64 {
    let mut total = 0;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                total += tree_size(&e.path());
            } else if let Ok(m) = e.metadata() {
                total += m.len();
            }
        }
    }
    total
}

fn files_with_ext(dir: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            files_with_ext(&p, exts, out);
        } else if p.extension().is_some_and(|x| exts.iter().any(|w| x.eq_ignore_ascii_case(w))) {
            out.push(p);
        }
    }
}

pub fn update_packages(dir: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    files_with_ext(dir, &["msu", "cab"], &mut all);
    all.sort_by_key(|p| {
        let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let ssu = n.contains("ssu") || n.contains("servicingstack");
        (!ssu, n)
    });
    all
}

fn copy_tree(ctx: &Ctx, src: &Path, dst: &Path, skip: &[&str]) -> Result<()> {
    let mut files: Vec<(PathBuf, PathBuf, u64)> = Vec::new();
    fn walk(dir: &Path, rel: &Path, skip: &[&str], out: &mut Vec<(PathBuf, PathBuf, u64)>) -> Result<()> {
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            let r = rel.join(e.file_name());
            if e.file_type()?.is_dir() {
                walk(&e.path(), &r, skip, out)?;
            } else {
                let key = r.to_string_lossy().to_lowercase().replace('/', "\\");
                if skip.iter().any(|s| *s == key) {
                    continue;
                }
                out.push((e.path(), r, e.metadata()?.len()));
            }
        }
        Ok(())
    }
    walk(src, Path::new(""), skip, &mut files)?;
    let total: u64 = files.iter().map(|f| f.2).sum::<u64>().max(1);
    let mut done = 0u64;
    for (from, rel, size) in files {
        ctx.check_cancel()?;
        let to = dst.join(&rel);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(&from, &to).with_context(|| format!("copying {}", from.display()))?;
        let mut perm = std::fs::metadata(&to)?.permissions();
        if perm.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = std::fs::set_permissions(&to, perm);
        }
        done += size;
        ctx.sub_progress(done as f32 * 100.0 / total as f32);
    }
    Ok(())
}

fn build_label(source_label_fallback: &str, build: u32) -> String {
    let label = format!("XOS_{build}");
    if label.len() <= 32 && build != 0 {
        label
    } else {
        source_label_fallback.chars().take(32).collect()
    }
}

fn build(req: &BuildRequest, ctx: &Ctx, work: &Path, mounted: &mut Option<PathBuf>) -> Result<BuildSummary> {
    let iso_dir = work.join("iso");
    let mount_dir = work.join("mount");

    ctx.stage("Reading the playbook", 2, 4);
    let loaded = appx::load_playbook(&req.playbook, work)?;
    let playbook_dir = match &req.playbook {
        PlaybookSource::Apbx(_) => Some(work.join("playbook")),
        PlaybookSource::Embedded => None,
    };
    for opt in &req.options {
        if !loaded.conf.all_option_names().contains(&opt.as_str()) {
            bail!("The playbook has no option '{}'.", opt);
        }
    }
    let drivers = match &req.drivers_dir {
        Some(d) => {
            let mut infs = Vec::new();
            files_with_ext(d, &["inf"], &mut infs);
            if infs.is_empty() {
                bail!("The driver folder {} holds no .inf files.", d.display());
            }
            ctx.log(&format!("{} driver packages found", infs.len()));
            Some(d.clone())
        }
        None => None,
    };
    let updates = match &req.updates_dir {
        Some(d) => {
            let list = update_packages(d);
            if list.is_empty() {
                bail!("The update folder {} holds no .msu or .cab files.", d.display());
            }
            ctx.log(&format!("{} update packages found", list.len()));
            list
        }
        None => Vec::new(),
    };

    ctx.stage("Opening the source", 4, 10);
    let source_size = if req.source_iso.is_dir() {
        tree_size(&req.source_iso)
    } else {
        std::fs::metadata(&req.source_iso)?.len()
    };
    let updates_size: u64 = updates.iter().filter_map(|u| std::fs::metadata(u).ok()).map(|m| m.len()).sum();
    check_space(work, source_size, updates_size, 0, false)?;
    let source = Source::open(ctx, &req.source_iso, OpenMode::Full(iso_dir.clone()))?;
    ctx.check_cancel()?;
    let image = source.image_file()?;
    let image_is_esd = image.extension().is_some_and(|e| e.eq_ignore_ascii_case("esd"));
    check_space(work, source_size, updates_size, tree_size(&iso_dir), image_is_esd)?;
    let info = mount::info_from_image(&image)?;
    ctx.log(&format!(
        "Windows build {}, {}, default language {}, {} editions",
        info.build,
        info.architecture,
        info.default_language,
        info.editions.len()
    ));
    if !loaded.conf.supported_builds.iter().any(|b| b.trim().parse::<u32>().ok() == Some(info.build)) {
        bail!(
            "Windows build {} is not supported by this playbook (supported: {}).",
            info.build,
            loaded.conf.supported_builds.join(", ")
        );
    }
    if let Some(i) = req.edition_index {
        if !info.editions.iter().any(|e| e.index == i) {
            bail!("The ISO has no edition with index {}.", i);
        }
    }
    for i in &req.keep_editions {
        if !info.editions.iter().any(|e| e.index == *i) {
            bail!("The ISO has no edition with index {}.", i);
        }
    }

    ctx.stage("Copying the ISO files", 10, 14);
    if !source.extracted {
        copy_tree(ctx, &source.root, &iso_dir, &["sources\\install.wim", "sources\\install.esd"])?;
    }
    std::fs::create_dir_all(iso_dir.join("sources"))?;
    for name in ["boot.wim", "install.wim", "install.esd"] {
        let p = iso_dir.join("sources").join(name);
        if let Ok(m) = std::fs::metadata(&p) {
            let mut perm = m.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = std::fs::set_permissions(&p, perm);
        }
    }

    ctx.stage("Exporting the Windows image", 14, 34);
    let is_esd = image.extension().is_some_and(|e| e.eq_ignore_ascii_case("esd"));
    let to_export: Vec<u32> = match req.edition_index {
        Some(i) => vec![i],
        None if !req.keep_editions.is_empty() => {
            info.editions.iter().map(|e| e.index).filter(|i| req.keep_editions.contains(i)).collect()
        }
        None => info.editions.iter().map(|e| e.index).collect(),
    };
    if to_export.len() < info.editions.len() && req.edition_index.is_none() {
        ctx.log(&format!("Keeping {} of {} editions", to_export.len(), info.editions.len()));
    }
    let final_wim = iso_dir.join("sources").join("install.wim");
    let reuse_extracted_wim = source.extracted && !is_esd && to_export.len() == info.editions.len() && final_wim.is_file();
    if reuse_extracted_wim {
        ctx.log("Using the extracted install.wim directly (all editions kept)");
        drop(source);
    } else {
        let new_wim = work.join("install-new.wim");
        for (n, idx) in to_export.iter().enumerate() {
            ctx.check_cancel()?;
            let span = 20.0 / to_export.len() as f32;
            ctx.range(14.0 + span * n as f32, 14.0 + span * (n + 1) as f32);
            if to_export.len() > 1 {
                let ed_name = info.editions.iter().find(|e| e.index == *idx).map(|e| e.name.as_str()).unwrap_or("");
                ctx.set_stage_text(&format!("Exporting Windows image ({} of {}: {ed_name})", n + 1, to_export.len()));
            }
            dism::export_image(ctx, &image, *idx, &new_wim, is_esd)?;
        }
        drop(source);
        let _ = std::fs::remove_file(iso_dir.join("sources").join("install.esd"));
        let _ = std::fs::remove_file(&final_wim);
        std::fs::rename(&new_wim, &final_wim).context("moving the exported install.wim into place")?;
    }

    let images = dism::wim_editions(&final_wim)?;
    let patterns = if req.remove_apps_offline {
        let p = appx::removal_patterns(&loaded, &req.options, info.build);
        ctx.log(&format!("{} app name patterns from the playbook", p.len()));
        p
    } else {
        Vec::new()
    };
    let exe = match req.payload_exe.clone() {
        Some(p) => p,
        None => std::env::current_exe().context("locating the running XOS")?,
    };
    let dl = work.join("dl");
    let setup = payload::find_toolkit_setup(ctx, req.toolkit_setup.as_deref(), playbook_dir.as_deref(), &dl);
    let mut removed_total = 0usize;
    let mut components_total = 0usize;
    let mut deep_total = 0usize;
    let mut features_total = 0usize;
    ctx.stage("Servicing the Windows image", 34, 64);
    let work_phases = [
        drivers.is_some(),
        !updates.is_empty(),
        req.remove_apps_offline,
        !req.remove_components.is_empty(),
        !req.remove_deep.is_empty(),
        req.reset_base && !updates.is_empty(),
        !req.add_features.is_empty(),
    ]
    .into_iter()
    .filter(|&on| on)
    .count()
    .max(1);
    for (n, img) in images.iter().enumerate() {
        ctx.check_cancel()?;
        let span = 30.0 / images.len() as f32;
        let lo = 34.0 + span * n as f32;
        let prefix = if images.len() > 1 {
            format!("({} of {}: {})", n + 1, images.len(), img.name)
        } else {
            img.name.clone()
        };
        let work_lo = lo + span * 0.15;
        let work_hi = lo + span * 0.80;
        let phase_span = (work_hi - work_lo) / work_phases as f32;
        let mut phase_idx = 0usize;
        let next_phase = |idx: &mut usize| -> (f32, f32) {
            let p_lo = work_lo + phase_span * (*idx as f32);
            let p_hi = (p_lo + phase_span).min(work_hi);
            *idx += 1;
            (p_lo, p_hi)
        };
        ctx.log(&format!("Image {}: {}", img.index, img.name));
        ctx.set_stage_text(&format!("Mounting {prefix}"));
        ctx.range(lo, work_lo);
        std::fs::create_dir_all(&mount_dir)?;
        *mounted = Some(mount_dir.clone());
        dism::mount_image(ctx, &final_wim, img.index, &mount_dir)?;
        if let Some(d) = &drivers {
            let (p_lo, p_hi) = next_phase(&mut phase_idx);
            ctx.set_stage_text(&format!("Adding drivers to {prefix}"));
            ctx.range(p_lo, p_hi);
            ctx.log("Adding drivers");
            dism::add_drivers(ctx, &mount_dir, d)?;
        }
        if !updates.is_empty() {
            let (p_lo, p_hi) = next_phase(&mut phase_idx);
            let u_span = (p_hi - p_lo) / updates.len() as f32;
            for (u_i, pkg) in updates.iter().enumerate() {
                ctx.check_cancel()?;
                ctx.set_stage_text(&format!("Adding updates to {prefix} ({} of {})", u_i + 1, updates.len()));
                ctx.range(p_lo + u_span * u_i as f32, p_lo + u_span * (u_i + 1) as f32);
                ctx.log(&format!("Adding update {}", pkg.display()));
                match dism::add_package(ctx, &mount_dir, pkg) {
                    Ok(()) => {}
                    Err(e) => match e.downcast_ref::<DismError>() {
                        Some(d) if d.code == dism::ERROR_NOT_APPLICABLE => {
                            ctx.warn(&format!(
                                "{} does not apply to {} and was skipped.",
                                pkg.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                                img.name
                            ));
                        }
                        Some(d) if dism::is_invalid_acl(d.code) => {
                            bail!(
                                "Windows on this PC could not read the update package {} (DISM error 0x80070228): its DISM is older than the package format. Install the latest Windows updates on this PC, then build again. Packages the image already contains, such as checkpoint updates for older builds, can be left out.",
                                pkg.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                            );
                        }
                        _ => return Err(e),
                    },
                }
            }
        }
        if req.remove_apps_offline {
            let (p_lo, p_hi) = next_phase(&mut phase_idx);
            ctx.set_stage_text(&format!("Listing apps in {prefix}"));
            ctx.range(p_lo, p_lo);
            let provisioned = dism::list_provisioned(ctx, &mount_dir)?;
            let victims = appx::select(&patterns, &provisioned);
            ctx.log(&format!("Removing {} of {} provisioned apps", victims.len(), provisioned.len()));
            let a_span = (p_hi - p_lo) / victims.len().max(1) as f32;
            for (v_i, v) in victims.iter().enumerate() {
                ctx.check_cancel()?;
                ctx.set_stage_text(&format!("Removing apps from {prefix} ({} of {})", v_i + 1, victims.len()));
                ctx.range(p_lo + a_span * v_i as f32, p_lo + a_span * (v_i + 1) as f32);
                match dism::remove_provisioned(ctx, &mount_dir, &v.package_name) {
                    Ok(()) => removed_total += 1,
                    Err(e) if dism::is_cancelled(&e) => return Err(e),
                    Err(e) => ctx.log(&format!("Could not remove {}: {e}", v.package_name)),
                }
            }
        }
        if !req.remove_components.is_empty() {
            let (p_lo, p_hi) = next_phase(&mut phase_idx);
            ctx.set_stage_text(&format!("Removing Windows components from {prefix}"));
            ctx.range(p_lo, p_hi);
            components_total += remove_components(ctx, &mount_dir, &req.remove_components, &img.name)?;
        }
        if !req.remove_deep.is_empty() {
            let (p_lo, p_hi) = next_phase(&mut phase_idx);
            ctx.set_stage_text(&format!("Deep removal in {prefix}"));
            ctx.range(p_lo, p_hi);
            ctx.log("Deep removal: servicing records are changed so Windows lets these parts go");
            match deep::run(ctx, &mount_dir, &req.remove_deep, &img.name) {
                Ok(o) => {
                    deep_total += o.removed.len();
                    if !o.incomplete.is_empty() {
                        ctx.warn(&format!(
                            "Deep removal was incomplete in {} for: {}. See the build log.",
                            img.name,
                            o.incomplete.iter().filter_map(|i| deep::find(i)).map(|c| c.title).collect::<Vec<_>>().join(", ")
                        ));
                    }
                }
                Err(e) if dism::is_cancelled(&e) => return Err(e),
                Err(e) => ctx.warn(&format!("Deep removal failed in {}: {e}. The ISO is built without it.", img.name)),
            }
        }
        if req.reset_base && updates.is_empty() {
            ctx.log("Component store cleanup skipped: no updates were added, and on a stock image it makes the image larger");
        } else if req.reset_base {
            let (p_lo, p_hi) = next_phase(&mut phase_idx);
            ctx.set_stage_text(&format!("Cleaning component store in {prefix}"));
            ctx.range(p_lo, p_hi);
            ctx.log("Cleaning up the component store (ResetBase)");
            match dism::reset_base(ctx, &mount_dir) {
                Ok(()) => ctx.log("Component store cleaned up"),
                Err(e) if dism::is_cancelled(&e) => return Err(e),
                Err(e) => ctx.warn(&format!("The component store of {} could not be cleaned up: {e}. The ISO is built without it.", img.name)),
            }
        }
        if !req.add_features.is_empty() {
            let (p_lo, p_hi) = next_phase(&mut phase_idx);
            ctx.set_stage_text(&format!("Turning on Windows features in {prefix}"));
            ctx.range(p_lo, p_hi);
            let sxs = iso_dir.join("sources").join("sxs");
            let sxs = sxs.is_dir().then_some(sxs);
            ctx.log("Turning on Windows features");
            features_total += features::enable(ctx, &mount_dir, &req.add_features, sxs.as_deref(), &img.name)?;
        }
        ctx.set_stage_text(&format!("Writing XOS payload to {prefix}"));
        ctx.range(work_hi, work_hi);
        if deep::removes_defender(&req.remove_deep) {
            ctx.log("Defender: removed by deep removal, so it is not disabled separately");
        } else if defender::wanted(&req.options) {
            ctx.log("Disabling Defender in the image (Tamper Protection blocks it at first boot)");
            match defender::disable_offline(ctx, &mount_dir) {
                Ok(n) => ctx.log(&format!("Defender: {n} services set to Disabled")),
                Err(e) => ctx.warn(&format!("Defender could not be disabled in {}: {e}. XOS will try again at first boot, where Tamper Protection may block it.", img.name)),
            }
        }
        let mut drivers_blocked = false;
        if req.block_driver_updates {
            ctx.log("Blocking driver downloads from Windows Update in the image");
            match wudrivers::block_offline(&mount_dir) {
                Ok(n) => {
                    drivers_blocked = true;
                    ctx.log(&format!("Windows Update drivers: {n} values written to the image's SOFTWARE hive"));
                }
                Err(e) => ctx.warn(&format!("Driver downloads from Windows Update could not be blocked in {}: {e}. Windows may install drivers before XOS blocks them at first sign-in.", img.name)),
            }
        }
        if let Err(e) = payload::write_runonce_fallback(&mount_dir) {
            ctx.warn(&format!("The fallback first-boot trigger could not be written to {}: {e}.", img.name));
        } else {
            ctx.log("Wrote RunOnce fallback trigger to the image's SOFTWARE hive");
        }
        let cfg = IsoSetupConfig {
            schema: config::SCHEMA,
            toolkit_version: xos_core::build_id::full_version(),
            playbook: if playbook_dir.is_some() { config::APBX_FILE.to_string() } else { "embedded".to_string() },
            playbook_version: loaded.conf.version.clone(),
            options: req.options.clone(),
            toolkit_setup: setup.is_some(),
            source_build: info.build,
            edition: img.name.clone(),
            built: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            lab_collect: req.lab_collect,
            local_account: req.local_account.is_some(),
            removed_components: req.remove_components.clone(),
            removed_deep: req.remove_deep.clone(),
            driver_updates_blocked: drivers_blocked,
        };
        let apbx = match &req.playbook {
            PlaybookSource::Apbx(p) => Some(p.as_path()),
            PlaybookSource::Embedded => None,
        };
        payload::write_payload(&PayloadInput {
            mount_dir: &mount_dir,
            toolkit_exe: &exe,
            config: &cfg,
            apbx,
            toolkit_setup: setup.as_deref(),
        })?;
        let post_unattend = UnattendParams {
            edition_id: String::new(),
            architecture: info.architecture.clone(),
            pick_edition_index: None,
            local_account: req.local_account.clone(),
            bypass_hardware: false,
            skip_oobe: req.skip_oobe.clone(),
            image_language: info.default_language.clone(),
            lab_auto_disk: false,
            computer_name: req.computer_name.clone(),
            time_zone: req.time_zone.clone(),
            owner: req.owner.clone(),
            organization: req.organization.clone(),
        };
        payload::write_panther_unattend(&mount_dir, &unattend::generate_post_install(&post_unattend))?;
        ctx.log("Wrote offline Panther unattend.xml to the image");
        ctx.log("Saving the image");
        ctx.set_stage_text(&format!("Saving {prefix}"));
        ctx.range(work_hi, lo + span);
        dism::unmount(ctx, &mount_dir, true)?;
        *mounted = None;
    }

    if should_compact_wim(req) {
        ctx.stage("Compacting the Windows image", 64, 72);
        compact_wim(ctx, &final_wim, &images, &work.join("install-compact.wim"), is_esd)?;
    } else {
        ctx.log("Skipping WIM compaction: no apps or components were removed");
    }

    if let Some(d) = &drivers {
        ctx.stage("Adding drivers to Windows Setup", 72, 78);
        let boot = iso_dir.join("sources").join("boot.wim");
        *mounted = Some(mount_dir.clone());
        let boot_index = setup_boot_index(&dism::wim_editions(&boot).unwrap_or_default());
        ctx.log(&format!("Windows Setup is image {boot_index} of boot.wim"));
        dism::mount_image(ctx, &boot, boot_index, &mount_dir)?;
        dism::add_drivers(ctx, &mount_dir, d)?;
        dism::unmount(ctx, &mount_dir, true)?;
        *mounted = None;
    }

    ctx.stage("Writing the answer file", 78, 79);
    let language = info.default_language.clone();
    {
        std::fs::create_dir_all(work.join("wimtmp"))?;
        let fixed_images = dism::wim_editions(&iso_dir.join("sources").join("install.wim")).unwrap_or_default();
        for img in &fixed_images {
            match wiminfo::ensure_edition_metadata(&iso_dir.join("sources").join("install.wim"), &work.join("wimtmp"), img.index, &info.languages, &info.default_language) {
                Ok(true) => {
                    ctx.log(&format!("Image {}: restored the edition, installation type and language metadata Windows Setup needs", img.index));
                    let wim = iso_dir.join("sources").join("install.wim");
                    let check = dism::wim_detail(&wim, img.index)
                        .map_err(|e| anyhow!("Image {}: the edition metadata could not be read back: {e:#}", img.index))?;
                    if check.edition_id.is_empty() || (!info.default_language.is_empty() && check.default_language.is_empty() && check.languages.is_empty()) {
                        bail!("Image {}: the edition or language metadata is still missing after it was written", img.index);
                    }
                }
                Ok(false) => {}
                Err(e) => ctx.warn(&format!("Image {}: could not check the edition metadata: {e:#}", img.index)),
            }
        }
    }
    let edition_id = if req.edition_index.is_some() {
        let wim = iso_dir.join("sources").join("install.wim");
        let id = dism::wim_detail(&wim, 1).map(|d| d.edition_id).unwrap_or_default();
        if unattend::generic_key(&id).is_some() {
            id
        } else {
            let name = dism::wim_editions(&wim).ok().and_then(|e| e.first().map(|e| e.name.clone())).unwrap_or_default();
            unattend::edition_id_from_name(&name).map(str::to_string).unwrap_or(id)
        }
    } else {
        String::new()
    };
    ctx.log(&format!("Edition id for the answer file: '{edition_id}'"));
    if req.edition_index.is_some() && unattend::generic_key(&edition_id).is_none() {
        ctx.warn(&format!("No generic product key for edition '{edition_id}'; Windows Setup may prompt for a product key or reject the answer file."));
    }
    ctx.log(&format!(
        "Answer file options: local_account={}, bypass_hardware={}, skip_oobe={}, computer_name={}, time_zone={}",
        match &req.local_account {
            Some(a) => format!("yes (user='{}')", a.user.trim()),
            None => "no".to_string(),
        },
        req.bypass_hardware,
        match &req.skip_oobe {
            Some(o) => format!("yes (kbd='{}', region='{}')", o.input_locale.trim(), o.user_locale.trim()),
            None => "no".to_string(),
        },
        req.computer_name.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("auto"),
        req.time_zone.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("auto"),
    ));
    let params = UnattendParams {
        edition_id,
        architecture: info.architecture.clone(),
        pick_edition_index: req.edition_index,
        local_account: req.local_account.clone(),
        bypass_hardware: req.bypass_hardware,
        skip_oobe: req.skip_oobe.clone(),
        image_language: language,
        lab_auto_disk: req.lab_auto_disk,
        computer_name: req.computer_name.clone(),
        time_zone: req.time_zone.clone(),
        owner: req.owner.clone(),
        organization: req.organization.clone(),
    };
    std::fs::write(iso_dir.join("autounattend.xml"), unattend::generate(&params))?;
    ctx.check_cancel()?;

    ctx.stage("Writing the ISO", 79, 98);
    let label = build_label("XOS_WINDOWS", info.build);
    let c2 = ctx.clone();
    isowrite::write_iso(&iso_dir, &req.output_iso, &label, &move |done, total| {
        c2.sub_progress(done as f32 * 100.0 / total.max(1) as f32);
    }, &ctx.cancel)?;
    ctx.check_cancel()?;

    let size = std::fs::metadata(&req.output_iso).map(|m| m.len()).map_err(|e| anyhow!("The output ISO was not written: {e}"))?;
    let edition = match req.edition_index {
        Some(i) => info.editions.iter().find(|e| e.index == i).map(|e| e.name.clone()).unwrap_or_default(),
        None => "All editions".to_string(),
    };
    ctx.log(&format!("Done: {} ({} bytes)", req.output_iso.display(), size));
    Ok(BuildSummary {
        output_iso: req.output_iso.clone(),
        size_bytes: size,
        elapsed_secs: 0,
        edition,
        source_build: info.build,
        removed_apps: removed_total,
        removed_components: components_total,
        removed_deep: deep_total,
        added_features: features_total,
        warnings: ctx.snapshot().warnings,
        log_file: PathBuf::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_image_of_boot_wim() {
        let e = |index: u32, name: &str| crate::mount::EditionInfo { index, name: name.into() };
        assert_eq!(setup_boot_index(&[e(1, "Microsoft Windows PE (amd64)"), e(2, "Microsoft Windows Setup (amd64)")]), 2);
        assert_eq!(setup_boot_index(&[e(1, "Microsoft Windows Setup (amd64)")]), 1);
        assert_eq!(setup_boot_index(&[e(1, "PE"), e(2, "Other")]), 2);
        assert_eq!(setup_boot_index(&[]), 2);
    }

    #[test]
    fn space_estimate_depends_on_source_kind() {
        assert_eq!(needed_bytes(1000, 50, false), 3050);
        assert_eq!(needed_bytes(1000, 50, true), 4550);
    }

    #[test]
    fn drive_root_parses_paths() {
        assert_eq!(drive_root(Path::new(r"C:\nonexistent-xos-dir")).as_deref(), Some("C:\\"));
        assert_eq!(drive_root(Path::new(r"\\?\C:\nonexistent-xos-dir")).as_deref(), Some("C:\\"));
        assert_eq!(drive_root(&std::env::temp_dir()).map(|r| r.len()), Some(3));
    }

    #[test]
    fn label_fits() {
        assert_eq!(build_label("X", 26200), "XOS_26200");
        assert_eq!(build_label("ABC", 0), "ABC");
    }

    #[test]
    fn compact_wim_gate_follows_removals() {
        let mut r = BuildRequest::new("a.iso", "b.iso");
        assert!(!should_compact_wim(&r));
        r.remove_apps_offline = true;
        assert!(should_compact_wim(&r));
        r.remove_apps_offline = false;
        r.remove_components.push("speech".into());
        assert!(should_compact_wim(&r));
        r.remove_components.clear();
        r.remove_deep.push("edge".into());
        assert!(should_compact_wim(&r));
        r.remove_deep.clear();
        r.reset_base = true;
        assert!(!should_compact_wim(&r));
        r.updates_dir = Some(PathBuf::from("C:\\upd"));
        assert!(should_compact_wim(&r));
    }

    #[test]
    fn ctx_progress_and_log() {
        let c = Ctx::detached();
        c.stage("a", 10, 30);
        c.set_stage_text("a1");
        c.sub_progress(50.0);
        assert_eq!(c.snapshot().stage, "a1");
        assert_eq!(c.snapshot().percent, 20);
        c.log("one");
        c.log("two");
        let (lines, total) = c.log_since(1);
        assert_eq!(total, 3);
        assert_eq!(lines, vec!["one", "two"]);
        c.warn("w");
        c.warn("w");
        assert_eq!(c.snapshot().warnings.len(), 1);
    }

    #[test]
    fn updates_sorted_ssu_first() {
        let dir = std::env::temp_dir().join(format!("xos-isobuild-upd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["windows11-kb2.msu", "ssu-kb1.msu", "a.txt", "windows11-kb1.cab"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        let names: Vec<String> =
            update_packages(&dir).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["ssu-kb1.msu", "windows11-kb1.cab", "windows11-kb2.msu"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
