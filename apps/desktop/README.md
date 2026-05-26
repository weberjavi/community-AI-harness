# Desktop app

Phase 1 desktop skeleton:

- Tauri 2 shell in `src-tauri/`
- local Axum UI server from `crates/ui_server`
- SQLite settings and imported-pack store from `crates/local_store`
- server-rendered chat/settings/pack pages
- Guardrail Pack YAML validation and inactive-by-default community import
- deterministic Active Policy Stack summary with non-disableable Safety Floor
- local scanner preview for privacy/safety findings before any model call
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

The chat page currently runs the Phase 3 local scanner only; it does not call a model provider yet.

The server is intentionally not exposed on `0.0.0.0` and does not enable CORS.
