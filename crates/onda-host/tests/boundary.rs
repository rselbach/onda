//! Enforces that portable core crates stay free of `#[cfg(target_os` gates.

use std::fs;
use std::path::Path;

const PORTABLE_CRATES: &[&str] = &[
    "crates/onda-domain",
    "crates/onda-app",
    "crates/onda-adapters",
    "crates/onda-asr",
    "crates/onda-audio",
    "crates/onda-cleanup",
    "crates/onda-history",
    "crates/onda-models",
];

fn non_test_code(source: &str) -> &str {
    let mut offset = 0;
    let lines: Vec<&str> = source.split_inclusive('\n').collect();
    for pair in lines.windows(2) {
        let first = pair[0].trim();
        let second = pair[1].trim();
        if first == "#[cfg(test)]" && second.starts_with("mod ") && second.ends_with('{') {
            return &source[..offset];
        }
        offset += pair[0].len();
    }
    source
}

fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).expect("readable src dir") {
        let path = entry.expect("readable entry").path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn portable_crates_contain_no_target_os_branches() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut violations = Vec::new();
    for rel in PORTABLE_CRATES {
        let src = root.join(rel).join("src");
        let mut files = Vec::new();
        collect_rs_files(&src, &mut files);
        for file in files {
            let text = fs::read_to_string(&file).expect("readable source");
            let code = non_test_code(&text);
            if code.contains("cfg(target_os") || code.contains("target_os =") {
                violations.push(file.strip_prefix(&root).unwrap().display().to_string());
            }
        }
    }
    assert!(
        violations.is_empty(),
        "portable crates must not branch on target_os (use Platform or Ports): {violations:?}"
    );
}
