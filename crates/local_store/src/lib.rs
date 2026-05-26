//! Local-only persistence boundary.
//!
//! The store keeps settings and mediation metadata on-device. It deliberately
//! persists settings and pack metadata as JSON at the edge so the domain model
//! can evolve without leaking SQLite details into core vocabulary.

use anyhow::{bail, Context, Result};
use harness_domain::{AppSettings, CloudProviderConfig, ProviderKind};
use harness_packs::{GuardrailPack, InterventionAction, PackSource, PackTrustLevel, ValidatedPack};
use rusqlite::{params, Connection, OptionalExtension};
use std::fs;
use std::path::{Path, PathBuf};

const SETTINGS_KEY: &str = "default";

#[derive(Clone, Debug)]
pub struct SettingsStore {
    db_path: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstalledGuardrailPack {
    pub pack: GuardrailPack,
    pub trust_level: PackTrustLevel,
    pub source: PackSource,
    pub source_sha256: String,
    pub active: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewLocalEvidenceEvent {
    pub interaction_id: String,
    pub policy_hash: String,
    pub provider_kind: Option<ProviderKind>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub finding_categories: Vec<String>,
    pub input_action: InterventionAction,
    pub output_action: Option<InterventionAction>,
    pub active_pack_ids: Vec<String>,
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

    pub fn load_cloud_provider_config(&self) -> Result<Option<CloudProviderConfig>> {
        let connection = self.connection()?;
        let json: Option<String> = connection
            .query_row(
                "SELECT config_json FROM cloud_provider_config WHERE key = ?1",
                params![SETTINGS_KEY],
                |row| row.get(0),
            )
            .optional()
            .context("failed to read cloud provider config")?;

        match json {
            Some(json) => match serde_json::from_str(&json) {
                Ok(config) => Ok(Some(config)),
                Err(_) => Ok(None),
            },
            None => Ok(None),
        }
    }

    pub fn save_cloud_provider_config(&self, config: &CloudProviderConfig) -> Result<()> {
        config
            .validate()
            .context("cloud provider config failed validation")?;
        let json = serde_json::to_string_pretty(config)
            .context("failed to encode cloud provider config")?;
        let connection = self.connection()?;
        connection
            .execute(
                "INSERT INTO cloud_provider_config (key, provider_id, config_json, updated_at)
                 VALUES (?1, ?2, ?3, datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET
                   provider_id = excluded.provider_id,
                   config_json = excluded.config_json,
                   updated_at = datetime('now')",
                params![SETTINGS_KEY, config.provider_id, json],
            )
            .context("failed to save cloud provider config")?;
        Ok(())
    }

    pub fn install_guardrail_pack(&self, raw_yaml: &str, validated: &ValidatedPack) -> Result<()> {
        let pack_json =
            serde_json::to_string_pretty(&validated.pack).context("failed to encode pack JSON")?;
        let trust_level_json = serde_json::to_string(&validated.trust_level)
            .context("failed to encode pack trust level")?;
        let source_json =
            serde_json::to_string(&validated.source).context("failed to encode pack source")?;
        let connection = self.connection()?;

        connection
            .execute(
                "INSERT INTO guardrail_packs (
                   id, version, trust_level_json, source_json, source_sha256,
                   raw_yaml, pack_json, active, installed_at, schema_validated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, datetime('now'), datetime('now'))
                 ON CONFLICT(id, version) DO UPDATE SET
                   trust_level_json = excluded.trust_level_json,
                   source_json = excluded.source_json,
                   source_sha256 = excluded.source_sha256,
                   raw_yaml = excluded.raw_yaml,
                   pack_json = excluded.pack_json,
                   active = 0,
                   schema_validated_at = datetime('now')",
                params![
                    validated.pack.metadata.id,
                    validated.pack.metadata.version,
                    trust_level_json,
                    source_json,
                    validated.source_sha256,
                    raw_yaml,
                    pack_json,
                ],
            )
            .context("failed to install guardrail pack")?;

        Ok(())
    }

    pub fn list_guardrail_packs(&self) -> Result<Vec<InstalledGuardrailPack>> {
        let connection = self.connection()?;
        let mut statement = connection
            .prepare(
                "SELECT pack_json, trust_level_json, source_json, source_sha256, active
                 FROM guardrail_packs
                 ORDER BY active DESC, id ASC, version ASC",
            )
            .context("failed to prepare guardrail pack list query")?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })
            .context("failed to list guardrail packs")?;

        let mut installed = Vec::new();
        for row in rows {
            let (pack_json, trust_level_json, source_json, source_sha256, active) =
                row.context("failed to read guardrail pack row")?;
            installed.push(InstalledGuardrailPack {
                pack: serde_json::from_str(&pack_json)
                    .context("stored guardrail pack JSON is invalid")?,
                trust_level: serde_json::from_str(&trust_level_json)
                    .context("stored guardrail pack trust level is invalid")?,
                source: serde_json::from_str(&source_json)
                    .context("stored guardrail pack source is invalid")?,
                source_sha256,
                active: active != 0,
            });
        }

        Ok(installed)
    }

