use std::fmt;

#[derive(Debug)]
pub enum ModelRuntimeError {
    MissingApiKey { provider_id: String },
    InvalidProviderConfig(String),
    CredentialStore(String),
    ProviderHttp(String),
    ProviderResponse(String),
}

impl fmt::Display for ModelRuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingApiKey { provider_id } => {
                write!(f, "missing API key for provider `{provider_id}`")
            }
            Self::InvalidProviderConfig(message) => write!(f, "invalid provider config: {message}"),
            Self::CredentialStore(message) => write!(f, "credential store error: {message}"),
            Self::ProviderHttp(message) => write!(f, "provider HTTP error: {message}"),
            Self::ProviderResponse(message) => write!(f, "provider response error: {message}"),
        }
    }
}

impl std::error::Error for ModelRuntimeError {}

impl From<reqwest::Error> for ModelRuntimeError {
    fn from(error: reqwest::Error) -> Self {
        Self::ProviderHttp(error.to_string())
    }
}
