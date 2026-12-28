// The pages and what they share do not name the server's modules (#323). The
// lowest group is a crate of its own, so the compiler refuses it there. Pages
// and server are one crate, and code behind the feature `ssr` could name both;
// this test keeps the direction. What a page needs from the server's stores is
// declared in `first_frame` and filled in `page_data`.

use localsky::engine::clock::{code_only, without_tests};
use std::path::{Path, PathBuf};

const PAGES: [&str; 5] = [
    "app",
    "components",
    "first_frame",
    "other_pages",
    "push_client",
];
/// What the pages and the server both use.
const HELPERS: [&str; 4] = ["base", "docs", "install_facts", "timefmt"];

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

/// The modules that a file declares behind the feature `ssr`.
fn server_modules(declared_in: &Path, under: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut gated = false;
    for line in read(declared_in).lines() {
        let declared = line
            .trim_start_matches("pub ")
            .strip_prefix("mod ")
            .and_then(|rest| rest.strip_suffix(';'));
        if line == "#[cfg(feature = \"ssr\")]" {
            gated = true;
        } else if let Some(name) = declared {
            if gated {
                found.push(format!("{under}{name}"));
            }
            gated = false;
        } else if !line.starts_with("//") && !line.starts_with("#[") {
            gated = false;
        }
    }
    found
}

/// Every path after `crate::`, with the braces of a `use` written out.
fn named(code: &str) -> Vec<String> {
    let mut all = Vec::new();
    let mut rest = code;
    while let Some(at) = rest.find("crate::") {
        rest = &rest[at + "crate::".len()..];
        branch(rest, "", &mut all);
    }
    all
}

/// One branch of a `use`. Returns the text after it.
fn branch<'a>(text: &'a str, before: &str, all: &mut Vec<String>) -> &'a str {
    let text = text.trim_start();
    if let Some(mut inner) = text.strip_prefix('{') {
        loop {
            inner = branch(inner, before, all);
            // Over an `as` name to the next branch or the end.
            let Some(stop) = inner.find([',', '}']) else {
                return "";
            };
            let ends = inner[stop..].starts_with('}');
            inner = inner[stop + 1..].trim_start();
            if ends {
                return inner;
            }
            if let Some(after) = inner.strip_prefix('}') {
                return after;
            }
        }
    }
    let end = text
        .find(|c: char| !c.is_alphanumeric() && c != '_')
        .unwrap_or(text.len());
    let path = format!("{before}{}", &text[..end]);
    match text[end..].strip_prefix("::") {
        Some(next) if next.starts_with(|c: char| c == '{' || c == '_' || c.is_alphabetic()) => {
            branch(next, &format!("{path}::"), all)
        }
        _ => {
            all.push(path);
            &text[end..]
        }
    }
}

fn rust_files(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).expect("a folder of the source") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

/// The program's part of a file: no comments, no words in quotes, and not its
/// tests, wherever they stand.
fn code(path: &Path) -> String {
    code_only(&without_tests(&read(path)))
}

/// A part of the server named without `crate::` in front, which a file can do
/// after `use crate::config;`.
fn named_short(code: &str, part: &str) -> bool {
    code.match_indices(part).any(|(at, _)| {
        let before = &code[..at];
        let starts = !before.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == ':');
        starts && code[at + part.len()..].starts_with("::")
    })
}

#[test]
fn the_pages_do_not_name_the_server() {
    let src = src();
    let mut server = server_modules(&src.join("lib.rs"), "");
    for shared in ["config", "engine", "tempest"] {
        let parts = server_modules(&src.join(shared).join("mod.rs"), &format!("{shared}::"));
        assert!(!parts.is_empty(), "{shared} has parts of the server");
        server.extend(parts);
    }
    for known in ["persistence", "controllers", "api", "config::loader"] {
        assert!(server.iter().any(|m| m == known), "{known} in {server:?}");
    }

    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let (mut read_files, mut wrong) = (0, Vec::new());
    for path in files {
        let place = path.strip_prefix(&src).unwrap();
        let first = place.iter().next().unwrap().to_string_lossy();
        let module = first.trim_end_matches(".rs");
        let page = PAGES.contains(&module);
        if !page && !HELPERS.contains(&module) {
            continue;
        }
        read_files += 1;
        let code = code(&path);
        for part in server.iter().filter(|m| m.contains("::")) {
            if named_short(&code, part) {
                wrong.push(format!("{}: {part}", place.display()));
            }
        }
        for name in named(&code) {
            let within = |m: &str| name == m || name.starts_with(&format!("{m}::"));
            if server.iter().any(|m| within(m)) || (!page && PAGES.iter().any(|m| within(m))) {
                wrong.push(format!("{}: crate::{name}", place.display()));
            }
        }
    }
    assert!(
        read_files > 100,
        "only {read_files} files of the pages read"
    );
    assert!(
        wrong.is_empty(),
        "these name a group above their own:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn a_use_is_read_with_all_its_branches() {
    let code = "use crate::api::info;\nuse crate::{\n    auth::{self, hash as h, users::*},\n    base,\n};\nlet x = crate::persistence::open();";
    assert_eq!(
        named(code),
        [
            "api::info",
            "auth::self",
            "auth::hash",
            "auth::users",
            "base",
            "persistence::open"
        ]
    );
}

#[test]
fn a_part_of_the_server_is_found_without_its_full_path() {
    let short = |code: &str| named_short(code, "config::loader");
    assert!(short("use crate::config;\nlet c = config::loader::load();"));
    assert!(!short("let c = my_config::loader::load();"));
    assert!(!short("let c = other::config::loader::load();"));
    assert!(!short("let c = config::loader_name;"));
}
