use anyhow::{Context, Result};
use chrono::{DateTime, Local, Timelike, Utc};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const AME_LOG_ROOT: &str = r"C:\ProgramData\AME\Logs";

#[derive(Debug, Clone, Default)]
pub struct LogHeader {
    pub engine: String,
    pub windows_version: String,
    pub system_language: String,
    pub user_language: String,
    pub architecture: String,
    pub system_memory: String,
    pub system_threads: usize,
    pub free_space: String,
    pub playbook: String,
    pub version: String,
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

struct Inner {
    output: File,
    yml: File,
    yml_line: usize,
}

pub struct SessionLog {
    dir: PathBuf,
    inner: Mutex<Inner>,
}

pub fn folder_name(local: DateTime<Local>, playbook_name: &str) -> String {
    let hour = local.hour();
    let (h12, suffix) = match hour {
        0 => (12, "AM"),
        1..=11 => (hour, "AM"),
        12 => (12, "PM"),
        _ => (hour - 12, "PM"),
    };
    format!(
        "[{} ({}.{:02} {})] {}",
        local.format("%Y-%m-%d"),
        h12,
        local.minute(),
        suffix,
        playbook_name
    )
}

pub fn clock(now: DateTime<Utc>) -> String {
    now.format("%H:%M:%S").to_string()
}

pub fn prefixed_lines(prefix: &str, message: &str) -> String {
    let mut out = String::new();
    let normalized = message.replace("\r\n", "\n").replace('\r', "\n");
    for line in normalized.split('\n') {
        out.push_str(prefix);
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    out
}

pub fn info_text(time: &str, message: &str) -> String {
    prefixed_lines(&format!("[Info | {}]", time), message)
}

pub fn warning_text(time: &str, entry_line: Option<usize>, message: &str) -> String {
    match entry_line {
        Some(n) => prefixed_lines(&format!("[Warning | Log.yml:{} | {}]", n, time), message),
        None => prefixed_lines(&format!("[Warning | {}]", time), message),
    }
}

pub fn error_text(time: &str, entry_line: usize, message: &str) -> String {
    prefixed_lines(&format!("[Error | Log.yml:{} | {}]", entry_line, time), message)
}

pub fn process_text(stream: Stream, time: &str, line: &str) -> String {
    let kind = match stream {
        Stream::Out => "Out",
        Stream::Err => "Err",
    };
    format!("[Process | {} | {}] {}\n", kind, time, line)
}

pub fn status_banner(text: &str) -> String {
    let bar = "-".repeat(50);
    format!("{}\n[Status] {}\n{}\n\n", bar, text, bar)
}

fn yaml_scalar(text: &str) -> String {
    if text.contains('\n') {
        let mut out = String::from("|-\n");
        for line in text.replace("\r\n", "\n").split('\n') {
            out.push_str("  ");
            out.push_str(line);
            out.push('\n');
        }
        out.pop();
        out
    } else {
        format!("'{}'", text.replace('\'', "''"))
    }
}

pub fn yaml_entry(message: &str, kind: &str, time: &str, trace: &str) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!("Message: {}\n", yaml_scalar(message)));
    out.push_str(&format!("Type: {}\n", kind));
    out.push_str(&format!("Time: {}\n", time));
    if !trace.is_empty() {
        out.push_str("Trace: |-\n");
        for line in trace.split('\n') {
            out.push_str("  ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

pub fn yaml_header(now: DateTime<Utc>, h: &LogHeader) -> String {
    let mut out = String::new();
    out.push_str(&format!("CreationTime: {}\n", now.format("%Y/%m/%d %H:%M:%S")));
    out.push_str(&format!("ClientVersion: {}\n", h.engine));
    out.push_str(&format!("WindowsVersion: {}\n", h.windows_version));
    out.push_str(&format!("SystemLanguage: {}\n", h.system_language));
    out.push_str(&format!("UserLanguage: {}\n", h.user_language));
    out.push_str(&format!("Architecture: {}\n", h.architecture));
    out.push_str(&format!("SystemMemory: {}\n", h.system_memory));
    out.push_str(&format!("SystemThreads: {}\n", h.system_threads));
    out.push_str(&format!("FreeSpace: {}\n", h.free_space));
    out.push_str(&format!("Playbook: {}\n", h.playbook));
    out.push_str(&format!("Version: {}\n", h.version));
    out.push_str("Options:\n");
    for o in &h.options {
        out.push_str(&format!("- {}\n", o));
    }
    out
}

pub fn continue_line(existing: &str) -> usize {
    let mut counting = false;
    let mut lines = 1usize;
    for line in existing.split('\n') {
        if !counting && line.trim_end_matches('\r') == "---" {
            counting = true;
        }
        if counting {
            lines += 1;
        }
    }
    if counting {
        lines - 1
    } else {
        1
    }
}

impl SessionLog {
    pub fn create(root: &Path, playbook_name: &str, header: &LogHeader) -> Result<SessionLog> {
        fs::create_dir_all(root).with_context(|| format!("creating {}", root.display()))?;
        let base = folder_name(Local::now(), playbook_name);
        let mut dir = root.join(&base);
        let mut n = 2;
        while dir.exists() {
            dir = root.join(format!("{} ({})", base, n));
            n += 1;
        }
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut output = File::create(dir.join("Output.txt"))?;
        let mut yml = File::create(dir.join("Log.yml"))?;
        write!(output, "XOS Toolkit playbook engine {}\n\n", header.engine)?;
        output.flush()?;
        yml.write_all(yaml_header(Utc::now(), header).as_bytes())?;
        yml.flush()?;
        Ok(SessionLog {
            dir,
            inner: Mutex::new(Inner {
                output,
                yml,
                yml_line: 1,
            }),
        })
    }

    pub fn open_append(dir: &Path) -> Result<SessionLog> {
        let output = OpenOptions::new()
            .append(true)
            .open(dir.join("Output.txt"))
            .with_context(|| format!("opening {}", dir.join("Output.txt").display()))?;
        let yml_path = dir.join("Log.yml");
        let existing = fs::read_to_string(&yml_path).unwrap_or_default();
        let yml = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&yml_path)
            .with_context(|| format!("opening {}", yml_path.display()))?;
        Ok(SessionLog {
            dir: dir.to_path_buf(),
            inner: Mutex::new(Inner {
                output,
                yml,
                yml_line: continue_line(&existing),
            }),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn write_output(&self, inner: &mut Inner, text: &str) {
        let _ = inner.output.write_all(text.as_bytes());
        let _ = inner.output.flush();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn raw(&self, text: &str) {
        let mut inner = self.lock();
        self.write_output(&mut inner, text);
    }

    pub fn close(&self) {
        let mut inner = self.lock();
        let _ = inner.output.flush();
        let _ = inner.output.sync_all();
        let _ = inner.yml.flush();
        let _ = inner.yml.sync_all();
    }

    pub fn info(&self, message: &str) {
        self.raw(&info_text(&clock(Utc::now()), message));
    }

    pub fn separator(&self) {
        self.raw("---\n");
    }

    pub fn status(&self, text: &str) {
        self.raw(&status_banner(text));
    }

    pub fn process(&self, stream: Stream, line: &str) {
        self.raw(&process_text(stream, &clock(Utc::now()), line));
    }

    pub fn warning(&self, message: &str) {
        self.raw(&warning_text(&clock(Utc::now()), None, message));
    }

    fn entry(&self, kind: &str, message: &str, trace: &str) -> usize {
        let mut inner = self.lock();
        let now = Utc::now();
        let text = yaml_entry(message, kind, &now.format("%Y/%m/%d %H:%M:%S").to_string(), trace);
        let n = inner.yml_line + 1;
        inner.yml_line += text.matches('\n').count();
        let _ = inner.yml.write_all(text.as_bytes());
        let _ = inner.yml.flush();
        n
    }

    pub fn warning_entry(&self, message: &str, trace: &str) {
        let n = self.entry("Warning", message, trace);
        self.raw(&warning_text(&clock(Utc::now()), Some(n), message));
    }

    pub fn error_entry(&self, message: &str, trace: &str) {
        let n = self.entry("Error", message, trace);
        self.raw(&error_text(&clock(Utc::now()), n, message));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn folder_names_use_ame_twelve_hour_grammar() {
        let t = Local.with_ymd_and_hms(2026, 11, 25, 0, 11, 0).unwrap();
        assert_eq!(folder_name(t, "XOS"), "[2026-11-25 (12.11 AM)] XOS");
        let t = Local.with_ymd_and_hms(2026, 11, 25, 13, 6, 0).unwrap();
        assert_eq!(folder_name(t, "XOS"), "[2026-11-25 (1.06 PM)] XOS");
        let t = Local.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
        assert_eq!(folder_name(t, "XOS"), "[2026-11-25 (12.00 PM)] XOS");
    }

    #[test]
    fn info_lines_prefix_every_line() {
        assert_eq!(info_text("05:11:31", "a\nb"), "[Info | 05:11:31] a\n[Info | 05:11:31] b\n");
    }

    #[test]
    fn warning_and_error_forms() {
        assert_eq!(warning_text("05:11:31", Some(2), "x"), "[Warning | Log.yml:2 | 05:11:31] x\n");
        assert_eq!(warning_text("05:11:31", None, "x"), "[Warning | 05:11:31] x\n");
        assert_eq!(error_text("01:02:15", 71, "x"), "[Error | Log.yml:71 | 01:02:15] x\n");
    }

    #[test]
    fn process_and_status_forms() {
        assert_eq!(process_text(Stream::Out, "05:11:26", "hi"), "[Process | Out | 05:11:26] hi\n");
        assert_eq!(process_text(Stream::Err, "05:11:26", "bad"), "[Process | Err | 05:11:26] bad\n");
        let b = status_banner("Initializing");
        assert_eq!(b, format!("{}\n[Status] Initializing\n{}\n\n", "-".repeat(50), "-".repeat(50)));
    }

    #[test]
    fn yaml_entries_quote_and_block() {
        let e = yaml_entry("it's", "Error", "2026/11/25 05:11:31", "A >\nB");
        assert_eq!(
            e,
            "---\nMessage: 'it''s'\nType: Error\nTime: 2026/11/25 05:11:31\nTrace: |-\n  A >\n  B\n"
        );
        let e = yaml_entry("a\nb", "Warning", "t", "");
        assert_eq!(e, "---\nMessage: |-\n  a\n  b\nType: Warning\nTime: t\n");
    }

    #[test]
    fn appended_log_continues_the_entry_numbering() {
        let h = LogHeader {
            engine: "1".into(),
            options: vec!["a".into()],
            ..Default::default()
        };
        let header = yaml_header(Utc.with_ymd_and_hms(2026, 11, 25, 5, 11, 31).unwrap(), &h);
        assert_eq!(continue_line(&header), 1);
        let first = yaml_entry("x", "Warning", "t", "");
        let text = format!("{}{}", header, first);
        assert_eq!(continue_line(&text), 1 + first.matches('\n').count());
    }

    #[test]
    fn header_lists_options() {
        let h = LogHeader {
            engine: "1.0.0".into(),
            options: vec!["a".into(), "b".into()],
            ..Default::default()
        };
        let text = yaml_header(Utc.with_ymd_and_hms(2026, 11, 25, 5, 11, 31).unwrap(), &h);
        assert!(text.starts_with("CreationTime: 2026/11/25 05:11:31\n"));
        assert!(text.ends_with("Options:\n- a\n- b\n"));
    }
}
