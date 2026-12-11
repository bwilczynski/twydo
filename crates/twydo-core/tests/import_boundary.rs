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

/// The paths a source file names, as segments: every leaf of every `use` tree (groups
/// flattened), the aliases and globs they introduce, every path in the code and in the
/// arguments of macro invocations (parsed as expressions, best effort), and the strings.
#[derive(Default)]
struct Names {
    /// Every leaf of a use tree, full path.
    uses: Vec<Vec<String>>,
    /// `alias -> full path` for `use a::b as c` and plain `use a::b` (`b -> a::b`).
    aliases: Vec<(String, Vec<String>)>,
    /// The prefixes of `use a::b::*`.
    globs: Vec<Vec<String>>,
    paths: Vec<Vec<String>>,
    strings: Vec<String>,
}

fn flatten(tree: &syn::UseTree, prefix: &mut Vec<String>, names: &mut Names) {
    match tree {
        syn::UseTree::Path(p) => {
            prefix.push(p.ident.to_string());
            flatten(&p.tree, prefix, names);
            prefix.pop();
        }
        syn::UseTree::Name(n) => {
            let mut v = prefix.clone();
            if n.ident != "self" {
                v.push(n.ident.to_string());
            }
            if let Some(last) = v.last().cloned() {
                names.aliases.push((last, v.clone()));
            }
            names.uses.push(v);
        }
        syn::UseTree::Rename(r) => {
            let mut v = prefix.clone();
            if r.ident != "self" {
                v.push(r.ident.to_string());
            }
            names.aliases.push((r.rename.to_string(), v.clone()));
            names.uses.push(v);
        }
        syn::UseTree::Glob(_) => {
            names.globs.push(prefix.clone());
            names.uses.push(prefix.clone());
        }
        syn::UseTree::Group(g) => {
            for t in &g.items {
                flatten(t, prefix, names);
            }
        }
    }
}

impl<'ast> syn::visit::Visit<'ast> for Names {
    fn visit_item_use(&mut self, i: &'ast syn::ItemUse) {
        let mut names = Names::default();
        flatten(&i.tree, &mut Vec::new(), &mut names);
        self.uses.extend(names.uses);
        self.aliases.extend(names.aliases);
        self.globs.extend(names.globs);
    }

    fn visit_path(&mut self, p: &'ast syn::Path) {
        self.paths
            .push(p.segments.iter().map(|s| s.ident.to_string()).collect());
        syn::visit::visit_path(self, p);
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        self.visit_path(&m.path);
        let args = m.parse_body_with(
            syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated,
        );
        if let Ok(args) = args {
            for e in &args {
                self.visit_expr(e);
            }
        }
    }

    fn visit_lit_str(&mut self, l: &'ast syn::LitStr) {
        self.strings.push(l.value());
    }
}

/// Module sequences and names only the legacy facade may reach.
const BANNED_SEQUENCES: [&[&str]; 4] = [
    &["model", "meta"],
    &["model", "repeat"],
    &["model", "task"],
    &["edit", "complete"],
];
const BANNED_NAMES: [&str; 3] = ["meta_edit", "MetaJson", "tasks_from_calendar"];

/// What `src` reaches that it may not: a path outside `crate::legacy` naming a banned module or
/// name (a use leaf anywhere in a group, an alias target, a path in code), or, when
/// `strings`, a string literal naming a 2Do property.
fn violations(src: &str, strings: bool) -> Vec<String> {
    use syn::visit::Visit;
    let file = syn::parse_file(src).expect("a Rust file");
    let mut names = Names::default();
    names.visit_file(&file);
    let mut out = Vec::new();
    // Every path as written and as an alias or a glob makes it: `m::repeat::X` after
    // `use crate::model as m`, `repeat::X` after `use crate::model::*`.
    let mut all: Vec<Vec<String>> = names.uses.clone();
    for p in &names.paths {
        all.push(p.clone());
        for (alias, target) in &names.aliases {
            if p.first() == Some(alias) {
                all.push(target.iter().chain(p[1..].iter()).cloned().collect());
            }
        }
        for g in &names.globs {
            all.push(g.iter().chain(p.iter()).cloned().collect());
        }
    }
    for p in &all {
        let rooted = matches!(p.as_slice(), [a, b, ..] if a == "crate" && b == "legacy")
            || matches!(p.as_slice(), [a, ..] if a == "legacy");
        if rooted {
            continue;
        }
        let bad_seq = BANNED_SEQUENCES
            .iter()
            .any(|seq| p.windows(seq.len()).any(|w| w.iter().eq(seq.iter())));
        // A bare name is a local or an import already checked at its `use`; only a longer
        // path (or a use leaf) names a module.
        let bad_name = p.len() > 1
            && p.iter()
                .any(|s| BANNED_NAMES.contains(&s.as_str()) || s == "meta");
        if bad_seq || bad_name {
            let text = p.join("::");
            if !out.contains(&text) {
                out.push(text);
            }
        }
    }
    if strings {
        out.extend(
            names
                .strings
                .iter()
                .filter(|s| s.contains("X-2DOAPP"))
                .map(|s| format!("\"{s}\"")),
        );
    }
    out
}

