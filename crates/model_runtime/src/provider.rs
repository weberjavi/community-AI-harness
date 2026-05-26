use crate::ModelRuntimeError;
use async_trait::async_trait;
use harness_domain::PromptEnvelope;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelProviderHealth {
    pub healthy: bool,
    pub message: String,
}

impl ModelProviderHealth {
    pub fn healthy(message: impl Into<String>) -> Self {
        Self {
            healthy: true,
            message: message.into(),
        }
    }

    pub fn unhealthy(message: impl Into<String>) -> Self {
        Self {
            healthy: false,
            message: message.into(),
        }
    }
}

#[async_trait]
pub trait ModelProvider: Send + Sync {
    fn provider_id(&self) -> &str;

    async fn health_check(&self) -> Result<ModelProviderHealth, ModelRuntimeError> {
        Ok(ModelProviderHealth::healthy(format!(
            "provider `{}` is configured",
            self.provider_id()
        )))
    }

    async fn generate(&self, envelope: PromptEnvelope) -> Result<ModelResponse, ModelRuntimeError>;

    async fn generate_stream(
        &self,
        envelope: PromptEnvelope,
        on_token: &mut (dyn FnMut(ModelToken) -> Result<(), ModelRuntimeError> + Send),
    ) -> Result<ModelResponse, ModelRuntimeError> {
        let response = self.generate(envelope).await?;
        for token in response.tokens.clone() {
            on_token(token)?;
        }
        Ok(response)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelResponse {
    pub full_text: String,
    pub tokens: Vec<ModelToken>,
}

impl ModelResponse {
    pub fn from_full_text(text: impl Into<String>) -> Self {
        let full_text = text.into();
        Self {
            tokens: vec![ModelToken {
                text: full_text.clone(),
            }],
            full_text,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelToken {
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct FakeModelProvider {
    provider_id: String,
    response_text: String,
    seen_envelopes: Arc<Mutex<Vec<PromptEnvelope>>>,
}

impl FakeModelProvider {
    pub fn new(response_text: impl Into<String>) -> Self {
        Self {
            provider_id: "fake_provider".to_owned(),
            response_text: response_text.into(),
            seen_envelopes: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn seen_envelopes(&self) -> Vec<PromptEnvelope> {
        self.seen_envelopes
            .lock()
            .expect("fake provider lock poisoned")
            .clone()
    }
}

#[async_trait]
impl ModelProvider for FakeModelProvider {
    fn provider_id(&self) -> &str {
        &self.provider_id
    }

    async fn generate(&self, envelope: PromptEnvelope) -> Result<ModelResponse, ModelRuntimeError> {
        self.seen_envelopes
            .lock()
            .expect("fake provider lock poisoned")
            .push(envelope);
        Ok(ModelResponse::from_full_text(self.response_text.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_domain::PromptMessage;

    #[tokio::test]
    async fn fake_provider_accepts_prompt_envelope_not_raw_input() {
        let provider = FakeModelProvider::new("hello");
        let envelope = PromptEnvelope::new(
            vec![PromptMessage::user("safe prompt")],
            "policy-hash",
            vec!["safety_floor_es".to_owned()],
        );

        let response = provider
            .generate(envelope.clone())
            .await
            .expect("fake provider responds");

        assert_eq!(response.full_text, "hello");
        assert_eq!(provider.seen_envelopes(), vec![envelope]);
    }
}
