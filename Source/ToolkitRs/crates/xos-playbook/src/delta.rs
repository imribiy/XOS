use crate::model::{build_action, Action, ActionKind, ErrorAction};
use crate::payload::{self, LoadedPlaybook, PayloadSource, APBX_PASSWORD};
use crate::plan::{make_plan, Plan};
use crate::state;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::Path;

pub const DELTA_MANIFEST_REL: &str = "Configuration/xos-deltas.json";

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(bytes.len() + 72);
    padded.extend_from_slice(bytes);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in padded.chunks_exact(64) {
        for i in 0..16 {
            let j = i * 4;
            w[i] = u32::from_be_bytes([chunk[j], chunk[j + 1], chunk[j + 2], chunk[j + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut a = h[0];
        let mut b = h[1];
        let mut c = h[2];
        let mut d = h[3];
        let mut e = h[4];
        let mut f = h[5];
        let mut g = h[6];
        let mut hh = h[7];
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{:08x}", word));
    }
    out
}

pub fn action_fingerprint(action: &Action) -> Option<String> {
    if matches!(action.kind, ActionKind::WriteStatus { .. } | ActionKind::Task { .. }) {
        return None;
    }
    let tag = action.kind.tag();
    let error_action = match action.error_action {
        ErrorAction::Log => "log",
        ErrorAction::Ignore => "ignore",
        ErrorAction::Notify => "notify",
        ErrorAction::Halt => "halt",
    };
    let mut canonical = format!("{}\0{}", tag, error_action);
    for (k, v) in &action.raw {
        if matches!(k.as_str(), "weight" | "errorAction") {
            continue;
        }
        let norm = v.replace("\r\n", "\n");
        canonical.push('\0');
        canonical.push_str(k);
        canonical.push('=');
        canonical.push_str(&norm);
    }
    for pg in &action.parent_gates {
        let mut parts = Vec::new();
        if !pg.option.is_empty() {
            parts.push(format!("option:{}", pg.option.join(",")));
        }
        if !pg.options.is_empty() {
            parts.push(format!("options:{}", pg.options.join(",")));
        }
        if !pg.builds.is_empty() {
            parts.push(format!("builds:{}", pg.builds.join(",")));
        }
        if !parts.is_empty() {
            canonical.push_str("\0parent_gate=");
            canonical.push_str(&parts.join(";"));
        }
    }
    let hex = sha256_hex(canonical.as_bytes());
    Some(hex[..24].to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanupAction {
    pub tag: String,
    pub fields: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeltaEntry {
    pub from_version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from_commit: String,
    pub requires_full_apply: bool,
    #[serde(default)]
    pub known_options: Vec<String>,
    #[serde(default)]
    pub added_or_modified_fingerprints: Vec<String>,
    #[serde(default)]
    pub changed_executables: Vec<String>,
    #[serde(default)]
    pub changed_appx_groups: Vec<String>,
    #[serde(default)]
    pub removed_count: usize,
    #[serde(default)]
    pub cleanup_actions: Vec<CleanupAction>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeltaManifest {
    pub schema_version: u32,
    pub target_version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target_commit: String,
    pub entries: Vec<DeltaEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeltaPlanSummary {
    pub from_version: String,
    pub to_version: String,
    pub delta_actions: usize,
    pub full_actions: usize,
    pub changed_executables: Vec<String>,
    pub changed_appx_groups: Vec<String>,
    pub newly_enabled_options: Vec<String>,
    pub cleanup_count: usize,
    pub removed_count: usize,
}

#[derive(Debug, Clone)]
pub enum DeltaPlanResult {
    Delta { plan: Plan, summary: DeltaPlanSummary },
    FallbackFull { reason: String },
}

fn parse_delta_manifest(bytes: &[u8]) -> Option<DeltaManifest> {
    let text = std::str::from_utf8(bytes).ok()?;
    let manifest: DeltaManifest = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    if manifest.schema_version != 1 {
        return None;
    }
    Some(manifest)
}

pub fn load_embedded_delta_manifest() -> Option<DeltaManifest> {
    payload::embedded_file(DELTA_MANIFEST_REL).and_then(parse_delta_manifest)
}

pub fn load_delta_manifest(dir: &Path) -> Option<DeltaManifest> {
    let path = dir.join("Configuration").join("xos-deltas.json");
    let bytes = fs::read(path).ok()?;
    parse_delta_manifest(&bytes)
}

fn load_apbx_delta_manifest(archive: &Path) -> Option<DeltaManifest> {
    let file = fs::File::open(archive).ok()?;
    let mut zip = zip::ZipArchive::new(file).ok()?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index_decrypt(i, APBX_PASSWORD).ok()?;
        let rel = entry.enclosed_name()?.to_string_lossy().replace('\\', "/");
        if rel.eq_ignore_ascii_case(DELTA_MANIFEST_REL) {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).ok()?;
            return parse_delta_manifest(&bytes);
        }
    }
    None
}

pub fn load_delta_manifest_for_source(source: &PayloadSource) -> Option<DeltaManifest> {
    match source {
        PayloadSource::Embedded => load_embedded_delta_manifest(),
        PayloadSource::Folder(dir) => load_delta_manifest(dir),
        PayloadSource::Apbx(path) => load_apbx_delta_manifest(path),
    }
}

fn action_command_texts(action: &Action) -> Vec<&str> {
    match &action.kind {
        ActionKind::Cmd { command, .. } | ActionKind::PowerShell { command, .. } => vec![command.as_str()],
        ActionKind::Run { exe, args, .. } => vec![exe.as_str(), args.as_str()],
        _ => Vec::new(),
    }
}

fn action_combined_command_lower(action: &Action) -> Option<String> {
    let parts = action_command_texts(action);
    if parts.is_empty() {
        return None;
    }
    Some(parts.join(" ").to_ascii_lowercase())
}

fn action_references_changed_executable(
    action: &Action,
    changed_executables: &[String],
    wallpaper_changed: bool,
) -> bool {
    let Some(combined) = action_combined_command_lower(action) else {
        return false;
    };
    if wallpaper_changed
        && (combined.contains("setwallpaper.ps1")
            || (combined.contains("xcopy") && combined.contains("\"windows\"")))
    {
        return true;
    }
    for exec_rel in changed_executables {
        let rel_fwd = exec_rel.replace('\\', "/").to_ascii_lowercase();
        let rel_bwd = exec_rel.replace('/', "\\").to_ascii_lowercase();
        let basename = rel_fwd.rsplit('/').next().unwrap_or(rel_fwd.as_str());
        if (!basename.is_empty() && combined.contains(basename))
            || (!rel_fwd.is_empty() && combined.contains(&rel_fwd))
            || (!rel_bwd.is_empty() && combined.contains(&rel_bwd))
        {
            return true;
        }
    }
    false
}

fn extract_remove_appx_groups(text_lower: &str) -> Vec<String> {
    if !text_lower.contains("removeappx.ps1") {
        return Vec::new();
    }
    let mut groups = Vec::new();
    let bytes = text_lower.as_bytes();
    let needle = b"-group";
    let mut pos = 0usize;
    while pos + needle.len() <= bytes.len() {
        if &bytes[pos..pos + needle.len()] == needle {
            let after = pos + needle.len();
            if after < bytes.len() && bytes[after].is_ascii_whitespace() {
                let mut i = after;
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i < bytes.len() {
                    let quote = if bytes[i] == b'"' || bytes[i] == b'\'' {
                        let q = bytes[i];
                        i += 1;
                        Some(q)
                    } else {
                        None
                    };
                    let start = i;
                    while i < bytes.len() {
                        match quote {
                            Some(q) if bytes[i] == q => break,
                            None if bytes[i].is_ascii_whitespace() || bytes[i] == b';' => break,
                            _ => i += 1,
                        }
                    }
                    if i > start {
                        groups.push(text_lower[start..i].to_string());
                    }
                }
            }
        }
        pos += 1;
    }
    groups
}

fn action_matches_changed_appx_group(action: &Action, changed_groups: &[String]) -> bool {
    if changed_groups.is_empty() {
        return false;
    }
    let Some(combined) = action_combined_command_lower(action) else {
        return false;
    };
    let found = extract_remove_appx_groups(&combined);
    if found.is_empty() {
        return false;
    }
    changed_groups
        .iter()
        .any(|g| found.iter().any(|f| f.eq_ignore_ascii_case(g)))
}

fn is_version_tag_action(action: &Action) -> bool {
    action_combined_command_lower(action)
        .map(|s| s.contains("xos-playbook-v"))
        .unwrap_or(false)
}

fn file_basename_eq(action: &Action, name: &str) -> bool {
    action
        .file
        .rsplit(['/', '\\'])
        .next()
        .map(|f| f.eq_ignore_ascii_case(name))
        .unwrap_or(false)
}

fn action_contains_lower(action: &Action, needle: &str) -> bool {
    action_combined_command_lower(action)
        .map(|s| s.contains(needle))
        .unwrap_or(false)
}

pub fn make_delta_plan(
    loaded: &LoadedPlaybook,
    manifest: &DeltaManifest,
    from_version: &str,
    prev_options: &[String],
    new_options: &[String],
    build: Option<u64>,
) -> DeltaPlanResult {
    if manifest.schema_version != 1 {
        return DeltaPlanResult::FallbackFull {
            reason: format!("unsupported delta manifest schema version {}", manifest.schema_version),
        };
    }
    if state::compare_versions(&manifest.target_version, &loaded.conf.version) != Ordering::Equal {
        return DeltaPlanResult::FallbackFull {
            reason: format!(
                "delta manifest targets version {}, not {}",
                manifest.target_version, loaded.conf.version
            ),
        };
    }
    let Some(entry) = manifest
        .entries
        .iter()
        .find(|e| state::compare_versions(&e.from_version, from_version) == Ordering::Equal)
    else {
        return DeltaPlanResult::FallbackFull {
            reason: format!("no delta entry for version {}", from_version),
        };
    };
    if entry.requires_full_apply {
        return DeltaPlanResult::FallbackFull {
            reason: format!("delta from {} requires a full apply", from_version),
        };
    }

    let loaded_fps: HashSet<String> = loaded.actions.iter().filter_map(action_fingerprint).collect();
    if entry
        .added_or_modified_fingerprints
        .iter()
        .any(|fp| !loaded_fps.contains(fp))
    {
        return DeltaPlanResult::FallbackFull {
            reason: "delta manifest does not match this playbook".to_string(),
        };
    }

    let full_plan = make_plan(&loaded.actions, &loaded.conf, new_options, build, &loaded.warnings);
    let prev_plan = make_plan(&loaded.actions, &loaded.conf, prev_options, build, &[]);
    let full_actions_count = full_plan.included_count();

    let fp_set: HashSet<&str> = entry.added_or_modified_fingerprints.iter().map(String::as_str).collect();
    let wallpaper_changed = entry
        .changed_executables
        .iter()
        .any(|p| p.replace('\\', "/").to_ascii_lowercase().starts_with("windows/web/wallpaper/"));

    let mut selected = vec![false; full_plan.actions.len()];
    for (idx, planned) in full_plan.actions.iter().enumerate() {
        if !planned.included {
            continue;
        }
        if matches!(planned.action.kind, ActionKind::WriteStatus { .. }) {
            continue;
        }
        let fp_hit = action_fingerprint(&planned.action)
            .map(|fp| fp_set.contains(fp.as_str()))
            .unwrap_or(false);
        let exec_hit =
            action_references_changed_executable(&planned.action, &entry.changed_executables, wallpaper_changed);
        let appx_hit = action_matches_changed_appx_group(&planned.action, &entry.changed_appx_groups);
        let newly_included = !prev_plan.actions[idx].included;
        let version_tag = is_version_tag_action(&planned.action);

        if fp_hit || exec_hit || appx_hit || newly_included || version_tag {
            selected[idx] = true;
        }
    }

    let need_stock_capture = full_plan
        .actions
        .iter()
        .enumerate()
        .any(|(i, p)| selected[i] && action_contains_lower(&p.action, "network.bat"));
    let need_event_backup = full_plan
        .actions
        .iter()
        .enumerate()
        .any(|(i, p)| selected[i] && file_basename_eq(&p.action, "23-event-logging.yml"));
    let need_edge_prepare = full_plan
        .actions
        .iter()
        .enumerate()
        .any(|(i, p)| selected[i] && file_basename_eq(&p.action, "30-edge.yml"));
    let need_defender_backup = full_plan
        .actions
        .iter()
        .enumerate()
        .any(|(i, p)| selected[i] && file_basename_eq(&p.action, "03-defender.yml"));

    for (idx, planned) in full_plan.actions.iter().enumerate() {
        if !planned.included || selected[idx] {
            continue;
        }
        if need_stock_capture && action_contains_lower(&planned.action, "stockvaluecapture.ps1") {
            selected[idx] = true;
        } else if need_event_backup && action_contains_lower(&planned.action, "eventchannelbackup.ps1") {
            selected[idx] = true;
        } else if need_edge_prepare
            && action_contains_lower(&planned.action, "removeedge.ps1")
            && action_contains_lower(&planned.action, "prepareruntime")
        {
            selected[idx] = true;
        } else if need_defender_backup && action_contains_lower(&planned.action, "defenderrunbackup.ps1") {
            selected[idx] = true;
        }
    }

    let mut last_ws: Option<(usize, &str)> = None;
    let mut last_emitted_ws: Option<&str> = None;
    for (idx, planned) in full_plan.actions.iter().enumerate() {
        if !planned.included {
            continue;
        }
        if let ActionKind::WriteStatus { status } = &planned.action.kind {
            last_ws = Some((idx, status.as_str()));
            continue;
        }
        if selected[idx] {
            if let Some((ws_idx, ws_text)) = last_ws {
                if last_emitted_ws != Some(ws_text) {
                    selected[ws_idx] = true;
                    last_emitted_ws = Some(ws_text);
                }
            }
        }
    }

    let mut warnings = full_plan.warnings.clone();
    let mut cleanup_raw = Vec::new();
    for (i, c) in entry.cleanup_actions.iter().enumerate() {
        let fields: Vec<(String, String)> = c.fields.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        match build_action("xos-deltas.json", i + 1, &c.tag, fields) {
            Ok(parsed) => {
                warnings.extend(parsed.warnings);
                cleanup_raw.push(parsed.action);
            }
            Err(e) => warnings.push(format!("delta cleanup action {} skipped: {}", i + 1, e)),
        }
    }
    let cleanup_plan = make_plan(&cleanup_raw, &loaded.conf, new_options, build, &[]);
    warnings.extend(cleanup_plan.warnings);

    let mut delta_planned = Vec::new();
    for (idx, planned) in full_plan.actions.into_iter().enumerate() {
        if selected[idx] {
            delta_planned.push(planned);
        }
    }

    let mut cleanup_count = 0usize;
    for planned in cleanup_plan.actions {
        if planned.included {
            delta_planned.push(planned);
            cleanup_count += 1;
        }
    }

    let mut total_weight = 0u64;
    for (i, p) in delta_planned.iter_mut().enumerate() {
        p.index = i + 1;
        total_weight += u64::from(p.action.weight);
    }

    let mut seen_w = HashSet::new();
    warnings.retain(|w| seen_w.insert(w.clone()));

    let plan = Plan {
        selected: new_options.to_vec(),
        actions: delta_planned,
        total_weight,
        warnings,
    };

    let newly_enabled_options: Vec<String> = new_options
        .iter()
        .filter(|opt| !prev_options.iter().any(|p| p == *opt))
        .cloned()
        .collect();

    let summary = DeltaPlanSummary {
        from_version: from_version.to_string(),
        to_version: loaded.conf.version.clone(),
        delta_actions: plan.included_count(),
        full_actions: full_actions_count,
        changed_executables: entry.changed_executables.clone(),
        changed_appx_groups: entry.changed_appx_groups.clone(),
        newly_enabled_options,
        cleanup_count,
        removed_count: entry.removed_count,
    };

    DeltaPlanResult::Delta { plan, summary }
}

pub fn preview_delta(
    source: &PayloadSource,
    from_version: &str,
    prev_options: &[String],
    new_options: &[String],
    build: Option<u64>,
) -> Result<DeltaPlanResult> {
    let loaded = crate::cli::load_source(source)?;
    let Some(manifest) = load_delta_manifest_for_source(source) else {
        return Ok(DeltaPlanResult::FallbackFull {
            reason: format!("playbook has no delta manifest ({})", DELTA_MANIFEST_REL),
        });
    };
    Ok(make_delta_plan(
        &loaded,
        &manifest,
        from_version,
        prev_options,
        new_options,
        build,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conf::{FeatureOption, FeaturePage, PageKind, PlaybookConf};

    fn make_action(file: &str, line: usize, tag: &str, fields: &[(&str, &str)]) -> Action {
        let pairs = fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        build_action(file, line, tag, pairs).unwrap().action
    }

    fn test_conf(options: &[&str]) -> PlaybookConf {
        PlaybookConf {
            name: "XOS".to_string(),
            version: "0.832".to_string(),
            pages: vec![FeaturePage {
                kind: PageKind::Checkbox,
                description: String::new(),
                default_option: None,
                is_required: false,
                options: options
                    .iter()
                    .map(|n| FeatureOption {
                        name: n.to_string(),
                        text: String::new(),
                        description: String::new(),
                        checked: false,
                    })
                    .collect(),
            }],
            ..Default::default()
        }
    }

    fn test_loaded(actions: Vec<Action>, options: &[&str]) -> LoadedPlaybook {
        LoadedPlaybook {
            conf: test_conf(options),
            actions,
            warnings: Vec::new(),
            entry: "Configuration\\custom.yml".to_string(),
            appx_removal_tsv: None,
        }
    }

    fn base_manifest(entry: DeltaEntry) -> DeltaManifest {
        DeltaManifest {
            schema_version: 1,
            target_version: "0.832".to_string(),
            target_commit: "abcdef0".to_string(),
            entries: vec![entry],
        }
    }

    #[test]
    fn sha256_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn fingerprint_rules_and_determinism() {
        let ws = make_action("a.yml", 1, "writeStatus", &[("status", "Working")]);
        assert_eq!(action_fingerprint(&ws), None);

        let task = make_action("a.yml", 2, "task", &[("path", "sub.yml")]);
        assert_eq!(action_fingerprint(&task), None);

        let a1 = make_action(
            "a.yml",
            10,
            "registryValue",
            &[
                ("path", r"HKLM\SOFTWARE\XOS"),
                ("value", "Flag"),
                ("type", "REG_DWORD"),
                ("data", "1"),
                ("option", "opt-a"),
                ("weight", "5"),
                ("errorAction", "Ignore"),
            ],
        );
        let a2 = make_action(
            "b.yml",
            99,
            "registryValue",
            &[
                ("data", "1"),
                ("type", "REG_DWORD"),
                ("value", "Flag"),
                ("path", r"HKLM\SOFTWARE\XOS"),
                ("option", "opt-a"),
                ("weight", "1"),
                ("errorAction", "Ignore"),
            ],
        );
        let fp1 = action_fingerprint(&a1).unwrap();
        let fp2 = action_fingerprint(&a2).unwrap();
        assert_eq!(fp1.len(), 24);
        assert_eq!(fp1, fp2);

        let a_gate = make_action(
            "b.yml",
            99,
            "registryValue",
            &[
                ("data", "1"),
                ("type", "REG_DWORD"),
                ("value", "Flag"),
                ("path", r"HKLM\SOFTWARE\XOS"),
                ("options", "opt-b"),
                ("builds", ">=22631"),
                ("weight", "1"),
                ("errorAction", "Ignore"),
            ],
        );
        assert_ne!(fp1, action_fingerprint(&a_gate).unwrap());

        let a3 = make_action(
            "a.yml",
            10,
            "registryValue",
            &[
                ("path", r"HKLM\SOFTWARE\XOS"),
                ("value", "Flag"),
                ("type", "REG_DWORD"),
                ("data", "1"),
                ("errorAction", "Log"),
            ],
        );
        assert_ne!(fp1, action_fingerprint(&a3).unwrap());

        let c1 = make_action("a.yml", 1, "cmd", &[("command", "echo a\r\necho b")]);
        let c2 = make_action("a.yml", 1, "cmd", &[("command", "echo a\necho b")]);
        assert_eq!(action_fingerprint(&c1), action_fingerprint(&c2));
    }

    #[test]
    fn delta_selects_fingerprints_executables_appx_options_bcdedit_and_cleanup() {
        let ws1 = make_action("a.yml", 1, "writeStatus", &[("status", "Phase 1")]);
        let unchanged = make_action(
            "a.yml",
            2,
            "registryValue",
            &[("path", r"HKLM\A"), ("value", "V0"), ("type", "REG_DWORD"), ("data", "0")],
        );
        let modified = make_action(
            "a.yml",
            3,
            "registryValue",
            &[("path", r"HKLM\A"), ("value", "V1"), ("type", "REG_DWORD"), ("data", "1")],
        );
        let ws2 = make_action("a.yml", 4, "writeStatus", &[("status", "Phase 2")]);
        let exec_action = make_action(
            "a.yml",
            5,
            "powerShell",
            &[("command", r".\detect-windows-build.ps1")],
        );
        let appx_action = make_action(
            "a.yml",
            6,
            "powerShell",
            &[("command", r".\RemoveAppx.ps1 -Group Store")],
        );
        let newly_opted = make_action(
            "a.yml",
            7,
            "registryValue",
            &[
                ("path", r"HKLM\B"),
                ("value", "Opt"),
                ("type", "REG_DWORD"),
                ("data", "1"),
                ("option", "opt-new"),
            ],
        );
        let bcd = make_action(
            "a.yml",
            8,
            "run",
            &[("exe", "bcdedit.exe"), ("args", "/set {current} description XOS-Playbook-V0.832")],
        );

        let modified_fp = action_fingerprint(&modified).unwrap();
        let loaded = test_loaded(
            vec![ws1, unchanged, modified, ws2, exec_action, appx_action, newly_opted, bcd],
            &["opt-old", "opt-new"],
        );
        let mut cleanup_fields = BTreeMap::new();
        cleanup_fields.insert("path".to_string(), r"HKLM\Old".to_string());
        cleanup_fields.insert("value".to_string(), "Stale".to_string());
        cleanup_fields.insert("operation".to_string(), "delete".to_string());
        cleanup_fields.insert("errorAction".to_string(), "Ignore".to_string());

        let manifest = base_manifest(DeltaEntry {
            from_version: "0.831".to_string(),
            from_commit: "1111111".to_string(),
            requires_full_apply: false,
            known_options: Vec::new(),
            added_or_modified_fingerprints: vec![modified_fp],
            changed_executables: vec!["detect-windows-build.ps1".to_string()],
            changed_appx_groups: vec!["store".to_string()],
            removed_count: 2,
            cleanup_actions: vec![CleanupAction {
                tag: "registryValue".to_string(),
                fields: cleanup_fields,
            }],
        });

        let res = make_delta_plan(
            &loaded,
            &manifest,
            "0.831",
            &["opt-old".to_string()],
            &["opt-old".to_string(), "opt-new".to_string()],
            Some(26100),
        );
        let DeltaPlanResult::Delta { plan, summary } = res else {
            panic!("expected Delta");
        };
        assert_eq!(summary.from_version, "0.831");
        assert_eq!(summary.to_version, "0.832");
        assert_eq!(summary.full_actions, 8);
        assert_eq!(summary.delta_actions, 8);
        assert_eq!(summary.cleanup_count, 1);
        assert_eq!(summary.removed_count, 2);
        assert_eq!(summary.newly_enabled_options, vec!["opt-new".to_string()]);
        assert_eq!(plan.actions.len(), 8);
        assert_eq!(plan.actions[0].index, 1);
        assert_eq!(plan.actions[7].index, 8);
        assert!(matches!(plan.actions[0].action.kind, ActionKind::WriteStatus { .. }));
        assert!(matches!(plan.actions[7].action.kind, ActionKind::RegistryValue { .. }));
    }

    #[test]
    fn delta_resolves_cross_phase_prerequisites_and_dedups_write_status() {
        let ws_a = make_action("00-pre.yml", 1, "writeStatus", &[("status", "Prep")]);
        let stock = make_action("00-pre.yml", 2, "powerShell", &[("command", "StockValueCapture.ps1")]);
        let event_bk = make_action("00-pre.yml", 3, "powerShell", &[("command", "EventChannelBackup.ps1")]);
        let edge_prep = make_action(
            "00-pre.yml",
            4,
            "powerShell",
            &[("command", "RemoveEdge.ps1 -PrepareRuntime")],
        );
        let def_bk = make_action("00-pre.yml", 5, "powerShell", &[("command", "DefenderRunBackup.ps1")]);
        let ws_b = make_action("03-defender.yml", 6, "writeStatus", &[("status", "Prep")]);
        let def_act = make_action(
            r"Configuration\tweaks\03-defender.yml",
            7,
            "registryValue",
            &[("path", r"HKLM\Def"), ("value", "X"), ("type", "REG_DWORD"), ("data", "1")],
        );
        let ev_act = make_action(
            r"Configuration\tweaks\23-event-logging.yml",
            8,
            "registryValue",
            &[("path", r"HKLM\Ev"), ("value", "X"), ("type", "REG_DWORD"), ("data", "1")],
        );
        let edge_act = make_action(
            r"Configuration\tweaks\30-edge.yml",
            9,
            "registryValue",
            &[("path", r"HKLM\Edge"), ("value", "X"), ("type", "REG_DWORD"), ("data", "1")],
        );
        let net_act = make_action("20-net.yml", 10, "cmd", &[("command", "network.bat")]);

        let fps = vec![
            action_fingerprint(&def_act).unwrap(),
            action_fingerprint(&ev_act).unwrap(),
            action_fingerprint(&edge_act).unwrap(),
            action_fingerprint(&net_act).unwrap(),
        ];
        let loaded = test_loaded(
            vec![ws_a, stock, event_bk, edge_prep, def_bk, ws_b, def_act, ev_act, edge_act, net_act],
            &[],
        );
        let manifest = base_manifest(DeltaEntry {
            from_version: "0.831".to_string(),
            from_commit: "111".to_string(),
            requires_full_apply: false,
            known_options: Vec::new(),
            added_or_modified_fingerprints: fps,
            changed_executables: Vec::new(),
            changed_appx_groups: Vec::new(),
            removed_count: 0,
            cleanup_actions: Vec::new(),
        });

        let DeltaPlanResult::Delta { plan, .. } = make_delta_plan(&loaded, &manifest, "0.831", &[], &[], Some(26100))
        else {
            panic!("expected Delta");
        };
        let ws_count = plan
            .actions
            .iter()
            .filter(|p| matches!(p.action.kind, ActionKind::WriteStatus { .. }))
            .count();
        assert_eq!(ws_count, 1);
        assert_eq!(plan.actions.len(), 9);
    }

    #[test]
    fn delta_wallpaper_change_matches_setwallpaper_and_xcopy() {
        let a1 = make_action("a.yml", 1, "powerShell", &[("command", "SetWallpaper.ps1")]);
        let a2 = make_action("a.yml", 2, "cmd", &[("command", r#"xcopy "Windows" "%SystemRoot%" /E /Y"#)]);
        let a3 = make_action("a.yml", 3, "cmd", &[("command", "echo untouched")]);
        let loaded = test_loaded(vec![a1, a2, a3], &[]);
        let manifest = base_manifest(DeltaEntry {
            from_version: "0.831".to_string(),
            from_commit: "111".to_string(),
            requires_full_apply: false,
            known_options: Vec::new(),
            added_or_modified_fingerprints: Vec::new(),
            changed_executables: vec!["Windows/Web/Wallpaper/XOS/dark.png".to_string()],
            changed_appx_groups: Vec::new(),
            removed_count: 0,
            cleanup_actions: Vec::new(),
        });
        let DeltaPlanResult::Delta { plan, .. } = make_delta_plan(&loaded, &manifest, "0.831", &[], &[], Some(26100))
        else {
            panic!("expected Delta");
        };
        assert_eq!(plan.actions.len(), 2);
    }

    #[test]
    fn delta_fallback_cases() {
        let loaded = test_loaded(Vec::new(), &[]);
        let manifest = base_manifest(DeltaEntry {
            from_version: "0.831".to_string(),
            from_commit: "111".to_string(),
            requires_full_apply: true,
            known_options: Vec::new(),
            added_or_modified_fingerprints: Vec::new(),
            changed_executables: Vec::new(),
            changed_appx_groups: Vec::new(),
            removed_count: 0,
            cleanup_actions: Vec::new(),
        });
        assert!(matches!(
            make_delta_plan(&loaded, &manifest, "0.830", &[], &[], Some(26100)),
            DeltaPlanResult::FallbackFull { .. }
        ));
        assert!(matches!(
            make_delta_plan(&loaded, &manifest, "0.831", &[], &[], Some(26100)),
            DeltaPlanResult::FallbackFull { .. }
        ));
        let mut stale = base_manifest(DeltaEntry {
            from_version: "0.831".to_string(),
            from_commit: "111".to_string(),
            requires_full_apply: false,
            known_options: Vec::new(),
            added_or_modified_fingerprints: Vec::new(),
            changed_executables: Vec::new(),
            changed_appx_groups: Vec::new(),
            removed_count: 0,
            cleanup_actions: Vec::new(),
        });
        stale.target_version = "0.830".to_string();
        assert!(matches!(
            make_delta_plan(&loaded, &stale, "0.831", &[], &[], Some(26100)),
            DeltaPlanResult::FallbackFull { .. }
        ));

        let unmatched = base_manifest(DeltaEntry {
            from_version: "0.831".to_string(),
            from_commit: String::new(),
            requires_full_apply: false,
            known_options: Vec::new(),
            added_or_modified_fingerprints: vec!["deadbeefdeadbeefdeadbeef".to_string()],
            changed_executables: Vec::new(),
            changed_appx_groups: Vec::new(),
            removed_count: 0,
            cleanup_actions: Vec::new(),
        });
        assert!(matches!(
            make_delta_plan(&loaded, &unmatched, "0.831", &[], &[], Some(26100)),
            DeltaPlanResult::FallbackFull { .. }
        ));
    }

    #[test]
    fn parent_gates_change_action_fingerprint() {
        let base = make_action(
            "a.yml",
            1,
            "registryValue",
            &[("path", r"HKLM\A"), ("value", "V"), ("type", "REG_DWORD"), ("data", "1")],
        );
        let mut gated = base.clone();
        gated.parent_gates.push(crate::model::Gates {
            option: vec!["disable-defender".to_string()],
            options: Vec::new(),
            builds: vec![">=22631".to_string()],
        });
        assert_ne!(action_fingerprint(&base), action_fingerprint(&gated));
    }

    #[test]
    fn embedded_delta_manifest_matches_rust_fingerprints() {
        let loaded = payload::load_embedded().expect("embedded playbook");
        let manifest = load_embedded_delta_manifest().expect("embedded xos-deltas.json");
        assert_eq!(manifest.schema_version, 1);
        assert_eq!(manifest.target_version, loaded.conf.version);
        assert!(!manifest.entries.is_empty());

        let rust_fps: HashSet<String> = loaded
            .actions
            .iter()
            .filter_map(action_fingerprint)
            .collect();
        for entry in &manifest.entries {
            for fp in &entry.added_or_modified_fingerprints {
                assert!(
                    rust_fps.contains(fp),
                    "delta entry from {} has fingerprint {} not found in Rust embedded playbook",
                    entry.from_version,
                    fp
                );
            }
        }

        let defaults = crate::conf::default_options(&loaded.conf);
        let res_830 = make_delta_plan(&loaded, &manifest, "0.830", &defaults, &defaults, Some(26200));
        let DeltaPlanResult::Delta { plan: plan_830, summary: summary_830 } = res_830 else {
            panic!("expected Delta for 0.830 -> {}", loaded.conf.version);
        };
        assert!(!plan_830.actions.is_empty());
        assert!(summary_830.delta_actions > 0);
        assert!(
            summary_830.delta_actions < summary_830.full_actions / 5,
            "expected delta_actions ({}) < full_actions / 5 ({})",
            summary_830.delta_actions,
            summary_830.full_actions / 5
        );

        let res_819 = make_delta_plan(&loaded, &manifest, "0.819", &defaults, &defaults, Some(26200));
        let DeltaPlanResult::Delta { plan: plan_819, summary: summary_819 } = res_819 else {
            panic!("expected Delta for 0.819 -> {}", loaded.conf.version);
        };
        assert!(!plan_819.actions.is_empty());
        assert!(
            summary_819.delta_actions < summary_819.full_actions / 2,
            "expected delta_actions ({}) < full_actions / 2 ({})",
            summary_819.delta_actions,
            summary_819.full_actions / 2
        );
    }
}
