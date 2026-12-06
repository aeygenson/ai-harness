//! Rules from AGENTS.md that a program can check, so they hold without
//! anyone reading the text: every module says what it is for, files stay
//! short, OS-specific code stays in `harness-platform`, the engine stays
//! free of `tokio` and UI, Russian text goes through the translations, and
//! there are no emoji in the code.
//!
//! The checks read the source as plain text, line by line. "Production code"
//! is everything in `crates/*/src` before the file's first `#[cfg(test)]` at
//! the start of a line; files that are whole test modules (`tests.rs`, a
//! `tests/` folder) and the test-only crate `harness-fake` are left out.

#![cfg(test)]

use std::fs;
use std::path::{Path, PathBuf};

/// AGENTS.md: at most about 300 lines of production code per file.
const MAX_CODE_LINES: usize = 300;

/// Files that were already longer than [`MAX_CODE_LINES`] when this check
/// came in, with their size then. They may shrink but not grow; once one is
/// split below the limit, take it out of this list.
const LONG_FILES: &[(&str, usize)] = &[
    ("crates/harness-tui/src/tabs/tasks/runner.rs", 373),
    ("crates/harness-tui/src/tabs/tasks/run.rs", 355),
    ("crates/harness-cli/src/tasks.rs", 347),
    ("crates/harness-agents/src/adapters/mock.rs", 318),
    ("crates/harness-tui/src/app/mouse.rs", 316),
    ("crates/harness-core/src/plugins/ops/mod.rs", 303),
];

/// The only files whose production code may hold Russian letters: the
/// translations, and the table that maps a Russian keyboard layout to keys.
const RUSSIAN_ALLOWED: &[&str] = &[
    "crates/harness-tui/src/ui/i18n.rs",
    "crates/harness-tui/src/ui/keys.rs",
];

/// Crates the engine must not use (AGENTS.md: `harness-core` has no `tokio`
/// and no UI). Tests of the engine may still use them.
const NOT_IN_CORE: &[&str] = &["tokio", "ratatui", "crossterm"];

/// The workspace root: two folders above this crate.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every `.rs` file under `dir`, as paths relative to the workspace root
/// with `/` between folders (the same on Windows).
fn rust_files(dir: &Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let relative = path.strip_prefix(root()).unwrap();
            let parts: Vec<_> = relative.iter().map(|p| p.to_string_lossy()).collect();
            found.push(parts.join("/"));
        }
    }
}

/// The source files of every crate (`crates/*/src`), sorted.
fn source_files() -> Vec<String> {
    let mut found = Vec::new();
    for krate in fs::read_dir(root().join("crates")).unwrap() {
        let src = krate.unwrap().path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut found);
        }
    }
    found.sort();
    found
}

/// Is the whole file test code?
fn is_test_file(path: &str) -> bool {
    path.ends_with("/tests.rs")
        || path.contains("/src/tests/")
        || path.starts_with("crates/harness-fake/")
}

/// The file's production lines: everything before its test module.
fn production_lines(path: &str) -> Vec<String> {
    let text = fs::read_to_string(root().join(path)).unwrap();
    text.lines()
        .take_while(|line| !line.starts_with("#[cfg(test)]"))
        .map(str::to_string)
        .collect()
}

/// Lines that count towards the size limit: not blank, not a comment.
fn code_lines(lines: &[String]) -> usize {
    lines
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .count()
}

/// Does the text hold a Russian (Cyrillic) letter?
fn has_russian(text: &str) -> bool {
    text.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
}

/// Does the text hold an emoji? The TUI's own marks (`✓`, `✗`, `●`, `→`,
/// box drawing) are below this range, so they stay allowed.
fn has_emoji(text: &str) -> bool {
    text.chars()
        .any(|c| ('\u{1F000}'..='\u{1FAFF}').contains(&c) || c == '\u{FE0F}')
}

/// Does the line switch code on or off by operating system?
fn is_os_cfg(line: &str) -> bool {
    let line = line.trim();
    (line.starts_with("#[cfg") || line.contains("cfg!("))
        && ["unix", "windows", "target_os", "target_family"]
            .iter()
            .any(|os| line.contains(os))
}

/// Fails with every problem found, one per line, or passes when there is none.
fn assert_none(rule: &str, problems: &[String]) {
    assert!(
        problems.is_empty(),
        "{rule} (AGENTS.md):\n{}",
        problems.join("\n")
    );
}

