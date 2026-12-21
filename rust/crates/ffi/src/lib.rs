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
