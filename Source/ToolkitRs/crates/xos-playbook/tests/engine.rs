use std::fs;
use std::path::PathBuf;
use xos_playbook::{
    default_options, extract_to, load, make_plan, parse_conf, parse_str, render_text, ActionKind, ErrorAction, PayloadSource,
    RunAs,
};

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn playbook_dir() -> PathBuf {
    crate_dir().join("..").join("..").join("..").join("Playbook")
}

fn golden(name: &str) -> PathBuf {
    crate_dir().join("tests").join("golden").join(name)
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn shipped_conf() -> xos_playbook::PlaybookConf {
    parse_conf(&fs::read(playbook_dir().join("playbook.conf")).unwrap()).unwrap()
}

fn shipped_version() -> String {
    let text = fs::read_to_string(playbook_dir().join("playbook.conf")).unwrap();
    let start = text.find("<Version>").unwrap() + "<Version>".len();
    let end = start + text[start..].find("</Version>").unwrap();
    text[start..end].trim().to_string()
}

fn shipped_yaml() -> Vec<u8> {
    fs::read(playbook_dir().join("Configuration").join("custom.yml")).unwrap()
}

fn versionless(text: &str) -> String {
    text.replace(&format!("XOS-Playbook-V{}", shipped_version()), "XOS-Playbook-V*")
}

fn lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

#[test]
fn custom_yml_equals_pyyaml_golden() {
    let loaded = load(&playbook_dir()).unwrap();
    let ours: Vec<serde_json::Value> = loaded
        .actions
        .iter()
        .map(|a| {
            let fields: serde_json::Map<String, serde_json::Value> = a
                .raw
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(versionless(v))))
                .collect();
            serde_json::json!({
                "tag": a.kind.tag(),
                "fields": fields,
            })
        })
        .collect();
    let expected: Vec<serde_json::Value> =
        serde_json::from_str(&versionless(&fs::read_to_string(golden("custom.yml.json")).unwrap())).unwrap();
    assert_eq!(ours.len(), expected.len());
    assert_eq!(ours.len(), 864);
    for (i, (a, b)) in ours.iter().zip(expected.iter()).enumerate() {
        assert_eq!(
            a,
            b,
            "action {} ({}:{}) differs from PyYAML",
            i + 1,
            loaded.actions[i].file,
            loaded.actions[i].line
        );
    }
}