#[test]
fn every_module_starts_with_a_doc_comment() {
    let problems: Vec<String> = source_files()
        .into_iter()
        .filter(|path| {
            let text = fs::read_to_string(root().join(path)).unwrap();
            let first = text.lines().find(|line| !line.trim().is_empty());
            !first.is_some_and(|line| line.starts_with("//!"))
        })
        .collect();
    assert_none("Every module starts with a `//!` comment", &problems);
}

#[test]
fn production_code_stays_short() {
    let mut problems = Vec::new();
    for path in source_files().iter().filter(|p| !is_test_file(p)) {
        let lines = code_lines(&production_lines(path));
        let known = LONG_FILES.iter().find(|(long, _)| long == path);
        match known {
            Some((_, size)) if lines > *size => problems.push(format!(
                "{path}: {lines} lines of code, it may not grow past {size}; split it"
            )),
            Some(_) if lines <= MAX_CODE_LINES => problems.push(format!(
                "{path}: {lines} lines now, take it out of LONG_FILES"
            )),
            None if lines > MAX_CODE_LINES => problems.push(format!(
                "{path}: {lines} lines of code, more than {MAX_CODE_LINES}; split it by topic"
            )),
            _ => {}
        }
    }
    assert_none(
        "At most about 300 lines of production code per file",
        &problems,
    );
}

#[test]
fn os_specific_code_stays_in_harness_platform() {
    let mut problems = Vec::new();
    for path in source_files().iter().filter(|p| !is_test_file(p)) {
        if path.starts_with("crates/harness-platform/") {
            continue;
        }
        for (number, line) in production_lines(path).iter().enumerate() {
            if is_os_cfg(line) {
                problems.push(format!("{path}:{}: {}", number + 1, line.trim()));
            }
        }
    }
    assert_none(
        "`#[cfg(unix)]`, `#[cfg(windows)]` and the like only in harness-platform or tests",
        &problems,
    );
}

#[test]
fn russian_text_goes_through_the_translations() {
    let mut problems = Vec::new();
    for path in source_files().iter().filter(|p| !is_test_file(p)) {
        if RUSSIAN_ALLOWED.contains(&path.as_str()) {
            continue;
        }
        for (number, line) in production_lines(path).iter().enumerate() {
            if has_russian(line) {
                problems.push(format!("{path}:{}: {}", number + 1, line.trim()));
            }
        }
    }
    assert_none(
        "Comments are in English; Russian text for the user goes into ui/i18n.rs",
        &problems,
    );
}

#[test]
fn no_emoji_in_the_code() {
    let mut problems = Vec::new();
    for path in source_files() {
        let text = fs::read_to_string(root().join(&path)).unwrap();
        for (number, line) in text.lines().enumerate() {
            if has_emoji(line) {
                problems.push(format!("{path}:{}", number + 1));
            }
        }
    }
    assert_none("No emoji in code or comments", &problems);
}

#[test]
fn the_engine_does_not_use_tokio_or_ui_crates() {
    let text = fs::read_to_string(root().join("crates/harness-core/Cargo.toml")).unwrap();
    let manifest: toml::Table = toml::from_str(&text).unwrap();
    let dependencies = manifest["dependencies"].as_table().unwrap();
    let problems: Vec<String> = NOT_IN_CORE
        .iter()
        .filter(|name| dependencies.contains_key(**name))
        .map(|name| format!("crates/harness-core/Cargo.toml: {name}"))
        .collect();
    assert_none("harness-core has no tokio and no UI", &problems);
}

#[test]
fn the_checks_recognise_what_they_look_for() {
    assert!(has_russian("// привет"));
    assert!(!has_russian("// hello ✓ ✗ ● →"));
    assert!(has_emoji("// done \u{1F680}"));
    assert!(!has_emoji("✓ ✗ ● → ┌─┐ ◐"));
    assert!(is_os_cfg("    #[cfg(windows)]"));
    assert!(is_os_cfg("if cfg!(target_os = \"macos\") {"));
    assert!(!is_os_cfg("#[cfg(test)]"));
    let lines = ["// a comment", "", "fn main() {}", "    //! doc"].map(String::from);
    assert_eq!(code_lines(&lines), 1);
}
