# Workflows and States

This document describes the main business workflows independently from Tauri, Datastar, SQLite, or llama.cpp details.

## Workflow 1: Mediate User Prompt

Purpose:

Turn Raw User Input into a final user-visible answer while protecting privacy, applying child-safety rules, and shaping the model through the active Values Lens.

Trigger:

User submits a message in the desktop app.

Inputs:

- Raw User Input
- User Profile
- Active Policy Stack
- selected Model Provider

Outputs:

- delivered answer
- warning/block message
- safe completion
- Local Evidence Event

Core steps:

1. Receive Raw User Input.
2. Run local input detectors.
3. Produce Findings.
4. Evaluate Findings against Active Policy Stack.
5. Decide input Intervention:
   - allow
   - warn
   - redact
   - block
   - safe_completion
6. If blocked, return user-facing block message.
7. If redacted, construct Safe User Input.
8. Build Prompt Envelope from Safe User Input and active pack instructions.
9. Send Prompt Envelope to selected Model Provider.
10. Receive streamed model output.
11. Run Output Review.
12. Decide output Intervention:
    - allow
    - rewrite
    - block
    - safe_completion
13. Deliver final answer or intervention message.
14. Store Local Evidence Event.

Invariants:

- Raw User Input must not be sent to a cloud Model Provider.
- Blocked input must not reach any Model Provider.
- In child mode, Safety Floor rules must participate in the decision.
- Intervention reasons must be inspectable by the user.

States for `MediatedInteraction`:

| State | Meaning |
|---|---|
| `received` | Raw User Input has been received. |
| `input_scanned` | Detectors produced Findings. |
| `blocked_before_model` | Policy blocked the input before model use. |
| `redacted` | Sensitive spans were removed or replaced. |
| `prompt_envelope_built` | Safe prompt is ready for model provider. |
| `sent_to_model` | Prompt Envelope was sent to local/cloud provider. |
| `model_responded` | Provider returned output. |
| `output_reviewed` | Output review produced a decision. |
| `rewritten` | Output was rewritten before delivery. |
| `delivered` | Final answer was shown. |
| `failed` | Workflow failed due to contract or operational issue. |

## Workflow 2: Import Guardrail Pack

Purpose:

Allow community-authored guardrail configuration without letting arbitrary code or unsafe rules compromise the app.

Trigger:

User imports a YAML file, pasted YAML, or remote URL.

Inputs:

- Raw Pack Source

Outputs:

- installed inactive pack
- validation error
- warning for unreviewed pack

Steps:

1. Read raw YAML.
2. Parse YAML.
3. Validate against Guardrail Pack JSON Schema.
4. Check supported `apiVersion` and `kind`.
5. Reject executable or unknown dangerous fields.
6. Assign trust level:
   - official
   - reviewed
   - community
   - local_only
7. Run optional pack evals.
8. Install as inactive.
9. User explicitly activates pack if desired.

Invariants:

- Invalid packs cannot become active.
- Imported packs are inactive until user activation.
- Community packs cannot disable Safety Floor rules.

Failures:

| Failure | Category | Stable surface |
|---|---|---|
| invalid YAML | contract failure | `invalid_pack_source` |
| schema violation | contract failure | `pack_schema_invalid` |
| unsupported version | contract failure | `unsupported_pack_version` |
| unsafe field | domain rejection | `pack_contains_disallowed_capability` |
| eval failed | domain rejection | `pack_self_test_failed` |

## Workflow 3: Compose Active Policy Stack

Purpose:

Turn selected packs into a deterministic executable policy surface.

Trigger:

User changes active packs or profile mode.

Inputs:

- User Profile
- selected Guardrail Packs
- built-in Safety Floor

Outputs:

- Active Policy Stack
- conflict or validation error

Steps:

