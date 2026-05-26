use serde::{Deserialize, Serialize};

/// Final provider-ready prompt. Model Runtime accepts this trusted type, not
/// `RawUserInput`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptEnvelope {
    pub messages: Vec<PromptMessage>,
    pub policy_stack_hash: String,
    pub active_pack_ids: Vec<String>,
}

impl PromptEnvelope {
    pub fn new(
        messages: Vec<PromptMessage>,
        policy_stack_hash: impl Into<String>,
        active_pack_ids: Vec<String>,
    ) -> Self {
        Self {
            messages,
            policy_stack_hash: policy_stack_hash.into(),
            active_pack_ids,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptMessage {
    pub role: PromptRole,
    pub content: String,
}

impl PromptMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: PromptRole::System,
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: PromptRole::User,
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: PromptRole::Assistant,
            content: content.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptRole {
    System,
    User,
    Assistant,
}

impl PromptRole {
    pub fn as_openai_role(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_roles_have_openai_wire_names() {
        assert_eq!(PromptRole::System.as_openai_role(), "system");
        assert_eq!(PromptRole::User.as_openai_role(), "user");
        assert_eq!(PromptRole::Assistant.as_openai_role(), "assistant");
    }
}
