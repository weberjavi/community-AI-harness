# AGENTS.md

This repository is intended to be implemented by coding agents using the plan and domain model in `docs/`.

## Default load order

1. `README.md`
2. `docs/IMPLEMENTATION_PLAN.md`
3. `docs/domain/glossary.md`
4. `docs/domain/bounded-contexts.md`
5. `docs/domain/workflows.md`
6. `docs/domain/domain-model.md`
7. Relevant ADRs in `docs/adr/`
8. Relevant schemas and official packs

## Design principles

The domain model follows the local vendored `design-context` principles from Archaeostudio:

- model language first, not tables or endpoints
- keep bounded contexts semantic, not merely folder-based
- distinguish trusted and untrusted representations
- make workflows, states, invariants, and failure modes explicit
- keep external effects at the edges
- hide model-provider, UI, and persistence details behind stable interfaces
- use ADRs for structural decisions

## Implementation rules

- Local-first by default. Do not add a hosted backend unless an ADR explicitly changes this.
- No accounts, no central telemetry, no SaaS dependency in the core app.
- Keep child/privacy safety rules outside community override.
- Guardrail packs are data, not executable code.
- The core mediation workflow must not know whether the model is local llama.cpp or a cloud provider.
- Store API keys only in OS keychain / Tauri Stronghold, never in plaintext SQLite.
- Bind any local HTTP server only to `127.0.0.1` with origin/session-token checks.
- Prefer small, testable Rust modules with explicit input/output types.
