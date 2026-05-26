# Community AI Harness — Implementation Plan

## 1. Goal

Build a sustainable, open-source, local-first desktop application that acts as a safe mediation layer between a user and an AI model.

The app should:

- protect sensitive data before it reaches a model provider
- support children and teenagers with age-appropriate safeguards
- expose transparent values lenses, such as cooperative, inclusive, mutual-aid framing
- support community-authored guardrail configuration through YAML files
- work with local models through `llama.cpp`
- optionally support cloud models through bring-your-own-key
- avoid recurring infrastructure costs

## 2. Architectural shape

```text
Tauri Desktop App
  ├── Datastar UI served by local Axum server
  ├── Interaction Mediation Core
  │   ├── input detectors
  │   ├── policy stack evaluator
  │   ├── redaction / blocking / warning decisions
  │   ├── prompt envelope builder
  │   └── output reviewer
  ├── Guardrail Pack Governance
  │   ├── YAML parser
  │   ├── JSON Schema validator
  │   ├── trust-level assignment
  │   ├── priority/conflict resolver
  │   └── pack self-test runner
  ├── Model Runtime
  │   ├── llama.cpp sidecar
  │   ├── GGUF model manager
  │   ├── cloud BYOK adapters
  │   └── streaming abstraction
  ├── Local Profile and Privacy Settings
  └── Local Evidence Store
```

## 3. Stack

```text
Desktop shell:     Tauri 2
Core language:     Rust
Frontend:          Datastar + server-rendered HTML
Local server:      Axum
Templating:        Askama, Maud, or handwritten HTML fragments
Storage:           SQLite
Config:            serde_yaml + JSON Schema validation
Local model:       llama.cpp sidecar binary
Cloud model:       OpenAI-compatible first, Anthropic/Gemini later
Secrets:           OS keychain / Tauri Stronghold
Downloads:         reqwest with checksum verification
Distribution:      GitHub Releases
```

## 4. Suggested repository structure

```text
community-AI-harness/
  apps/
    desktop/
      src-tauri/
      ui/
        templates/
        static/
          datastar.js
          app.css

  crates/
    domain/
      src/
        findings.rs
        interventions.rs
        prompt_envelope.rs
        profile.rs

    guardrails/
      src/
        engine.rs
        detectors/
        policy_stack.rs
        redaction.rs
        output_review.rs

    packs/
      src/
        schema.rs
        import.rs
        validate.rs
        compose.rs
        evals.rs

    model_runtime/
      src/
        provider.rs
        llama_cpp.rs
        openai_compatible.rs
        model_catalog.rs

    local_store/
      src/
        sqlite.rs
        migrations/

    ui_server/
      src/
        routes.rs
        sse.rs
        security.rs

  official-packs/
  schemas/
  model-catalog/
  docs/

  integrations/
    pi/
      package.json
      README.md
      src/
        index.ts
        pack-loader.ts
        detectors.ts
        policy.ts
        pi-hooks.ts
        commands.ts
```

`integrations/pi/` is optional and should be treated as an edge adapter over the shared Guardrail Pack and mediation concepts, not as a fork of the desktop app.

The repository does not need to start with all crates. It can begin as one Rust workspace with a few modules and split later when module boundaries are proven.

## 5. Stable interfaces

Keep these interfaces stable and deep. The UI, persistence, and model providers should depend on them, not the other way around.

```rust
pub trait GuardrailEngine {
    fn evaluate_input(
        &self,
        input: RawUserInput,
        policy: &ActivePolicyStack,
        profile: &UserProfile,
    ) -> InputDecision;
}
```

```rust
pub trait PromptEnvelopeBuilder {
    fn build(
        &self,
        safe_input: SafeUserInput,
        policy: &ActivePolicyStack,
        profile: &UserProfile,
    ) -> PromptEnvelope;
}
```

```rust
pub trait ModelProvider {
    fn generate_stream(
        &self,
        envelope: PromptEnvelope,
    ) -> ModelTokenStream;
}
```

```rust
pub trait OutputReviewer {
    fn review(
        &self,
        output: RawModelOutput,
        policy: &ActivePolicyStack,
        profile: &UserProfile,
    ) -> OutputDecision;
}
```

## 6. Implementation phases

Sequencing note: after Phase 3, implementation intentionally prioritizes Cloud BYOK before the llama.cpp runtime so the UI and mediation workflow can be tested quickly against frontier models. After Phase 5, implementation should refine the output critic/rewrite behavior before taking on llama.cpp/GGUF packaging complexity. Local Ollama support is sufficient for local Phase 7 testing, but it does not replace the later full llama.cpp/GGUF local-model milestone. This does not change the product architecture: cloud providers stay optional, BYOK-only, explicit in the UI, and behind the same local mediation boundary.

