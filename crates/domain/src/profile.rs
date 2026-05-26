use serde::{Deserialize, Serialize};
use std::fmt;

/// Local settings that shape mediation for one user profile.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    pub profile_id: String,
    pub display_name: String,
    pub age_band: AgeBand,
    pub child_mode_enabled: bool,
    pub safety_floor_enabled: bool,
    pub active_pack_ids: Vec<String>,
    pub selected_provider_id: Option<String>,
    pub history_mode: HistoryMode,
    pub cloud_mode_allowed: bool,
}

impl UserProfile {
    pub fn validate(&self) -> Result<(), SettingsValidationError> {
        if self.child_mode_enabled && !self.safety_floor_enabled {
            return Err(SettingsValidationError::ChildModeRequiresSafetyFloor);
        }

        if matches!(self.history_mode, HistoryMode::LocalHistory) && self.child_mode_enabled {
            return Err(SettingsValidationError::ChildModeDisallowsLocalHistoryByDefault);
        }

        Ok(())
    }
}

impl Default for UserProfile {
    fn default() -> Self {
        Self {
            profile_id: "default".to_owned(),
            display_name: "Default profile".to_owned(),
            age_band: AgeBand::Adult,
            child_mode_enabled: false,
            safety_floor_enabled: true,
            active_pack_ids: vec![
                "safety_floor_es".to_owned(),
                "cooperative_community_lens_es".to_owned(),
            ],
            selected_provider_id: None,
            history_mode: HistoryMode::MetadataOnly,
            cloud_mode_allowed: false,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum AgeBand {
    #[serde(rename = "under_8")]
    Under8,
    #[serde(rename = "8_10")]
    Age8To10,
    #[serde(rename = "11_13")]
    Age11To13,
    #[serde(rename = "14_16")]
    Age14To16,
    #[serde(rename = "adult")]
    Adult,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryMode {
    Ephemeral,
    MetadataOnly,
    LocalHistory,
}

/// Persisted app settings snapshot.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub profile: UserProfile,
    pub theme: String,
}

impl AppSettings {
    pub fn validate(&self) -> Result<(), SettingsValidationError> {
        self.profile.validate()
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            profile: UserProfile::default(),
            theme: "system".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SettingsValidationError {
    ChildModeRequiresSafetyFloor,
    ChildModeDisallowsLocalHistoryByDefault,
}

impl fmt::Display for SettingsValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChildModeRequiresSafetyFloor => {
                write!(f, "child mode requires the Safety Floor to be active")
            }
            Self::ChildModeDisallowsLocalHistoryByDefault => write!(
                f,
                "child mode uses metadata-only or ephemeral history by default"
            ),
        }
    }
}

impl std::error::Error for SettingsValidationError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_are_valid_and_local_first() {
        let settings = AppSettings::default();

        assert!(settings.validate().is_ok());
        assert!(settings.profile.safety_floor_enabled);
        assert!(!settings.profile.cloud_mode_allowed);
        assert_eq!(settings.profile.history_mode, HistoryMode::MetadataOnly);
    }

    #[test]
    fn child_mode_requires_safety_floor() {
        let profile = UserProfile {
            child_mode_enabled: true,
            safety_floor_enabled: false,
            ..UserProfile::default()
        };

        assert_eq!(
            profile.validate(),
            Err(SettingsValidationError::ChildModeRequiresSafetyFloor)
        );
    }
}
