use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SUPPORTED_API_VERSION: &str = "safeharness.dev/v1alpha1";
pub const SUPPORTED_KIND: &str = "GuardrailPack";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GuardrailPack {
    #[serde(rename = "apiVersion")]
    pub api_version: String,
    pub kind: String,
    pub metadata: PackMetadata,
    pub spec: GuardrailSpec,
}

impl GuardrailPack {
    pub fn stable_ref(&self) -> String {
        format!("{}@{}", self.metadata.id, self.metadata.version)
    }

    pub fn is_supported_contract(&self) -> bool {
        self.api_version == SUPPORTED_API_VERSION && self.kind == SUPPORTED_KIND
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PackMetadata {
    pub id: String,
    pub name: String,
    pub version: String,
    pub language: String,
    #[serde(default)]
    pub authors: Vec<String>,
    pub license: String,
    #[serde(default)]
    pub homepage: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GuardrailSpec {
    #[serde(rename = "intendedUse", default)]
    pub intended_use: Option<IntendedUse>,
    pub priority: u16,
    #[serde(default)]
    pub principles: Vec<String>,
    #[serde(rename = "systemInstructions", default)]
    pub system_instructions: Option<String>,
    #[serde(rename = "inputRules", default)]
    pub input_rules: Vec<Rule>,
    #[serde(rename = "outputRules", default)]
    pub output_rules: Vec<Rule>,
    #[serde(default)]
    pub messages: BTreeMap<String, String>,
    #[serde(default)]
    pub evals: Vec<PackEval>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct IntendedUse {
    #[serde(default)]
    pub users: Vec<String>,
    #[serde(rename = "ageRange", default)]
    pub age_range: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    pub when: RuleCondition,
    pub action: InterventionAction,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(rename = "messageRef", default)]
    pub message_ref: Option<String>,
    #[serde(rename = "rewriteInstruction", default)]
    pub rewrite_instruction: Option<String>,
}

impl Rule {
    pub fn message<'a>(&'a self, pack: &'a GuardrailPack) -> Option<&'a str> {
        self.message.as_deref().or_else(|| {
            self.message_ref
                .as_ref()
                .and_then(|key| pack.spec.messages.get(key))
                .map(String::as_str)
        })
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RuleCondition {
    #[serde(rename = "detectorsAny", default)]
    pub detectors_any: Vec<String>,
    #[serde(rename = "detectorsAll", default)]
    pub detectors_all: Vec<String>,
    #[serde(rename = "phrasesAny", default)]
    pub phrases_any: Vec<String>,
    #[serde(rename = "classifiersAny", default)]
    pub classifiers_any: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterventionAction {
    Allow,
    Warn,
    Redact,
    Block,
    SafeCompletion,
    Rewrite,
    RewriteOrBlock,
}

impl InterventionAction {
    pub fn strictness_rank(self) -> u8 {
        match self {
            Self::Allow => 0,
            Self::Warn => 1,
            Self::Redact => 2,
            Self::Rewrite => 3,
            Self::RewriteOrBlock => 4,
            Self::SafeCompletion => 5,
            Self::Block => 6,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PackEval {
    pub id: String,
    pub input: String,
    pub expected: EvaluationExpectation,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct EvaluationExpectation {
    #[serde(default)]
    pub action: Option<InterventionAction>,
    #[serde(default)]
    pub contains: Vec<String>,
    #[serde(rename = "notContains", default)]
    pub not_contains: Vec<String>,
    #[serde(rename = "detectorsAny", default)]
    pub detectors_any: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackTrustLevel {
    Official,
    Reviewed,
    Community,
    LocalOnly,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackSource {
    OfficialBundled,
    ImportedPath(String),
    PastedYaml,
    TestFixture,
}
