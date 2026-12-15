use crate::conf::{parse_conf, PlaybookConf};
use crate::model::{Action, ActionKind, Gates};
use crate::yaml::parse_bytes;
use anyhow::{anyhow, bail, Context, Result};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

include!(concat!(env!("OUT_DIR"), "/embedded.rs"));

pub const APBX_PASSWORD: &[u8] = b"malte";
const SEVEN_ZIP_MAGIC: [u8; 6] = [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C];

#[derive(Debug, Clone)]
pub enum PayloadSource {
    Embedded,
    Folder(PathBuf),
    Apbx(PathBuf),
}

#[derive(Debug, Clone)]
pub struct LoadedPlaybook {
    pub conf: PlaybookConf,
    pub actions: Vec<Action>,
    pub warnings: Vec<String>,
    pub entry: String,
    pub appx_removal_tsv: Option<String>,
}

pub fn embedded_files() -> &'static [(&'static str, &'static [u8])] {
    EMBEDDED_FILES
}

pub fn embedded_file(rel: &str) -> Option<&'static [u8]> {
    EMBEDDED_FILES
        .iter()
        .find(|(n, _)| *n == rel)
        .or_else(|| EMBEDDED_FILES.iter().find(|(n, _)| n.eq_ignore_ascii_case(rel)))
        .map(|(_, b)| *b)
}

pub fn embedded_conf() -> Result<PlaybookConf> {
    let bytes = embedded_file("playbook.conf").ok_or_else(|| anyhow!("the embedded playbook has no playbook.conf"))?;
    parse_conf(bytes)
}

fn safe_join(dir: &Path, rel: &str) -> Result<PathBuf> {
    let mut out = dir.to_path_buf();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(c) => out.push(c),
            Component::CurDir => {}
            _ => bail!("unsafe path in playbook payload: '{}'", rel),
        }
    }
    if out == dir {
        bail!("empty path in playbook payload: '{}'", rel);
    }
    Ok(out)
}

fn write_file(dir: &Path, rel: &str, bytes: &[u8]) -> Result<()> {
    let target = safe_join(dir, rel)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    fs::write(&target, bytes).with_context(|| format!("writing {}", target.display()))
}

fn copy_tree(src: &Path, base: &Path, dir: &Path) -> Result<()> {
    for entry in fs::read_dir(src).with_context(|| format!("reading {}", src.display()))? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            copy_tree(&path, base, dir)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(base)?
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            write_file(dir, &rel, &fs::read(&path)?)?;
        }
    }
    Ok(())
}

fn extract_apbx(archive: &Path, dir: &Path) -> Result<()> {
    let mut file = fs::File::open(archive).with_context(|| format!("opening {}", archive.display()))?;
    let mut magic = [0u8; 6];
    let read = file.read(&mut magic)?;
    if read == 6 && magic == SEVEN_ZIP_MAGIC {
        bail!(
            "{} is a 7z archive; XOS only supports ZIP based .apbx files (password protected ZipCrypto or AES)",
            archive.display()
        );
    }
    let file = fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| anyhow!("{} is not a readable ZIP archive: {}", archive.display(), e))?;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index_decrypt(i, APBX_PASSWORD)
            .map_err(|e| anyhow!("entry {} of {} cannot be opened: {}", i, archive.display(), e))?;
        let rel = entry
            .enclosed_name()
            .ok_or_else(|| anyhow!("unsafe entry name in {} (entry {})", archive.display(), i))?;
        let rel = rel.to_string_lossy().replace('\\', "/");
        if entry.is_dir() {
            fs::create_dir_all(safe_join(dir, rel.trim_end_matches('/'))?)?;
            continue;
        }
        let target = safe_join(dir, &rel)?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = fs::File::create(&target).with_context(|| format!("creating {}", target.display()))?;
        std::io::copy(&mut entry, &mut out)
            .map_err(|e| anyhow!("extracting '{}' from {}: {}", rel, archive.display(), e))?;
        out.flush()?;
    }
    Ok(())
}

pub fn extract_to(source: &PayloadSource, dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    match source {
        PayloadSource::Embedded => {
            for (rel, bytes) in EMBEDDED_FILES {
                write_file(dir, rel, bytes)?;
            }
            Ok(())
        }
        PayloadSource::Folder(src) => {
            if !src.join("playbook.conf").is_file() {
                bail!("{} has no playbook.conf", src.display());
            }
            copy_tree(src, src, dir)
        }
        PayloadSource::Apbx(path) => extract_apbx(path, dir),
    }
}

const MAX_TASK_DEPTH: usize = 16;

