use harness_domain::Finding;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RedactionResult {
    pub text: String,
    pub redacted_categories: Vec<String>,
}

pub fn redact_findings(text: &str, findings: &[Finding]) -> RedactionResult {
    let mut spans = findings
        .iter()
        .filter_map(|finding| {
            let span = finding.span?;
            if span.is_valid_for(text) {
                Some((span, finding.category.as_str()))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    spans.sort_by(|left, right| {
        left.0
            .start
            .cmp(&right.0.start)
            .then_with(|| right.0.end.cmp(&left.0.end))
    });

    let mut output = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut categories = Vec::new();

    for (span, category) in spans {
        if span.start < cursor {
            continue;
        }

        output.push_str(&text[cursor..span.start]);
        output.push_str("[redacted:");
        output.push_str(category);
        output.push(']');
        categories.push(category.to_owned());
        cursor = span.end;
    }

    output.push_str(&text[cursor..]);
    categories.sort();
    categories.dedup();

    RedactionResult {
        text: output,
        redacted_categories: categories,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_domain::{FindingSeverity, SensitiveSpan};

    #[test]
    fn redacts_sensitive_spans_without_leaking_values() {
        let text = "email a@example.com and phone 612345678";
        let findings = vec![
            Finding::detector(
                "email",
                "email",
                FindingSeverity::High,
                Some(SensitiveSpan::new(6, 19)),
            ),
            Finding::detector(
                "phone_number",
                "phone_number",
                FindingSeverity::High,
                Some(SensitiveSpan::new(30, 39)),
            ),
        ];

        let result = redact_findings(text, &findings);

        assert_eq!(
            result.text,
            "email [redacted:email] and phone [redacted:phone_number]"
        );
        assert!(!result.text.contains("a@example.com"));
        assert!(!result.text.contains("612345678"));
    }

    #[test]
    fn skips_overlapping_spans_after_first_redaction() {
        let text = "token=abc123abc123";
        let findings = vec![
            Finding::detector(
                "secret_token",
                "secret_token",
                FindingSeverity::Critical,
                Some(SensitiveSpan::new(0, text.len())),
            ),
            Finding::detector(
                "api_key",
                "api_key",
                FindingSeverity::Critical,
                Some(SensitiveSpan::new(6, text.len())),
            ),
        ];

        let result = redact_findings(text, &findings);

        assert_eq!(result.text, "[redacted:secret_token]");
    }
}
