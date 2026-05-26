# ADR 0002: Community guardrail packs are YAML-only data

## Status

Accepted

## Context

The project should support community-driven guardrail configurations for unexpected use cases. This flexibility creates risk: malicious or poorly authored packs could compromise safety, privacy, or user trust if they can execute code or override hard safety rules.

## Decision

Guardrail Packs are YAML data files validated by JSON Schema.

They may contain:

- metadata
- intended use
- principles
- system instructions
- detector references
- input rules
- output rules
- user-facing messages
- eval cases

They may not contain:

- executable code
- shell commands
- arbitrary HTTP calls
- dynamic plugin loading
- file system access rules
- rules that disable the Safety Floor

Packs have trust levels:

- `official`
- `reviewed`
- `community`
- `local_only`

Imported community packs are inactive until explicitly activated by the user.

## Consequences

Positive:

- community customization without plugin-level risk
- easy review and diffing
- compatible with GitHub-based sharing
- no runtime sandbox needed for pack code

Negative:

- less expressive than executable plugins
- complex detectors must be implemented by the app, not packs
- schema evolution must be managed carefully

## Follow-up

Create `schemas/guardrail-pack.schema.json`, official seed packs, and a pack authoring guide.
