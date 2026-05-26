use crate::{ApiKeyStore, ModelProvider, ModelProviderHealth, ModelResponse, ModelRuntimeError};
use async_trait::async_trait;
use harness_domain::{CloudProviderConfig, PromptEnvelope, PromptRole};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct OpenAiCompatibleProvider {
    provider_id: String,
    base_url: String,
    model: String,
    api_key: String,
    client: Client,
}

impl OpenAiCompatibleProvider {
    pub fn from_config(
        config: &CloudProviderConfig,
        key_store: Arc<dyn ApiKeyStore>,
    ) -> Result<Self, ModelRuntimeError> {
        config
            .validate()
            .map_err(|error| ModelRuntimeError::InvalidProviderConfig(error.to_string()))?;
        let api_key = key_store.get_api_key(&config.provider_id)?.ok_or_else(|| {
            ModelRuntimeError::MissingApiKey {
                provider_id: config.provider_id.clone(),
            }
        })?;

        Ok(Self {
            provider_id: config.provider_id.clone(),
            base_url: config.base_url.trim_end_matches('/').to_owned(),
            model: config.model.clone(),
            api_key,
            client: Client::new(),
        })
    }

    fn chat_completions_url(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }

    fn models_url(&self) -> String {
        format!("{}/models", self.base_url)
    }

    fn request_for_envelope(&self, envelope: PromptEnvelope) -> OpenAiChatRequest {
        OpenAiChatRequest {
            model: self.model.clone(),
            stream: false,
            messages: envelope
                .messages
                .into_iter()
                .map(|message| OpenAiMessage {
                    role: message.role.as_openai_role().to_owned(),
                    content: message.content,
                })
                .collect(),
        }
    }
}

#[async_trait]
impl ModelProvider for OpenAiCompatibleProvider {
    fn provider_id(&self) -> &str {
        &self.provider_id
    }

    async fn health_check(&self) -> Result<ModelProviderHealth, ModelRuntimeError> {
        let response = self
            .client
            .get(self.models_url())
            .bearer_auth(&self.api_key)
            .send()
            .await?;
        let status = response.status();
        let body = response.text().await?;

        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Ok(ModelProviderHealth::unhealthy(
                "Provider rejected the API key. Check the BYOK credential.",
            ));
        }

        if !status.is_success() {
            return Ok(ModelProviderHealth::unhealthy(format!(
                "Provider is reachable but returned {status} from `/models`. Check the base URL and provider preset."
            )));
        }

        let Ok(decoded) = serde_json::from_str::<OpenAiModelsResponse>(&body) else {
            return Ok(ModelProviderHealth::healthy(
                "Provider is reachable, but its model-list response was not OpenAI-compatible. Try chat if this provider does not support `/models`.",
            ));
        };

        if decoded.data.iter().any(|model| model.id == self.model) {
            Ok(ModelProviderHealth::healthy(format!(
                "Provider is reachable and model `{}` is available.",
                self.model
            )))
        } else if decoded.data.is_empty() {
            Ok(ModelProviderHealth::healthy(
                "Provider is reachable, but the model list was empty. Verify the model name before chatting.",
            ))
        } else {
            Ok(ModelProviderHealth::unhealthy(format!(
                "Provider is reachable, but model `{}` was not listed. Check the model name.",
                self.model
            )))
        }
    }

    async fn generate(&self, envelope: PromptEnvelope) -> Result<ModelResponse, ModelRuntimeError> {
        let request = self.request_for_envelope(envelope);
        let response = self
            .client
            .post(self.chat_completions_url())
            .bearer_auth(&self.api_key)
            .json(&request)
            .send()
            .await?;
        let status = response.status();
        let body = response.text().await?;

        if !status.is_success() {
            return Err(ModelRuntimeError::ProviderHttp(format!(
                "provider returned {status}: {body}"
            )));
        }

        let decoded: OpenAiChatResponse = serde_json::from_str(&body)
            .map_err(|error| ModelRuntimeError::ProviderResponse(error.to_string()))?;
        let content = decoded
            .choices
            .into_iter()
            .find_map(|choice| choice.message.content)
            .ok_or_else(|| {
                ModelRuntimeError::ProviderResponse(
                    "response did not contain a message content choice".to_owned(),
                )
            })?;

        Ok(ModelResponse::from_full_text(content))
    }
}

#[derive(Debug, Serialize)]
struct OpenAiChatRequest {
    model: String,
    messages: Vec<OpenAiMessage>,
    stream: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct OpenAiMessage {
    role: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct OpenAiChatResponse {
    choices: Vec<OpenAiChoice>,
}

#[derive(Debug, Deserialize)]
struct OpenAiChoice {
    message: OpenAiChoiceMessage,
}

#[derive(Debug, Deserialize)]
struct OpenAiChoiceMessage {
    content: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiModelsResponse {
    data: Vec<OpenAiModelSummary>,
}

#[derive(Debug, Deserialize)]
struct OpenAiModelSummary {
    id: String,
}

#[allow(dead_code)]
fn _role_is_openai_compatible(role: PromptRole) -> &'static str {
    role.as_openai_role()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InMemoryApiKeyStore;
    use harness_domain::{PromptMessage, ProviderKind};

    #[test]
    fn builds_request_from_prompt_envelope() {
        let config = config();
        let key_store = Arc::new(InMemoryApiKeyStore::new());
        key_store
            .save_api_key(&config.provider_id, "sk-test")
            .expect("key saves");
        let provider =
            OpenAiCompatibleProvider::from_config(&config, key_store).expect("provider builds");
        let request = provider.request_for_envelope(PromptEnvelope::new(
            vec![
                PromptMessage::system("use safety floor"),
                PromptMessage::user("safe input"),
            ],
            "policy-hash",
            vec!["safety_floor_es".to_owned()],
        ));
        let json = serde_json::to_value(request).expect("request serializes");

        assert_eq!(json["model"], "gpt-test");
        assert_eq!(json["stream"], false);
        assert_eq!(json["messages"][0]["role"], "system");
        assert_eq!(json["messages"][1]["role"], "user");
    }

    #[test]
    fn refuses_to_build_without_api_key() {
        let config = config();
        let key_store = Arc::new(InMemoryApiKeyStore::new());

        let error = OpenAiCompatibleProvider::from_config(&config, key_store)
            .expect_err("missing key rejected");

        assert!(matches!(error, ModelRuntimeError::MissingApiKey { .. }));
    }

    fn config() -> CloudProviderConfig {
        CloudProviderConfig {
            provider_id: "provider".to_owned(),
            display_name: "Provider".to_owned(),
            kind: ProviderKind::OpenAiCompatible,
            base_url: "https://api.example.test/v1".to_owned(),
            model: "gpt-test".to_owned(),
            enabled: true,
        }
    }
}
