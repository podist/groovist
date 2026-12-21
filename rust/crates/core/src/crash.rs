// SPDX-License-Identifier: MIT
//! Crash reports kept on the phone (PRV-9): Rust panics (through [`install`]) and JVM
//! exceptions (Kotlin calls [`record`]) become text files in one directory, which the app
//! keeps out of backups. Nothing is sent anywhere; the user can export them to a file.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// At most this many reports are kept; older ones are deleted when a new one is written.
pub const KEEP: usize = 20;

/// Where a crash came from; part of the report's file name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Rust,
    Jvm,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Rust => "rust",
            Kind::Jvm => "jvm",
        }
    }
}

/// One stored report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The file name: `<unix ms>-<kind>.txt`, so names sort by time.
    pub name: String,
    pub text: String,
}

/// Writes every later Rust panic in this process to `dir` (created if needed), then runs
/// the panic hook that was there before (the default one prints it).
pub fn install(dir: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let mut body = format!(
            "thread '{}' panicked at {}:\n{}\n",
            thread.name().unwrap_or("<unnamed>"),
            info.location()
                .map_or_else(|| "an unknown place".to_owned(), ToString::to_string),
            panic_message(info.payload()),
        );
        let _ = write!(
            body,
            "\nbacktrace:\n{}",
            std::backtrace::Backtrace::force_capture()
        );
        // Nothing to do if it can't be written: the process is going down anyway.
        let _ = record(&dir, Kind::Rust, &body);
        previous(info);
    }));
}

/// The text a panic was raised with.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    if let Some(s) = payload.downcast_ref::<&str>() {
        s
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s
    } else {
        "(no message)"
    }
}

/// Stores one report of `kind` with the app version and time on top, and deletes the
/// oldest beyond [`KEEP`].
///
/// # Errors
/// If the directory or file can't be written.
pub fn record(dir: &Path, kind: Kind, body: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let kind = kind.as_str();
    let text = format!(
        "groovist {} ({kind}), at {ms} ms since 1970\n\n{body}",
        crate::version()
    );
    let (path, mut file) = create_new(dir, ms, kind)?;
    file.write_all(text.as_bytes())?;
    drop(file);
    let reports = names(dir)?;
    for old in reports.iter().take(reports.len().saturating_sub(KEEP)) {
        let _ = std::fs::remove_file(dir.join(old));
    }
    Ok(path)
}

/// Creates `<ms>-<kind>.txt`, or with `-1`, `-2`... if taken: two crashes in one millisecond
/// (two threads, or Rust and the JVM) keep separate files. `create_new` makes the check and
/// the creation one step, so two writers can't both get the same name.
fn create_new(dir: &Path, ms: u128, kind: &str) -> std::io::Result<(PathBuf, std::fs::File)> {
    let mut n = 0;
    loop {
        let name = if n == 0 {
            format!("{ms:013}-{kind}.txt")
        } else {
            format!("{ms:013}-{kind}-{n}.txt")
        };
        let path = dir.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Report file names, oldest first. A missing directory has none.
fn names(dir: &Path) -> std::io::Result<Vec<String>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| Path::new(n).extension().is_some_and(|e| e == "txt"))
        .collect();
    names.sort();
    Ok(names)
}

/// How many reports are stored.
///
/// # Errors
/// If the directory can't be read.
pub fn count(dir: &Path) -> std::io::Result<usize> {
    Ok(names(dir)?.len())
}

/// The stored reports, newest first.
///
/// # Errors
/// If the directory or a report can't be read.
pub fn reports(dir: &Path) -> std::io::Result<Vec<Report>> {
    names(dir)?
        .into_iter()
        .rev()
        .map(|name| {
            // Lossy: a report cut off mid-character by the dying process still reads.
            let text = String::from_utf8_lossy(&std::fs::read(dir.join(&name))?).into_owned();
            Ok(Report { name, text })
        })
        .collect()
}

/// Every report in one text, newest first, for the user to export.
///
/// # Errors
/// If a report can't be read.
pub fn export(dir: &Path) -> std::io::Result<String> {
    let mut out = String::new();
    for r in reports(dir)? {
        let _ = write!(out, "===== {}\n{}\n\n", r.name, r.text.trim_end());
    }
    Ok(out)
}

