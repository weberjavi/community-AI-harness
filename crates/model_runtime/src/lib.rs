//! Model runtime boundary.
//!
//! Providers accept `PromptEnvelope`, never `RawUserInput`. Cloud credentials
//! are accessed through an API-key store abstraction so SQLite only stores
//! provider configuration, not secrets.

mod credentials;
mod error;
mod ollama;
mod openai_compatible;
mod provider;

pub use credentials::{ApiKeyStore, InMemoryApiKeyStore, KeychainApiKeyStore};
pub use error::ModelRuntimeError;
pub use ollama::OllamaProvider;
pub use openai_compatible::OpenAiCompatibleProvider;
pub use provider::{
    FakeModelProvider, ModelProvider, ModelProviderHealth, ModelResponse, ModelToken,
};
