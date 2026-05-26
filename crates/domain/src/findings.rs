use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawUserInput {
    pub text: String,
}

impl RawUserInput {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeUserInput {
    pub text: String,
}

impl SafeUserInput {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub category: String,
    pub detector_id: String,
    pub signal_kind: FindingSignalKind,
    pub severity: FindingSeverity,
    pub span: Option<SensitiveSpan>,
}

impl Finding {
    pub fn detector(
        category: impl Into<String>,
        detector_id: impl Into<String>,
        severity: FindingSeverity,
        span: Option<SensitiveSpan>,
    ) -> Self {
        Self {
            category: category.into(),
            detector_id: detector_id.into(),
            signal_kind: FindingSignalKind::Detector,
            severity,
            span,
        }
    }

    pub fn classifier(
        category: impl Into<String>,
        classifier_id: impl Into<String>,
        severity: FindingSeverity,
        span: Option<SensitiveSpan>,
    ) -> Self {
        Self {
            category: category.into(),
            detector_id: classifier_id.into(),
            signal_kind: FindingSignalKind::Classifier,
            severity,
            span,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingSignalKind {
    Detector,
    Classifier,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingSeverity {
    Info,
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SensitiveSpan {
    pub start: usize,
    pub end: usize,
}

impl SensitiveSpan {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub fn is_valid_for(self, text: &str) -> bool {
        self.start < self.end
            && self.end <= text.len()
            && text.is_char_boundary(self.start)
            && text.is_char_boundary(self.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_span_validates_byte_boundaries() {
        let text = "niña@example.com";

        assert!(SensitiveSpan::new(0, text.len()).is_valid_for(text));
        assert!(!SensitiveSpan::new(0, text.len() + 1).is_valid_for(text));
        assert!(!SensitiveSpan::new(1, 1).is_valid_for(text));
    }
}
