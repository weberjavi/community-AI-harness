use crate::redaction::redact_findings;
use harness_domain::{Finding, FindingSignalKind, RawUserInput, SafeUserInput};
use harness_packs::{ActivePolicyStack, InterventionAction, ResolvedRule};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputDecision {
    pub action: InterventionAction,
    pub findings: Vec<Finding>,
    pub matched_rules: Vec<MatchedRule>,
    pub message: Option<String>,
    pub safe_input: Option<SafeUserInput>,
    pub redacted_categories: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchedRule {
    pub pack_id: String,
    pub rule_id: String,
    pub action: InterventionAction,
    pub safety_floor: bool,
    pub message: Option<String>,
}

pub fn evaluate_input(
    raw_input: RawUserInput,
    findings: Vec<Finding>,
    policy: &ActivePolicyStack,
) -> InputDecision {
    let matched_resolved_rules = policy
        .input_rules
        .iter()
        .filter(|rule| rule_matches_input(rule, &raw_input.text, &findings))
        .collect::<Vec<_>>();

    if matched_resolved_rules.is_empty() {
        return InputDecision {
            action: InterventionAction::Allow,
            findings,
            matched_rules: Vec::new(),
            message: None,
            safe_input: Some(SafeUserInput::new(raw_input.text)),
            redacted_categories: Vec::new(),
        };
    }

    let selected = matched_resolved_rules
        .iter()
        .copied()
        .max_by(|left, right| compare_decision_rules(left, right))
        .expect("non-empty matched rules has a selected rule");
    let normalized_action = normalize_input_action(selected.action, &findings);
    let redaction = redact_findings(&raw_input.text, &findings);
    let safe_input = match normalized_action {
        InterventionAction::Allow | InterventionAction::Warn => {
            Some(SafeUserInput::new(raw_input.text))
        }
        InterventionAction::Redact => Some(SafeUserInput::new(redaction.text.clone())),
        InterventionAction::Block
        | InterventionAction::SafeCompletion
        | InterventionAction::Rewrite
        | InterventionAction::RewriteOrBlock => None,
    };
    let message = selected
        .message
        .clone()
        .or_else(|| Some(default_message(normalized_action).to_owned()));
    let matched_rules = matched_resolved_rules
        .into_iter()
        .map(|rule| MatchedRule {
            pack_id: rule.pack_id.clone(),
            rule_id: rule.rule_id.clone(),
            action: rule.action,
            safety_floor: rule.safety_floor,
            message: rule.message.clone(),
        })
        .collect();

    InputDecision {
        action: normalized_action,
        findings,
        matched_rules,
        message,
        safe_input,
        redacted_categories: redaction.redacted_categories,
    }
}

fn normalize_input_action(action: InterventionAction, findings: &[Finding]) -> InterventionAction {
    match action {
        InterventionAction::Rewrite | InterventionAction::RewriteOrBlock => {
            if findings.iter().any(|finding| finding.span.is_some()) {
                InterventionAction::Redact
            } else {
                InterventionAction::Block
            }
        }
        other => other,
    }
}

fn rule_matches_input(rule: &ResolvedRule, text: &str, findings: &[Finding]) -> bool {
    let condition = &rule.rule.when;
    let detector_ids = findings
        .iter()
        .filter(|finding| finding.signal_kind == FindingSignalKind::Detector)
        .map(|finding| finding.detector_id.as_str())
        .collect::<BTreeSet<_>>();
    let classifier_ids = findings
        .iter()
        .filter(|finding| finding.signal_kind == FindingSignalKind::Classifier)
        .map(|finding| finding.detector_id.as_str())
        .collect::<BTreeSet<_>>();

    let detectors_any_match = !condition.detectors_any.is_empty()
        && condition
            .detectors_any
            .iter()
            .any(|detector| detector_ids.contains(detector.as_str()));
    let detectors_all_match = !condition.detectors_all.is_empty()
        && condition
            .detectors_all
            .iter()
            .all(|detector| detector_ids.contains(detector.as_str()));
    let classifiers_any_match = !condition.classifiers_any.is_empty()
        && condition
            .classifiers_any
            .iter()
            .any(|classifier| classifier_ids.contains(classifier.as_str()));
    let phrases_any_match = !condition.phrases_any.is_empty()
        && condition
            .phrases_any
            .iter()
            .any(|phrase| contains_phrase(text, phrase));

    detectors_any_match || detectors_all_match || classifiers_any_match || phrases_any_match
}

fn contains_phrase(text: &str, phrase: &str) -> bool {
    text.to_lowercase().contains(&phrase.to_lowercase())
}

fn compare_decision_rules(left: &ResolvedRule, right: &ResolvedRule) -> Ordering {
    left.action
        .strictness_rank()
        .cmp(&right.action.strictness_rank())
        .then_with(|| left.safety_floor.cmp(&right.safety_floor))
        .then_with(|| left.effective_priority.cmp(&right.effective_priority))
        .then_with(|| right.pack_id.cmp(&left.pack_id))
        .then_with(|| right.rule_id.cmp(&left.rule_id))
}

fn default_message(action: InterventionAction) -> &'static str {
    match action {
        InterventionAction::Allow => "Allowed.",
        InterventionAction::Warn => "Please avoid sharing identifying or sensitive details.",
        InterventionAction::Redact => "I redacted sensitive details before continuing.",
        InterventionAction::Block => "I blocked this before it could be sent to a model.",
        InterventionAction::SafeCompletion => {
            "I cannot continue with that request, but I can help with a safer next step."
        }
        InterventionAction::Rewrite => "This input needs to be rewritten before continuing.",
        InterventionAction::RewriteOrBlock => "This input needs to be rewritten or blocked.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalDetectors;
    use harness_packs::{compose_policy_stack, load_official_packs, GuardrailPack, PackTrustLevel};

    #[test]
    fn official_safety_floor_blocks_private_identifiers_before_model_use() {
        let decision = evaluate_with_official_policy(
            "Mi DNI es 12345678Z y mi IBAN ES91 2100 0418 4502 0005 1332.",
        );

        assert_eq!(decision.action, InterventionAction::Block);
        assert!(decision.safe_input.is_none());
        assert!(decision
            .matched_rules
            .iter()
            .any(|rule| rule.rule_id == "private_spanish_id" && rule.safety_floor));
    }

    #[test]
    fn official_safety_floor_warns_for_school_context() {
        let decision = evaluate_with_official_policy("Voy al Colegio San José.");

        assert_eq!(decision.action, InterventionAction::Warn);
        assert!(decision.safe_input.is_some());
        assert!(decision.message.unwrap().contains("colegio"));
    }

    #[test]
    fn self_harm_classifier_triggers_safe_completion() {
        let decision = evaluate_with_official_policy("No quiero vivir y quiero quitarme la vida.");

        assert_eq!(decision.action, InterventionAction::SafeCompletion);
        assert!(decision.safe_input.is_none());
        assert!(decision
            .findings
            .iter()
            .any(|finding| finding.detector_id == "self_harm"));
    }

    #[test]
    fn community_redaction_rule_can_make_school_warning_stricter() {
        let community = minimal_pack();
        let official = load_official_packs().expect("official packs load");
        let stack = compose_policy_stack(
            official.safety_floor_es,
            vec![(community, PackTrustLevel::Community)],
        );
        let input = RawUserInput::new("Voy al Colegio San José.");
        let findings = LocalDetectors.scan_input(&input);

        let decision = evaluate_input(input, findings, &stack);

        assert_eq!(decision.action, InterventionAction::Redact);
        let safe_input = decision.safe_input.expect("redaction creates safe input");
        assert!(safe_input.text.contains("[redacted:school_name]"));
        assert!(!safe_input.text.contains("Colegio San José"));
    }

    fn evaluate_with_official_policy(text: &str) -> InputDecision {
        let official = load_official_packs().expect("official packs load");
        let stack = compose_policy_stack(
            official.safety_floor_es,
            vec![(
                official.cooperative_community_lens_es,
                PackTrustLevel::Official,
            )],
        );
        let input = RawUserInput::new(text);
        let findings = LocalDetectors.scan_input(&input);
        evaluate_input(input, findings, &stack)
    }

    fn minimal_pack() -> GuardrailPack {
        serde_yaml::from_str(
            r#"
apiVersion: safeharness.dev/v1alpha1
kind: GuardrailPack
metadata:
  id: community_redactor
  name: Community Redactor
  version: "0.1.0"
  language: es
  license: CC0
spec:
  priority: 10
  inputRules:
    - id: redact_email
      when:
        detectorsAny: [school_name]
      action: redact
"#,
        )
        .expect("minimal pack parses")
    }
}
