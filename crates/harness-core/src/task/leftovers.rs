//! Things a step left in the project that nobody should commit: another git
//! repository inside it (a generator that ran `git init`), and the output of
//! a build or a package manager (`target/`, `node_modules/` ...).
//!
//! The developer's skill used to ask for both in words; the step's own
//! commit shows whether it happened, so the harness says so as a fact (see
//! [`crate::task::weakened`]). They are read from the step's diff.

use crate::task::diff::FileDiff;
use crate::task::weakened::{sign, Kind, Sign};

/// Folders that only a build, a test run or a package manager fills, in
/// several ecosystems. A file inside one of them is not source code. Names
/// that are also common for source (`build/`, `dist/`, `bin/`) are left out.
const BUILD_FOLDERS: &[&str] = &[
    "target",        // Rust (Cargo), Java (Maven)
    "node_modules",  // JavaScript, TypeScript
    ".venv",         // Python
    "venv",          // Python
    "__pycache__",   // Python
    ".pytest_cache", // Python
    ".mypy_cache",   // Python
    ".gradle",       // Java, Kotlin (Gradle)
    ".next",         // JavaScript (Next.js)
    "obj",           // C# (.NET)
];

/// The signs of another repository and of build output among the step's files.
pub(super) fn signs(files: &[FileDiff]) -> Vec<Sign> {
    let mut signs: Vec<Sign> = files
        .iter()
        .filter(|file| file.nested_repository)
        .map(|file| sign(Kind::NestedRepository, &file.path, 1))
        .collect();
    // One sign per build folder with the number of its files: a committed
    // `node_modules/` holds thousands of them.
    let mut folders: Vec<Sign> = Vec::new();
    for file in files.iter().filter(|file| !file.deleted) {
        let Some(folder) = build_folder(&file.path) else {
            continue;
        };
        match folders.iter_mut().find(|known| known.path == folder) {
            Some(known) => known.lines += 1,
            None => folders.push(sign(Kind::BuildOutput, folder, 1)),
        }
    }
    signs.extend(folders);
    signs
}

/// The start of `path` up to and including its first build folder
/// (`web/node_modules` for `web/node_modules/a/b.js`), or `None`.
fn build_folder(path: &str) -> Option<&str> {
    let mut end = 0;
    // The last part is the file's own name, not a folder.
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        parts.peek()?;
        end += part.len();
        if BUILD_FOLDERS.contains(&part) {
            return Some(&path[..end]);
        }
        end += 1; // the `/`
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn added(path: &str) -> FileDiff {
        FileDiff {
            path: path.to_string(),
            added: vec!["x".to_string()],
            ..FileDiff::default()
        }
    }

    #[test]
    fn a_build_folder_is_found_at_any_depth_but_not_as_a_file_name() {
        assert_eq!(build_folder("target/debug/app"), Some("target"));
        assert_eq!(
            build_folder("web/node_modules/left-pad/index.js"),
            Some("web/node_modules")
        );
        assert_eq!(build_folder("src/target.rs"), None);
        assert_eq!(build_folder("docs/target"), None);
        assert_eq!(build_folder("src/targets/a.rs"), None);
    }

    #[test]
    fn committed_build_output_is_one_sign_per_folder_with_its_file_count() {
        let files = [
            added("node_modules/a/index.js"),
            added("node_modules/b/index.js"),
            added("src/app.py"),
            added("svc/__pycache__/app.cpython-312.pyc"),
        ];

        let found = signs(&files);

        assert_eq!(
            found,
            [
                sign(Kind::BuildOutput, "node_modules", 2),
                sign(Kind::BuildOutput, "svc/__pycache__", 1)
            ]
        );
    }

    #[test]
    fn removing_build_output_is_not_a_sign() {
        let removed = FileDiff {
            path: "target/debug/app".to_string(),
            deleted: true,
            ..FileDiff::default()
        };

        assert_eq!(signs(&[removed]), []);
    }

    #[test]
    fn another_repository_is_a_sign() {
        let nested = FileDiff {
            path: "app".to_string(),
            nested_repository: true,
            ..FileDiff::default()
        };

        let found = signs(&[nested]);

        assert_eq!(found, [sign(Kind::NestedRepository, "app", 1)]);
    }
}
