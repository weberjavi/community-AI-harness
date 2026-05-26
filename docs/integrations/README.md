# Integrations

This directory contains design notes for using Community AI Harness guardrails in other local-first harnesses.

Current integration plans:

- [`pi-session-guardrails.md`](pi-session-guardrails.md) — optional Pi extension/package that applies YAML Guardrail Packs inside a Pi coding-agent session.

Integration rule: external harness support should be an edge adapter over the shared Guardrail Pack and mediation concepts, not a fork of the domain model.
