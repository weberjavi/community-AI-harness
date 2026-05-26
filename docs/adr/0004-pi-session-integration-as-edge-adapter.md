# ADR 0004: Pi session integration as an edge adapter

## Status

Accepted

## Context

The project owns a local-first guardrail domain model and a YAML Guardrail Pack format intended for community sharing. The initial product target is a desktop mediation app, but the same pack model could be useful inside a Pi coding-agent session, where the main risks are different:

- leaking secrets or private data from project files, tool output, or user prompts
- sending sensitive context to a cloud model provider
- executing destructive shell commands or file mutations
- publishing content externally through tools such as `gh`, package registries, or git remotes
- hiding values/style steering inside an agent session

Pi already supports extension points through TypeScript extensions and shareable Pi packages. A Pi integration can therefore be built without forking Pi and without creating a hosted backend.

## Decision

Host a Pi integration in this repository as an optional edge adapter over the shared guardrail model.

The Pi integration should:

- live under `integrations/pi/`
- be distributed as a Pi package when it is stable
- reuse `schemas/guardrail-pack.schema.json` as the canonical Guardrail Pack contract
- reuse official packs from `official-packs/` or package-time copies generated from that source of truth
- keep community Guardrail Packs as YAML data, not executable Pi packages
- load packs from explicit local/global/project locations and from user-confirmed imports
- keep imported packs inactive until the user activates them
- apply a Pi-specific, non-disableable coding safety floor focused on secrets, destructive tool use, and external publishing
- support values lenses transparently by appending active pack instructions to the Pi system prompt
- avoid sending full transcripts or telemetry anywhere

The Pi integration is not a replacement for the desktop app. It is an adapter for another harness. The Interaction Mediation and Guardrail Pack Governance concepts remain canonical; Pi-specific hooks are edge concerns.

## Pi API surface to use

The integration should use Pi extension APIs rather than Pi internals:

- `input` to scan, block, warn, or redact raw user prompts before agent processing
- `before_agent_start` to inject active Values Lens/system instructions and active-pack disclosure
- `context` to redact sensitive data from accumulated messages before provider calls
- `tool_call` to block or confirm risky tool calls
- `tool_result` to redact secrets from tool outputs before they re-enter model context
- `message_end` to review assistant output and replace unsafe final answers when needed
- `before_provider_request` only as a last-chance payload audit/sanitizer, not as the primary enforcement point
- extension commands such as `/guardrails status`, `/guardrails import`, `/guardrails activate`, and `/guardrails test`

## Pack sharing rule

A user should not need to install an untrusted Pi package to use an untrusted community Guardrail Pack.

Recommended model:

1. Install one trusted guardrail loader extension.
2. Import or reference YAML Guardrail Packs as data.
3. Validate imported packs against the schema.
4. Activate packs explicitly.

This preserves the project invariant that Guardrail Packs are data-only. Pi packages and extensions execute code with full user permissions, so third-party packs should be shared as plain YAML unless the user explicitly trusts the package author.

## Consequences

Positive:

- the repo remains the source of truth for schema, vocabulary, and official packs
- YAML packs can be shared across the desktop app and Pi sessions
- Pi users can get useful guardrails before the desktop app is complete
- implementation does not require a Pi fork or hosted service
- the Pi integration can dogfood pack validation and evals early

Negative:

- the first implementation may duplicate some detector/evaluator logic in TypeScript until a shared core exists
- Pi extension ordering matters; later-loaded extensions may mutate context after this adapter unless users load the guardrail adapter last
- this is risk reduction, not a sandbox or formal security boundary
- child-safety semantics from the desktop app do not map cleanly to coding sessions

## Non-goals

- Do not fork or patch Pi internals.
- Do not create a hosted pack registry for MVP.
- Do not treat Pi as a child-facing product surface.
- Do not require community packs to include executable code.
- Do not store API keys or secrets in extension settings.

## Follow-up

- Use `docs/integrations/pi-session-guardrails.md` as the implementation handoff for a later coding session.
- Add a package skeleton under `integrations/pi/`.
- Add contract tests shared with official Guardrail Packs.
- Decide whether a shared guardrail core should be exposed to TypeScript through a Rust/WASM build or maintained as a small TypeScript evaluator until the Rust core stabilizes.
