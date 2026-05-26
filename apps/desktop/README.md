# Desktop app

Desktop alpha skeleton:

- Tauri 2 shell in `src-tauri/`
- local Axum UI server from `crates/ui_server`
- SQLite settings, imported-pack metadata, and metadata-only evidence events from `crates/local_store`
- server-rendered chat/settings/pack pages
- Guardrail Pack YAML validation and inactive-by-default community import
- deterministic Active Policy Stack summary with non-disableable Safety Floor
- local scanner and mediated ephemeral follow-up chat flow with per-message intervention explanations before any model call
- BYOK OpenAI-compatible/OpenRouter cloud provider presets with API key storage outside SQLite
- local Ollama provider for testing with models on `localhost`, including a settings health check
- streamed OpenAI-compatible/Ollama chat completion through a Prompt Envelope boundary, with reviewed answer deltas delivered to the UI
- per-run local session token for mutating endpoints
- local-only static UI runtime at `ui/static/datastar.js`

## Development

Prerequisites:

- Rust toolchain with Cargo
- platform prerequisites for Tauri 2

From the repository root, once Rust dependencies are available:

```bash
cargo run -p community_ai_harness_desktop
```

The desktop shell starts an Axum server bound to `127.0.0.1` on a random port, stores settings/imported-pack metadata in the app data directory, and opens the local UI in a Tauri webview.

Cloud chat test flow with BYOK:

1. Open Settings.
2. Choose the OpenAI or OpenRouter preset, or enter a custom OpenAI-compatible base URL, model name, and your own API key.
3. Use **Test provider** to check connectivity without saving a newly typed key.
4. Enable the cloud provider. The API key is stored in the OS keychain, not SQLite.
5. Return to Chat and submit a prompt. Local guardrails block, safe-complete, warn, or redact before any provider call.
6. The answer panel shows the final reviewed answer plus active packs, intervention reasons, and metadata evidence id.

Local Ollama test flow:

1. Install Ollama.
2. Start it locally: `ollama serve`.
3. Pull a model, for example: `ollama pull llama3.2`.
4. In Settings, use **Ollama on this computer**.
5. Keep base URL as `http://127.0.0.1:11434`, set model to the model you pulled, and use **Test Ollama**.
6. Enable the local provider.
7. Chat requests still go through local guardrails first, then a Prompt Envelope is sent to local Ollama.

The Phase 5 chat flow streams provider responses internally, runs output review, then streams reviewed answer deltas to the UI. The server is intentionally not exposed on `0.0.0.0` and does not enable CORS.
