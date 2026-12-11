//! The importer reaches the 2Do format only through `crate::legacy`.

use std::fs;
use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// Code with comments and string literals removed.
fn code(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or("");
        let mut in_str = false;
        for c in line.chars() {
            if c == '"' {
                in_str = !in_str;
            } else if !in_str {
                out.push(c);
            }
        }
        out.push('\n');
    }
    out
}

#[test]
fn importer_reaches_2do_only_through_legacy() {
    let mut files = Vec::new();
    rust_files(&src().join("import"), &mut files);
    assert!(!files.is_empty());
    let banned = [
        "model::meta",
        "meta_edit",
        "edit::complete",
        "tasks_from_calendar",
        "MetaJson",
        "X-2DOAPP",
    ];
    for f in files {
        let text = fs::read_to_string(&f).unwrap();
        // inspect.rs, convert.rs and verify.rs may name the 2Do properties conversion removes in strings.
        let text = if matches!(
            f.file_name().and_then(|n| n.to_str()),
            Some("inspect.rs" | "convert.rs" | "verify.rs")
        ) {
            code(&text)
        } else {
            text
        };
        for line in text.lines() {
            for b in banned {
                if line.contains(b) && !line.contains("crate::legacy::") {
                    panic!("{}: `{b}` outside crate::legacy: {line}", f.display());
                }
            }
        }
    }
}

#[test]
fn legacy_facade_names_are_used_only_by_the_importer() {
    let mut files = Vec::new();
    rust_files(&src(), &mut files);
    let import = src().join("import");
    let facade = src().join("legacy.rs");
    for f in files {
        if f.starts_with(&import) || f == facade {
            continue;
        }
        let text = fs::read_to_string(&f).unwrap();
        for line in text.lines() {
            let t = line.trim_start();
            if t.starts_with("//") {
                continue;
            }
            assert!(
                !line.contains("crate::legacy") && !line.contains("twydo_core::legacy"),
                "{} uses the legacy facade: {line}",
                f.display()
            );
        }
    }
}
