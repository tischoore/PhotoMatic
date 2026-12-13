//! initialize_photomatic_settings_db: resets PhotoMatic's central settings database
//! (%APPDATA%\Tischer\PhotoMatic\photomatic.sqlite3) and fills in the standard paper sizes.
//!
//! Usage: initialize_photomatic_settings_db [--yes]
//!   --yes   don't ask before resetting (for scripts)
//!
//! Exit codes: 0 done, 1 cancelled, 2 failed.

use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h" || a == "/?") {
        println!("Usage: initialize_photomatic_settings_db [--yes]");
        println!("Resets PhotoMatic's central settings database and fills in the standard paper sizes.");
        println!("  --yes   don't ask before resetting");
        return ExitCode::SUCCESS;
    }
    if let Some(unknown) = args.iter().find(|a| *a != "--yes") {
        eprintln!("Unknown option: {unknown} (try --help)");
        return ExitCode::from(2);
    }
    let assume_yes = !args.is_empty();
    let path = photomatic::settings_db_path();
    let code = run(&path, assume_yes, &mut io::stdin().lock(), &mut io::stdout(), &mut |path| photomatic::reset_settings_db(path));
    ExitCode::from(code)
}

/// Whether the answer to "Are you sure?" is YES (any case, surrounding spaces ignored).
fn confirmed(answer: &str) -> bool {
    answer.trim().eq_ignore_ascii_case("yes")
}

/// Explains, asks (unless `assume_yes`), then `reset`s the database at `path`. Returns the exit
/// code: 0 done, 1 cancelled, 2 failed.
fn run(
    path: &Path,
    assume_yes: bool,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
    reset: &mut dyn FnMut(&Path) -> Result<usize, String>,
) -> u8 {
    let _ = writeln!(output, "PhotoMatic settings database: {}", path.display());
    let _ = writeln!(output, "Resetting it erases the settings, Recent Projects, the design library and every paper size,");
    let _ = writeln!(output, "then fills in the standard paper sizes. Project files are not touched.");
    if !assume_yes {
        let _ = write!(output, "Are you sure? Type YES to continue: ");
        let _ = output.flush();
        let mut answer = String::new();
        if input.read_line(&mut answer).is_err() || !confirmed(&answer) {
            let _ = writeln!(output, "Cancelled; nothing was changed.");
            return 1;
        }
    }
    match reset(path) {
        Ok(count) => {
            let _ = writeln!(output, "Done: {count} paper sizes.");
            0
        }
        Err(err) => {
            let _ = writeln!(output, "Failed: {err}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_with(answer: &str, assume_yes: bool, result: Result<usize, String>) -> (u8, String, bool) {
        let mut called = false;
        let mut out = Vec::new();
        let code = run(Path::new(r"C:\x\photomatic.sqlite3"), assume_yes, &mut answer.as_bytes(), &mut out, &mut |_| {
            called = true;
            result.clone()
        });
        (code, String::from_utf8(out).unwrap(), called)
    }

    #[test]
    fn only_yes_confirms() {
        assert!(confirmed("YES\r\n"));
        assert!(confirmed(" yes "));
        assert!(!confirmed("y"));
        assert!(!confirmed(""));
        assert!(!confirmed("no"));
    }

    #[test]
    fn anything_but_yes_cancels_without_resetting() {
        let (code, out, called) = run_with("n\n", false, Ok(38));
        assert_eq!((code, called), (1, false));
        assert!(out.contains("Cancelled"));
        assert_eq!(run_with("", false, Ok(38)).0, 1, "no answer (end of input) cancels");
    }

    #[test]
    fn yes_or_the_flag_resets_and_reports_the_count() {
        let (code, out, called) = run_with("YES\n", false, Ok(38));
        assert_eq!((code, called), (0, true));
        assert!(out.contains("Done: 38 paper sizes."));
        assert_eq!(run_with("", true, Ok(38)).0, 0);
    }

    #[test]
    fn a_failed_reset_exits_with_2() {
        let (code, out, _) = run_with("yes\n", false, Err("locked".into()));
        assert_eq!(code, 2);
        assert!(out.contains("Failed: locked"));
    }

    #[test]
    fn resetting_a_real_database_gives_the_standard_paper_sizes() {
        let path = std::env::temp_dir().join(format!("photomatic-test-{}-init.sqlite3", std::process::id()));
        assert_eq!(photomatic::reset_settings_db(&path), Ok(photomatic::DEFAULT_PAPER_SIZE_COUNT));
        assert_eq!(photomatic::reset_settings_db(&path), Ok(38), "a second reset starts over");
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }
}
