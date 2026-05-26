//! Local-only persistence boundary.
//!
//! The store keeps settings and mediation metadata on-device. It deliberately
//! persists settings as JSON at the edge so the domain model can evolve without
//! leaking SQLite details into the core vocabulary.

use anyhow::{Context, Result};
use harness_domain::AppSettings;
use rusqlite::{params, Connection, OptionalExtension};
use std::fs;
use std::path::{Path, PathBuf};

const SETTINGS_KEY: &str = "default";

#[derive(Clone, Debug)]
pub struct SettingsStore {
    db_path: PathBuf,
}

impl SettingsStore {
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self> {
        let db_path = db_path.as_ref().to_path_buf();

        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create settings directory {}", parent.display())
            })?;
        }

        let store = Self { db_path };
        store.migrate()?;
        store.ensure_default_settings()?;
        Ok(store)
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn load_settings(&self) -> Result<AppSettings> {
        let connection = self.connection()?;
        let json: Option<String> = connection
            .query_row(
                "SELECT value_json FROM app_settings WHERE key = ?1",
                params![SETTINGS_KEY],
                |row| row.get(0),
            )
            .optional()
            .context("failed to read app settings")?;

        match json {
            Some(json) => {
                serde_json::from_str(&json).context("stored app settings are invalid JSON")
            }
            None => Ok(AppSettings::default()),
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        settings.validate().context("settings failed validation")?;

        let json =
            serde_json::to_string_pretty(settings).context("failed to encode app settings")?;
        let connection = self.connection()?;
        connection
            .execute(
                "INSERT INTO app_settings (key, value_json, updated_at)
                 VALUES (?1, ?2, datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET
                   value_json = excluded.value_json,
                   updated_at = datetime('now')",
                params![SETTINGS_KEY, json],
            )
            .context("failed to save app settings")?;

        Ok(())
    }

    fn migrate(&self) -> Result<()> {
        let connection = self.connection()?;
        connection
            .execute_batch(
                "PRAGMA foreign_keys = ON;
                 CREATE TABLE IF NOT EXISTS app_settings (
                   key TEXT PRIMARY KEY,
                   value_json TEXT NOT NULL,
                   updated_at TEXT NOT NULL
                 );",
            )
            .context("failed to migrate local settings store")?;
        Ok(())
    }

    fn ensure_default_settings(&self) -> Result<()> {
        let existing = self.load_settings()?;
        self.save_settings(&existing)
    }

    fn connection(&self) -> Result<Connection> {
        Connection::open(&self.db_path)
            .with_context(|| format!("failed to open SQLite database {}", self.db_path.display()))
    }
}

pub fn local_store_ready() -> bool {
    AppSettings::default().validate().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn stores_and_loads_settings() {
        let path = unique_temp_db_path();
        let store = SettingsStore::open(&path).expect("store opens");

        let mut settings = store.load_settings().expect("settings load");
        settings.theme = "dark".to_owned();
        settings.profile.display_name = "Local tester".to_owned();

        store.save_settings(&settings).expect("settings save");
        let loaded = store.load_settings().expect("settings reload");

        assert_eq!(loaded.theme, "dark");
        assert_eq!(loaded.profile.display_name, "Local tester");

        let _ = fs::remove_file(path);
    }

    fn unique_temp_db_path() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("community-ai-harness-test-{nanos}.sqlite3"))
    }
}
