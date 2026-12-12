use super::wildcard;
use super::{ActionResult, ExecCtx, Failure};
use crate::log::{clock, Stream};
use crate::model::{ActionKind, AppxKind, AppxOp};
use chrono::Utc;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const CACHE_FOLDERS: &[&str] = &["LocalCache", "TempState", r"AC\INetCache"];

pub fn matching_package_dirs(packages_dir: &Path, pattern: &str) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(packages_dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter(|e| wildcard::matches(pattern, &e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

fn clear_children(dir: &Path) -> (usize, usize) {
    let mut ok = 0;
    let mut failed = 0;
    let Ok(rd) = fs::read_dir(dir) else {
        return (0, 0);
    };
    for e in rd.flatten() {
        let p = e.path();
        let r = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
        match r {
            Ok(()) => ok += 1,
            Err(_) => failed += 1,
        }
    }
    (ok, failed)
}

pub fn packages_dir(profile: &str) -> Option<PathBuf> {
    if profile.trim().is_empty() {
        None
    } else {
        Some(PathBuf::from(profile).join(r"AppData\Local\Packages"))
    }
}

fn clear_cache(ctx: &ExecCtx, name: &str) -> ActionResult {
    ctx.log.info(&format!("Removing APPX family '{}'...", name));
    let Some(packages) = packages_dir(&ctx.user.profile) else {
        return Err(Failure::new(format!(
            "AppxAction cannot clear the cache of '{}': the signed-in user's profile folder is unknown.",
            name
        )));
    };
    let dirs = matching_package_dirs(&packages, name);
    for d in &dirs {
        for sub in CACHE_FOLDERS {
            let target = d.join(sub);
            if target.is_dir() {
                let (ok, failed) = clear_children(&target);
                ctx.log
                    .info(&format!("Cleared {} entries ({} locked) in '{}'.", ok, failed, target.display()));
            }
        }
    }
    ctx.log.raw(&format!("[Process | {}] Complete!\n", clock(Utc::now())));
    Ok(())
}

pub fn removal_script(kind: AppxKind, name: &str) -> String {
    let property = match kind {
        AppxKind::Family => "PackageFamilyName",
        AppxKind::Package => "PackageFullName",
        AppxKind::App => "Name",
    };
    let quoted = name.replace('\'', "''");
    format!(
        "Get-AppxPackage -AllUsers | Where-Object {{ $_.{} -like '{}' }} | Remove-AppxPackage -AllUsers",
        property, quoted
    )
}

fn remove(ctx: &ExecCtx, kind: AppxKind, name: &str) -> ActionResult {
    let label = match kind {
        AppxKind::Family => "family",
        AppxKind::Package => "package",
        AppxKind::App => "app",
    };
    ctx.log.info(&format!("Removing APPX {} '{}'...", label, name));
    let ps = format!(
        "{}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
        std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string())
    );
    let out = Command::new(ps)
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &removal_script(kind, name)])
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|e| Failure::with_detail(format!("AppxAction failed to remove '{}'.", name), format!("[Win32Exception] {}", e)))?;
    for line in String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.trim().is_empty()) {
        ctx.log.process(Stream::Out, line);
    }
    for line in String::from_utf8_lossy(&out.stderr).lines().filter(|l| !l.trim().is_empty()) {
        ctx.log.process(Stream::Err, line);
    }
    if out.status.success() {
        Ok(())
    } else {
        Err(Failure::new(format!("AppxAction failed to remove '{}'.", name)))
    }
}

pub fn run(ctx: &ExecCtx, kind: &ActionKind) -> ActionResult {
    let ActionKind::Appx {
        operation,
        name,
        kind,
        ..
    } = kind
    else {
        return Err(Failure::new("not an appx action"));
    };
    match operation {
        AppxOp::ClearCache => clear_cache(ctx, name),
        AppxOp::Remove => remove(ctx, *kind, name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_profile_has_no_packages_dir() {
        assert!(packages_dir("").is_none());
        assert!(packages_dir("  ").is_none());
        assert_eq!(
            packages_dir(r"C:\Users\x").unwrap(),
            PathBuf::from(r"C:\Users\x\AppData\Local\Packages")
        );
    }

    #[test]
    fn removal_script_filters_by_kind() {
        assert_eq!(
            removal_script(AppxKind::Family, "*Foo*"),
            "Get-AppxPackage -AllUsers | Where-Object { $_.PackageFamilyName -like '*Foo*' } | Remove-AppxPackage -AllUsers"
        );
        assert!(removal_script(AppxKind::App, "It's").contains("'It''s'"));
    }
}