/// Deletes every report.
///
/// # Errors
/// If a report can't be deleted.
pub fn clear(dir: &Path) -> std::io::Result<()> {
    for name in names(dir)? {
        std::fs::remove_file(dir.join(name))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("groovist-crash-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn no_directory_means_no_reports() {
        let dir = temp_dir("none");
        assert_eq!(reports(&dir).unwrap(), []);
        assert_eq!(export(&dir).unwrap(), "");
        clear(&dir).unwrap();
    }

    #[test]
    fn records_list_newest_first_and_export_together() {
        let dir = temp_dir("list");
        let first = record(&dir, Kind::Jvm, "java.lang.IllegalStateException: one").unwrap();
        let second = record(&dir, Kind::Rust, "two").unwrap();
        assert!(
            first
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .ends_with("-jvm.txt")
        );
        let all = reports(&dir).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].name, second.file_name().unwrap().to_str().unwrap());
        assert!(
            all[0]
                .text
                .starts_with(&format!("groovist {} (rust)", crate::version()))
        );
        assert!(
            all[1]
                .text
                .ends_with("java.lang.IllegalStateException: one")
        );
        let text = export(&dir).unwrap();
        let (a, b) = (text.find("two").unwrap(), text.find("one").unwrap());
        assert!(a < b, "newest first: {text}");
        assert!(text.starts_with("===== "));
        clear(&dir).unwrap();
        assert_eq!(reports(&dir).unwrap(), []);
    }

    #[test]
    fn keeps_only_the_newest() {
        let dir = temp_dir("keep");
        std::fs::create_dir_all(&dir).unwrap();
        // Older reports than any real one, so the new one sorts last.
        for i in 0..KEEP + 3 {
            std::fs::write(dir.join(format!("{i:013}-jvm.txt")), "old").unwrap();
        }
        std::fs::write(dir.join("notes.md"), "not a report").unwrap();
        record(&dir, Kind::Rust, "new").unwrap();
        let all = reports(&dir).unwrap();
        assert_eq!(all.len(), KEEP);
        assert!(all[0].text.ends_with("new"));
        assert_eq!(all[KEEP - 1].name, format!("{:013}-jvm.txt", 4));
        assert!(dir.join("notes.md").exists());
    }

    #[test]
    fn same_millisecond_reports_dont_overwrite() {
        let dir = temp_dir("same");
        std::fs::create_dir_all(&dir).unwrap();
        let (a, _) = create_new(&dir, 7, "rust").unwrap();
        let (b, _) = create_new(&dir, 7, "rust").unwrap();
        let (c, _) = create_new(&dir, 7, "rust").unwrap();
        assert_eq!(a, dir.join("0000000000007-rust.txt"));
        assert_eq!(b, dir.join("0000000000007-rust-1.txt"));
        assert_eq!(c, dir.join("0000000000007-rust-2.txt"));
    }

    #[test]
    fn a_cut_off_report_still_reads_and_counts() {
        let dir = temp_dir("cut");
        std::fs::create_dir_all(&dir).unwrap();
        // Ends partway through a two-byte character.
        std::fs::write(dir.join("0000000000001-rust.txt"), b"panicked: caf\xc3").unwrap();
        record(&dir, Kind::Jvm, "fine").unwrap();
        assert_eq!(count(&dir).unwrap(), 2);
        let text = export(&dir).unwrap();
        assert!(text.contains("panicked: caf\u{fffd}"), "{text}");
        assert!(text.contains("fine"));
    }

    #[test]
    fn a_panic_is_recorded_with_its_message_and_place() {
        let dir = temp_dir("hook");
        install(dir.clone());
        let result = std::thread::Builder::new()
            .name("crasher".to_owned())
            .spawn(|| panic!("deliberate test panic"))
            .unwrap()
            .join();
        // Back to the default hook, so other tests' panics aren't written here.
        drop(std::panic::take_hook());
        assert!(result.is_err());
        let all = reports(&dir).unwrap();
        let report = all
            .iter()
            .find(|r| r.text.contains("deliberate test panic"))
            .expect("the panic's report");
        assert!(report.name.ends_with("-rust.txt"));
        assert!(
            report.text.contains("thread 'crasher' panicked at"),
            "{}",
            report.text
        );
        assert!(report.text.contains("crash.rs"), "{}", report.text);
        assert!(report.text.contains("backtrace:"), "{}", report.text);
    }

    #[test]
    fn unreadable_directory_is_an_error() {
        let dir = temp_dir("file");
        std::fs::write(&dir, "a file, not a directory").unwrap();
        assert!(reports(&dir).is_err());
        assert!(count(&dir).is_err());
        assert!(record(&dir, Kind::Rust, "x").is_err());
        std::fs::remove_file(&dir).unwrap();
    }

    #[test]
    fn panic_messages() {
        assert_eq!(panic_message(&"static"), "static");
        assert_eq!(panic_message(&"owned".to_owned()), "owned");
        assert_eq!(panic_message(&42), "(no message)");
    }
}