    pub fn active_guardrail_packs(&self) -> Result<Vec<InstalledGuardrailPack>> {
        Ok(self
            .list_guardrail_packs()?
            .into_iter()
            .filter(|pack| pack.active)
            .collect())
    }

    pub fn set_guardrail_pack_active(&self, id: &str, version: &str, active: bool) -> Result<()> {
        let connection = self.connection()?;
        let updated = connection
            .execute(
                "UPDATE guardrail_packs SET active = ?3 WHERE id = ?1 AND version = ?2",
                params![id, version, i64::from(active)],
            )
            .context("failed to update guardrail pack activation")?;

        if updated == 0 {
            bail!("guardrail pack {id}@{version} is not installed");
        }

        Ok(())
    }

    pub fn record_local_evidence_event(&self, event: &NewLocalEvidenceEvent) -> Result<i64> {
        let provider_kind_json = event
            .provider_kind
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .context("failed to encode evidence provider kind")?;
        let finding_categories_json = serde_json::to_string(&event.finding_categories)
            .context("failed to encode evidence finding categories")?;
        let input_action_json = serde_json::to_string(&event.input_action)
            .context("failed to encode evidence input action")?;
        let output_action_json = event
            .output_action
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .context("failed to encode evidence output action")?;
        let active_pack_ids_json = serde_json::to_string(&event.active_pack_ids)
            .context("failed to encode evidence active packs")?;
        let connection = self.connection()?;

        connection
            .execute(
                "INSERT INTO local_evidence_events (
                   interaction_id, occurred_at, policy_hash, provider_kind_json,
                   provider_id, model_id, finding_categories_json, input_action_json,
                   output_action_json, active_pack_ids_json
                 ) VALUES (?1, datetime('now'), ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    &event.interaction_id,
                    &event.policy_hash,
                    &provider_kind_json,
                    &event.provider_id,
                    &event.model_id,
                    &finding_categories_json,
                    &input_action_json,
                    &output_action_json,
                    &active_pack_ids_json,
                ],
            )
            .context("failed to record local evidence event")?;

