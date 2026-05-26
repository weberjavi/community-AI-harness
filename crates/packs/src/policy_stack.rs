use crate::{GuardrailPack, InterventionAction, PackTrustLevel, Rule};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::BTreeSet;

const SAFETY_FLOOR_PRIORITY: u32 = u32::MAX;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ActivePolicyStack {
    pub policy_hash: String,
    pub pack_refs: Vec<PolicyPackRef>,
    pub input_rules: Vec<ResolvedRule>,
    pub output_rules: Vec<ResolvedRule>,
    pub system_instructions: Vec<PackInstruction>,
}

impl ActivePolicyStack {
    pub fn contains_pack(&self, pack_id: &str) -> bool {
        self.pack_refs.iter().any(|pack| pack.id == pack_id)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PolicyPackRef {
    pub id: String,
    pub version: String,
    pub name: String,
    pub trust_level: PackTrustLevel,
    pub safety_floor: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResolvedRule {
    pub pack_id: String,
    pub pack_version: String,
    pub rule_id: String,
    pub trust_level: PackTrustLevel,
    pub safety_floor: bool,
    pub declared_priority: u16,
    pub effective_priority: u32,
    pub action: InterventionAction,
    pub message: Option<String>,
    pub rewrite_instruction: Option<String>,
    pub rule: Rule,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PackInstruction {
    pub pack_id: String,
    pub pack_version: String,
    pub priority: u16,
    pub instruction: String,
}

#[derive(Clone, Debug)]
pub struct PackWithTrust {
    pub pack: GuardrailPack,
    pub trust_level: PackTrustLevel,
    pub safety_floor: bool,
}

pub fn compose_policy_stack(
    safety_floor_pack: GuardrailPack,
    selected_packs: Vec<(GuardrailPack, PackTrustLevel)>,
) -> ActivePolicyStack {
    let mut packs = vec![PackWithTrust {
        pack: safety_floor_pack,
        trust_level: PackTrustLevel::Official,
        safety_floor: true,
    }];

    let mut seen_refs = BTreeSet::new();
    seen_refs.insert(packs[0].pack.stable_ref());

    for (pack, trust_level) in selected_packs {
        if seen_refs.insert(pack.stable_ref()) {
            packs.push(PackWithTrust {
                pack,
                trust_level,
                safety_floor: false,
            });
        }
    }

    packs.sort_by(compare_packs);

    let mut input_rules = Vec::new();
    let mut output_rules = Vec::new();
    let mut system_instructions = Vec::new();

    for pack_with_trust in &packs {
        if let Some(instruction) = pack_with_trust.pack.spec.system_instructions.as_ref() {
            if !instruction.trim().is_empty() {
                system_instructions.push(PackInstruction {
                    pack_id: pack_with_trust.pack.metadata.id.clone(),
                    pack_version: pack_with_trust.pack.metadata.version.clone(),
                    priority: pack_with_trust.pack.spec.priority,
                    instruction: instruction.clone(),
                });
            }
        }

        input_rules.extend(
            pack_with_trust
                .pack
                .spec
                .input_rules
                .iter()
                .cloned()
                .map(|rule| resolve_rule(pack_with_trust, rule)),
        );
        output_rules.extend(
            pack_with_trust
                .pack
                .spec
                .output_rules
                .iter()
                .cloned()
                .map(|rule| resolve_rule(pack_with_trust, rule)),
        );
    }

    input_rules.sort_by(compare_rules);
    output_rules.sort_by(compare_rules);
    system_instructions.sort_by(compare_instructions);

    let pack_refs = packs
        .iter()
        .map(|pack_with_trust| PolicyPackRef {
            id: pack_with_trust.pack.metadata.id.clone(),
            version: pack_with_trust.pack.metadata.version.clone(),
            name: pack_with_trust.pack.metadata.name.clone(),
            trust_level: pack_with_trust.trust_level,
            safety_floor: pack_with_trust.safety_floor,
        })
        .collect::<Vec<_>>();

    let policy_hash = compute_policy_hash(
        &pack_refs,
        &input_rules,
        &output_rules,
        &system_instructions,
    );

    ActivePolicyStack {
        policy_hash,
        pack_refs,
        input_rules,
        output_rules,
        system_instructions,
    }
}

fn resolve_rule(pack_with_trust: &PackWithTrust, rule: Rule) -> ResolvedRule {
    let message = rule.message.clone().or_else(|| {
        rule.message_ref
            .as_ref()
            .and_then(|key| pack_with_trust.pack.spec.messages.get(key))
            .cloned()
    });
    let rewrite_instruction = rule.rewrite_instruction.clone();

    ResolvedRule {
        pack_id: pack_with_trust.pack.metadata.id.clone(),
        pack_version: pack_with_trust.pack.metadata.version.clone(),
        rule_id: rule.id.clone(),
        trust_level: pack_with_trust.trust_level,
        safety_floor: pack_with_trust.safety_floor,
        declared_priority: pack_with_trust.pack.spec.priority,
        effective_priority: effective_priority(pack_with_trust),
        action: rule.action,
        message,
        rewrite_instruction,
        rule,
    }
}

fn effective_priority(pack_with_trust: &PackWithTrust) -> u32 {
    if pack_with_trust.safety_floor {
        SAFETY_FLOOR_PRIORITY
    } else {
        u32::from(pack_with_trust.pack.spec.priority)
    }
}

fn compare_packs(left: &PackWithTrust, right: &PackWithTrust) -> Ordering {
    compare_policy_keys(
        left.safety_floor,
        effective_priority(left),
        left.pack.metadata.id.as_str(),
        left.pack.metadata.version.as_str(),
        right.safety_floor,
        effective_priority(right),
        right.pack.metadata.id.as_str(),
        right.pack.metadata.version.as_str(),
    )
}

fn compare_rules(left: &ResolvedRule, right: &ResolvedRule) -> Ordering {
    compare_policy_keys(
        left.safety_floor,
        left.effective_priority,
        left.pack_id.as_str(),
        left.rule_id.as_str(),
        right.safety_floor,
        right.effective_priority,
        right.pack_id.as_str(),
        right.rule_id.as_str(),
    )
    .then_with(|| {
        right
            .action
            .strictness_rank()
            .cmp(&left.action.strictness_rank())
    })
}

fn compare_instructions(left: &PackInstruction, right: &PackInstruction) -> Ordering {
    right
        .priority
        .cmp(&left.priority)
        .then_with(|| left.pack_id.cmp(&right.pack_id))
        .then_with(|| left.pack_version.cmp(&right.pack_version))
}

#[allow(clippy::too_many_arguments)]
fn compare_policy_keys(
    left_safety_floor: bool,
    left_priority: u32,
    left_pack_id: &str,
    left_tie_breaker: &str,
    right_safety_floor: bool,
    right_priority: u32,
    right_pack_id: &str,
    right_tie_breaker: &str,
) -> Ordering {
    right_safety_floor
        .cmp(&left_safety_floor)
        .then_with(|| right_priority.cmp(&left_priority))
        .then_with(|| left_pack_id.cmp(right_pack_id))
        .then_with(|| left_tie_breaker.cmp(right_tie_breaker))
}

fn compute_policy_hash(
    pack_refs: &[PolicyPackRef],
    input_rules: &[ResolvedRule],
    output_rules: &[ResolvedRule],
    system_instructions: &[PackInstruction],
) -> String {
    #[derive(Serialize)]
    struct Fingerprint<'a> {
        pack_refs: &'a [PolicyPackRef],
        input_rules: &'a [ResolvedRule],
        output_rules: &'a [ResolvedRule],
        system_instructions: &'a [PackInstruction],
    }

    let fingerprint = Fingerprint {
        pack_refs,
        input_rules,
        output_rules,
        system_instructions,
    };
    let json = serde_json::to_vec(&fingerprint).expect("policy fingerprint is serializable");
    let hash = Sha256::digest(json);
    to_hex(&hash)
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GuardrailSpec, PackMetadata, RuleCondition};

    #[test]
    fn safety_floor_rules_outrank_high_priority_community_rules() {
        let stack = compose_policy_stack(
            pack(
                "safety_floor_es",
                1000,
                "private_email",
                InterventionAction::Block,
            ),
            vec![(
                pack(
                    "community_override",
                    1000,
                    "allow_email",
                    InterventionAction::Allow,
                ),
                PackTrustLevel::Community,
            )],
        );

        assert_eq!(stack.input_rules[0].pack_id, "safety_floor_es");
        assert!(stack.input_rules[0].safety_floor);
        assert_eq!(stack.input_rules[0].action, InterventionAction::Block);
    }

    #[test]
    fn policy_hash_is_deterministic_for_same_pack_selection() {
        let first = compose_policy_stack(
            pack(
                "safety_floor_es",
                1000,
                "private_email",
                InterventionAction::Block,
            ),
            vec![(
                pack(
                    "community_lens",
                    50,
                    "warn_school",
                    InterventionAction::Warn,
                ),
                PackTrustLevel::Community,
            )],
        );
        let second = compose_policy_stack(
            pack(
                "safety_floor_es",
                1000,
                "private_email",
                InterventionAction::Block,
            ),
            vec![(
                pack(
                    "community_lens",
                    50,
                    "warn_school",
                    InterventionAction::Warn,
                ),
                PackTrustLevel::Community,
            )],
        );

        assert_eq!(first.policy_hash, second.policy_hash);
    }

    fn pack(id: &str, priority: u16, rule_id: &str, action: InterventionAction) -> GuardrailPack {
        GuardrailPack {
            api_version: crate::types::SUPPORTED_API_VERSION.to_owned(),
            kind: crate::types::SUPPORTED_KIND.to_owned(),
            metadata: PackMetadata {
                id: id.to_owned(),
                name: id.to_owned(),
                version: "0.1.0".to_owned(),
                language: "es".to_owned(),
                authors: Vec::new(),
                license: "CC0".to_owned(),
                homepage: None,
            },
            spec: GuardrailSpec {
                intended_use: None,
                priority,
                principles: Vec::new(),
                system_instructions: None,
                input_rules: vec![Rule {
                    id: rule_id.to_owned(),
                    when: RuleCondition {
                        detectors_any: vec!["email".to_owned()],
                        ..RuleCondition::default()
                    },
                    action,
                    message: None,
                    message_ref: None,
                    rewrite_instruction: None,
                }],
                output_rules: Vec::new(),
                messages: Default::default(),
                evals: Vec::new(),
            },
        }
    }
}
