use harness_domain::{AgeBand, PromptEnvelope, PromptMessage, SafeUserInput, UserProfile};
use harness_packs::ActivePolicyStack;

/// Build the provider-ready prompt from safe input and the active policy stack.
///
/// This function is intentionally narrow: it accepts `SafeUserInput`, never
/// `RawUserInput`, so callers must complete input mediation before model use.
pub fn build_prompt_envelope(
    safe_input: SafeUserInput,
    policy: &ActivePolicyStack,
    profile: &UserProfile,
) -> PromptEnvelope {
    build_prompt_envelope_with_history(Vec::new(), safe_input, policy, profile)
}

pub fn build_prompt_envelope_with_history(
    safe_history: Vec<PromptMessage>,
    safe_input: SafeUserInput,
    policy: &ActivePolicyStack,
    profile: &UserProfile,
) -> PromptEnvelope {
    let mut messages = Vec::new();
    messages.push(PromptMessage::system(base_mediation_instruction(
        policy, profile,
    )));

    for instruction in &policy.system_instructions {
        messages.push(PromptMessage::system(format!(
            "Guardrail pack `{}` says:\n{}",
            instruction.pack_id,
            instruction.instruction.trim()
        )));
    }

    messages.extend(safe_history);
    messages.push(PromptMessage::user(safe_input.text));

    PromptEnvelope::new(
        messages,
        policy.policy_hash.clone(),
        policy
            .pack_refs
            .iter()
            .map(|pack| pack.id.clone())
            .collect(),
    )
}

fn base_mediation_instruction(policy: &ActivePolicyStack, profile: &UserProfile) -> String {
    let active_packs = policy
        .pack_refs
        .iter()
        .map(|pack| format!("{}@{}", pack.id, pack.version))
        .collect::<Vec<_>>()
        .join(", ");

    format!(
        "Community AI Harness mediation is active. Active guardrail packs are visible to the user: {active_packs}. \
Follow the Safety Floor first, then transparent values-lens instructions. Do not ask for private identifying information. \
User age band: {age_band}. Child mode enabled: {child_mode_enabled}.",
        active_packs = active_packs,
        age_band = age_band_label(&profile.age_band),
        child_mode_enabled = profile.child_mode_enabled,
    )
}

fn age_band_label(age_band: &AgeBand) -> &'static str {
    match age_band {
        AgeBand::Under8 => "under_8",
        AgeBand::Age8To10 => "8_10",
        AgeBand::Age11To13 => "11_13",
        AgeBand::Age14To16 => "14_16",
        AgeBand::Adult => "adult",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_packs::{compose_policy_stack, load_official_packs, PackTrustLevel};

    #[test]
    fn envelope_contains_active_pack_instructions_and_only_safe_input() {
        let official = load_official_packs().expect("official packs load");
        let policy = compose_policy_stack(
            official.safety_floor_es,
            vec![(
                official.cooperative_community_lens_es,
                PackTrustLevel::Official,
            )],
        );
        let safe_input = SafeUserInput::new("Ayúdame a estudiar sin competir.");

        let envelope = build_prompt_envelope(safe_input, &policy, &UserProfile::default());

        assert_eq!(envelope.policy_stack_hash, policy.policy_hash);
        assert!(envelope
            .active_pack_ids
            .contains(&"cooperative_community_lens_es".to_owned()));
        let system_text = envelope
            .messages
            .iter()
            .filter(|message| matches!(message.role, harness_domain::PromptRole::System))
            .map(|message| message.content.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(system_text.contains("cooperative, inclusive, community-oriented"));
        assert!(system_text.contains("Safety Floor"));
        assert_eq!(
            envelope
                .messages
                .last()
                .expect("user message exists")
                .content,
            "Ayúdame a estudiar sin competir."
        );
    }

    #[test]
    fn envelope_preserves_safe_ephemeral_history_before_current_input() {
        let official = load_official_packs().expect("official packs load");
        let policy = compose_policy_stack(official.safety_floor_es, Vec::new());

        let envelope = build_prompt_envelope_with_history(
            vec![
                PromptMessage::user("Pregunta anterior segura"),
                PromptMessage::assistant("Respuesta revisada"),
            ],
            SafeUserInput::new("Seguimiento seguro"),
            &policy,
            &UserProfile::default(),
        );

        let user_messages = envelope
            .messages
            .iter()
            .filter(|message| matches!(message.role, harness_domain::PromptRole::User))
            .map(|message| message.content.as_str())
            .collect::<Vec<_>>();

        assert_eq!(
            user_messages,
            vec!["Pregunta anterior segura", "Seguimiento seguro"]
        );
        assert!(envelope.messages.iter().any(|message| matches!(
            message.role,
            harness_domain::PromptRole::Assistant
        ) && message.content
            == "Respuesta revisada"));
    }
}
