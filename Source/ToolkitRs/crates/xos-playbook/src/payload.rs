use crate::conf::{parse_conf, PlaybookConf};
use crate::model::Action;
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
}

pub fn embedded_files() -> &'static [(&'static str, &'static [u8])] {
    EMBEDDED_FILES
}

pub fn embedded_file(rel: &str) -> Option<&'static [u8]> {
    EMBEDDED_FILES.iter().find(|(n, _)| *n == rel).map(|(_, b)| *b)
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

pub fn load(dir: &Path) -> Result<LoadedPlaybook> {
    let conf_path = dir.join("playbook.conf");
    let conf_bytes = fs::read(&conf_path).with_context(|| format!("reading {}", conf_path.display()))?;
    let conf = parse_conf(&conf_bytes)?;
    let config_dir = dir.join("Configuration");
    let entry = ["custom.yml", "main.yml"]
        .into_iter()
        .find(|n| config_dir.join(n).is_file())
        .ok_or_else(|| anyhow!("{} has neither custom.yml nor main.yml", config_dir.display()))?;
    let yaml_path = config_dir.join(entry);
    let bytes = fs::read(&yaml_path).with_context(|| format!("reading {}", yaml_path.display()))?;
    let parsed = parse_bytes(&format!("Configuration\\{}", entry), &bytes)?;
    Ok(LoadedPlaybook {
        conf,
        actions: parsed.actions,
        warnings: parsed.warnings,
        entry: format!("Configuration\\{}", entry),
    })
}
