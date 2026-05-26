use serde::{Deserialize, Serialize};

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
