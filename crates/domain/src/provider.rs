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
    Ollama,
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

    pub fn openrouter_default() -> Self {
        Self {
            provider_id: "openrouter".to_owned(),
            display_name: "OpenRouter".to_owned(),
            kind: ProviderKind::OpenRouter,
            base_url: "https://openrouter.ai/api/v1".to_owned(),
            model: "openai/gpt-4o-mini".to_owned(),
            enabled: false,
        }
    }

    pub fn ollama_local_default() -> Self {
        Self {
            provider_id: "ollama_local".to_owned(),
            display_name: "Ollama local".to_owned(),
            kind: ProviderKind::Ollama,
            base_url: "http://127.0.0.1:11434".to_owned(),
            model: "llama3.2".to_owned(),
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
        match self.kind {
            ProviderKind::OpenAiCompatible | ProviderKind::OpenRouter => {
                if self.model.trim().is_empty() {
                    return Err(CloudProviderConfigError::MissingModel);
                }
                if !(self.base_url.starts_with("https://")
                    || self.base_url.starts_with("http://127.0.0.1")
                    || self.base_url.starts_with("http://localhost"))
                {
                    return Err(CloudProviderConfigError::InvalidBaseUrl);
                }
            }
            ProviderKind::Ollama => {
                if self.model.trim().is_empty() {
                    return Err(CloudProviderConfigError::MissingModel);
                }
                if !(self.base_url.starts_with("http://127.0.0.1")
                    || self.base_url.starts_with("http://localhost"))
                {
                    return Err(CloudProviderConfigError::InvalidBaseUrl);
                }
            }
            _ => return Err(CloudProviderConfigError::UnsupportedCloudKind),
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
                "only OpenAI-compatible, OpenRouter, and local Ollama providers are supported first"
            ),
            Self::InvalidBaseUrl => write!(
                f,
                "provider base URL must be https for cloud providers or localhost/127.0.0.1 for local providers"
            ),
        }
    }
}

impl std::error::Error for CloudProviderConfigError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ollama_local_provider_requires_only_local_url_and_model() {
        let config = CloudProviderConfig::ollama_local_default();

        assert_eq!(config.kind, ProviderKind::Ollama);
        assert_eq!(config.base_url, "http://127.0.0.1:11434");
        assert_eq!(config.model, "llama3.2");
        assert!(config.validate().is_ok());
    }

    #[test]
    fn openai_compatible_provider_still_requires_model_and_https_or_local_url() {
        let config = CloudProviderConfig {
            model: String::new(),
            ..CloudProviderConfig::openai_compatible_default()
        };

        assert_eq!(
            config.validate(),
            Err(CloudProviderConfigError::MissingModel)
        );
    }

    #[test]
    fn openrouter_provider_uses_openai_compatible_https_endpoint() {
        let config = CloudProviderConfig::openrouter_default();

        assert_eq!(config.kind, ProviderKind::OpenRouter);
        assert_eq!(config.base_url, "https://openrouter.ai/api/v1");
        assert!(config.validate().is_ok());
    }
}
