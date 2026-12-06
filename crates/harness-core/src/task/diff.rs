//! A step's diff split into files: what each file gained and lost. The
//! signs of weakened checks ([`super::weakened`]) and of things left behind
//! ([`super::leftovers`]) are read from it.

/// The header line of a file that is another git repository inside the
/// project: git records it as a link to a commit (mode 160000), not as files.
const GITLINK_MODE: &str = "new file mode 160000";

/// What the diff did to one file.
#[derive(Debug, Default)]
pub(super) struct FileDiff {
    /// The file inside the project, with `/`.
    pub(super) path: String,
    /// The step deleted it.
    pub(super) deleted: bool,
    /// It is another git repository (with its own `.git`) that the step added.
    pub(super) nested_repository: bool,
    /// The lines the step added, without the leading `+`.
    pub(super) added: Vec<String>,
    /// The lines the step removed, without the leading `-`.
    pub(super) removed: Vec<String>,
}

/// Splits a unified diff into files. Lines starting with `---` or `+++` are
/// file names only in the header of a file (before its first `@@`); inside a
/// hunk, an added `++i` shows as `+++i` and is content.
pub(super) fn parse(patch: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut in_header = false;
    for line in patch.lines() {
        if line.starts_with("diff ") {
            files.push(FileDiff::default());
            in_header = true;
            continue;
        }
        // `let ... else` skips lines before the first `diff` line.
        let Some(file) = files.last_mut() else {
            continue;
        };
        if line.starts_with("@@") {
            in_header = false;
        } else if in_header {
            read_header_line(file, line);
        } else if let Some(text) = line.strip_prefix('+') {
            file.added.push(text.to_string());
        } else if let Some(text) = line.strip_prefix('-') {
            file.removed.push(text.to_string());
        }
    }
    files
}

/// Takes the file's path from a `---` / `+++` header line. A deleted file
/// has `+++ /dev/null`, so its path comes from the `---` line.
fn read_header_line(file: &mut FileDiff, line: &str) {
    if line.starts_with(GITLINK_MODE) {
        file.nested_repository = true;
    } else if let Some(old) = line.strip_prefix("--- ") {
        if old != "/dev/null" {
            file.path = header_path(old);
        }
    } else if let Some(new) = line.strip_prefix("+++ ") {
        if new == "/dev/null" {
            file.deleted = true;
        } else {
            file.path = header_path(new);
        }
    }
}

/// `b/src/a.rs` becomes `src/a.rs`. Git puts a name with unusual characters
/// in quotes (`"b/caf\303\251.rs"`); the quotes are dropped, the escapes stay,
/// which is good enough for a name in a message.
fn header_path(text: &str) -> String {
    let text = text.trim_matches('"');
    text.strip_prefix("a/")
        .or_else(|| text.strip_prefix("b/"))
        .unwrap_or(text)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nested_repository_is_told_apart_from_a_plain_file() {
        let patch = "diff --git a/sub b/sub\nnew file mode 160000\nindex 0000000..ed02df0\n\
                     --- /dev/null\n+++ b/sub\n@@ -0,0 +1 @@\n+Subproject commit ed02df0\n\
                     diff --git a/a.txt b/a.txt\nnew file mode 100644\n--- /dev/null\n\
                     +++ b/a.txt\n@@ -0,0 +1 @@\n+hello\n";

        let files = parse(patch);

        let found: Vec<(&str, bool)> = files
            .iter()
            .map(|f| (f.path.as_str(), f.nested_repository))
            .collect();
        assert_eq!(found, [("sub", true), ("a.txt", false)]);
        assert_eq!(files[1].added, ["hello"]);
    }
}
