//! The importer reaches the 2Do format only through `crate::import::legacy`.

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
    allow_presence_check: bool,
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

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if self.allow_presence_check
            && call.method == "is_some"
            && call.args.is_empty()
            && let syn::Expr::MethodCall(prop) = call.receiver.as_ref()
            && prop.method == "prop"
            && prop.args.len() == 1
            && let Some(syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(name),
                ..
            })) = prop.args.first()
            && name.value() == "X-2DOAPP-METADATA"
        {
            self.visit_expr(&prop.receiver);
        } else {
            syn::visit::visit_expr_method_call(self, call);
        }
    }

    fn visit_lit_str(&mut self, l: &'ast syn::LitStr) {
        self.strings.push(l.value());
    }
}

/// Modules and functions whose old paths must stay absent.
const BANNED_SEQUENCES: [&[&str]; 2] = [&["model", "meta"], &["model", "meta_edit"]];
const BANNED_NAMES: &[&str] = &[
    "MetaJson",
    "meta_edit",
    "parse_metadata",
    "start_is_malformed",
    "parse_rrule",
    "complete_recurring",
    "next_due",
    "twodo_codes",
    "json_meta",
    "is_auto_alarm",
];

/// What `src` reaches that it may not: a path outside `crate::import::legacy` naming a banned module or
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
        let rooted = matches!(p.as_slice(), [a, b, c, ..] if a == "crate" && b == "import" && c == "legacy")
            || matches!(p.as_slice(), [a,b,..] if a == "super" && b == "legacy")
            || matches!(p.as_slice(), [a, ..] if a == "legacy");
        if rooted {
            continue;
        }
        let bad_seq = BANNED_SEQUENCES
            .iter()
            .any(|seq| p.windows(seq.len()).any(|w| w.iter().eq(seq.iter())));
        // A bare name is a local or an import already checked at its `use`; only a longer
        // path (or a use leaf) names a module.
        let bad_name = p.len() > 1 && p.iter().any(|s| BANNED_NAMES.contains(&s.as_str()));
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
        if f.starts_with(src().join("import/legacy"))
            || f.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("test_"))
        {
            continue;
        }
        let text = fs::read_to_string(&f).unwrap();
        // inspect.rs, convert.rs and verify.rs name the 2Do properties conversion removes.
        let named_properties = matches!(
            f.file_name().and_then(|n| n.to_str()),
            Some("inspect.rs" | "convert.rs" | "verify.rs")
        );
        let v = violations(&text, !named_properties);
        assert!(
            v.is_empty(),
            "{}: outside crate::import::legacy: {v:?}",
            f.display()
        );
    }
}

#[test]
fn the_boundary_check_sees_grouped_mixed_and_aliased_imports() {
    let bad = |src: &str| !violations(src, true).is_empty();
    // Permitted alone.
    assert!(!bad("use crate::import::legacy::{RRule, parse_rrule};"));
    assert!(!bad(
        "use crate::import::legacy; fn f() { legacy::next_due(); }"
    ));
    assert!(!bad(
        "fn f() { crate::import::legacy::complete_recurring(); }"
    ));
    // Forbidden alone, however it is spelled.
    assert!(bad("use crate::model::meta::Metadata;"));
    assert!(bad("use crate::model::{Task, meta::Metadata};"));
    assert!(!bad("use crate::model::repeat::{End, RRule};"));
    assert!(!bad("use crate::edit::complete::rule_text;"));
    assert!(!bad("use crate::model::task::read_alarms;"));
    assert!(bad("use crate::{edit::complete::next_due, ical};"));
    assert!(bad("use crate::model::task::parse_metadata as read;"));
    assert!(bad("use crate::model as m; fn f() { m::meta::parse(); }"));
    assert!(bad("fn f() { crate::edit::complete::next_due(); }"));
    assert!(bad("fn f() -> crate::model::meta::MetaFormat { todo!() }"));
    // One permitted path never exempts another, on one line or in one group.
    assert!(bad(
        "use crate::import::legacy::RRule; use crate::model::meta::Metadata;"
    ));
    assert!(bad("use crate::{legacy::RRule, model::meta::Metadata};"));
    assert!(bad(
        "fn f() { crate::import::legacy::next_due(crate::model::meta::x()); }"
    ));
    // A parent module aliased, globbed or reached through a macro argument.
    assert!(bad(
        "use crate::model as m; fn f() { m::repeat::parse_rrule(); }"
    ));
    assert!(bad(
        "use crate::edit as e; fn f() { e::complete::next_due(); }"
    ));
    assert!(bad(
        "use crate::model::*; fn f() { repeat::parse_rrule(); }"
    ));
    assert!(bad("use crate::edit::*; fn f() { complete::next_due(); }"));
    assert!(bad(
        "use crate::model::{self as m}; fn f() { m::task::parse_metadata(); }"
    ));
    assert!(bad(
        "fn f() { let _ = format!(\"{:?}\", crate::model::repeat::parse_rrule(1)); }"
    ));
    assert!(bad(
        "fn f() { assert!(crate::edit::complete::next_due(), \"x\"); }"
    ));
    assert!(!bad(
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
    let crates = src().parent().unwrap().parent().unwrap().to_path_buf();
    for entry in fs::read_dir(crates).unwrap() {
        let path = entry.unwrap().path().join("src");
        if path.is_dir() {
            rust_files(&path, &mut files);
        }
    }
    let import = src().join("import");
    assert!(import.join("legacy/mod.rs").is_file());
    assert!(!src().join("legacy.rs").exists());
    for name in ["meta.rs", "meta_edit.rs"] {
        assert!(!src().join("model").join(name).exists());
    }
    for f in files {
        if f.starts_with(&import) {
            continue;
        }
        let text = fs::read_to_string(&f).unwrap();
        let presence_only = f == src().join("model/own.rs");
        assert!(
            !reaches_legacy(&text, presence_only),
            "{} reaches the importer oracle or legacy properties",
            f.display()
        );
    }
}

fn reaches_legacy(text: &str, allow_presence_check: bool) -> bool {
    use syn::visit::Visit;
    let mut names = Names {
        allow_presence_check,
        ..Names::default()
    };
    names.visit_file(&syn::parse_file(text).unwrap());
    names.uses.iter().any(|p| p.iter().any(|n| n == "legacy"))
        || names.uses.iter().chain(&names.paths).any(|p| {
            p.iter().any(|name| {
                (p.len() > 1 && name == "legacy") || BANNED_NAMES.contains(&name.as_str())
            }) || BANNED_SEQUENCES
                .iter()
                .any(|seq| p.windows(seq.len()).any(|w| w.iter().eq(seq.iter())))
        })
        || names
            .strings
            .iter()
            .any(|s| s.contains("X-2DOAPP") || s.contains("<2Do Meta>"))
}

#[test]
fn legacy_paths_cannot_be_aliased_or_reexported() {
    let bad = |src| reaches_legacy(src, false);
    assert!(bad("pub use crate::import::{legacy as other};"));
    assert!(bad(
        "use crate::import as i; fn x() { i::legacy::next_due() }"
    ));
    assert!(bad("use crate::model::parse_metadata as read;"));
    assert!(bad(r#"fn x() { t.prop_mut("X-2DOAPP-METADATA"); }"#));
    assert!(!bad("fn x() { let _ = StorageFormat::Legacy; }"));
    assert!(!reaches_legacy(
        r#"fn x() { t.prop("X-2DOAPP-METADATA").is_some(); }"#,
        true
    ));
    assert!(reaches_legacy(
        r#"fn x() { t.prop("X-2DOAPP-METADATA").map(decode); }"#,
        true
    ));
}
