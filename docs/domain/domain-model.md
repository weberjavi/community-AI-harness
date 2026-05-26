# Domain Model

This document classifies the core concepts as entities, value objects, aggregates, and trusted/untrusted representations.

## Trusted and untrusted representations

| Representation | Trust level | Notes |
|---|---|---|
| `RawUserInput` | untrusted | Exact user text/attachments before scanning. |
| `ParsedUserInput` | partially trusted | Shape has been parsed, but safety not decided. |
| `ScannedUserInput` | partially trusted | Findings are attached. |
| `SafeUserInput` | trusted for prompt building | Allowed or redacted according to policy. |
| `PromptEnvelope` | trusted for provider call | Only representation allowed to reach Model Provider. |
| `RawModelOutput` | untrusted | Provider output before review. |
| `ReviewedModelOutput` | trusted for delivery | Passed or transformed by Output Review. |
| `DeliveredAnswer` | final | User-visible result. |

Important rule:

`RawUserInput` must never cross into cloud provider adapters.

## Entities

### `UserProfile`

Why entity:

Continuity over time matters. A profile owns local settings such as age band, active policy stack, selected provider, and history preference.

Important fields:

- `profile_id`
- `display_name`
- `age_band`
- `child_mode_enabled`
- `active_policy_stack_id`
- `selected_provider_id`
- `history_mode`

Invariants:

- child mode requires Safety Floor active
- cloud mode must be explicit

### `GuardrailPack`

Why entity:

Identified by `pack_id + version`; lifecycle includes import, validation, installation, activation, review/trust status.

Important fields:

- `pack_id`
- `version`
- `name`
- `language`
- `trust_level`
- `source`
- `schema_validated_at`

Invariants:

- cannot activate if schema invalid
- cannot execute code

### `ModelInstallation`

Why entity:

A local model has lifecycle: catalog entry, download, checksum verification, license acceptance, activation, deletion.

Important fields:

- `model_id`
- `provider_kind = local_llama_cpp`
- `file_path`
- `sha256`
- `license_accepted`
- `status`

Invariants:

- activated model must exist on disk
- checksum must be verified
- license must be accepted

### `MediatedInteraction`

Why entity:

A single interaction has lifecycle state and may emit Local Evidence Events.

Important fields:

- `interaction_id`
- `profile_id`
- `state`
- `input_findings`
- `input_intervention`
- `provider_kind`
- `model_id`
- `output_findings`
- `output_intervention`

Invariants:

- delivered interaction must have passed output review
- cloud interaction must have used Prompt Envelope, not Raw User Input

### `ConversationSession`

Why entity:

Optional continuity when local history is enabled.

Default:

Disabled or ephemeral.

## Value objects

| Value object | Meaning |
|---|---|
| `PackId` | Stable pack identifier. |
| `PackVersion` | Semantic version for a pack. |
| `RuleId` | Stable identifier for a pack rule. |
| `DetectorId` | Stable identifier for detector source. |
| `TrustLevel` | `official`, `reviewed`, `community`, `local_only`. |
| `AgeBand` | Example: `under_8`, `8_10`, `11_13`, `14_16`, `adult`. |
| `LanguageTag` | BCP-47-like language tag, e.g. `es`, `en`. |
| `PolicyPriority` | Numeric priority for rule ordering. |
| `SensitiveSpan` | A detected text range and category. |
| `RedactedPrompt` | Prompt after replacing sensitive spans. |
| `PromptEnvelope` | Final provider-ready prompt. |
| `ModelId` | Stable model identifier. |
| `ProviderKind` | `llama_cpp`, `openai_compatible`, `anthropic`, etc. |
| `Checksum` | SHA-256 checksum for model/pack source. |
| `InterventionAction` | `allow`, `warn`, `redact`, `block`, `rewrite`, etc. |
| `FindingCategory` | Category such as `phone_number`, `self_harm`, `hustle_framing`. |
| `PolicyStackHash` | Hash of active packs/rules for reproducibility. |

## Aggregates

### `ActivePolicyStack`

Aggregate root: `ActivePolicyStack`

Contains:

- Safety Floor reference
- selected Guardrail Packs
- resolved rules
- conflict resolution output
- hash

Invariants:

- Safety Floor is always present in child mode
- Safety Floor hard rules cannot be disabled by community packs
- conflict resolution is deterministic
- only schema-valid packs participate

### `ModelInstallation`

Aggregate root: `ModelInstallation`

Contains:

- model metadata
- local file state
- checksum result
- license acceptance
- load status

Invariants:

- no activation without checksum
- no activation without license acceptance
- unavailable file means model is not loadable

### `MediatedInteraction`

Aggregate root: `MediatedInteraction`

Contains:

- lifecycle state
- findings
- interventions
- provider reference
- output review result

Invariants:

- blocked input cannot transition to `sent_to_model`
- `delivered` requires output review
- cloud provider calls require Safe User Input / Prompt Envelope

## Failure taxonomy

| Failure | Category | Owner | Recovery |
|---|---|---|---|
| invalid pack YAML | contract failure | Pack Governance | show validation error |
| pack schema invalid | contract failure | Pack Governance | reject activation |
| community pack tries to override Safety Floor | domain rejection | Pack Governance | reject conflicting rule |
| raw input contains phone/address | domain safety finding | Interaction Mediation | block/warn/redact per policy |
| llama.cpp process fails | operational failure | Model Runtime | restart/show error |
| model download checksum mismatch | operational/security failure | Model Runtime | delete file/retry |
| cloud provider timeout | operational failure | Model Runtime | retry or show unavailable |
| API key invalid | contract/operational failure | Model Runtime | ask user to update key |
| output contains unsafe request | domain safety finding | Interaction Mediation | rewrite/block/safe-complete |

## Cross-context contracts

### Interaction Mediation -> Guardrail Pack Governance

Request:

- active profile id
- active pack selection

Response:

- Active Policy Stack
- stable policy hash
- executable rules

Failures:

- no active valid policy stack
- safety floor unavailable

### Interaction Mediation -> Model Runtime

Request:

- Prompt Envelope
- selected provider

Response:

- token stream or provider failure

Important contract:

Model Runtime never receives Raw User Input.

### Interaction Mediation -> Local Evidence

Request:

- interaction metadata
- findings categories
- intervention action
- policy hash
- provider/model metadata

Response:

- stored event id or storage failure

Important contract:

Local Evidence should not require full transcript storage.
