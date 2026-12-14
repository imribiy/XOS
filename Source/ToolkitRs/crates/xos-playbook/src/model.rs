use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub file: String,
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.file, self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub enum ErrorAction {
    #[default]
    Log,
    Ignore,
    Notify,
    Halt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub enum RunAs {
    #[default]
    TrustedInstaller,
    System,
    CurrentUser,
    CurrentUserElevated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum RegType {
    Sz,
    ExpandSz,
    MultiSz,
    Dword,
    Qword,
    Binary,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub enum RegValueOp {
    #[default]
    Add,
    Set,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum RegKeyOp {
    Add,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ServiceOp {
    Change,
    Delete,
    Start,
    Stop,
    Continue,
    Pause,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub enum AppxOp {
    #[default]
    Remove,
    ClearCache,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub enum AppxKind {
    #[default]
    Family,
    Package,
    App,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct Gates {
    pub option: Vec<String>,
    pub options: Vec<String>,
    pub builds: Vec<String>,
}

impl Gates {
    pub fn is_empty(&self) -> bool {
        self.option.is_empty() && self.options.is_empty() && self.builds.is_empty()
    }

    pub fn option_names(&self) -> impl Iterator<Item = &str> {
        self.option
            .iter()
            .chain(self.options.iter())
            .map(|n| n.strip_prefix('!').unwrap_or(n).trim())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProcessSpec {
    pub exe_dir: bool,
    pub wait: bool,
    pub runas: RunAs,
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ActionKind {
    RegistryValue {
        path: String,
        value: String,
        value_type: Option<RegType>,
        data: String,
        operation: RegValueOp,
    },
    RegistryKey {
        path: String,
        operation: RegKeyOp,
    },
    Service {
        name: String,
        operation: ServiceOp,
        startup: Option<u32>,
    },
    File {
        path: String,
    },
    Appx {
        operation: AppxOp,
        name: String,
        kind: AppxKind,
        verbose_output: bool,
        unregister: bool,
    },
    TaskKill {
        name: String,
        path_contains: Option<String>,
    },
    Cmd {
        command: String,
        #[serde(flatten)]
        spec: ProcessSpec,
    },
    PowerShell {
        command: String,
        #[serde(flatten)]
        spec: ProcessSpec,
    },
    Run {
        exe: String,
        args: String,
        #[serde(flatten)]
        spec: ProcessSpec,
        show_output: bool,
        show_error: bool,
    },
    WriteStatus {
        status: String,
    },
    Task {
        path: String,
    },
}

impl ActionKind {
    pub fn tag(&self) -> &'static str {
        match self {
            ActionKind::RegistryValue { .. } => "registryValue",
            ActionKind::RegistryKey { .. } => "registryKey",
            ActionKind::Service { .. } => "service",
            ActionKind::File { .. } => "file",
            ActionKind::Appx { .. } => "appx",
            ActionKind::TaskKill { .. } => "taskKill",
            ActionKind::Cmd { .. } => "cmd",
            ActionKind::PowerShell { .. } => "powerShell",
            ActionKind::Run { .. } => "run",
            ActionKind::WriteStatus { .. } => "writeStatus",
            ActionKind::Task { .. } => "task",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Action {
    pub kind: ActionKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    pub line: usize,
    pub gates: Gates,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parent_gates: Vec<Gates>,
    pub error_action: ErrorAction,
    pub weight: u32,
    pub raw: BTreeMap<String, String>,
}

impl Action {
    pub fn all_gates(&self) -> impl Iterator<Item = &Gates> {
        std::iter::once(&self.gates).chain(self.parent_gates.iter())
    }
}

pub struct ParsedAction {
    pub action: Action,
    pub warnings: Vec<String>,
}

struct Fields<'a> {
    file: &'a str,
    line: usize,
    tag: &'a str,
    raw: BTreeMap<String, String>,
    used: Vec<&'static str>,
}

impl<'a> Fields<'a> {
    fn err(&self, message: String) -> ParseError {
        ParseError {
            file: self.file.to_string(),
            line: self.line,
            message,
        }
    }

    fn take(&mut self, key: &'static str) -> Option<String> {
        self.used.push(key);
        self.raw.get(key).cloned()
    }

    fn required(&mut self, key: &'static str) -> Result<String, ParseError> {
        self.take(key)
            .ok_or_else(|| self.err(format!("!{} is missing required key '{}'", self.tag, key)))
    }

    fn boolean(&mut self, key: &'static str, default: bool) -> Result<bool, ParseError> {
        match self.take(key) {
            None => Ok(default),
            Some(v) => match v.trim().to_ascii_lowercase().as_str() {
                "true" => Ok(true),
                "false" => Ok(false),
                _ => Err(self.err(format!("!{} key '{}' is not a boolean: '{}'", self.tag, key, v))),
            },
        }
    }

    fn number<T: std::str::FromStr>(&mut self, key: &'static str) -> Result<Option<T>, ParseError> {
        match self.take(key) {
            None => Ok(None),
            Some(v) => v
                .trim()
                .parse::<T>()
                .map(Some)
                .map_err(|_| self.err(format!("!{} key '{}' is not a number: '{}'", self.tag, key, v))),
        }
    }

    fn list(&mut self, key: &'static str) -> Vec<String> {
        match self.take(key) {
            None => Vec::new(),
            Some(v) => v
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }

    fn enum_of<T: Copy>(
        &mut self,
        key: &'static str,
        default: Option<T>,
        table: &[(&str, T)],
    ) -> Result<Option<T>, ParseError> {
        match self.take(key) {
            None => Ok(default),
            Some(v) => {
                let lower = v.trim().to_ascii_lowercase();
                table
                    .iter()
                    .find(|(n, _)| n.to_ascii_lowercase() == lower)
                    .map(|(_, t)| Some(*t))
                    .ok_or_else(|| self.err(format!("!{} key '{}' has unknown value '{}'", self.tag, key, v)))
            }
        }
    }

    fn process(&mut self, wait_default: bool) -> Result<ProcessSpec, ParseError> {
        let exe_dir = self.boolean("exeDir", false)?;
        let wait = self.boolean("wait", wait_default)?;
        let runas = self
            .enum_of(
                "runas",
                Some(RunAs::TrustedInstaller),
                &[
                    ("trustedInstaller", RunAs::TrustedInstaller),
                    ("system", RunAs::System),
                    ("currentUser", RunAs::CurrentUser),
                    ("currentUserElevated", RunAs::CurrentUserElevated),
                ],
            )?
            .unwrap_or_default();
        let timeout_ms = self.number::<u64>("timeout")?;
        Ok(ProcessSpec {
            exe_dir,
            wait,
            runas,
            timeout_ms,
        })
    }
}

pub fn build_action(
    file: &str,
    line: usize,
    tag: &str,
    fields: Vec<(String, String)>,
) -> Result<ParsedAction, ParseError> {
    let mut raw = BTreeMap::new();
    for (k, v) in fields {
        raw.insert(k, v);
    }
    let mut f = Fields {
        file,
        line,
        tag,
        raw,
        used: Vec::new(),
    };
    let gates = Gates {
        option: f.list("option"),
        options: f.list("options"),
        builds: f.list("builds"),
    };
    if let Some(bad) = gates.builds.iter().find(|b| crate::plan::parse_build_entry(b).is_none()) {
        return Err(f.err(format!(
            "!{} builds entry '{}' is not a build number (write it alone, such as '>=22631'; no dots)",
            tag, bad
        )));
    }
    let error_action = f
        .enum_of(
            "errorAction",
            Some(ErrorAction::Log),
            &[
                ("Log", ErrorAction::Log),
                ("Ignore", ErrorAction::Ignore),
                ("Notify", ErrorAction::Notify),
                ("Halt", ErrorAction::Halt),
            ],
        )?
        .unwrap_or_default();
    let weight = f.number::<u32>("weight")?.unwrap_or(1);

    let kind = match tag {
        "registryValue" => {
            let path = f.required("path")?;
            let value = f.required("value")?;
            let operation = f
                .enum_of(
                    "operation",
                    Some(RegValueOp::Add),
                    &[
                        ("add", RegValueOp::Add),
                        ("set", RegValueOp::Set),
                        ("delete", RegValueOp::Delete),
                    ],
                )?
                .unwrap_or_default();
            let value_type = f.enum_of(
                "type",
                None,
                &[
                    ("REG_SZ", RegType::Sz),
                    ("REG_EXPAND_SZ", RegType::ExpandSz),
                    ("REG_MULTI_SZ", RegType::MultiSz),
                    ("REG_DWORD", RegType::Dword),
                    ("REG_QWORD", RegType::Qword),
                    ("REG_BINARY", RegType::Binary),
                    ("REG_NONE", RegType::None),
                ],
            )?;
            let data = f.take("data").unwrap_or_default();
            if operation != RegValueOp::Delete && value_type.is_none() {
                return Err(f.err("!registryValue without operation delete needs key 'type'".to_string()));
            }
            ActionKind::RegistryValue {
                path,
                value,
                value_type,
                data,
                operation,
            }
        }
        "registryKey" => {
            let path = f.required("path")?;
            let operation = f
                .enum_of(
                    "operation",
                    Some(RegKeyOp::Delete),
                    &[("add", RegKeyOp::Add), ("delete", RegKeyOp::Delete)],
                )?
                .unwrap_or(RegKeyOp::Delete);
            ActionKind::RegistryKey { path, operation }
        }
        "service" => {
            let name = f.required("name")?;
            let operation = f
                .enum_of(
                    "operation",
                    Some(ServiceOp::Delete),
                    &[
                        ("change", ServiceOp::Change),
                        ("delete", ServiceOp::Delete),
                        ("start", ServiceOp::Start),
                        ("stop", ServiceOp::Stop),
                        ("continue", ServiceOp::Continue),
                        ("pause", ServiceOp::Pause),
                    ],
                )?
                .unwrap_or(ServiceOp::Delete);
            let startup = f.number::<u32>("startup")?;
            if operation == ServiceOp::Change && startup.is_none() {
                return Err(f.err("!service operation change needs key 'startup'".to_string()));
            }
            ActionKind::Service {
                name,
                operation,
                startup,
            }
        }
        "file" => ActionKind::File {
            path: f.required("path")?,
        },
        "appx" => {
            let name = f.required("name")?;
            let operation = f
                .enum_of(
                    "operation",
                    Some(AppxOp::Remove),
                    &[("remove", AppxOp::Remove), ("clearCache", AppxOp::ClearCache)],
                )?
                .unwrap_or_default();
            let kind = f
                .enum_of(
                    "type",
                    Some(AppxKind::Family),
                    &[
                        ("family", AppxKind::Family),
                        ("package", AppxKind::Package),
                        ("app", AppxKind::App),
                    ],
                )?
                .unwrap_or_default();
            let verbose_output = f.boolean("verboseOutput", false)?;
            let unregister = f.boolean("unregister", false)?;
            ActionKind::Appx {
                operation,
                name,
                kind,
                verbose_output,
                unregister,
            }
        }
        "taskKill" => ActionKind::TaskKill {
            name: f.required("name")?,
            path_contains: f.take("pathContains"),
        },
        "cmd" => {
            let command = f.required("command")?;
            let spec = f.process(false)?;
            ActionKind::Cmd { command, spec }
        }
        "powerShell" => {
            let command = f.required("command")?;
            let spec = f.process(false)?;
            ActionKind::PowerShell { command, spec }
        }
        "run" => {
            let exe = f.required("exe")?;
            let args = f.take("args").unwrap_or_default();
            let spec = f.process(true)?;
            let show_output = f.boolean("showOutput", true)?;
            let show_error = f.boolean("showError", true)?;
            ActionKind::Run {
                exe,
                args,
                spec,
                show_output,
                show_error,
            }
        }
        "writeStatus" | "status" => ActionKind::WriteStatus {
            status: f.required("status")?,
        },
        "task" => ActionKind::Task {
            path: f.required("path")?,
        },
        other => {
            return Err(f.err(format!("unknown action tag '!{}'", other)));
        }
    };

    let mut warnings = Vec::new();
    for key in f.raw.keys() {
        if !f.used.contains(&key.as_str()) {
            warnings.push(format!(
                "{}:{}: unknown key '{}' on !{} kept in raw",
                file, line, key, tag
            ));
        }
    }

    Ok(ParsedAction {
        action: Action {
            kind,
            file: file.to_string(),
            line,
            gates,
            parent_gates: Vec::new(),
            error_action,
            weight,
            raw: f.raw,
        },
        warnings,
    })
}
