# Community AI Harness

A local-first, open-source desktop app that mediates AI usage through privacy, child-safety, and transparent community-values guardrails.

The app is designed to work without hosted infrastructure:

- local desktop UI
- local guardrail engine
- local model support through `llama.cpp` and GGUF models
- optional cloud model support with the user's own API key
- community-authored YAML guardrail packs
- no accounts
- no central logging
- no backend required

## Product idea

```text
User / child / learner
  -> local desktop app
  -> local privacy + safety + values guardrails
  -> local llama.cpp model OR cloud model with BYOK
  -> output safety / values review
  -> final answer
```

The app should make its value lens explicit. It should not secretly manipulate responses. Example framing:

> This assistant is using a child-safe, cooperative, inclusive, community-oriented lens.

## Initial target use cases

- safer AI use by children and teenagers
- families wanting local-first privacy protection
- schools, libraries, cooperatives, and community education projects
- users wanting AI responses shaped by transparent non-hyper-individualistic values
- communities authoring their own guardrail packs for unexpected use cases

## Recommended stack

```text
Desktop shell:     Tauri 2
Backend/core:      Rust
Frontend:          Datastar + server-rendered HTML
Local server:      Axum on 127.0.0.1
Storage:           SQLite
Config:            YAML + JSON Schema
Local model:       llama.cpp sidecar
Model format:      GGUF
Cloud mode:        BYOK OpenAI/Anthropic/Gemini/OpenRouter
Secrets:           OS keychain / Tauri Stronghold
Distribution:      GitHub Releases
Docs:              GitHub Pages
```

## Key domain concepts

- **Harness**: the desktop app that mediates AI usage.
- **Mediated Interaction**: one prompt/response lifecycle processed through guardrails.
- **Guardrail Pack**: YAML configuration defining rules, principles, messages, detectors, and evals.
- **Safety Floor**: built-in, non-disableable child/privacy safety rules.
- **Values Lens**: explicit worldview/style layer, e.g. cooperative, inclusive, mutual-aid.
- **Policy Stack**: ordered composition of active guardrail packs.
- **Prompt Envelope**: final prompt sent to the model after mediation.
- **Model Provider**: local llama.cpp or a cloud provider adapter.
- **Output Review**: post-generation scan and possible rewrite/block.

## Important documents

- `docs/IMPLEMENTATION_PLAN.md` — full technical roadmap
- `docs/domain/glossary.md` — canonical language
- `docs/domain/bounded-contexts.md` — context boundaries and ownership
- `docs/domain/workflows.md` — core workflows and states
- `docs/domain/domain-model.md` — entities, value objects, aggregates, invariants
- `docs/integrations/pi-session-guardrails.md` — plan for using Guardrail Packs inside Pi sessions
- `schemas/guardrail-pack.schema.json` — initial Guardrail Pack schema
- `official-packs/` — seed YAML packs
- `model-catalog/models.json` — starter local model catalog placeholder
- `docs/adr/` — architecture decision records, including Pi integration as an edge adapter

## Non-goals for the MVP

- hosted SaaS backend
- account system
- central telemetry
- full browser traffic interception
- parental surveillance dashboard with full transcripts
- ideological steering hidden from the user
- safety guarantees beyond risk reduction

## MVP definition

The implementation now targets a cloud-first UI-testable alpha before the full local-model MVP.

The first UI-testable alpha should support:

1. Tauri desktop app with Datastar UI.
2. Local Axum server bound to `127.0.0.1`.
3. Local PII/privacy scanner.
4. Built-in Safety Floor pack.
5. Cooperative/community Values Lens pack.
6. Community Guardrail Pack import and schema validation.
7. BYOK OpenAI-compatible cloud provider with keys outside SQLite.
8. Chat flow through the mediation engine after local checks.
9. Metadata-only local event log.

The full local-first MVP additionally requires llama.cpp/GGUF support so the same workflow can run without any external model provider.
