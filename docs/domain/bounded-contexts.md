# Bounded Contexts

The project is modeled as several semantic contexts. Context boundaries protect meaning and keep model-provider, UI, persistence, and pack-governance concerns from leaking into the mediation core.

## 1. Interaction Mediation Context

Strategic role: core differentiator.

Purpose:

Own the business meaning of safe AI mediation. It decides how Raw User Input becomes Safe User Input, how a Prompt Envelope is built, and whether model output can be delivered.

Owns:

- Mediated Interaction lifecycle
- input findings
- policy-driven intervention decisions
- redaction/pseudonymisation results
- prompt envelope construction
- output review decisions

Does not own:

- Datastar UI rendering
- SQLite schema details
- llama.cpp process management
- cloud provider SDK details
- YAML import mechanics

Core vocabulary:

- Mediated Interaction
- Raw User Input
- Safe User Input
- Finding
- Intervention
- Prompt Envelope
- Output Review

Key workflows:

- Mediate User Prompt
- Review Model Output

Key invariant:

Cloud providers must never receive blocked or unresolved sensitive data.

## 2. Guardrail Pack Governance Context

Strategic role: core differentiator.

Purpose:

Own the lifecycle, validation, trust, and composition of Guardrail Packs.

Owns:

- Guardrail Pack schema
- pack validation
- pack trust levels
- official/community distinction
- pack installation and activation
- Policy Stack composition
- Safety Floor enforcement
- pack eval execution

Does not own:

- model execution
- UI implementation
- persistence implementation
- final user response rendering

Core vocabulary:

- Guardrail Pack
- Safety Floor
- Values Lens
- Policy Stack
- Active Policy Stack
- Community Pack
- Official Pack
- Pack Eval

Key invariant:

Community packs can shape values and style, but cannot override the Safety Floor.

## 3. Model Runtime Context

Strategic role: supporting/generic capability.

Purpose:

Hide differences between local and cloud model execution behind a stable Model Provider interface.

Owns:

- llama.cpp sidecar lifecycle
- local model catalog
- model download and checksum verification
- local GGUF import
- cloud provider adapters
- token streaming abstraction

Does not own:

- whether a prompt is safe enough to send
- values lens selection
- child safety policy
- UI display decisions

Core vocabulary:

- Model Provider
- Model Installation
- Model Catalog
- Provider Kind
- Model Token Stream

Key invariant:

A model must be loadable and checksum-verified before activation as a local provider.

## 4. Local Profile and Privacy Context

Strategic role: supporting capability.

Purpose:

Own local user settings and privacy preferences.

Owns:

- User Profile
- age band
- active pack selection
- selected model provider
- local/cloud mode preference
- chat history preference
- child mode

Does not own:

- pack validation internals
- detector logic
- model generation

Key invariant:

In child mode, the Safety Floor must be active and non-disableable.

## 5. Local Evidence Context

Strategic role: supporting capability.

Purpose:

Record local-only metadata that helps users understand what happened without turning the app into surveillance infrastructure.

Owns:

- Local Evidence Event
- metadata persistence
- optional local export
- retention/delete settings

Does not own:

- guardrail decisions
- full transcript storage by default
- remote logging

Key invariant:

No full conversation content is stored unless the user explicitly enables local history.

## 6. Desktop UI Context

Strategic role: edge/interface.

Purpose:

Render the local UI and translate user actions into application requests.

Owns:

- Datastar views
- chat screen
- settings screen
- model manager screen
- pack import screen
- intervention explanations

Does not own:

- domain decisions
- model safety rules
- provider implementation details
- SQLite data meaning

Boundary rule:

The UI can display guardrail decisions, but must not invent them.

## 7. External Harness Integration Context

Strategic role: edge/interface.

Purpose:

Adapt the shared Guardrail Pack and mediation concepts to other local-first harnesses without changing the core domain model. The first planned adapter is the Pi Session Adapter.

Owns:

- Pi extension/package wiring
- Pi command names and UI prompts
- mapping Pi events to mediation phases
- Pi-specific coding safety floor enforcement
- project/global pack discovery for Pi sessions

Does not own:

- canonical Guardrail Pack schema
- pack trust semantics
- core intervention vocabulary
- model-provider implementation details
- desktop UI behavior

Core vocabulary:

- Pi Session Adapter
- Pi Coding Safety Floor
- Guardrail Pack
- Active Policy Stack
- Finding
- Intervention

Boundary rule:

External harness adapters may translate guardrail decisions into harness-specific hooks, but must not redefine Guardrail Pack semantics.

## Context relationships

```text
Desktop UI
  -> Interaction Mediation
  -> Guardrail Pack Governance
  -> Model Runtime
  -> Local Evidence

External Harness Integration / Pi Session Adapter
  -> Guardrail Pack Governance
  -> Interaction Mediation concepts
  -> Local Evidence metadata

Local Profile and Privacy
  -> provides profile and active settings to mediation and pack composition

Model Runtime
  -> downstream dependency of Interaction Mediation

Local Evidence
  -> receives outcomes after mediation decisions
```

## Boundary review questions

- Does the mediation core know about llama.cpp flags? It should not.
- Does a YAML pack decide directly to call a model? It should not.
- Can the UI bypass the Safety Floor? It should not.
- Can cloud adapters receive Raw User Input? They should not.
- Can persistence schema changes force domain vocabulary changes? They should not.
- Does a Pi adapter redefine Guardrail Pack semantics? It should not.
- Can a community Pi pack weaken the Pi Coding Safety Floor? It should not.
