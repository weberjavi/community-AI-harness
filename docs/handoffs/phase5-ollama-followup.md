# Handoff — Phase 5 Ollama/local follow-up chat

Purpose: enable a fresh session to continue from the current UI-testable mediation workflow, now with local Ollama support and ephemeral follow-up chat.

## Current state

The app now has the Phase 5 mediated chat path wired through the UI:

```text
raw input
  -> local detectors
  -> input policy decision
  -> block/warn/redact/allow
  -> PromptEnvelope with active pack instructions and safe ephemeral history
  -> selected model provider
  -> output review
  -> final answer
  -> metadata-only local evidence event
```

The temporary Pi RPC adapter was removed. Local model testing is through Ollama instead.

## Main files changed

- `crates/domain/src/provider.rs`
  - Added `ProviderKind::Ollama` and `CloudProviderConfig::ollama_local_default()`.
  - Ollama validation only allows `http://127.0.0.1...` or `http://localhost...` and requires a model.

- `crates/model_runtime/src/ollama.rs`
  - New local Ollama provider using `/api/chat` with `stream: false`.
  - Accepts only `PromptEnvelope`, preserving the model-runtime boundary.

- `crates/guardrails/src/prompt_envelope.rs`
  - Added `build_prompt_envelope_with_history()` for safe ephemeral follow-up context.

- `crates/guardrails/src/output_review.rs`
  - Added basic model-independent output review.

- `crates/local_store/src/lib.rs`
  - Added metadata-only `local_evidence_events` persistence.
  - Does not store raw prompt/output by default.

- `crates/ui_server/src/lib.rs`
  - Added `POST /api/chat` mediated endpoint.
  - Added Ollama settings UI.
  - Added browser-memory-only follow-up chat UI with “New chat”.
  - Server re-checks client-provided ephemeral history before adding it to a prompt envelope.

- `apps/desktop/README.md`
  - Documents Ollama and BYOK test flows.

## Important behavior

- Ollama local mode does not require API keys or cloud mode.
- OpenAI-compatible/BYOK mode remains available.
- OpenRouter can be used via the existing OpenAI-compatible provider with base URL `https://openrouter.ai/api/v1`.
- Follow-up history is held in browser memory only, capped to recent turns, and cleared by “New chat”.
- If client-provided history contains blocked private data, `/api/chat` returns `400` and no provider call occurs.
- Blocked current input also records metadata-only evidence and does not call a provider.

## Tests/checks last run

```bash
. "$HOME/.cargo/env"
cargo fmt --all -- --check
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

All passed before this handoff.

## How to run locally

```bash
ollama pull llama3.2
cargo run -p community_ai_harness_desktop
```

If `ollama serve` says the port is already in use, Ollama is already running. Check with:

```bash
curl http://127.0.0.1:11434/api/tags
```

In Settings, enable **Ollama on this computer** with:

```text
Base URL: http://127.0.0.1:11434
Model: llama3.2
```

## Recommended next session focus

1. Stabilize Phase 5 UX:
   - provider health check and clearer Ollama errors
   - cleaner intervention explanations per message
   - OpenRouter/OpenAI/Ollama presets in settings

2. Decide v0.1 alpha scope:
   - likely Ollama local + OpenAI-compatible BYOK/OpenRouter + follow-up chat + pack visibility + evidence metadata

3. Start Phase 6 only after Phase 5 is committed/stable:
   - llama.cpp sidecar
   - GGUF model import/download
   - checksum verification
   - license acceptance

Suggested skills: `tdd` for provider health checks and safety-boundary tests; `diagnose` if Ollama/provider errors are confusing.