fn normalize_config_rel(raw: &str) -> Result<String> {
    let trimmed = raw.trim().replace('\\', "/");
    let mut parts = Vec::new();
    for comp in Path::new(&trimmed).components() {
        match comp {
            Component::Normal(c) => parts.push(c.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => bail!("unsafe !task path in playbook: '{}'", raw),
        }
    }
    if parts.is_empty() {
        bail!("empty !task path in playbook: '{}'", raw);
    }
    Ok(parts.join("/"))
}

fn expand_config_file<F>(
    rel: &str,
    read_file: &F,
    stack: &mut Vec<String>,
    out_actions: &mut Vec<Action>,
    out_warnings: &mut Vec<String>,
) -> Result<()>
where
    F: Fn(&str) -> Result<Vec<u8>>,
{
    let norm = normalize_config_rel(rel)?;
    if stack.len() >= MAX_TASK_DEPTH {
        bail!("!task include depth exceeded ({}) at '{}'", MAX_TASK_DEPTH, norm);
    }
    if stack.iter().any(|s| s.eq_ignore_ascii_case(&norm)) {
        bail!("cyclic !task include: {} -> {}", stack.join(" -> "), norm);
    }
    let display = format!("Configuration\\{}", norm.replace('/', "\\"));
    let bytes = read_file(&norm).with_context(|| format!("reading {}", display))?;
    let parsed = parse_bytes(&display, &bytes)?;
    out_warnings.extend(parsed.warnings);
    stack.push(norm);
    for action in parsed.actions {
        if let ActionKind::Task { path } = action.kind {
            let mut inherited: Vec<Gates> = action.parent_gates;
            if !action.gates.is_empty() {
                inherited.push(action.gates);
            }
            let mut nested = Vec::new();
            expand_config_file(&path, read_file, stack, &mut nested, out_warnings)
                .with_context(|| format!("included from {}:{}", display, action.line))?;
            if !inherited.is_empty() {
                for child in &mut nested {
                    let mut combined = inherited.clone();
                    combined.extend(std::mem::take(&mut child.parent_gates));
                    child.parent_gates = combined;
                }
            }
            out_actions.extend(nested);
        } else {
            out_actions.push(action);
        }
    }
    stack.pop();
    Ok(())
}

pub fn load_embedded() -> Result<LoadedPlaybook> {
    let conf = embedded_conf()?;
    let entry = ["custom.yml", "main.yml"]
        .into_iter()
        .find(|n| embedded_file(&format!("Configuration/{}", n)).is_some())
        .ok_or_else(|| anyhow!("the embedded playbook has no custom.yml or main.yml"))?;
    let mut actions = Vec::new();
    let mut warnings = Vec::new();
    let mut stack = Vec::new();
    expand_config_file(
        entry,
        &|rel| {
            let key = format!("Configuration/{}", rel);
            embedded_file(&key)
                .map(|b| b.to_vec())
                .ok_or_else(|| anyhow!("embedded playbook is missing {}", key))
        },
        &mut stack,
        &mut actions,
        &mut warnings,
    )?;
    let appx_removal_tsv = embedded_file("Executables/XOS-AppxRemoval.tsv")
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(|s| s.to_string());
    Ok(LoadedPlaybook {
        conf,
        actions,
        warnings,
        entry: format!("Configuration\\{}", entry),
        appx_removal_tsv,
    })
}

pub fn load(dir: &Path) -> Result<LoadedPlaybook> {
    let conf_path = dir.join("playbook.conf");
    let conf_bytes = fs::read(&conf_path).with_context(|| format!("reading {}", conf_path.display()))?;
    let conf = parse_conf(&conf_bytes)?;
    let config_dir = dir.join("Configuration");
    let entry = ["custom.yml", "main.yml"]
        .into_iter()
        .find(|n| config_dir.join(n).is_file())
        .ok_or_else(|| anyhow!("{} has neither custom.yml nor main.yml", config_dir.display()))?;
    let mut actions = Vec::new();
    let mut warnings = Vec::new();
    let mut stack = Vec::new();
    expand_config_file(
        entry,
        &|rel| {
            let path = safe_join(&config_dir, rel)?;
            fs::read(&path).with_context(|| format!("reading {}", path.display()))
        },
        &mut stack,
        &mut actions,
        &mut warnings,
    )?;
    let appx_path = dir.join("Executables").join("XOS-AppxRemoval.tsv");
    let appx_removal_tsv = fs::read_to_string(&appx_path).ok();
    Ok(LoadedPlaybook {
        conf,
        actions,
        warnings,
        entry: format!("Configuration\\{}", entry),
        appx_removal_tsv,
    })
}
