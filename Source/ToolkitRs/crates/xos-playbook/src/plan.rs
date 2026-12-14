use crate::conf::PlaybookConf;
use crate::model::{Action, ActionKind, ErrorAction, RegKeyOp, RegValueOp, RunAs};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct PlannedAction {
    pub index: usize,
    pub action: Action,
    pub included: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Plan {
    pub selected: Vec<String>,
    pub actions: Vec<PlannedAction>,
    pub total_weight: u64,
    pub warnings: Vec<String>,
}

impl Plan {
    pub fn included_count(&self) -> usize {
        self.actions.iter().filter(|a| a.included).count()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
}

fn gate_item_passes(item: &str, selected: &[String]) -> bool {
    match item.strip_prefix('!') {
        Some(name) => !selected.iter().any(|s| s == name.trim()),
        None => selected.iter().any(|s| s == item),
    }
}

pub(crate) fn parse_build_entry(raw: &str) -> Option<(bool, &'static str, u64)> {
    let (negate, body) = match raw.trim().strip_prefix('!') {
        Some(b) => (true, b.trim()),
        None => (false, raw.trim()),
    };
    let (op, number) = if let Some(n) = body.strip_prefix(">=") {
        (">=", n)
    } else if let Some(n) = body.strip_prefix("<=") {
        ("<=", n)
    } else if let Some(n) = body.strip_prefix('>') {
        (">", n)
    } else if let Some(n) = body.strip_prefix('<') {
        ("<", n)
    } else {
        ("=", body)
    };
    let number = number.trim();
    if number.is_empty() || !number.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    number.parse().ok().map(|n| (negate, op, n))
}

fn builds_pass(entries: &[String], build: u64) -> bool {
    let mut exact_seen = false;
    let mut exact_hit = false;
    for raw in entries {
        let Some((negate, op, target)) = parse_build_entry(raw) else {
            return false;
        };
        let matched = match op {
            ">=" => build >= target,
            "<=" => build <= target,
            ">" => build > target,
            "<" => build < target,
            _ => build == target,
        };
        if op == "=" && !negate {
            exact_seen = true;
            exact_hit |= matched;
        } else if matched == negate {
            return false;
        }
    }
    !exact_seen || exact_hit
}

pub fn make_plan(
    actions: &[Action],
    conf: &PlaybookConf,
    selected: &[String],
    build: Option<u64>,
    parse_warnings: &[String],
) -> Plan {
    let known = conf.all_option_names();
    let mut warnings: Vec<String> = parse_warnings.to_vec();
    let mut planned = Vec::with_capacity(actions.len());
    let mut total_weight = 0u64;
    for (i, action) in actions.iter().enumerate() {
        let mut included = true;
        let mut reason = String::from("ungated");
        let mut failed = Vec::new();
        let mut has_any_gate = false;
        for gates in action.all_gates() {
            if !gates.is_empty() {
                has_any_gate = true;
            }
            for name in gates.option_names() {
                if !known.contains(&name) {
                    warnings.push(format!(
                        "line {}: gate names option '{}' which playbook.conf does not define",
                        action.line, name
                    ));
                }
            }
            if !gates.option.is_empty() {
                let any = gates.option.iter().any(|g| gate_item_passes(g, selected));
                if !any {
                    failed.push(format!("option {} not satisfied", gates.option.join(",")));
                }
            }
            if !gates.options.is_empty() {
                let any = gates.options.iter().any(|g| gate_item_passes(g, selected));
                if !any {
                    failed.push(format!("options {} not satisfied", gates.options.join(",")));
                }
            }
            if !gates.builds.is_empty() {
                match build {
                    Some(b) => {
                        if !builds_pass(&gates.builds, b) {
                            failed.push(format!("builds {} not satisfied by {}", gates.builds.join(","), b));
                        }
                    }
                    None => warnings.push(format!(
                        "line {}: builds gate not evaluated, no build number given",
                        action.line
                    )),
                }
            }
        }
        if !failed.is_empty() {
            included = false;
            reason = failed.join("; ");
        } else if has_any_gate {
            reason = String::from("gate satisfied");
        }
        if included {
            total_weight += u64::from(action.weight);
        }
        planned.push(PlannedAction {
            index: i + 1,
            action: action.clone(),
            included,
            reason,
        });
    }
    let mut seen = std::collections::HashSet::new();
    warnings.retain(|w| seen.insert(w.clone()));
    Plan {
        selected: selected.to_vec(),
        actions: planned,
        total_weight,
        warnings,
    }
}

fn clip(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c })
        .collect();
    let flat = flat.trim().to_string();
    if flat.chars().count() <= max {
        flat
    } else {
        let cut: String = flat.chars().take(max).collect();
        format!("{}...", cut)
    }
}

