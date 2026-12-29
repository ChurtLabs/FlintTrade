//! Command-line options.

use std::path::PathBuf;

use crate::{logbook, settings};

/// The help text.
pub const USAGE: &str = "\
flinttrade-desk [options]

FlintTrade's native desk. Practice and Live both need a connected broker.

  --bench <seconds>   redraw every frame for this long, print frame timing, exit
  --continuous        redraw every frame without exiting (shows the worst case)
  --layout <file>     layout file (default: in your config folder)
  --reset-layout      ignore the saved layout and start from the default
  --workspace <dir>   the FlintTrade workspace whose PIN locks the desk
                      (default: FLINTTRADE_WORKSPACE_DIR, FLINTTRADE_HOME,
                      then FlintTrade's own folder)
  --log <file>        log file (default: desk.log in your log folder)
  --no-tray           no tray icon: closing the window asks to quit
  --gpu-info          print the graphics adapter the desk would draw with, exit
  --kit-shell         draw the main window's frame and dock with GPUI Kit
                      instead of NSH (the widgets stay as they are)
  --help              show this text
";

/// What the command line asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Run for this many seconds, print frame timing and exit.
    pub bench: Option<f64>,
    /// Redraw every frame.
    pub continuous: bool,
    /// The layout file. The look file sits beside it.
    pub layout: PathBuf,
    /// Start from the default layout.
    pub reset_layout: bool,
    /// The workspace whose PIN locks the desk; `None` finds it as
    /// FlintTrade does.
    pub workspace: Option<PathBuf>,
    /// The log file.
    pub log: PathBuf,
    /// No tray icon: closing the window asks to quit.
    pub no_tray: bool,
    /// Print the graphics adapter and exit.
    pub gpu_info: bool,
    /// Draw the main window's shell with NSH (`crate::nsh_shell`), as the
    /// desk does unless `--kit-shell` asks for GPUI Kit's.
    pub nsh_shell: bool,
}

/// Why the options were not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionsError {
    /// `--help` was asked for.
    Help,
    /// The command line was wrong; the text says how.
    Invalid(String),
}

impl std::fmt::Display for OptionsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Help => f.write_str("help asked for"),
            Self::Invalid(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for OptionsError {}

/// Reads the options from `args`, without the program name. `default_layout`
/// is used when `--layout` is not given, and `default_log` when `--log` is
/// not.
///
/// # Errors
///
/// [`OptionsError::Help`] for `--help`, [`OptionsError::Invalid`] for
/// anything it cannot read.
pub fn parse(
    args: impl IntoIterator<Item = String>,
    default_layout: PathBuf,
    default_log: PathBuf,
) -> Result<Options, OptionsError> {
    let mut o = Options {
        bench: None,
        continuous: false,
        layout: default_layout,
        reset_layout: false,
        workspace: None,
        log: default_log,
        no_tray: false,
        gpu_info: false,
        nsh_shell: true,
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .ok_or_else(|| OptionsError::Invalid(format!("{name} needs a value")))
        };
        let bad =
            |name: &str, e: &dyn std::fmt::Display| OptionsError::Invalid(format!("{name}: {e}"));
        match arg.as_str() {
            "--bench" => {
                let seconds: f64 = value("--bench")?.parse().map_err(|e| bad("--bench", &e))?;
                if !(seconds.is_finite() && seconds > 0.0) {
                    return Err(bad("--bench", &"must be a positive number of seconds"));
                }
                o.bench = Some(seconds);
            }
            "--continuous" => o.continuous = true,
            "--layout" => o.layout = PathBuf::from(value("--layout")?),
            "--reset-layout" => o.reset_layout = true,
            "--workspace" => o.workspace = Some(PathBuf::from(value("--workspace")?)),
            "--log" => o.log = PathBuf::from(value("--log")?),
            "--no-tray" => o.no_tray = true,
            "--gpu-info" => o.gpu_info = true,
            // What asked for NSH's shell while it was a trial still does.
            "--nsh-shell" => o.nsh_shell = true,
            "--kit-shell" => o.nsh_shell = false,
            "--help" | "-h" => return Err(OptionsError::Help),
            other => return Err(OptionsError::Invalid(format!("unknown option {other}"))),
        }
    }
    Ok(o)
}

/// Reads the process's own command line.
///
/// # Errors
///
/// As [`parse`].
pub fn from_env() -> Result<Options, OptionsError> {
    parse(
        std::env::args().skip(1),
        settings::default_layout_path(),
        logbook::default_log_path(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Options, OptionsError> {
        parse(
            args.iter().map(|a| (*a).to_owned()),
            PathBuf::from("default.json"),
            PathBuf::from("desk.log"),
        )
    }

    #[::core::prelude::v1::test]
    fn defaults() {
        let o = read(&[]).expect("options");
        assert_eq!(o.layout, PathBuf::from("default.json"));
        assert!(o.bench.is_none() && !o.continuous && !o.reset_layout);
        assert!(o.workspace.is_none());
        assert_eq!(o.log, PathBuf::from("desk.log"));
        assert!(!o.no_tray && !o.gpu_info);
        // NSH's shell unless GPUI Kit's is asked for.
        assert!(o.nsh_shell);
    }

    #[::core::prelude::v1::test]
    fn every_option_reads() {
        let o = read(&[
            "--bench",
            "20",
            "--continuous",
            "--layout",
            "x.json",
            "--reset-layout",
            "--workspace",
            "/tmp/ws",
            "--log",
            "/tmp/desk.log",
            "--no-tray",
            "--gpu-info",
            "--kit-shell",
        ])
        .expect("options");
        assert_eq!(o.bench, Some(20.0));
        assert_eq!(o.layout, PathBuf::from("x.json"));
        assert!(o.continuous && o.reset_layout);
        assert_eq!(o.workspace, Some(PathBuf::from("/tmp/ws")));
        assert_eq!(o.log, PathBuf::from("/tmp/desk.log"));
        assert!(o.no_tray && o.gpu_info && !o.nsh_shell);
        assert!(read(&["--nsh-shell"]).expect("options").nsh_shell);
    }

    #[::core::prelude::v1::test]
    fn mistakes_are_refused() {
        assert_eq!(read(&["--help"]), Err(OptionsError::Help));
        for args in [
            &["--bench"][..],
            &["--bench", "-1"],
            // The old example market's options are gone.
            &["--seed", "7"],
            &["--tick-ms", "10"],
            &["--workspace"],
            &["--log"],
            &["--live"],
        ] {
            assert!(
                matches!(read(args), Err(OptionsError::Invalid(_))),
                "{args:?}"
            );
        }
    }
}
