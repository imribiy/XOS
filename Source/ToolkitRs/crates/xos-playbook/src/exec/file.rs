use super::wildcard;
use super::{ActionResult, ExecCtx, Failure};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn expand(path: &str) -> String {
    xos_sys::expand_environment_variables(path)
}

pub fn split_wildcard(path: &str) -> Option<(PathBuf, String)> {
    let p = Path::new(path);
    let last = p.file_name()?.to_string_lossy().to_string();
    if !wildcard::has_wildcard(&last) {
        return None;
    }
    Some((p.parent()?.to_path_buf(), last))
}

fn clear_readonly(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        let mut perm = meta.permissions();
        if perm.readonly() {
            perm.set_readonly(false);
            let _ = fs::set_permissions(path, perm);
        }
    }
}

fn delete_once(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        fs::remove_dir_all(path)
    } else {
        clear_readonly(path);
        fs::remove_file(path).or_else(|_| fs::remove_dir(path))
    }
}

fn hidden(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn take_ownership(path: &Path) {
    let p = path.display().to_string();
    hidden("takeown.exe", &["/F", &p, "/R", "/D", "Y"]);
    hidden("icacls.exe", &[&p, "/grant", "*S-1-5-32-544:(F)", "/T", "/C", "/Q"]);
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

pub fn delete_error(first: std::io::Result<()>, shown: &str) -> (bool, String) {
    match first {
        Err(e) if super::is_access_denied(&e) => (
            true,
            "[UnauthorizedAccessException] Attempted to perform an unauthorized operation.".to_string(),
        ),
        Err(e) => (false, format!("[IOException] {}", e)),
        Ok(()) => (false, format!("[IOException] '{}' still exists after the delete", shown)),
    }
}

fn remove_one(ctx: &ExecCtx, path: &Path) -> Result<(), (bool, String)> {
    let shown = path.display().to_string();
    ctx.log.info(&format!("Removing file or directory '{}'...", shown));
    if !exists(path) {
        ctx.log.info(&format!("File or directory '{}' not found.", shown));
        return Ok(());
    }
    let first = delete_once(path);
    if first.is_ok() && !exists(path) {
        return Ok(());
    }
    take_ownership(path);
    let _ = delete_once(path);
    if !exists(path) {
        return Ok(());
    }
    if path.is_dir() {
        ctx.log.info("Directory still exists.. trying second method.");
        let cmd = format!("rmdir /Q /S \"{}\"", shown);
        ctx.log.info(&format!("Running cmd command '{}'...", cmd));
        hidden("cmd.exe", &["/c", &cmd]);
        if !exists(path) {
            return Ok(());
        }
    }
    Err(delete_error(first, &shown))
}

pub fn run(ctx: &ExecCtx, path: &str) -> ActionResult {
    let expanded = expand(path);
    let targets: Vec<PathBuf> = match split_wildcard(&expanded) {
        Some((dir, pattern)) => match fs::read_dir(&dir) {
            Ok(rd) => rd
                .flatten()
                .filter(|e| wildcard::matches(&pattern, &e.file_name().to_string_lossy()))
                .map(|e| e.path())
                .collect(),
            Err(_) => Vec::new(),
        },
        None => vec![PathBuf::from(&expanded)],
    };
    if targets.is_empty() {
        ctx.log.info(&format!("File or directory '{}' not found.", expanded));
        return Ok(());
    }
    let mut failures = super::FailureSet::default();
    for t in targets {
        if let Err((denied, m)) = remove_one(ctx, &t) {
            let summary = format!("FileAction failed to remove '{}'.", t.display());
            failures.push(
                ctx,
                if denied {
                    Failure::access_denied(summary, m)
                } else {
                    Failure::with_detail(summary, m)
                },
            );
        }
    }
    failures.finish(ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_split_only_in_last_segment() {
        let (d, p) = split_wildcard(r"C:\a\b\Edge*").unwrap();
        assert_eq!(d, PathBuf::from(r"C:\a\b"));
        assert_eq!(p, "Edge*");
        assert!(split_wildcard(r"C:\a*\b").is_none());
        assert!(split_wildcard(r"C:\a\b.lnk").is_none());
    }

    #[test]
    fn delete_errors_flag_access_denied() {
        let (denied, text) = delete_error(Err(std::io::Error::from_raw_os_error(5)), "x");
        assert!(denied && text.starts_with("[UnauthorizedAccessException]"));
        let (denied, text) = delete_error(Ok(()), "C:\\x");
        assert!(!denied && text.contains("still exists"));
    }
}
