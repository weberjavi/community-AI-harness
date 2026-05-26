# ADR 0001: Local-first application with no hosted backend

## Status

Accepted

## Context

The project should be open-source and free to use without creating recurring infrastructure costs for maintainers. The app also targets privacy-sensitive use cases involving children and families, so central accounts, hosted logs, and server-side prompt processing would increase risk and maintenance burden.

## Decision

Build the MVP as a local-first desktop application.

- No hosted backend is required.
- No user accounts are required.
- No central telemetry is enabled by default.
- Settings and metadata are stored locally in SQLite.
- API keys are stored in OS keychain / Tauri Stronghold.
- Docs and releases may use GitHub/GitHub Pages, but runtime does not depend on project-owned servers.

## Consequences

Positive:

- no recurring infrastructure costs
- stronger privacy posture
- simpler open-source sustainability
- easier offline/local model story

Negative:

- no central sync between devices
- no hosted admin dashboard
- harder automatic updates/telemetry/debugging
- users manage their own model/API keys

## Follow-up

If future versions need optional sync or shared school/library deployment, introduce it behind a separate ADR and keep local-only mode as the default.