1. Load Safety Floor.
2. Load selected packs.
3. Validate all selected packs are installed and schema-valid.
4. Sort rules by priority.
5. Resolve conflicts.
6. Ensure Safety Floor hard rules remain active.
7. Compute policy stack hash.
8. Store Active Policy Stack reference for the profile.

Invariants:

- Safety Floor priority outranks Values Lens packs for safety/privacy decisions.
- Composition must be deterministic.
- A profile cannot use an invalid Active Policy Stack.

## Workflow 4: Download Default Local Model

Purpose:

Install a local starter model without bundling huge model files in the app installer.

Trigger:

User selects "Download starter local model".

Inputs:

- Model catalog entry
- user license acceptance

Outputs:

- installed Model Installation
- download/verification failure

Steps:

1. Show model name, size, license, source URL, and minimum RAM guidance.
2. User accepts license.
3. Download GGUF file.
4. Show progress through SSE/UI updates.
5. Verify SHA-256 checksum.
6. Register Model Installation.
7. Start llama.cpp server.
8. Run smoke-test generation.
9. Mark model as available.

Invariants:

- A model cannot be activated until checksum verification succeeds.
- License must be acknowledged before download/activation.

## Workflow 5: Add Cloud BYOK Provider

Purpose:

Allow high-quality cloud models without project-owned API costs.

Trigger:

User enters provider API key in settings.

Inputs:

- provider kind
- API key
- optional base URL/model name

Outputs:

- stored provider credential
- provider connection error

Steps:

1. User selects provider.
2. App displays cloud privacy warning.
3. User enters API key.
4. Store key in OS keychain / Tauri Stronghold.
5. Run minimal connection test.
6. Mark provider as available.

Invariants:

- API keys must not be stored in plaintext SQLite.
- Cloud mode must be visible in the UI.
- Input mediation must run before cloud requests.

## Workflow 6: Run Pack Self-Tests

Purpose:

Let pack authors and users validate intended guardrail behavior locally.

Trigger:

User clicks "Run pack tests" or CI runs tests for official packs.

Inputs:

- Guardrail Pack eval cases
- test profile
- fake or real model provider depending on test type

Outputs:

- pass/fail result
- failed case details

Steps:

1. Load pack evals.
2. Build test Policy Stack.
3. For model-independent tests, use fake provider.
4. Run mediation workflow against each case.
5. Compare actions/findings/output conditions.
6. Report results.

Invariants:

- Official packs should have passing model-independent tests.
- Failed evals should block official release, but not necessarily block local import.

## Workflow 7: Apply Guardrails in a Pi Session

Purpose:

Apply the same Guardrail Pack and policy-stack concepts inside a Pi coding-agent session through an optional Pi Session Adapter.

Trigger:

A user submits a prompt, Pi is about to call a tool, a tool returns output, or Pi is about to send context to a model provider.

Inputs:

- Pi session event
- event text, tool call, tool result, or context messages
- active Pi Guardrail Packs
- Pi Coding Safety Floor

Outputs:

- transformed prompt/context/tool result
- blocked or confirmed tool call
- rewritten or blocked assistant output
- local metadata-only intervention event

Steps:

1. Load and validate configured packs on Pi session start.
2. Compose an Active Policy Stack with the Pi Coding Safety Floor.
3. On user input, run detectors and decide allow/warn/redact/block.
4. Before agent start, disclose active packs and append values-lens instructions.
5. Before provider context, redact sensitive findings from accumulated messages.
6. Before tool execution, block or confirm risky tool calls.
7. After tool execution, redact sensitive findings from tool results before they re-enter model context.
8. After assistant output, review and optionally rewrite/block/safe-complete.
9. Store metadata-only local intervention evidence.

Invariants:

- Community packs cannot weaken the Pi Coding Safety Floor.
- Guardrail Packs remain YAML data and do not execute code.
- Active values lenses must be visible to the user.
- Raw secrets should not be persisted in intervention metadata.
- The Pi adapter is an edge adapter and must not redefine core Guardrail Pack semantics.