### Phase 0 — Domain/design foundation

Duration: 3–5 days.

Deliverables:

- `docs/domain/glossary.md`
- `docs/domain/bounded-contexts.md`
- `docs/domain/workflows.md`
- `docs/domain/domain-model.md`
- `schemas/guardrail-pack.schema.json`
- ADRs for local-first/no-backend, YAML-only packs, and llama.cpp sidecar

Exit criteria:

- canonical terms are defined
- bounded contexts have ownership and non-responsibilities
- core workflows are explicit
- MVP scope is clear enough to implement

### Phase 1 — Desktop skeleton

Duration: 1 week.

Build:

- Tauri 2 app
- Axum server bound to `127.0.0.1` on random port
- Datastar script vendored locally
- base chat page
- settings page placeholder
- SQLite setup
- local session token / origin checks

Security defaults:

- never bind to `0.0.0.0`
- no CORS by default
- validate `Origin` and `Host`
- require local session token for mutating endpoints

Exit criteria:

- app opens a local UI
- settings can be written/read from SQLite
- no external backend is required

### Phase 2 — Guardrail Pack engine

Duration: 1–2 weeks.

Build:

- YAML parser
- JSON Schema validation
- pack registry
- pack installer
- trust level: `official`, `reviewed`, `community`, `local_only`
- Safety Floor pack loading
- Policy Stack composer
- rule priority resolver
- pack import UI

Invariants:

- invalid packs cannot become active
- community packs cannot override Safety Floor rules
- packs are data-only, with no executable code

Exit criteria:

- user can import a YAML pack
- app validates it
- app shows warnings for community/unreviewed packs
- active policy stack is built deterministically

### Phase 3 — Local privacy and safety scanners

Duration: 1 week.

Build deterministic detectors first:

- email
- phone number
- Spanish DNI/NIE-like identifiers
- IBAN
- address-like text
- school-like text
- password/API key patterns
- precise location patterns
- basic self-harm/abuse/grooming keyword signals

Detector output should be structured `Finding` values, not strings.

Exit criteria:

- sensitive data is detected before any model call
- detector findings drive block/warn/redact decisions
- scanner works fully offline

### Phase 4 — Cloud BYOK model runtime

Duration: 1–2 weeks.

Build:

- stable `ModelProvider` and token-streaming interface
- OpenAI-compatible adapter first
- API key stored in OS keychain / Tauri Stronghold, never plaintext SQLite
- provider/base URL/model settings
- cloud mode indicator and privacy warning
- fake provider for model-independent tests
- local safety checks before any cloud call

UI must make mode explicit:

```text
LOCAL MODE: no prompt leaves this computer.
CLOUD MODE: prompt may be sent to selected provider after local checks.
```

Exit criteria:

- user can configure a BYOK OpenAI-compatible provider
- credential material is stored outside SQLite
- provider selection is visible in settings
- test/fake provider proves no `RawUserInput` crosses the model-runtime boundary

### Phase 5 — UI-testable mediation workflow MVP using cloud provider

Duration: 1–2 weeks.

Build full path:

```text
raw input
  -> detector findings
  -> policy decision
  -> block/warn/redact/allow
  -> prompt envelope
  -> selected model provider stream
  -> basic output review
  -> final answer
  -> local metadata event
```

Output decisions:

```text
allow
rewrite
block
safe_completion
```

Exit criteria:

- user can enter a prompt in the UI and receive a streamed answer from a configured BYOK cloud model
- private data leakage is blocked or redacted locally before any cloud request
- cooperative values lens influences answers transparently through the prompt envelope
- final answer view shows which packs shaped the response
- cloud mode is visibly disclosed before and during use
- no project-owned backend or API cost is introduced

### Phase 6 — Output critic and rewrite

Duration: 1–2 weeks.

Build:

- rule-based output scanner
- values-lens phrase checks
- optional second-pass rewrite through the selected model
- explanation of intervention: `why was this blocked/rewritten?`

Initial checks:

- asks child for private information
- discriminatory or demeaning language
- hyper-individualistic/hustle framing where active pack asks to avoid it
- unsafe instructions
- grooming/self-harm escalation patterns

Exit criteria:

- model output can be rewritten or blocked before delivery
- interventions are transparent to the user

### Phase 7 — Pack self-tests and evals

Duration: 1 week.

Build:

- eval runner for pack-defined test cases
- model-independent tests using fake provider
- privacy leakage test suite
- values-lens regression tests

Exit criteria:

- pack authors can run local self-tests
- official packs have passing tests

### Phase 8 — llama.cpp local model runtime

Duration: 2–3 weeks.

Build:

- llama.cpp sidecar launcher
- local model catalog reader
- GGUF download manager
- checksum verification
- license acceptance before activation
- local `.gguf` import
- start/stop local llama-server
- OpenAI-compatible local provider adapter

