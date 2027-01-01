//! Command-line flags for app lifecycle control.

use hypercolor_macos_owner::MACOS_APP_BESIDE_UPDATE_ARGUMENT;

/// Parsed app lifecycle arguments.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AppArgs {
    /// Start the main window hidden.
    pub start_minimized: bool,
    /// Show the already-running app instance.
    pub show: bool,
    /// Ask the already-running app instance to quit.
    pub quit: bool,
    /// Connect at once although an update of this app is still open. Only its
    /// updater passes this, once the new daemon answers.
    pub beside_update: bool,
}

impl AppArgs {
    /// Parse process arguments.
    ///
    /// Unknown arguments are ignored so forwarded OS/runtime flags do not block
    /// app startup.
    #[must_use]
    pub fn parse<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut parsed = Self::default();

        for arg in args {
            match arg.as_ref() {
                "--minimized" | "--hidden" => parsed.start_minimized = true,
                "--show" => parsed.show = true,
                "--quit" => parsed.quit = true,
                MACOS_APP_BESIDE_UPDATE_ARGUMENT => parsed.beside_update = true,
                _ => {}
            }
        }

        parsed
    }

    /// Parse the current process arguments.
    #[must_use]
    pub fn parse_env() -> Self {
        Self::parse(std::env::args().skip(1))
    }
}
