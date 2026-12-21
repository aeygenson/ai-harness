//! The makers' install, update and remove commands, one for Linux and macOS and one for Windows.

/// A command for Linux and macOS, and one for Windows. `None`: the maker's
/// site says how.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Commands {
    /// The command for Linux and macOS.
    pub unix: Option<&'static str>,
    /// The command for Windows.
    pub windows: Option<&'static str>,
}

impl Commands {
    pub(super) const NONE: Self = Self {
        unix: None,
        windows: None,
    };

    /// The same command everywhere, such as `npm install -g …`.
    pub(super) const fn both(command: &'static str) -> Self {
        Self {
            unix: Some(command),
            windows: Some(command),
        }
    }

    /// The command for this computer's system. On Linux `npm install -g`
    /// installs into `~/.local`, which needs no `sudo`.
    pub fn here(&self) -> Option<String> {
        let command = harness_platform::program::on_this_system(self.unix, self.windows)?;
        Some(for_npm(
            command,
            harness_platform::program::npm_user_prefix(),
        ))
    }
}

/// `npm install -g …` with `--prefix "<prefix>"` when there is one.
pub(super) fn for_npm(command: &str, prefix: Option<&str>) -> String {
    match (command.strip_prefix("npm install -g "), prefix) {
        (Some(rest), Some(prefix)) => format!("npm install -g --prefix \"{prefix}\" {rest}"),
        _ => command.to_string(),
    }
}
