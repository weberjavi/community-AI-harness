# Handoff — Phase 5 cloud mediation workflow

Purpose: enable a fresh session to implement **Phase 5 — UI-testable mediation workflow using BYOK cloud provider** without rereading this full conversation.

## Current state

Repository is clean before this handoff. Current implementation is through reordered Phase 4.

Recent commits:

```text
6cfe7a0 docs: document cloud provider settings
700b209 feat: add cloud provider settings UI
f4ea2d9 feat: persist cloud provider configuration without secrets
a8d194e feat: add cloud model runtime boundary
8f65045 docs: prioritize cloud BYOK before local models
```

Full plan/order is in `docs/IMPLEMENTATION_PLAN.md`. Cloud BYOK intentionally comes before llama.cpp now.

## What already exists

- Desktop/Tauri skeleton: `apps/desktop/src-tauri/`
- Local Axum server/UI: `crates/ui_server/src/lib.rs`
- Local settings/pack/cloud-provider config store: `crates/local_store/src/lib.rs`
- Domain types: `crates/domain/src/`
- Guardrail pack schema/loader/composer: `crates/packs/src/`
- Offline scanner + input policy evaluation: `crates/guardrails/src/`
- Cloud model runtime boundary: `crates/model_runtime/src/`

Important endpoints already present:

- `GET/POST /api/settings`
- `POST /api/scan`
- `GET/POST /api/cloud-provider`
- `GET /api/packs`
- `POST /api/packs/import`
- `POST /api/packs/activation`

Cloud provider settings UI exists on `/settings`; chat UI still only runs local scanner preview.

## Key invariants to preserve

- No hosted backend.
- Bind only to `127.0.0.1`; no permissive CORS.
- Mutating endpoints require session token + origin/host checks.
- Cloud provider must never receive `RawUserInput`.
- Only `PromptEnvelope` may cross into `crates/model_runtime`.
- API keys must stay in OS keychain / key store, never plaintext SQLite.
- Community packs cannot weaken Safety Floor.
- Cloud mode must be explicit in the UI.
- Do not add local llama.cpp work in Phase 5; that is Phase 6.

## Phase 5 target

Make the app UI-testable end-to-end with a configured BYOK OpenAI-compatible model:

```text
raw input
  -> offline detector findings
  -> active policy stack decision
  -> block/warn/redact/allow
  -> prompt envelope with active pack instructions
  -> selected model provider
  -> basic output review
  -> final answer in UI
  -> metadata-only local evidence event
```

Minimum acceptable Phase 5 UX:

- User configures provider on `/settings`.
- User enters prompt on chat page.
- If blocked/safe-completed, UI shows intervention and no provider call occurs.
- If warned/redacted/allowed, UI makes CLOUD MODE clear and calls provider using safe input only.
- UI shows answer and active packs/intervention reasons.
- Tests prove raw secrets/private input are not sent to provider.

## Suggested implementation slices / atomic commits

1. `feat: add prompt envelope builder`
   - Build from `SafeUserInput`, `ActivePolicyStack`, active pack system instructions, and profile.
   - Good location: `crates/guardrails` or a new small mediation module if boundaries start to stretch.

2. `feat: add local evidence event store`
   - Metadata only: timestamp, policy hash, provider kind/id, finding categories, intervention action.
   - No raw prompt/output by default.

3. `feat: add mediated chat endpoint`
   - Likely `POST /api/chat`.
   - Runs scanner + `evaluate_input`.
   - Builds envelope only from `SafeUserInput`.
   - Instantiates configured cloud provider from `CloudProviderConfig` + key store.
   - Uses fake provider in tests.

4. `feat: connect chat UI to mediated cloud flow`
   - Replace scanner-only preview with real submit path.
   - Show CLOUD MODE warning when provider enabled.
   - Initial response can be non-streaming if needed; current `OpenAiCompatibleProvider` uses non-streaming chat completions.

5. `test: cover cloud mediation safety boundaries`
   - Blocked private data never reaches fake provider.
   - Redacted data reaches provider only as redacted text.
   - Prompt envelope contains active values-lens instructions.
   - API key never appears in response body or SQLite.

6. `docs: document phase 5 cloud chat test flow`
   - Update `apps/desktop/README.md` with local run + provider setup notes.

## Relevant implementation details

- `crates/model_runtime/src/provider.rs`
  - `ModelProvider::generate(PromptEnvelope) -> ModelResponse`
  - `FakeModelProvider` records seen envelopes for tests.

- `crates/model_runtime/src/openai_compatible.rs`
  - Builds `/chat/completions` request.
  - Current request uses `stream: false`.
  - This is acceptable for first UI-testable flow unless you choose to add streaming now.

- `crates/ui_server/src/lib.rs`
  - `default_api_key_store()` uses in-memory store under `cfg(test)`, OS keychain at runtime.
  - `build_active_policy_stack()` already composes official + active imported packs.
  - `scan_user_input()` shows pattern for protected mutating JSON endpoint.

- `crates/guardrails/src/engine.rs`
  - `evaluate_input(raw, findings, policy)` returns `InputDecision` with `safe_input` when provider use is allowed.

- `official-packs/`
  - Safety floor and cooperative lens are validated by tests.
  - Use `ActivePolicyStack.system_instructions` for prompt-envelope system text.

## Tests/checks to run

```bash
. "$HOME/.cargo/env"
cargo fmt --all -- --check
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Do not run real cloud-provider calls in automated tests. Use `FakeModelProvider` or local test doubles.

## Suggested skills for next session

- `tdd` — Phase 5 should be test-first because the safety boundary is important.
- `diagnose` only if provider/keychain integration behaves unexpectedly.

## Open decisions for Phase 5

- Whether to add a dedicated `crates/mediation` crate now or keep workflow orchestration in `ui_server` until boundaries are clearer.
- Whether to implement SSE/streaming immediately or ship first UI-testable flow as non-streaming then improve.
- Exact shape of metadata-only evidence events and retention/delete controls.
