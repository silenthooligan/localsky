// No view reads the clock itself.
//
// A page is drawn twice: by the server, then by the program in the browser,
// which starts from the server's values and has to build the same tree.
// `timefmt::now_epoch` answers both with the same second until the browser has
// taken the page over. A view that asks the machine instead is right on both
// sides and still different, now and then, on the minute or at midnight.

//
// The other way round, `timefmt::now_epoch` is for views only. On the server it
// belongs to the page being drawn on that thread, and a controller or a source
// that asked it could get a page's second in place of the present one.

use std::path::Path;

fn rust_files(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

/// The source with every test module blanked, so the code after one is read
/// too and the line numbers stay. The brace that closes a top-level module
/// stands alone at the start of its line.
fn without_test_modules(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut before = "";
    let mut inside = false;
    for line in text.lines() {
        inside |= matches!(
            before,
            "#[cfg(test)]" | "#[cfg(all(test, feature = \"ssr\"))]"
        ) && line.starts_with("mod ")
            && line.ends_with('{');
        if !inside {
            out.push_str(line);
        }
        out.push('\n');
        inside &= line != "}";
        before = line;
    }
    out
}

/// The lines outside comments and test modules that `wrong` is true for.
fn lines(files: &[std::path::PathBuf], wrong: impl Fn(&str) -> bool) -> String {
    let mut found = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(file).unwrap().replace("\r\n", "\n");
        let shipped = without_test_modules(&text);
        for (at, line) in shipped.lines().enumerate() {
            let code = line.trim_start();
            if !code.starts_with("//") && wrong(code) {
                found.push(format!("{}:{}: {code}", file.display(), at + 1));
            }
        }
    }
    found.join("\n")
}

/// Every source file, the views first and the rest second.
fn sources() -> (Vec<std::path::PathBuf>, Vec<std::path::PathBuf>) {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let shared = ["timefmt.rs", "first_frame.rs"].map(|name| src.join(name));
    files.retain(|file| !shared.contains(file));
    files
        .into_iter()
        .partition(|file| file.starts_with(src.join("components")) || *file == src.join("app.rs"))
}

#[test]
fn code_after_a_test_module_is_read() {
    let text = "one\n#[cfg(test)]\nmod tests {\n    fn a() {}\n}\ntwo\n";
    assert_eq!(without_test_modules(text), "one\n#[cfg(test)]\n\n\n\ntwo\n");
}

#[test]
fn views_take_the_time_from_the_page() {
    let (views, _) = sources();
    assert!(views.len() > 50, "found only {} views", views.len());
    let own_clock = lines(&views, |code| {
        code.contains("Utc::now(") || code.contains("Local::now(")
    });
    assert!(
        own_clock.is_empty(),
        "use crate::timefmt::now_epoch():\n{own_clock}"
    );
}

#[test]
fn only_views_take_the_time_from_the_page() {
    let (_, server) = sources();
    assert!(server.len() > 100, "found only {} files", server.len());
    let page_clock = lines(&server, |code| {
        code.contains("timefmt::now_epoch(") || code.contains("timefmt::today_in_tz(")
    });
    assert!(
        page_clock.is_empty(),
        "use chrono::Utc::now():\n{page_clock}"
    );
}
