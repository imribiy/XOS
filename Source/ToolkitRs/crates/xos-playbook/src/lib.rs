pub mod cli;
pub mod conf;
pub mod delta;
pub mod exec;
pub mod host;
pub mod identity;
pub mod log;
pub mod model;
pub mod payload;
pub mod plan;
pub mod runner;
pub mod settings;
pub mod state;
pub mod sysinfo;
pub mod tasksched;
pub mod toolkit_setup;
pub mod wmi;
pub mod yaml;

pub use conf::{default_options, parse_conf, FeatureOption, FeaturePage, PageKind, PlaybookConf};
pub use delta::{
    action_fingerprint, load_delta_manifest, load_delta_manifest_for_source, load_embedded_delta_manifest,
    make_delta_plan, preview_delta, CleanupAction, DeltaEntry, DeltaManifest, DeltaPlanResult, DeltaPlanSummary,
    DELTA_MANIFEST_REL,
};
pub use model::{
    Action, ActionKind, AppxKind, AppxOp, ErrorAction, Gates, ParseError, ProcessSpec, RegKeyOp, RegType,
    RegValueOp, RunAs, ServiceOp,
};
pub use payload::{
    embedded_conf, embedded_file, embedded_files, extract_to, load, load_embedded, LoadedPlaybook, PayloadSource,
    APBX_PASSWORD,
};
pub use plan::{make_plan, render_text, summarize, Plan, PlannedAction};
pub use settings::{
    check_drift, classify_drift, delete_provenance, extract_disabled_services,
    extract_managed_settings, is_excluded_setting, merge_delta_provenance, provenance_path,
    read_provenance, repair_drift_items, tracked_bcd_count, tracked_extra_count,
    update_provenance_value, write_provenance, AppliedProvenance, DriftItem, DriftStatus,
    ManagedSetting, EMBEDDED_REGISTRY_DEFAULTS_TSV,
};
pub use yaml::{parse_bytes, parse_str, ParsedYaml};