#[test]
fn importer_reaches_2do_only_through_legacy() {
    let mut files = Vec::new();
    rust_files(&src().join("import"), &mut files);
    assert!(!files.is_empty());
    for f in files {
        let text = fs::read_to_string(&f).unwrap();
        // inspect.rs, convert.rs and verify.rs name the 2Do properties conversion removes.
        let named_properties = matches!(
            f.file_name().and_then(|n| n.to_str()),
            Some("inspect.rs" | "convert.rs" | "verify.rs")
        );
        let v = violations(&text, !named_properties);
        assert!(
            v.is_empty(),
            "{}: outside crate::legacy: {v:?}",
            f.display()
        );
    }
}

#[test]
fn the_boundary_check_sees_grouped_mixed_and_aliased_imports() {
    let bad = |src: &str| !violations(src, true).is_empty();
    // Permitted alone.
    assert!(!bad("use crate::legacy::{RRule, parse_rrule};"));
    assert!(!bad("use crate::legacy; fn f() { legacy::next_due(); }"));
    assert!(!bad("fn f() { crate::legacy::complete_recurring(); }"));
    // Forbidden alone, however it is spelled.
    assert!(bad("use crate::model::meta::Metadata;"));
    assert!(bad("use crate::model::{Task, meta::Metadata};"));
    assert!(bad("use crate::model::repeat::{End, RRule};"));
    assert!(bad("use crate::{edit::complete::next_due, ical};"));
    assert!(bad("use crate::model::task::tasks_from_calendar as read;"));
    assert!(bad("use crate::model as m; fn f() { m::meta::parse(); }"));
    assert!(bad("fn f() { crate::edit::complete::next_due(); }"));
    assert!(bad("fn f() -> crate::model::meta::MetaFormat { todo!() }"));
    // One permitted path never exempts another, on one line or in one group.
    assert!(bad(
        "use crate::legacy::RRule; use crate::model::meta::Metadata;"
    ));
    assert!(bad("use crate::{legacy::RRule, model::meta::Metadata};"));
    assert!(bad(
        "fn f() { crate::legacy::next_due(crate::model::meta::x()); }"
    ));
    // A parent module aliased, globbed or reached through a macro argument.
    assert!(bad("use crate::model as m; fn f() { m::repeat::parse(); }"));
    assert!(bad(
        "use crate::edit as e; fn f() { e::complete::next_due(); }"
    ));
    assert!(bad("use crate::model::*; fn f() { repeat::parse(); }"));
    assert!(bad("use crate::edit::*; fn f() { complete::next_due(); }"));
    assert!(bad(
        "use crate::model::{self as m}; fn f() { m::task::tasks_from_calendar(); }"
    ));
    assert!(bad(
        "fn f() { let _ = format!(\"{:?}\", crate::model::repeat::parse(1)); }"
    ));
    assert!(bad(
        "fn f() { assert!(crate::edit::complete::next_due(), \"x\"); }"
    ));
    assert!(bad(
        "fn f(x: u8) { assert!(matches!(x, crate::model::repeat::Freq::Daily)); }"
    ));
    assert!(!bad("use crate::model as m; fn f() { m::Task::new(); }"));
    assert!(!bad("use crate::model::*; fn f() { let _ = Task::new(); }"));
    // Comments and unrelated model paths are not code that reaches the format.
    assert!(!bad(
        "// use crate::model::meta::Metadata;\nuse crate::model::{Status, Task};"
    ));
    assert!(!bad("/// see model::meta\nfn f() {}"));
    // A string naming a 2Do property, where that is not allowed.
    assert!(bad("fn f() -> &'static str { \"X-2DOAPP-METADATA\" }"));
    assert!(violations("fn f() -> &'static str { \"X-2DOAPP-METADATA\" }", false).is_empty());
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
