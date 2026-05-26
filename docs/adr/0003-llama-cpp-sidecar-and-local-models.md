# ADR 0003: Use llama.cpp sidecar for local models

## Status

Accepted

## Context

The project should eventually work fully locally. Bundling a full model inside the default installer would make releases too large. Embedding llama.cpp directly as a Rust library would increase integration complexity. Running llama.cpp as a local sidecar/server gives a stable boundary and allows use of existing GGUF models.

## Decision

Use `llama.cpp` as a sidecar binary managed by the desktop app.

The app will:

- ship or download the correct llama.cpp binary for the platform
- offer a first-run local starter model download
- support imported `.gguf` models
- verify model checksums before activation
- require license acknowledgement before model use
- communicate with llama.cpp through a local OpenAI-compatible HTTP API where possible

The default installer should not bundle a large model. An optional offline bundle may be provided later.

## Consequences

Positive:

- local-first inference path
- no hosted inference cost
- broad GGUF ecosystem support
- model runtime hidden behind Model Provider interface

Negative:

- packaging per OS is more complex
- local model quality depends on user hardware
- CPU inference may be slow
- sidecar process lifecycle must be managed carefully

## Follow-up

Start CPU-only. Add GPU acceleration or Ollama/LM Studio adapters later if demand appears.
