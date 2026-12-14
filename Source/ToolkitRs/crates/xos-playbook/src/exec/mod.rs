pub mod appx;
pub mod deferred;
pub mod file;
pub mod process;
pub mod registry;
pub mod service;
pub mod taskkill;
pub mod wildcard;

use crate::identity::UserInfo;
use crate::log::SessionLog;
use crate::model::{Action, ActionKind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct Failure {
    pub detail: Option<String>,
    pub summary: String,
    pub denied: bool,
    pub cancelled: bool,
}

pub const ERROR_ACCESS_DENIED: i32 = 5;

pub fn is_access_denied(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(ERROR_ACCESS_DENIED)
}

impl Failure {
    pub fn new(summary: impl Into<String>) -> Failure {
        Failure {
            detail: None,
            summary: summary.into(),
            denied: false,
            cancelled: false,
        }
    }

    pub fn with_detail(summary: impl Into<String>, detail: impl Into<String>) -> Failure {
        Failure {
            detail: Some(detail.into()),
            summary: summary.into(),
            denied: false,
            cancelled: false,
        }
    }

    pub fn access_denied(summary: impl Into<String>, detail: impl Into<String>) -> Failure {
        Failure {
            detail: Some(detail.into()),
            summary: summary.into(),
            denied: true,
            cancelled: false,
        }
    }

    pub fn cancelled() -> Failure {
        Failure {
            detail: None,
            summary: "Run cancelled by the user.".to_string(),
            denied: false,
            cancelled: true,
        }
    }

    pub fn warning_text(&self) -> String {
        self.detail.clone().unwrap_or_else(|| self.summary.clone())
    }
}

#[derive(Default)]
pub struct FailureSet {
    first_error: Option<Failure>,
    first_denied: Option<Failure>,
}

impl FailureSet {
    pub fn push(&mut self, ctx: &ExecCtx, f: Failure) {
        let slot = if f.denied { &mut self.first_denied } else { &mut self.first_error };
        if slot.is_none() {
            *slot = Some(f);
        } else {
            ctx.log.warning_entry(&f.warning_text(), "");
        }
    }

    pub fn finish(self, ctx: &ExecCtx) -> ActionResult {
        match (self.first_error, self.first_denied) {
            (Some(e), Some(d)) => {
                ctx.log.warning_entry(&d.warning_text(), "");
                Err(e)
            }
            (Some(e), None) => Err(e),
            (None, Some(d)) => Err(d),
            (None, None) => Ok(()),
        }
    }
}

pub type ActionResult = Result<(), Failure>;

pub struct ExecCtx {
    pub run_dir: PathBuf,
    pub exe_dir: PathBuf,
    pub user: UserInfo,
    pub log: Arc<SessionLog>,
    pub defer_refused: bool,
    pub line: AtomicUsize,
}

pub fn execute(ctx: &ExecCtx, action: &Action) -> ActionResult {
    ctx.line.store(action.line, Ordering::Relaxed);
    match &action.kind {
        ActionKind::RegistryValue { .. } | ActionKind::RegistryKey { .. } => registry::run(ctx, &action.kind),
        ActionKind::Service { .. } => service::run(ctx, &action.kind),
        ActionKind::File { path } => file::run(ctx, path),
        ActionKind::Appx { .. } => appx::run(ctx, &action.kind),
        ActionKind::TaskKill { name, path_contains } => taskkill::run(ctx, name, path_contains.as_deref()),
        ActionKind::Cmd { .. } | ActionKind::PowerShell { .. } | ActionKind::Run { .. } => {
            process::run(ctx, &action.kind)
        }
        ActionKind::WriteStatus { status } => {
            ctx.log.status(status);
            Ok(())
        }
        ActionKind::Task { path } => Err(Failure::new(format!("unresolved !task include '{}'", path))),
    }
}
