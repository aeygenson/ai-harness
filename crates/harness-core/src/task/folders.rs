//! Comparing two folder paths that git or the user may spell differently.

use std::path::{Path, PathBuf};

/// Do `a` and `b` name the same folder? Both are resolved first.
///
/// Git may give a path in another spelling than the harness: `/private/tmp`
/// for `/tmp` on macOS, `/` instead of `\` on Windows, or in full instead of
/// relative to the project (Claude Code's sandbox can cause that by leaving
/// a `commondir` file in `.git`). When either path cannot be resolved (a
/// folder that is gone, a network drive `canonicalize` fails on, on
/// Windows), the paths are compared as written, so two spellings of one
/// folder then count as different: that errs on the side of stopping.
pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    resolved(a) == resolved(b)
}

/// `path` with links, `.` and `..` resolved, or as written when that fails.
///
/// Resolve a path when it is noted, not only when it is compared: a link put
/// in its place later must not make it name another folder.
pub(crate) fn resolved(path: &Path) -> PathBuf {
    path.canonicalize()
        .unwrap_or_else(|_cannot| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_spellings_of_one_folder_are_the_same() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();

        assert!(same_folder(dir.path(), &dir.path().join("sub").join("..")));
        assert!(!same_folder(dir.path(), &dir.path().join("sub")));
    }

    #[test]
    fn missing_folders_are_compared_as_written() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone");

        assert!(same_folder(&gone, &gone));
        assert!(!same_folder(
            &gone,
            &dir.path().join("x").join("..").join("gone")
        ));
    }
}
