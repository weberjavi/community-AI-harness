use crate::{ModelProvider, ModelProviderHealth, ModelResponse, ModelRuntimeError, ModelToken};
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

    fn tags_url(&self) -> String {
        format!("{}/api/tags", self.base_url)
    }

    fn request_error(&self, error: reqwest::Error) -> ModelRuntimeError {
        if error.is_connect() {
            return ModelRuntimeError::ProviderHttp(format!(
                "Could not reach local Ollama at {}. Start Ollama with `ollama serve` and verify the base URL.",
                self.base_url
            ));
        }

        if error.is_timeout() {
            return ModelRuntimeError::ProviderHttp(format!(
                "Timed out contacting local Ollama at {}. Check that Ollama is running and responsive.",
                self.base_url
            ));
        }

        ModelRuntimeError::ProviderHttp(format!(
            "Ollama request to {} failed: {error}",
            self.base_url
        ))
    }

    fn unsuccessful_chat_error(
        &self,
        status: reqwest::StatusCode,
        body: &str,
    ) -> ModelRuntimeError {
        let body = body.trim();
        let lower = body.to_ascii_lowercase();
        if lower.contains("model") && lower.contains("not found") {
            return ModelRuntimeError::ProviderHttp(format!(
                "Ollama model `{}` is not available at {}. Run `ollama pull {}` and try again.",
                self.model, self.base_url, self.model
            ));
        }

        ModelRuntimeError::ProviderHttp(format!(
            "Ollama at {} returned {status}: {body}",
            self.base_url
        ))
    }

    fn request_for_envelope(&self, envelope: PromptEnvelope) -> OllamaChatRequest {
        self.request_for_envelope_with_stream(envelope, false)
    }

    fn stream_request_for_envelope(&self, envelope: PromptEnvelope) -> OllamaChatRequest {
        self.request_for_envelope_with_stream(envelope, true)
    }

    fn request_for_envelope_with_stream(
        &self,
        envelope: PromptEnvelope,
        stream: bool,
    ) -> OllamaChatRequest {
        OllamaChatRequest {
            model: self.model.clone(),
            stream,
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

    async fn health_check(&self) -> Result<ModelProviderHealth, ModelRuntimeError> {
        let response = self
            .client
            .get(self.tags_url())
            .send()
            .await
            .map_err(|error| self.request_error(error))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|error| self.request_error(error))?;

        if !status.is_success() {
            return Ok(ModelProviderHealth::unhealthy(format!(
                "Ollama is reachable at {}, but `/api/tags` returned {status}.",
                self.base_url
            )));
        }

        let decoded: OllamaTagsResponse = serde_json::from_str(&body).map_err(|error| {
            ModelRuntimeError::ProviderResponse(format!(
                "Ollama `/api/tags` response could not be parsed: {error}"
            ))
        })?;

        if decoded
            .models
            .iter()
            .any(|model| ollama_model_matches(&model.name, &self.model))
        {
            Ok(ModelProviderHealth::healthy(format!(
                "Ollama is reachable at {} and model `{}` is available.",
                self.base_url, self.model
            )))
        } else {
            Ok(ModelProviderHealth::unhealthy(format!(
                "Ollama is reachable at {}, but model `{}` is not installed. Run `ollama pull {}`.",
                self.base_url, self.model, self.model
            )))
        }
    }

    async fn generate(&self, envelope: PromptEnvelope) -> Result<ModelResponse, ModelRuntimeError> {
        let request = self.request_for_envelope(envelope);
        let response = self
            .client
            .post(self.chat_url())
            .json(&request)
            .send()
            .await
            .map_err(|error| self.request_error(error))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|error| self.request_error(error))?;

        if !status.is_success() {
            return Err(self.unsuccessful_chat_error(status, &body));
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

    async fn generate_stream(
        &self,
        envelope: PromptEnvelope,
        on_token: &mut (dyn FnMut(ModelToken) -> Result<(), ModelRuntimeError> + Send),
    ) -> Result<ModelResponse, ModelRuntimeError> {
        let request = self.stream_request_for_envelope(envelope);
        let mut response = self
            .client
            .post(self.chat_url())
            .json(&request)
            .send()
            .await
            .map_err(|error| self.request_error(error))?;
        let status = response.status();

        if !status.is_success() {
            let body = response
                .text()
                .await
                .map_err(|error| self.request_error(error))?;
            return Err(self.unsuccessful_chat_error(status, &body));
        }

        let mut buffer = String::new();
        let mut full_text = String::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| self.request_error(error))?
        {
            buffer.push_str(&String::from_utf8_lossy(&chunk));
            drain_ollama_stream_lines(&mut buffer, &mut full_text, on_token)?;
        }
        drain_ollama_stream_lines(&mut buffer, &mut full_text, on_token)?;
        if !buffer.trim().is_empty() {
            let line = buffer.trim_end_matches('\r').to_owned();
            buffer.clear();
            handle_ollama_stream_line(&line, &mut full_text, on_token)?;
        }

        if full_text.trim().is_empty() {
            return Err(ModelRuntimeError::ProviderResponse(
                "Ollama streaming response did not contain message content".to_owned(),
            ));
        }

        Ok(ModelResponse::from_full_text(full_text))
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

#[derive(Debug, Deserialize)]
struct OllamaChatStreamResponse {
    message: Option<OllamaMessage>,
    #[allow(dead_code)]
    done: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct OllamaTagsResponse {
    models: Vec<OllamaModelSummary>,
}

#[derive(Debug, Deserialize)]
struct OllamaModelSummary {
    name: String,
}

fn ollama_model_matches(available: &str, requested: &str) -> bool {
    available == requested
        || available.strip_suffix(":latest") == Some(requested)
        || requested.strip_suffix(":latest") == Some(available)
}

fn drain_ollama_stream_lines(
    buffer: &mut String,
    full_text: &mut String,
    on_token: &mut (dyn FnMut(ModelToken) -> Result<(), ModelRuntimeError> + Send),
) -> Result<(), ModelRuntimeError> {
    while let Some(newline_index) = buffer.find('\n') {
        let line = buffer[..newline_index].trim_end_matches('\r').to_owned();
        buffer.drain(..=newline_index);
        handle_ollama_stream_line(&line, full_text, on_token)?;
    }

    Ok(())
}

fn handle_ollama_stream_line(
    line: &str,
    full_text: &mut String,
    on_token: &mut (dyn FnMut(ModelToken) -> Result<(), ModelRuntimeError> + Send),
) -> Result<(), ModelRuntimeError> {
    let line = line.trim();
    if line.is_empty() {
        return Ok(());
    }

    let decoded: OllamaChatStreamResponse = serde_json::from_str(line).map_err(|error| {
        ModelRuntimeError::ProviderResponse(format!(
            "Ollama streaming response chunk could not be parsed: {error}"
        ))
    })?;
    if let Some(content) = decoded
        .message
        .map(|message| message.content)
        .filter(|content| !content.is_empty())
    {
        full_text.push_str(&content);
        on_token(ModelToken { text: content })?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_domain::{PromptMessage, ProviderKind};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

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
    fn parses_ollama_stream_chunks() {
        let mut buffer = concat!(
            "{\"message\":{\"role\":\"assistant\",\"content\":\"Hola \"},\"done\":false}\n",
            "{\"message\":{\"role\":\"assistant\",\"content\":\"mundo\"},\"done\":false}\n",
            "{\"done\":true}\n"
        )
        .to_owned();
        let mut full_text = String::new();
        let mut tokens = Vec::new();
        let mut on_token = |token: ModelToken| {
            tokens.push(token.text);
            Ok(())
        };

        drain_ollama_stream_lines(&mut buffer, &mut full_text, &mut on_token)
            .expect("stream parses");

        assert_eq!(full_text, "Hola mundo");
        assert_eq!(tokens, vec!["Hola ".to_owned(), "mundo".to_owned()]);
    }

    #[tokio::test]
    async fn health_check_accepts_latest_tag_for_requested_model() {
        let base_url =
            spawn_one_response_server("200 OK", r#"{"models":[{"name":"llama3.2:latest"}]}"#);
        let provider = ollama_provider(&base_url, "llama3.2");

        let health = provider.health_check().await.expect("health check runs");

        assert!(health.healthy, "unexpected health: {health:?}");
        assert!(health.message.contains("model `llama3.2` is available"));
    }

    #[tokio::test]
    async fn health_check_explains_missing_ollama_model() {
        let base_url =
            spawn_one_response_server("200 OK", r#"{"models":[{"name":"mistral:latest"}]}"#);
        let provider = ollama_provider(&base_url, "llama3.2");

        let health = provider.health_check().await.expect("health check runs");

        assert!(!health.healthy, "unexpected health: {health:?}");
        assert!(health.message.contains("model `llama3.2` is not installed"));
        assert!(health.message.contains("ollama pull llama3.2"));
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

    fn ollama_provider(base_url: &str, model: &str) -> OllamaProvider {
        OllamaProvider::from_config(&CloudProviderConfig {
            provider_id: "ollama_local".to_owned(),
            display_name: "Ollama local".to_owned(),
            kind: ProviderKind::Ollama,
            base_url: base_url.to_owned(),
            model: model.to_owned(),
            enabled: true,
        })
        .expect("provider builds")
    }

    fn spawn_one_response_server(status: &str, body: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("binds test server");
        let addr = listener.local_addr().expect("test server addr");
        let body = body.to_owned();
        let response = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}",
            length = body.len(),
        );

        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accepts one request");
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request);
            stream
                .write_all(response.as_bytes())
                .expect("writes response");
        });

        format!("http://{addr}")
    }
}