        Ok(connection.last_insert_rowid())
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
                 );
                 CREATE TABLE IF NOT EXISTS guardrail_packs (
                   id TEXT NOT NULL,
                   version TEXT NOT NULL,
                   trust_level_json TEXT NOT NULL,
                   source_json TEXT NOT NULL,
                   source_sha256 TEXT NOT NULL,
                   raw_yaml TEXT NOT NULL,
                   pack_json TEXT NOT NULL,
                   active INTEGER NOT NULL DEFAULT 0,
                   installed_at TEXT NOT NULL,
                   schema_validated_at TEXT NOT NULL,
                   PRIMARY KEY (id, version)
                 );
                 CREATE TABLE IF NOT EXISTS cloud_provider_config (
                   key TEXT PRIMARY KEY,
                   provider_id TEXT NOT NULL,
                   config_json TEXT NOT NULL,
                   updated_at TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS local_evidence_events (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   interaction_id TEXT NOT NULL,
                   occurred_at TEXT NOT NULL,
                   policy_hash TEXT NOT NULL,
                   provider_kind_json TEXT,
                   provider_id TEXT,
                   model_id TEXT,
                   finding_categories_json TEXT NOT NULL,
                   input_action_json TEXT NOT NULL,
                   output_action_json TEXT,
                   active_pack_ids_json TEXT NOT NULL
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
    use harness_domain::ProviderKind;
    use harness_packs::{import_pack_yaml, PackSource, PackTrustLevel};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    const MINIMAL_PACK: &str = r#"
apiVersion: safeharness.dev/v1alpha1
kind: GuardrailPack
metadata:
  id: local_pack
  name: Local Pack
  version: "0.1.0"
  language: es
  license: CC0
spec:
  priority: 10
  inputRules:
    - id: block_email
      when:
        detectorsAny: [email]
      action: block
"#;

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

    #[test]
    fn installs_imported_packs_inactive_then_activates() {
        let path = unique_temp_db_path();
        let store = SettingsStore::open(&path).expect("store opens");
        let imported = import_pack_yaml(
            MINIMAL_PACK,
            PackTrustLevel::Community,
            PackSource::PastedYaml,
        )
        .expect("pack imports");

        store
            .install_guardrail_pack(MINIMAL_PACK, &imported)
            .expect("pack installs");
        let installed = store.list_guardrail_packs().expect("packs list");
        assert_eq!(installed.len(), 1);
        assert!(!installed[0].active);

        store
            .set_guardrail_pack_active("local_pack", "0.1.0", true)
            .expect("pack activates");
        let active = store.active_guardrail_packs().expect("active packs list");
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].pack.metadata.id, "local_pack");

        let _ = fs::remove_file(path);
    }

    #[test]
    fn stores_cloud_provider_config_without_api_key_material() {
        let path = unique_temp_db_path();
        let store = SettingsStore::open(&path).expect("store opens");
        let config = CloudProviderConfig {
            provider_id: "openai_compatible_default".to_owned(),
            display_name: "OpenAI-compatible".to_owned(),
            kind: ProviderKind::OpenAiCompatible,
            base_url: "https://api.openai.com/v1".to_owned(),
            model: "gpt-4o-mini".to_owned(),
            enabled: true,
        };

        store
            .save_cloud_provider_config(&config)
            .expect("provider config saves");
        let loaded = store
            .load_cloud_provider_config()
            .expect("provider config loads")
            .expect("provider config exists");

        assert_eq!(loaded, config);
        let db_bytes = fs::read(&path).expect("database can be read for test assertion");
        let db_text = String::from_utf8_lossy(&db_bytes);
        assert!(!db_text.contains("sk-test"));
        assert!(!db_text.to_lowercase().contains("api_key"));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn records_metadata_only_local_evidence_events() {
        let path = unique_temp_db_path();
        let store = SettingsStore::open(&path).expect("store opens");
        let raw_secret = "learner@example.com";
        let event = NewLocalEvidenceEvent {
            interaction_id: "interaction-test".to_owned(),
            policy_hash: "policy-hash".to_owned(),
            provider_kind: Some(ProviderKind::OpenAiCompatible),
            provider_id: Some("openai_compatible_default".to_owned()),
            model_id: Some("gpt-test".to_owned()),
            finding_categories: vec!["email".to_owned()],
            input_action: InterventionAction::Block,
            output_action: None,
            active_pack_ids: vec!["safety_floor_es".to_owned()],
        };

        let event_id = store
            .record_local_evidence_event(&event)
            .expect("evidence event records");

        assert!(event_id > 0);
        let db_bytes = fs::read(&path).expect("database can be read for test assertion");
        let db_text = String::from_utf8_lossy(&db_bytes);
        assert!(db_text.contains("interaction-test"));
        assert!(db_text.contains("email"));
        assert!(!db_text.contains(raw_secret));

        let _ = fs::remove_file(path);
    }

    fn unique_temp_db_path() -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after unix epoch")
            .as_nanos();
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "community-ai-harness-test-{}-{nanos}-{counter}.sqlite3",
            std::process::id()
        ))
    }
}
