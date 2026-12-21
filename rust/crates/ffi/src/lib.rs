// SPDX-License-Identifier: MIT
//! The UniFFI surface Kotlin calls (the only bridge to Rust). Thin: each function hands
//! straight to `groovist-core`.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use groovist_core::db::{Db, DbError};

uniffi::setup_scaffolding!();

/// The app's version.
#[uniffi::export]
#[must_use]
pub fn version() -> String {
    groovist_core::version().to_owned()
}

/// Where the app keeps its files.
#[derive(uniffi::Record)]
pub struct AppConfig {
    /// For `userdata.db`: the backed-up files directory.
    pub userdata_dir: String,
    /// For `library.db`: the no-backup files directory.
    pub library_dir: String,
}

/// A failure Kotlin sees as `AppException`, with the message to show.
#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum AppError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("file: {0}")]
    Io(#[from] std::io::Error),
}

/// Writes every later Rust panic to `dir` as a crash report (PRV-9). Call first thing, before
/// creating [`App`]. `dir` should be out of backups (the no-backup directory).
#[uniffi::export]
pub fn install_crash_capture(dir: String) {
    groovist_core::crash::install(PathBuf::from(dir));
}

/// Stores a JVM crash report (an uncaught exception's stack trace) in `dir`.
///
/// # Errors
/// If it can't be written.
#[uniffi::export]
pub fn record_jvm_crash(dir: String, body: &str) -> Result<(), AppError> {
    groovist_core::crash::record(&PathBuf::from(dir), groovist_core::crash::Kind::Jvm, body)?;
    Ok(())
}

/// How many crash reports `dir` holds.
///
/// # Errors
/// If the directory can't be read.
#[uniffi::export]
pub fn crash_report_count(dir: String) -> Result<u32, AppError> {
    let n = groovist_core::crash::count(&PathBuf::from(dir))?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// Every crash report in one text, newest first, for the user to save to a file.
///
/// # Errors
/// If a report can't be read.
#[uniffi::export]
pub fn export_crash_reports(dir: String) -> Result<String, AppError> {
    Ok(groovist_core::crash::export(&PathBuf::from(dir))?)
}

/// Deletes every crash report in `dir`.
///
/// # Errors
/// If one can't be deleted.
#[uniffi::export]
pub fn clear_crash_reports(dir: String) -> Result<(), AppError> {
    Ok(groovist_core::crash::clear(&PathBuf::from(dir))?)
}

/// The app's Rust side: one per process, made by the Application.
#[derive(uniffi::Object)]
pub struct App {
    db: Mutex<Db>,
}

#[uniffi::export]
impl App {
    /// Opens the databases, creating and migrating them as needed.
    ///
    /// # Errors
    /// If a database can't be opened, or is newer than this build (a restored backup).
    #[uniffi::constructor]
    pub fn new(config: AppConfig) -> Result<Self, AppError> {
        let db = Db::open(
            &PathBuf::from(config.userdata_dir),
            &PathBuf::from(config.library_dir),
        )?;
        Ok(Self { db: Mutex::new(db) })
    }

    /// A stored setting; null if never set.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn setting(&self, key: &str) -> Result<Option<String>, AppError> {
        Ok(self.db().setting(key)?)
    }

    /// Stores a setting.
    ///
    /// # Errors
    /// If SQLite fails.
    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), AppError> {
        Ok(self.db().set_setting(key, value)?)
    }
}

impl App {
    /// The database. A panic while it was held can't leave it half-written (SQLite rolls
    /// back), so a poisoned lock is still safe to use.
    fn db(&self) -> MutexGuard<'_, Db> {
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(name: &str) -> AppConfig {
        let root = std::env::temp_dir().join(format!("groovist-ffi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (user, lib) = (root.join("files"), root.join("no_backup"));
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        AppConfig {
            userdata_dir: user.to_string_lossy().into_owned(),
            library_dir: lib.to_string_lossy().into_owned(),
        }
    }

    #[test]
    fn version_matches_core() {
        assert_eq!(super::version(), groovist_core::version());
    }

    #[test]
    fn opens_and_keeps_settings() {
        let config = dirs("open");
        let user = PathBuf::from(&config.userdata_dir);
        let app = App::new(config).unwrap();
        assert_eq!(app.setting("accent").unwrap(), None);
        app.set_setting("accent", "blue").unwrap();
        assert_eq!(app.setting("accent").unwrap().as_deref(), Some("blue"));
        assert!(user.join("userdata.db").exists());
    }

    #[test]
    fn an_unopenable_database_is_an_error_with_a_message() {
        let config = AppConfig {
            userdata_dir: "/nonexistent/groovist".to_owned(),
            library_dir: "/nonexistent/groovist".to_owned(),
        };
        let Err(err) = App::new(config) else {
            panic!("opened a database in a missing directory");
        };
        assert!(err.to_string().starts_with("database: "), "{err}");
    }

    #[test]
    fn crash_reports_round_trip() {
        let dir = std::env::temp_dir()
            .join(format!("groovist-ffi-crash-{}", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(crash_report_count(dir.clone()).unwrap(), 0);
        record_jvm_crash(dir.clone(), "java.lang.Error: boom").unwrap();
        assert_eq!(crash_report_count(dir.clone()).unwrap(), 1);
        assert!(
            export_crash_reports(dir.clone())
                .unwrap()
                .contains("java.lang.Error: boom")
        );
        clear_crash_reports(dir.clone()).unwrap();
        assert_eq!(crash_report_count(dir.clone()).unwrap(), 0);
        // A file where the directory should be: every call reports it.
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, "x").unwrap();
        let err = record_jvm_crash(dir.clone(), "").unwrap_err();
        assert!(err.to_string().starts_with("file: "), "{err}");
        assert!(crash_report_count(dir.clone()).is_err());
        assert!(export_crash_reports(dir.clone()).is_err());
        assert!(clear_crash_reports(dir.clone()).is_err());
        std::fs::remove_file(&dir).unwrap();
    }

    #[test]
    fn installed_capture_records_a_panic() {
        let dir = std::env::temp_dir()
            .join(format!("groovist-ffi-hook-{}", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let _ = std::fs::remove_dir_all(&dir);
        install_crash_capture(dir.clone());
        let joined = std::thread::spawn(|| panic!("ffi test panic")).join();
        // Back to the default hook, so other tests' panics aren't recorded.
        drop(std::panic::take_hook());
        assert!(joined.is_err());
        assert!(
            export_crash_reports(dir)
                .unwrap()
                .contains("ffi test panic")
        );
    }

    #[test]
    fn a_poisoned_lock_still_gives_the_database() {
        let app = App::new(dirs("poison")).unwrap();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _held = app.db.lock().unwrap();
            panic!("poison the lock");
        }));
        assert!(app.db.is_poisoned());
        app.set_setting("k", "v").unwrap();
    }
}