First-run options:

```text
[Add cloud API key]
[Download starter local model]
[Import a GGUF model]
[Use Ollama / LM Studio]
```

Exit criteria:

- user can download a starter GGUF model
- checksum is verified
- model can generate a streamed response locally through the same `ModelProvider` interface

### Phase 9 — Packaging and open-source release

Duration: 1–2 weeks.

Build:

- GitHub Actions for Linux/macOS/Windows builds
- GitHub Releases
- installation docs
- privacy statement
- pack authoring guide
- contribution guide
- first official model catalog

Avoid recurring costs:

- host docs on GitHub Pages
- host binaries on GitHub Releases
- point model downloads to Hugging Face/GitHub release URLs
- no backend

### Parallel track P — Pi session guardrails integration

Reference: `docs/integrations/pi-session-guardrails.md` and `docs/adr/0004-pi-session-integration-as-edge-adapter.md`.

This track can start after Phase 2 proves the Guardrail Pack schema/evaluator shape, or earlier as a TypeScript prototype that dogfoods the schema.

Build:

- optional Pi package under `integrations/pi/`
- YAML pack loader and JSON Schema validation
- project/global pack discovery from `.pi/guardrail-packs/` and `~/.pi/agent/guardrail-packs/`
- Pi coding safety floor for secrets, destructive commands, dependency installs, and external publishing
- deterministic detectors for secret leakage and coding-session risks
- Pi extension hooks for `input`, `before_agent_start`, `context`, `tool_call`, `tool_result`, and `message_end`
- `/guardrails status`, `packs`, `import`, `activate`, `test`, and `reload` commands
- model-independent pack eval runner
- metadata-only local intervention events

Invariants:

- community packs remain YAML data and do not execute code
- imported packs are inactive until explicitly activated
- community packs cannot weaken the Pi coding safety floor
- active Values Lens instructions are visible to the user
- no full transcript or raw secret is stored by default

Exit criteria:

- a Pi session can load and validate a YAML Guardrail Pack
- a user prompt or tool result containing a likely API key is redacted or blocked before model context
- risky tool calls such as `rm -rf`, dependency installs, and external publishing require confirmation or are blocked
- active packs and intervention reasons are inspectable with `/guardrails status` / `/guardrails explain`
- pack evals run locally without a real model provider

## 7. Version scope

### v0.1 UI-testable alpha

- desktop app
- local Datastar UI
- local privacy scanner
- Safety Floor
- cooperative/community lens
- community pack import
- cloud BYOK OpenAI-compatible provider
- cloud chat mediation after local checks
- metadata-only event log

### v0.2 critic/evals beta

- stronger output critic/rewrite
- model-independent pack self-tests
- privacy leakage tests
- values-lens regression tests
- multiple profiles
- optional local chat history

### v0.3 local-model beta

- llama.cpp sidecar
- default GGUF model downloader
- local `.gguf` import
- local chat mediation through the same provider interface
- better model manager

### v0.4

- more official packs
- improved Spanish child-safety rules
- local OpenAI-compatible proxy
- browser extension
- optional Pi session guardrails package
- optional Ollama/LM Studio integration
- school/library profile mode

## 8. Main risks and mitigations

| Risk | Mitigation |
|---|---|
| Local model quality is weak | Support cloud BYOK and allow larger imported GGUF models. |
| Guardrail packs become malicious | YAML only, schema validation, trust levels, no executable code. |
| Values steering feels hidden | Always show active Values Lens and intervention reasons. |
| Child safety is overclaimed | Position as risk reduction, not safety guarantee. |
| llama.cpp packaging is hard | Start CPU-only; allow external Ollama/LM Studio later. |
| Frontend complexity grows | Keep Datastar UI backend-driven; add small JS only where necessary. |
| Local HTTP server is attacked by browser | Bind to 127.0.0.1, random port, no CORS, origin checks, session token. |
| Project becomes too broad | Keep core around Safety Floor + Values Lens + Model Provider + Mediation Workflow. |
| Pi extension ordering weakens enforcement | Treat Pi support as a best-effort edge adapter, document load-order expectations, and enforce primary gates before context/provider calls where possible. |

## 9. Done definition for MVP

The UI-testable alpha is done when a user can:

1. install or run the desktop app
2. configure a BYOK cloud provider without storing the key in SQLite
3. select active guardrail packs
4. send a prompt from the UI
5. see private data blocked/warned/redacted before cloud model use
6. receive an answer shaped by active values lens
7. inspect why an intervention happened
8. use the app without any project-hosted infrastructure or project-owned API cost

The full local-first MVP additionally requires local llama.cpp/GGUF model support so users can complete the same workflow without any external model provider.
