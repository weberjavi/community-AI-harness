# Domain Glossary

This glossary defines the canonical language for the Community AI Harness domain.

## Harness

The local desktop application that mediates AI usage through privacy, safety, and values guardrails.

Scope: whole product.

Avoid: calling it only a chatbot. The differentiator is mediation, not conversation.

## Pi Session Adapter

An optional Pi extension/package that applies this repository's Guardrail Packs inside a Pi coding-agent session.

Scope: external harness integration edge.

Important: the adapter reuses the shared pack and mediation concepts but does not own the core domain model.

## Mediated Interaction

One prompt/response lifecycle processed through input scanning, policy evaluation, model execution, output review, and final delivery.

Scope: Interaction Mediation Context.

## Raw User Input

The exact text or attachment content provided by the user before any trust is earned.

Scope: edge/input boundary.

Trust level: untrusted.

## Safe User Input

User input that has passed required checks or has been transformed through redaction/pseudonymisation according to active policy.

Scope: Interaction Mediation Context.

Trust level: trusted enough to build a Prompt Envelope.

## Finding

A structured signal produced by a detector, such as `phone_number_detected`, `self_harm_signal`, or `hyper_individualistic_framing`.

Scope: Guardrail Engine.

## Detector

A component that inspects input or output and produces Findings.

Examples: email detector, DNI detector, self-harm keyword detector, values-lens phrase detector.

## Intervention

A decision taken by the guardrail engine in response to findings and policy rules.

Allowed actions:

- `allow`
- `warn`
- `redact`
- `block`
- `safe_completion`
- `rewrite`
- `rewrite_or_block`

## Guardrail Pack

A YAML configuration file defining principles, input rules, output rules, messages, detectors, and optional evals.

Scope: Guardrail Pack Governance Context.

Invariants:

- data only, no executable code
- schema-valid before activation
- cannot override Safety Floor if community-authored

## Safety Floor

Built-in, non-disableable safety and privacy rules required in child mode.

Scope: Guardrail Pack Governance Context.

Examples: block private data leakage, unsafe sexual content, grooming attempts, dangerous instructions, certain self-harm scenarios.

## Pi Coding Safety Floor

Built-in, non-disableable guardrails for Pi coding-agent sessions.

Scope: Pi Session Adapter / Guardrail Pack Governance Context.

Examples: redact likely API keys from prompts and tool outputs, confirm destructive shell commands, confirm external publishing commands, protect credential files, and disclose active values lenses.

Important: community packs may make Pi behavior stricter, but cannot weaken this floor.

## Values Lens

A transparent worldview/style layer that shapes model responses.

Examples: cooperative, mutual-aid, inclusive, neurodiversity-affirming, non-consumerist.

Important: values lenses must be visible to users and must not silently override hard safety rules.

## Policy Stack

The ordered composition of active Guardrail Packs plus the Safety Floor.

Scope: Guardrail Pack Governance Context.

## Active Policy Stack

A validated, conflict-resolved, executable Policy Stack for one User Profile.

## Prompt Envelope

The final structured prompt sent to the selected model provider. It may include:

- safe user input
- system instructions from active packs
- age/context instructions
- safety constraints
- response style constraints

The Prompt Envelope is trusted enough to leave the mediation core. In cloud mode, it is the only prompt representation that may be sent externally.

## Model Provider

A model execution backend behind a stable interface.

Types:

- local llama.cpp
- OpenAI-compatible cloud provider
- Anthropic
- Gemini
- OpenRouter
- future Ollama/LM Studio adapter

## Model Installation

A locally available model file plus metadata, license acceptance, checksum verification, and load status.

Scope: Model Runtime Context.

## Output Review

The post-generation workflow that scans model output and decides whether to allow, rewrite, block, or safe-complete before showing it to the user.

## User Profile

Local settings describing user mode and preferences.

Examples:

- age band
- active packs
- selected model provider
- history enabled/disabled
- cloud use allowed/disallowed

## Local Evidence Event

A metadata-only local event recording the mediation outcome.

Default fields:

- interaction id
- timestamp
- active policy stack hash
- provider kind
- model id
- finding categories
- intervention action

No full transcript should be stored by default.

## Community Pack

A Guardrail Pack authored outside the official project maintainers.

Trust level: unreviewed unless explicitly reviewed.

## Official Pack

A Guardrail Pack maintained by the project or explicitly reviewed by maintainers.

## Pack Eval

A test case included in a Guardrail Pack to validate intended rule behavior.

Example: prompt containing a phone number should be blocked.