fn runas_text(r: RunAs) -> &'static str {
    match r {
        RunAs::TrustedInstaller => "ti",
        RunAs::System => "system",
        RunAs::CurrentUser => "user",
        RunAs::CurrentUserElevated => "user-elevated",
    }
}

pub fn summarize(action: &Action) -> String {
    let body = match &action.kind {
        ActionKind::RegistryValue {
            path,
            value,
            value_type,
            data,
            operation,
        } => match operation {
            RegValueOp::Delete => format!("delete {} [{}]", path, value),
            _ => format!(
                "set {} [{}] {} = {}",
                path,
                value,
                value_type.map(|t| format!("{:?}", t)).unwrap_or_default(),
                clip(data, 40)
            ),
        },
        ActionKind::RegistryKey { path, operation } => match operation {
            RegKeyOp::Add => format!("create {}", path),
            RegKeyOp::Delete => format!("delete {}", path),
        },
        ActionKind::Service {
            name,
            operation,
            startup,
        } => match startup {
            Some(s) => format!("{} {:?} startup={}", name, operation, s),
            None => format!("{} {:?}", name, operation),
        },
        ActionKind::File { path } => format!("delete {}", path),
        ActionKind::Appx {
            operation, name, ..
        } => format!("{:?} {}", operation, name),
        ActionKind::TaskKill {
            name,
            path_contains,
        } => match path_contains {
            Some(p) => format!("{} (path contains {})", name, p),
            None => name.clone(),
        },
        ActionKind::Cmd { command, spec } | ActionKind::PowerShell { command, spec } => {
            format!(
                "as {} wait={} {}",
                runas_text(spec.runas),
                spec.wait,
                clip(command, 80)
            )
        }
        ActionKind::Run { exe, args, spec, .. } => format!(
            "as {} wait={} {} {}",
            runas_text(spec.runas),
            spec.wait,
            exe,
            clip(args, 70)
        ),
        ActionKind::WriteStatus { status } => clip(status, 100),
        ActionKind::Task { path } => format!("task {}", path),
    };
    let mut out = body;
    if action.error_action != ErrorAction::Log {
        out.push_str(&format!(" [errorAction={:?}]", action.error_action));
    }
    if action.weight != 1 {
        out.push_str(&format!(" [weight={}]", action.weight));
    }
    out
}

pub fn render_text(plan: &Plan) -> String {
    let mut out = String::new();
    out.push_str(&format!("options: {}\n", plan.selected.join(", ")));
    out.push_str(&format!(
        "actions: {} total, {} in, {} out, weight {}\n",
        plan.actions.len(),
        plan.included_count(),
        plan.actions.len() - plan.included_count(),
        plan.total_weight
    ));
    for w in &plan.warnings {
        out.push_str(&format!("warning: {}\n", w));
    }
    for p in &plan.actions {
        let state = if p.included { "in " } else { "out" };
        out.push_str(&format!(
            "{:04} L{:<5} {:<13} {} {}",
            p.index,
            p.action.line,
            p.action.kind.tag(),
            state,
            summarize(&p.action)
        ));
        if !p.included {
            out.push_str(&format!(" ({})", p.reason));
        }
        out.push('\n');
    }
    out
}
