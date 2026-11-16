//! Installed application indexing and icon caching.
///
/// Test-only lock serializing the dry-run tests that share the
/// process-wide `ZUG_DRY_RUN` env and `zug_platform` dry-run log
/// (launch, file_location, uninstall, quit, synonyms). Without a
/// shared lock, parallel tests race on the log and flake.
#[cfg(test)]
pub(crate) static DRY_RUN_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub mod file_location;
pub mod icons;
pub mod index;
pub mod launch;
pub mod lnk;
pub mod profiles;
pub mod quit;
pub mod synonyms;
pub mod uninstall;
pub mod watcher;
pub mod windows_enum;
