//! How the executable was started: command-line options and the start decision.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub uninstall: bool,
    pub quiet: bool,
    pub portable: bool,
}

/// Parses the command line; the first item (program name) and unknown options are ignored.
pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Args {
    let mut out = Args::default();
    for a in args.into_iter().skip(1) {
        match a.as_str() {
            "--uninstall" => out.uninstall = true,
            "--quiet" => out.quiet = true,
            "--portable" => out.portable = true,
            _ => {}
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    Uninstall { quiet: bool },
    Widget,
    Setup,
    OpenPickerInRunning,
}

/// What to do for these options, given whether this exe is the installed one and whether a widget
/// is already running.
pub fn decide(args: &Args, installed_exe: bool, running: bool) -> Start {
    if args.uninstall {
        Start::Uninstall { quiet: args.quiet }
    } else if args.portable {
        Start::Widget
    } else if !installed_exe {
        Start::Setup
    } else if running {
        Start::OpenPickerInRunning
    } else {
        Start::Widget
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_args_flags() {
        assert_eq!(parse_args(v(&["app.exe"])), Args::default());
        assert_eq!(parse_args(Vec::new()), Args::default());
        assert_eq!(parse_args(v(&["app.exe", "--uninstall"])), Args { uninstall: true, ..Args::default() });
        assert_eq!(
            parse_args(v(&["app.exe", "--uninstall", "--quiet"])),
            Args { uninstall: true, quiet: true, portable: false }
        );
        assert_eq!(parse_args(v(&["app.exe", "--portable"])), Args { portable: true, ..Args::default() });
        // Unknown options and the program name are ignored (even if it looks like a flag).
        assert_eq!(parse_args(v(&["--uninstall", "--bogus", "x"])), Args::default());
    }

    #[test]
    fn decide_table() {
        let none = Args::default();
        // Not installed: setup, whether or not a widget runs.
        assert_eq!(decide(&none, false, false), Start::Setup);
        assert_eq!(decide(&none, false, true), Start::Setup);
        // Installed: widget, or ask the running one to open the picker.
        assert_eq!(decide(&none, true, false), Start::Widget);
        assert_eq!(decide(&none, true, true), Start::OpenPickerInRunning);
        // Portable runs in place.
        let portable = Args { portable: true, ..none };
        for (i, r) in [(false, false), (false, true), (true, false), (true, true)] {
            assert_eq!(decide(&portable, i, r), Start::Widget);
        }
        // Uninstall wins over everything.
        let un = Args { uninstall: true, ..none };
        let unq = Args { uninstall: true, quiet: true, portable: true };
        for (i, r) in [(false, false), (false, true), (true, false), (true, true)] {
            assert_eq!(decide(&un, i, r), Start::Uninstall { quiet: false });
            assert_eq!(decide(&unq, i, r), Start::Uninstall { quiet: true });
        }
    }
}