#[test]
fn shipped_custom_yml_has_no_parse_warnings() {
    let loaded = load(&playbook_dir()).unwrap();
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

#[test]
fn action_lines_point_at_the_list_item() {
    let loaded = load(&playbook_dir()).unwrap();
    let mut cache: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    for a in &loaded.actions {
        let lines = cache.entry(a.file.clone()).or_insert_with(|| {
            let path = playbook_dir().join(&a.file);
            let raw = fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {}", path.display(), e));
            lf(raw.trim_start_matches('\u{feff}'))
                .lines()
                .map(|s| s.to_string())
                .collect()
        });
        let src = lines[a.line - 1].trim_start();
        assert!(
            src.starts_with(&format!("- !{}:", a.kind.tag())),
            "{}:{} is '{}' for {}",
            a.file,
            a.line,
            src,
            a.kind.tag()
        );
    }
}

#[test]
fn defaults_follow_the_spec() {
    let parsed = parse_str(
        "t.yml",
        "---\nactions:\n  - !cmd: {command: 'x'}\n  - !run: {exe: 'a.exe'}\n  - !powerShell: {command: 'p', errorAction: halt, weight: 7}\n  - !registryKey: {path: 'HKLM\\A'}\n",
    )
    .unwrap();
    match &parsed.actions[0].kind {
        ActionKind::Cmd { spec, .. } => {
            assert!(!spec.wait);
            assert_eq!(spec.runas, RunAs::TrustedInstaller);
        }
        _ => panic!(),
    }
    match &parsed.actions[1].kind {
        ActionKind::Run { spec, show_output, .. } => {
            assert!(spec.wait);
            assert!(*show_output);
        }
        _ => panic!(),
    }
    assert_eq!(parsed.actions[0].error_action, ErrorAction::Log);
    assert_eq!(parsed.actions[0].weight, 1);
    assert_eq!(parsed.actions[2].error_action, ErrorAction::Halt);
    assert_eq!(parsed.actions[2].weight, 7);
    assert!(matches!(
        parsed.actions[3].kind,
        ActionKind::RegistryKey {
            operation: xos_playbook::RegKeyOp::Delete,
            ..
        }
    ));
}

#[test]
fn unknown_keys_are_kept_and_warned() {
    let parsed = parse_str(
        "t.yml",
        "actions:\n  - !file: {path: 'C:\\x', bogus: 'y'}\n  - !status: {status: 'hi'}\n",
    )
    .unwrap();
    assert_eq!(parsed.actions[0].raw.get("bogus").map(String::as_str), Some("y"));
    assert_eq!(parsed.warnings.len(), 1);
    assert!(parsed.warnings[0].contains("t.yml:2"));
    assert_eq!(parsed.actions[1].kind.tag(), "writeStatus");
}

#[test]
fn unknown_tag_is_an_error_with_file_line_and_tag() {
    let err = parse_str("custom.yml", "---\nactions:\n  - !writeStatus: {status: 'a'}\n  - !frobnicate: {x: '1'}\n")
        .unwrap_err();
    assert_eq!(err.line, 4);
    assert_eq!(err.file, "custom.yml");
    let text = err.to_string();
    assert!(text.contains("custom.yml:4"), "{}", text);
    assert!(text.contains("!frobnicate"), "{}", text);
}

#[test]
fn bom_and_crlf_are_tolerated() {
    let text = "\u{feff}---\r\nactions:\r\n  - !powerShell:\r\n      command: >-\r\n        a\r\n        b\r\n      wait: true\r\n";
    let parsed = parse_str("t.yml", text).unwrap();
    assert_eq!(parsed.actions[0].raw["command"], "a b");
}

#[test]
fn conf_of_the_shipped_playbook() {
    let conf = shipped_conf();
    assert_eq!(conf.name, "XOS");
    assert_eq!(conf.version, shipped_version());
    assert!(conf.version.starts_with("0."));
    assert_eq!(conf.unique_id, "eba9e12d-9b6f-4ead-afd7-17fa2dd102cd");
    assert_eq!(conf.supported_builds, vec!["19045", "22631", "26200", "26300"]);
    assert_eq!(conf.requirements, vec!["DefenderToggled", "NoAntivirus"]);
    assert_eq!(conf.pages.len(), 7);
    assert_eq!(conf.upgradable_from, "any");
    assert_eq!(conf.pages[0].options[0].name, "disable-defender");
    assert_eq!(
        conf.pages[2].options[0].description,
        "Removes the Edge browser and shared WebView2 runtime. WebView2 can be reinstalled from XOS."
    );
    assert!(conf.pages[5].is_required);
    assert_eq!(
        default_options(&conf),
        vec![
            "disable-defender",
            "enable-uac",
            "remove-edge",
            "change-wallpaper",
            "disable-printing",
            "cleanup-taskbar",
            "remove-onedrive",
            "remove-teams",
            "remove-wsl",
            "remove-photos",
            "remove-ai",
            "remove-media-codecs",
            "remove-utilities",
            "remove-productivity",
            "remove-phone-link"
        ]
    );
}

#[test]
fn every_gate_names_an_option_of_playbook_conf() {
    let conf = shipped_conf();
    let known = conf.all_option_names();
    let loaded = load(&playbook_dir()).unwrap();
    let mut gated = 0;
    for a in &loaded.actions {
        for g in a.all_gates() {
            for name in g.option_names() {
                gated += 1;
                assert!(
                    known.contains(&name),
                    "{}:{} gates on unknown option '{}'",
                    a.file,
                    a.line,
                    name
                );
            }
        }
    }
    assert!(gated > 250);
}

#[test]
fn embedded_payload_extracts_and_loads() {
    let embedded = xos_playbook::load_embedded().unwrap();
    assert_eq!(embedded.conf.version, shipped_version());
    assert_eq!(embedded.actions.len(), 864);
    assert_eq!(embedded.entry, "Configuration\\custom.yml");
    let dir = scratch("embedded");
    extract_to(&PayloadSource::Embedded, &dir).unwrap();
    assert!(dir.join("Executables").join("XSudo.exe").is_file());
    assert!(!dir.join("Executables").join("XOS-Toolkit-Setup.exe").exists());
    let loaded = load(&dir).unwrap();
    assert_eq!(loaded.conf.version, shipped_version());
    assert_eq!(loaded.actions.len(), 864);
    assert_eq!(loaded.entry, "Configuration\\custom.yml");
    assert_eq!(
        fs::read(dir.join("Configuration").join("custom.yml")).unwrap(),
        shipped_yaml()
    );
    let folder = scratch("folder");
    extract_to(&PayloadSource::Folder(dir.clone()), &folder).unwrap();
    assert_eq!(load(&folder).unwrap().actions.len(), 864);
}

#[test]
fn plan_of_default_options_equals_golden() {
    let dir = scratch("plan");
    extract_to(&PayloadSource::Embedded, &dir).unwrap();
    let loaded = load(&dir).unwrap();
    let selected = default_options(&loaded.conf);
    let plan = make_plan(&loaded.actions, &loaded.conf, &selected, None, &loaded.warnings);
    let text = versionless(&render_text(&plan));
    let path = golden("plan-default.txt");
    if std::env::var_os("XOS_UPDATE_GOLDEN").is_some() {
        fs::write(&path, &text).unwrap();
    }
    let expected = lf(&fs::read_to_string(&path).unwrap());
    assert_eq!(text, expected);
    assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
    assert!(plan.included_count() > 400);
    assert!(plan.total_weight > 0);
    assert!(plan.to_json().contains("\"included\""));
}

#[test]
fn gating_table() {
    let conf = shipped_conf();
    let yaml = "actions:\n\
  - !writeStatus: {status: 'a'}\n\
  - !writeStatus: {status: 'b', option: 'x'}\n\
  - !writeStatus: {status: 'c', option: '!x'}\n\
  - !writeStatus: {status: 'd', options: ['x', 'y']}\n\
  - !writeStatus: {status: 'e', option: 'remove-edge', builds: ['>=22000', '!>26000']}\n\
  - !writeStatus: {status: 'f', option: 'nonexistent'}\n";
    let parsed = parse_str("t.yml", yaml).unwrap();
    let sel = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let included = |names: &[&str], build: Option<u64>| -> Vec<bool> {
        make_plan(&parsed.actions, &conf, &sel(names), build, &[])
            .actions
            .iter()
            .map(|p| p.included)
            .collect()
    };
    assert_eq!(included(&[], None), vec![true, false, true, false, false, false]);
    assert_eq!(included(&["x"], None), vec![true, true, false, true, false, false]);
    assert_eq!(included(&["y"], None), vec![true, false, true, true, false, false]);
    assert_eq!(
        included(&["remove-edge"], Some(22631)),
        vec![true, false, true, false, true, false]
    );
    assert_eq!(
        included(&["remove-edge"], Some(26100)),
        vec![true, false, true, false, false, false]
    );
    let plan = make_plan(&parsed.actions, &conf, &sel(&[]), None, &[]);
    assert!(plan.warnings.iter().any(|w| w.contains("nonexistent")));
}

#[test]
fn dotted_builds_and_list_values_are_refused() {
    for entry in ["22621.1265", "10.0.22631", ">=22000.1", "!>abc", ">="] {
        let yaml = format!("actions:\n  - !writeStatus: {{status: 'a', builds: ['{entry}']}}\n");
        let err = parse_str("t.yml", &yaml).err().unwrap_or_else(|| panic!("{entry} parsed"));
        assert!(err.to_string().contains("not a build number"), "{entry}: {err}");
    }
    let ok = "actions:\n  - !writeStatus: {status: 'a', builds: ['>= 22000', '!26100', '<=26300']}\n";
    assert!(parse_str("t.yml", ok).is_ok());
    let list_data = "actions:\n  - !registryValue: {path: 'HKLM\\\\SOFTWARE\\\\X', value: 'v', type: REG_MULTI_SZ, data: ['a', 'b']}\n";
    let err = parse_str("t.yml", list_data).err().expect("list-valued data parsed");
    assert!(err.to_string().contains("holds a list"), "{err}");
}

#[test]
fn repeated_warnings_are_listed_once() {
    let conf = shipped_conf();
    let yaml = "actions:\n  - !writeStatus: {status: 'a'}\n";
    let parsed = parse_str("t.yml", yaml).unwrap();
    let pw = vec!["w1".to_string(), "w2".to_string(), "w1".to_string()];
    let plan = make_plan(&parsed.actions, &conf, &[], None, &pw);
    assert_eq!(plan.warnings, vec!["w1".to_string(), "w2".to_string()]);
}

fn latest_release() -> Option<PathBuf> {
    let p = crate_dir()
        .join("..")
        .join("..")
        .join("..")
        .join("..")
        .join("Releases")
        .join("XOS V0.819.apbx");
    p.is_file().then_some(p)
}

#[test]
fn apbx_extracts_with_password_and_matches_source() {
    let Some(apbx) = latest_release() else {
        return;
    };
    let dir = scratch("apbx");
    extract_to(&PayloadSource::Apbx(apbx), &dir).unwrap();
    assert!(dir.join("Configuration").join("custom.yml").is_file());
    assert!(dir.join("Executables").join("XOS-Toolkit-Setup.exe").is_file());
    let loaded = load(&dir).unwrap();
    assert_eq!(loaded.conf.version, "0.819");
    assert_eq!(loaded.actions.len(), 824);
}

#[test]
fn seven_zip_is_refused() {
    let dir = scratch("sevenzip");
    let fake = dir.join("x.apbx");
    fs::write(&fake, [0x37u8, 0x7A, 0xBC, 0xAF, 0x27, 0x1C, 0, 4, 0, 0]).unwrap();
    let err = extract_to(&PayloadSource::Apbx(fake), &dir.join("out")).unwrap_err();
    assert!(err.to_string().contains("7z"), "{}", err);
}

#[test]
fn task_includes_expand_in_order_and_propagate_gates() {
    let dir = scratch("task-expand");
    fs::copy(playbook_dir().join("playbook.conf"), dir.join("playbook.conf")).unwrap();
    let cfg = dir.join("Configuration");
    fs::create_dir_all(cfg.join("sub")).unwrap();
    fs::write(
        cfg.join("custom.yml"),
        "---\nactions:\n  - !writeStatus: {status: 'first'}\n  - !task: {path: 'sub\\a.yml', option: 'remove-edge'}\n  - !writeStatus: {status: 'last'}\n",
    )
    .unwrap();
    fs::write(
        cfg.join("sub").join("a.yml"),
        "---\nactions:\n  - !writeStatus: {status: 'in-a'}\n  - !task: {path: 'sub/b.yml', option: 'remove-onedrive'}\n",
    )
    .unwrap();
    fs::write(
        cfg.join("sub").join("b.yml"),
        "---\nactions:\n  - !writeStatus: {status: 'in-b', builds: ['>=22000']}\n",
    )
    .unwrap();
    let loaded = load(&dir).unwrap();
    let statuses: Vec<&str> = loaded
        .actions
        .iter()
        .map(|a| match &a.kind {
            ActionKind::WriteStatus { status } => status.as_str(),
            _ => panic!("expected writeStatus"),
        })
        .collect();
    assert_eq!(statuses, vec!["first", "in-a", "in-b", "last"]);
    assert_eq!(loaded.actions[1].file, "Configuration\\sub\\a.yml");
    assert_eq!(loaded.actions[2].file, "Configuration\\sub\\b.yml");
    let sel = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let inc = |names: &[&str], build: u64| -> Vec<bool> {
        make_plan(&loaded.actions, &loaded.conf, &sel(names), Some(build), &[])
            .actions
            .iter()
            .map(|p| p.included)
            .collect()
    };
    assert_eq!(inc(&[], 22631), vec![true, false, false, true]);
    assert_eq!(inc(&["remove-edge"], 22631), vec![true, true, false, true]);
    assert_eq!(inc(&["remove-edge", "remove-onedrive"], 19045), vec![true, true, false, true]);
    assert_eq!(inc(&["remove-edge", "remove-onedrive"], 22631), vec![true, true, true, true]);
}

#[test]
fn task_includes_reject_cycles_and_traversal() {
    let dir = scratch("task-cycle");
    fs::copy(playbook_dir().join("playbook.conf"), dir.join("playbook.conf")).unwrap();
    let cfg = dir.join("Configuration");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(cfg.join("custom.yml"), "---\nactions:\n  - !task: {path: 'a.yml'}\n").unwrap();
    fs::write(cfg.join("a.yml"), "---\nactions:\n  - !task: {path: 'custom.yml'}\n").unwrap();
    let err = load(&dir).unwrap_err();
    assert!(format!("{:#}", err).contains("cyclic"), "{:#}", err);

    fs::write(cfg.join("custom.yml"), "---\nactions:\n  - !task: {path: '..\\playbook.conf'}\n").unwrap();
    let err = load(&dir).unwrap_err();
    assert!(format!("{:#}", err).contains("unsafe !task path"), "{:#}", err);
}
