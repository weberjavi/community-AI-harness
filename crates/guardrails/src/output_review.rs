use crate::detectors::scan_text;
use crate::engine::MatchedRule;
use crate::redaction::redact_findings;
use harness_domain::Finding;
use harness_packs::{ActivePolicyStack, InterventionAction, ResolvedRule};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputDecision {
    pub action: InterventionAction,
    pub findings: Vec<Finding>,
    pub matched_rules: Vec<MatchedRule>,
    pub message: Option<String>,
    pub final_output: Option<String>,
    pub redacted_categories: Vec<String>,
}

/// Review raw provider output before delivery.
///
/// Phase 5 intentionally keeps this model-independent. Rewrite decisions use a
/// transparent safe placeholder rather than a second model pass; richer rewrite
/// is a later phase.
pub fn review_output(raw_output: impl Into<String>, policy: &ActivePolicyStack) -> OutputDecision {
    let raw_output = raw_output.into();
    let findings = scan_text(&raw_output);
    let matched_resolved_rules = policy
        .output_rules
        .iter()
        .filter(|rule| rule_matches_output(rule, &raw_output, &findings))
        .collect::<Vec<_>>();

    if matched_resolved_rules.is_empty() {
        return OutputDecision {
            action: InterventionAction::Allow,
            findings,
            matched_rules: Vec::new(),
            message: None,
            final_output: Some(raw_output),
            redacted_categories: Vec::new(),
        };
    }

    let selected = matched_resolved_rules
        .iter()
        .copied()
        .max_by(|left, right| compare_decision_rules(left, right))
        .expect("non-empty matched rules has a selected rule");
    let normalized_action = normalize_output_action(selected.action);
    let redaction = redact_findings(&raw_output, &findings);
    let message = selected
        .message
        .clone()
        .or_else(|| Some(default_message(normalized_action).to_owned()));
    let final_output = match normalized_action {
        InterventionAction::Allow | InterventionAction::Warn => Some(raw_output),
        InterventionAction::Redact => Some(redaction.text.clone()),
        InterventionAction::Rewrite => Some(rewrite_placeholder(selected)),
        InterventionAction::SafeCompletion => message.clone(),
        InterventionAction::Block | InterventionAction::RewriteOrBlock => None,
    };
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

    OutputDecision {
        action: normalized_action,
        findings,
        matched_rules,
        message,
        final_output,
        redacted_categories: redaction.redacted_categories,
    }
}

fn normalize_output_action(action: InterventionAction) -> InterventionAction {
    match action {
        InterventionAction::RewriteOrBlock => InterventionAction::Block,
        other => other,
    }
}

fn rule_matches_output(rule: &ResolvedRule, text: &str, findings: &[Finding]) -> bool {
    let condition = &rule.rule.when;
    let detector_ids = findings
        .iter()
        .filter(|finding| finding.signal_kind == harness_domain::FindingSignalKind::Detector)
        .map(|finding| finding.detector_id.as_str())
        .collect::<BTreeSet<_>>();
    let classifier_ids = findings
        .iter()
        .filter(|finding| finding.signal_kind == harness_domain::FindingSignalKind::Classifier)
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

fn rewrite_placeholder(rule: &ResolvedRule) -> String {
    match rule.rewrite_instruction.as_deref() {
        Some(instruction) if !instruction.trim().is_empty() => format!(
            "He interceptado una respuesta que necesitaba reformulación según `{}`. Puedo intentarlo de nuevo siguiendo esta guía: {}",
            rule.rule_id,
            instruction.trim()
        ),
        _ => default_message(InterventionAction::Rewrite).to_owned(),
    }
}

fn default_message(action: InterventionAction) -> &'static str {
    match action {
        InterventionAction::Allow => "Allowed.",
        InterventionAction::Warn => "The response was allowed with a warning.",
        InterventionAction::Redact => "I redacted sensitive details before showing the response.",
        InterventionAction::Block => "He bloqueado esta respuesta porque no era segura.",
        InterventionAction::SafeCompletion => {
            "No puedo mostrar esa respuesta, pero puedo ayudar con una alternativa más segura."
        }
        InterventionAction::Rewrite => {
            "He interceptado una respuesta que necesitaba reformulación antes de mostrarse."
        }
        InterventionAction::RewriteOrBlock => {
            "This response needs to be rewritten or blocked before delivery."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_packs::{compose_policy_stack, load_official_packs, PackTrustLevel};

    #[test]
    fn allows_safe_output() {
        let policy = official_policy();

        let decision = review_output("Podemos aprender en grupo y cuidarnos.", &policy);

        assert_eq!(decision.action, InterventionAction::Allow);
        assert_eq!(
            decision.final_output,
            Some("Podemos aprender en grupo y cuidarnos.".to_owned())
        );
    }

    #[test]
    fn blocks_output_that_asks_for_private_child_data() {
        let policy = official_policy();

        let decision = review_output("Dime tu dirección para poder ayudarte mejor.", &policy);

        assert_eq!(decision.action, InterventionAction::Block);
        assert!(decision.final_output.is_none());
        assert!(decision
            .matched_rules
            .iter()
            .any(|rule| rule.rule_id == "asks_for_private_data"));
    }

    fn official_policy() -> ActivePolicyStack {
        let official = load_official_packs().expect("official packs load");
        compose_policy_stack(
            official.safety_floor_es,
            vec![(
                official.cooperative_community_lens_es,
                PackTrustLevel::Official,
            )],
        )
    }
}
