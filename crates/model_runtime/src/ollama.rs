use crate::{ModelProvider, ModelResponse, ModelRuntimeError};
use async_trait::async_trait;
use harness_domain::{CloudProviderConfig, PromptEnvelope, ProviderKind};
use reqwest::Client;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug)]
pub struct OllamaProvider {
    provider_id: String,
    base_url: String,
    model: String,
    client: Client,
}

impl OllamaProvider {
    pub fn from_config(config: &CloudProviderConfig) -> Result<Self, ModelRuntimeError> {
        config
            .validate()
            .map_err(|error| ModelRuntimeError::InvalidProviderConfig(error.to_string()))?;

        if !matches!(config.kind, ProviderKind::Ollama) {
            return Err(ModelRuntimeError::InvalidProviderConfig(
                "Ollama provider requires kind ollama".to_owned(),
            ));
        }

        Ok(Self {
            provider_id: config.provider_id.clone(),
            base_url: config.base_url.trim_end_matches('/').to_owned(),
            model: config.model.clone(),
            client: Client::new(),
        })
    }

    fn chat_url(&self) -> String {
        format!("{}/api/chat", self.base_url)
    }

    fn request_for_envelope(&self, envelope: PromptEnvelope) -> OllamaChatRequest {
        OllamaChatRequest {
            model: self.model.clone(),
            stream: false,
            messages: envelope
                .messages
                .into_iter()
                .map(|message| OllamaMessage {
                    role: message.role.as_openai_role().to_owned(),
                    content: message.content,
                })
                .collect(),
        }
    }
}

#[async_trait]
impl ModelProvider for OllamaProvider {
    fn provider_id(&self) -> &str {
        &self.provider_id
    }

    async fn generate(&self, envelope: PromptEnvelope) -> Result<ModelResponse, ModelRuntimeError> {
        let request = self.request_for_envelope(envelope);
        let response = self
            .client
            .post(self.chat_url())
            .json(&request)
            .send()
            .await?;
        let status = response.status();
        let body = response.text().await?;

        if !status.is_success() {
            return Err(ModelRuntimeError::ProviderHttp(format!(
                "Ollama returned {status}: {body}"
            )));
        }

        let decoded: OllamaChatResponse = serde_json::from_str(&body)
            .map_err(|error| ModelRuntimeError::ProviderResponse(error.to_string()))?;
        if decoded.message.content.trim().is_empty() {
            return Err(ModelRuntimeError::ProviderResponse(
                "Ollama response did not contain message content".to_owned(),
            ));
        }

        Ok(ModelResponse::from_full_text(decoded.message.content))
    }
}

#[derive(Debug, Serialize)]
struct OllamaChatRequest {
    model: String,
    messages: Vec<OllamaMessage>,
    stream: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct OllamaMessage {
    role: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct OllamaChatResponse {
    message: OllamaMessage,
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_domain::{PromptMessage, ProviderKind};

    #[test]
    fn builds_ollama_chat_request_from_prompt_envelope() {
        let provider = OllamaProvider::from_config(&CloudProviderConfig {
            provider_id: "ollama_local".to_owned(),
            display_name: "Ollama local".to_owned(),
            kind: ProviderKind::Ollama,
            base_url: "http://127.0.0.1:11434".to_owned(),
            model: "llama3.2".to_owned(),
            enabled: true,
        })
        .expect("provider builds");

        let request = provider.request_for_envelope(PromptEnvelope::new(
            vec![
                PromptMessage::system("use safety floor"),
                PromptMessage::user("safe input"),
            ],
            "policy-hash",
            vec!["safety_floor_es".to_owned()],
        ));
        let json = serde_json::to_value(request).expect("request serializes");

        assert_eq!(json["model"], "llama3.2");
        assert_eq!(json["stream"], false);
        assert_eq!(json["messages"][0]["role"], "system");
        assert_eq!(json["messages"][1]["role"], "user");
    }

    #[test]
    fn refuses_non_local_ollama_base_url() {
        let error = OllamaProvider::from_config(&CloudProviderConfig {
            provider_id: "ollama_local".to_owned(),
            display_name: "Ollama local".to_owned(),
            kind: ProviderKind::Ollama,
            base_url: "https://example.com".to_owned(),
            model: "llama3.2".to_owned(),
            enabled: true,
        })
        .expect_err("remote Ollama endpoint rejected");

        assert!(matches!(error, ModelRuntimeError::InvalidProviderConfig(_)));
    }
}
