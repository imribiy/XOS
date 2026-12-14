use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const EXCLUDED: &[&str] = &["Executables/XOS-Toolkit-Setup.exe"];

fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = read.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            println!("cargo:rerun-if-changed={}", path.display());
            walk(&path, base, out);
        } else if path.is_file() {
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if !EXCLUDED.contains(&rel.as_str()) {
                out.push((rel, path));
            }
        }
    }
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let playbook = manifest.join("..").join("..").join("..").join("Playbook");
    let playbook = fs::canonicalize(&playbook).unwrap_or(playbook);
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", playbook.display());

    let mut files = Vec::new();
    let conf = playbook.join("playbook.conf");
    if conf.is_file() {
        println!("cargo:rerun-if-changed={}", conf.display());
        files.push(("playbook.conf".to_string(), conf));
    }
    for sub in ["Configuration", "Executables"] {
        let dir = playbook.join(sub);
        println!("cargo:rerun-if-changed={}", dir.display());
        walk(&dir, &playbook, &mut files);
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    let mut code = String::from("pub static EMBEDDED_FILES: &[(&str, &[u8])] = &[\n");
    for (rel, path) in &files {
        let abs = path.to_string_lossy().replace('\\', "/");
        let abs = abs.strip_prefix("//?/").unwrap_or(&abs).to_string();
        code.push_str(&format!("    ({:?}, include_bytes!({:?})),\n", rel, abs));
    }
    code.push_str("];\n");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("embedded.rs");
    fs::write(out, code).unwrap();
}
