use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    LlamaCpp,
    OpenAiCompatible,
    Anthropic,
    Gemini,
    OpenRouter,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectedProvider {
    pub provider_id: String,
    pub kind: ProviderKind,
    pub model_id: Option<String>,
}

impl SelectedProvider {
    pub fn local_placeholder() -> Self {
        Self {
            provider_id: "local_llama_cpp".to_owned(),
            kind: ProviderKind::LlamaCpp,
            model_id: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudProviderConfig {
    pub provider_id: String,
    pub display_name: String,
    pub kind: ProviderKind,
    pub base_url: String,
    pub model: String,
    pub enabled: bool,
}

impl CloudProviderConfig {
    pub fn openai_compatible_default() -> Self {
        Self {
            provider_id: "openai_compatible_default".to_owned(),
            display_name: "OpenAI-compatible".to_owned(),
            kind: ProviderKind::OpenAiCompatible,
            base_url: "https://api.openai.com/v1".to_owned(),
            model: "gpt-4o-mini".to_owned(),
            enabled: false,
        }
    }

    pub fn validate(&self) -> Result<(), CloudProviderConfigError> {
        if self.provider_id.trim().is_empty() {
            return Err(CloudProviderConfigError::MissingProviderId);
        }
        if self.display_name.trim().is_empty() {
            return Err(CloudProviderConfigError::MissingDisplayName);
        }
        if self.model.trim().is_empty() {
            return Err(CloudProviderConfigError::MissingModel);
        }
        if !matches!(self.kind, ProviderKind::OpenAiCompatible) {
            return Err(CloudProviderConfigError::UnsupportedCloudKind);
        }
        if !(self.base_url.starts_with("https://")
            || self.base_url.starts_with("http://127.0.0.1")
            || self.base_url.starts_with("http://localhost"))
        {
            return Err(CloudProviderConfigError::InvalidBaseUrl);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CloudProviderConfigError {
    MissingProviderId,
    MissingDisplayName,
    MissingModel,
    UnsupportedCloudKind,
    InvalidBaseUrl,
}

impl fmt::Display for CloudProviderConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingProviderId => write!(f, "provider id is required"),
            Self::MissingDisplayName => write!(f, "provider display name is required"),
            Self::MissingModel => write!(f, "provider model is required"),
            Self::UnsupportedCloudKind => write!(
                f,
                "only OpenAI-compatible cloud providers are supported first"
            ),
            Self::InvalidBaseUrl => write!(
                f,
                "cloud provider base URL must be https, localhost, or 127.0.0.1"
            ),
        }
    }
}

impl std::error::Error for CloudProviderConfigError {}
