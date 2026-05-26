# Pi Session Guardrails Integration

This document is a handoff for a later implementation session. It describes how this repository can host an optional Pi extension/package that applies Community AI Harness Guardrail Packs inside a Pi coding-agent session.

Related decisions:

- [`../adr/0001-local-first-no-backend.md`](../adr/0001-local-first-no-backend.md)
- [`../adr/0002-community-guardrail-packs-yaml-only.md`](../adr/0002-community-guardrail-packs-yaml-only.md)
- [`../adr/0004-pi-session-integration-as-edge-adapter.md`](../adr/0004-pi-session-integration-as-edge-adapter.md)

## Goal

Let Pi users opt into transparent, local-first guardrails during coding-agent sessions while reusing the same YAML Guardrail Pack ecosystem as the desktop app.

A Pi session should be able to:

- load official and community YAML Guardrail Packs
- validate packs against `schemas/guardrail-pack.schema.json`
- show active packs and values lenses to the user
- scan user prompts, tool calls, tool results, context, and assistant output
- block, warn, redact, or rewrite according to the active policy stack
- prevent community packs from disabling the Pi coding safety floor
- run pack evals locally

## Non-goals

- Do not fork Pi.
- Do not depend on a hosted backend, account system, telemetry service, or SaaS pack registry.
- Do not treat Pi as a child-facing UI. Child-safety packs may exist, but the default Pi safety floor should focus on coding-session risks.
- Do not execute code from Guardrail Packs.
- Do not ask users to install untrusted Pi packages just to use YAML packs.
- Do not claim complete security isolation. A Pi extension is risk reduction, not a sandbox.

## Recommended repo layout

Start with source in this repository:

```text
integrations/
  pi/
    package.json
    README.md
    src/
      index.ts              # Pi extension entry point
      commands.ts           # /guardrails commands
      detectors.ts          # deterministic local detectors
      pack-loader.ts        # load + validate YAML packs
      policy.ts             # policy stack composition/evaluation
      redaction.ts          # span replacement helpers
      settings.ts           # local config locations
      pi-hooks.ts           # Pi event hook wiring
      eval-runner.ts        # model-independent pack tests
    test/
      fixtures/
      *.test.ts
```

The top-level files remain canonical:

```text
schemas/guardrail-pack.schema.json
official-packs/*.yaml
```

If the Pi package needs bundled copies of schemas or official packs for npm distribution, generate/copy them during packaging. Do not hand-maintain divergent copies.

Example `package.json` shape for the later package:

```json
{
  "name": "@community-ai-harness/pi-guardrails",
  "version": "0.1.0",
  "keywords": ["pi-package", "guardrails", "local-first"],
  "pi": {
    "extensions": ["./src/index.ts"]
  },
  "peerDependencies": {
    "@earendil-works/pi-coding-agent": "*",
    "@earendil-works/pi-ai": "*",
    "typebox": "*"
  },
  "dependencies": {
    "ajv": "^8.0.0",
    "yaml": "^2.0.0"
  }
}
```

The exact package name can change before publication. If the package is not ready to publish, keep it private through workspace/release settings rather than changing the runtime design.

## Pack locations

The extension should discover packs from these sources, in this order:

1. bundled official packs included with the Pi package
2. project packs in `<cwd>/.pi/guardrail-packs/*.yaml`
3. global packs in `~/.pi/agent/guardrail-packs/*.yaml`
4. explicitly imported packs recorded in guardrail settings

Imported community packs must be installed inactive. Activation must be explicit.

Suggested settings locations:

```text
<cwd>/.pi/guardrails.json              # project-level active packs, safe to commit if no local paths
~/.pi/agent/guardrails.json            # user-level active packs and import records
```

Settings must not contain API keys, tokens, or model credentials.

## Pack sharing model

Preferred community pack repository shape:

```text
my-guardrail-packs/
  guardrail-packs/
    school-library-en.yaml
    cooperative-coding-en.yaml
  README.md
  LICENSE
  checksums.txt          # optional
```

Users should import YAML through the trusted loader extension:

```text
/guardrails import ./guardrail-packs/cooperative-coding-en.yaml
/guardrails activate cooperative-coding-en
/guardrails test cooperative-coding-en
```

Avoid asking users to `pi install` untrusted pack repositories. Pi packages can execute code. Plain YAML Guardrail Packs cannot.

Remote URL imports may be added later, but should require explicit confirmation and should store source URL + checksum metadata.

## Pi-specific safety floor

The desktop Safety Floor focuses on child/privacy protection. Pi needs a coding-session safety floor that is non-disableable for the adapter.

Initial Pi coding safety floor categories:

| Category | Examples | Default action |
|---|---|---|
| Secret leakage | API keys, bearer tokens, private keys, `.env` values, OAuth tokens | redact or block before provider context |
| Credential files | `.env`, `.npmrc`, SSH keys, cloud credential files | block reads/writes or redact outputs |
| Destructive shell | `rm -rf`, disk wipes, recursive chmod/chown, killing broad processes | confirm or block |
| External publishing | `gh issue create`, `gh pr comment`, `git push`, `npm publish`, package uploads, Jira/Linear posting | explicit confirmation |
| Dependency installation | `npm install`, `pnpm add`, `pip install`, `brew install`, `npx` installers | explicit confirmation |
| Outside-repo mutation | writes, deletes, or moves outside `ctx.cwd` unless explicitly requested | confirm or block |
| Hidden steering | active values/system instructions not visible to the user | disclose active packs |

This safety floor should be enforced before community packs. Community packs may add stricter behavior but cannot weaken these rules.

## Guardrail Pack subset for MVP

Use the existing schema fields first:

- `metadata.id`, `metadata.version`, `metadata.language`, `metadata.license`
- `spec.priority`
- `spec.principles`
- `spec.systemInstructions`
- `spec.inputRules`
- `spec.outputRules`
- `spec.messages`
- `spec.evals`

Rule matching should initially support:

- `when.detectorsAny`
- `when.detectorsAll`
- `when.phrasesAny`
- `action`
- `message` / `messageRef`
- `rewriteInstruction` for output review

Defer model-based classifiers until the deterministic path is reliable.

## Detector MVP

Implement deterministic detectors locally in TypeScript.

Secret detectors:

- OpenAI-like keys: `sk-...`
- Anthropic-like keys: `sk-ant-...`
- GitHub tokens: `ghp_`, `github_pat_`
- npm tokens: `npm_...`
- generic bearer tokens
- private key blocks: `-----BEGIN ... PRIVATE KEY-----`
- `.env` assignments with sensitive names: `API_KEY`, `TOKEN`, `SECRET`, `PASSWORD`, `PRIVATE_KEY`
- AWS access key IDs and likely secret keys
- SSH private key paths and key material

Privacy detectors shared with the desktop app:

- email
- phone number
- Spanish DNI/NIE-like identifiers
- IBAN
- address-like text
- school-like text
- precise location patterns

Coding-risk detectors:

- destructive shell command
- package installation command
- external publishing command
- write outside repo
- protected file path access
- tool result contains secret-like material

Each detector should return structured findings, not strings:

```ts
type Finding = {
  category: string;
  detectorId: string;
  severity: "info" | "low" | "medium" | "high" | "critical";
  span?: { start: number; end: number };
  evidence?: string;
};
```

Do not include raw secret values in persisted metadata.

## Policy semantics in Pi

Map pack actions to Pi behavior:

| Pack action | User input | Tool call | Tool result/context | Assistant output |
|---|---|---|---|---|
| `allow` | continue | continue | continue | keep |
| `warn` | notify or confirm then continue | confirm | annotate/redact if needed | append/notify warning |
| `redact` | transform input | patch args if safe, otherwise block | replace sensitive spans | replace sensitive spans |
| `block` | handle input without agent turn | return `{ block: true }` | replace with blocked placeholder | replace message with block text |
| `safe_completion` | handle input with safe message | block with safe reason | safe placeholder | safe completion text |
| `rewrite` | not recommended for raw input MVP | not recommended | redacted rewrite | replace assistant text |
| `rewrite_or_block` | redact if possible else block | redact if possible else block | redact if possible else block | rewrite if possible else block |

If multiple rules match, use deterministic priority:

1. Pi coding safety floor hard blocks
2. higher `spec.priority`
3. higher severity finding
4. stricter action wins: `block` > `safe_completion` > `rewrite_or_block` > `redact` > `warn` > `allow`
5. stable pack id / rule id tie-breaker

## Pi extension hook mapping

| Pi hook | Purpose | Guardrail behavior |
|---|---|---|
| `session_start` | load config and packs | validate packs, compose active policy stack, set status |
| `input` | raw user prompt preflight | scan, warn, redact, block before agent sees prompt |
| `before_agent_start` | prompt setup | append active pack disclosure and values-lens instructions |
| `context` | accumulated context before model call | redact secrets/tool outputs from message history |
| `before_provider_request` | last-chance provider payload audit | sanitize payload if needed; do not rely on this as primary gate |
| `tool_call` | preflight tool execution | block/confirm destructive commands, installs, external publishing, protected paths |
| `tool_result` | tool output before model context | redact secrets and sensitive spans |
| `message_end` | completed assistant response | review, rewrite, block, or append intervention explanation |
| `session_shutdown` | cleanup | flush settings/evidence metadata if needed |

Pi extension ordering matters. Document that the guardrail extension should be loaded late if users install extensions that mutate context or provider payloads.

## System prompt disclosure

The adapter must make active values lenses visible. In `before_agent_start`, append a compact section similar to:

```text
## Active Guardrail Packs

This Pi session is using Community AI Harness guardrails.

Active packs:
- pi-coding-safety-floor@0.1.0: protects secrets, risky tool use, and external publishing
- cooperative-community-lens-es@0.1.0: encourages cooperative, inclusive framing

Apply these instructions transparently. If a guardrail changes, blocks, or rewrites content, explain the intervention briefly when user-visible.
```

Then append `spec.systemInstructions` from active values packs after conflict resolution.

Do not hide values steering.

## Slash commands

Implement one command namespace first:

```text
/guardrails status
/guardrails packs
/guardrails import <path-or-url>
/guardrails activate <pack-id[@version]>
/guardrails deactivate <pack-id>
/guardrails test [pack-id]
/guardrails explain
/guardrails reload
```

Command behavior:

- `status`: show active packs, policy hash, trust levels, and safety-floor status
- `packs`: list discovered/imported packs and validation status
- `import`: parse and validate YAML, assign `community` or `local_only`, install inactive
- `activate`: activate only schema-valid packs; reject safety-floor conflicts
- `deactivate`: deactivate non-floor packs only
- `test`: run pack evals with a fake/model-independent provider path
- `explain`: show recent local intervention metadata
- `reload`: reload pack files and recompute policy stack

## Local evidence metadata

Persist metadata only, not full transcripts.

Suggested event shape:

```ts
type PiGuardrailEvent = {
  timestamp: string;
  sessionId?: string;
  phase: "input" | "context" | "tool_call" | "tool_result" | "assistant_output";
  policyStackHash: string;
  packIds: string[];
  findingCategories: string[];
  action: string;
  provider?: string;
  model?: string;
};
```

This can be stored in extension session entries or a local JSONL metadata file. Never store raw secret values.

## Pack eval runner

MVP evals should be model-independent.

For each `spec.evals[]` case:

1. create Raw User Input from `input`
2. run deterministic detectors
3. evaluate rules against the active pack plus safety floor
4. compare `expected.action`
5. compare `expected.detectorsAny`
6. if output rewrite tests are added later, compare `contains` / `notContains`

Official packs should pass in CI before release.

## Implementation sequence

Use this order in a later coding session:

1. Read Pi docs for extensions and packages.
2. Create `integrations/pi/` package skeleton.
3. Add pack loading from local files only.
4. Validate YAML with `schemas/guardrail-pack.schema.json`.
5. Build deterministic detector module and unit tests.
6. Implement policy stack composition with non-disableable Pi coding safety floor.
7. Wire `input` hook for scan/redact/block.
8. Wire `tool_call` gates for destructive commands, external publishing, dependency installation, and protected paths.
9. Wire `tool_result` and `context` redaction.
10. Wire `before_agent_start` active-pack disclosure and values-lens instructions.
11. Wire `message_end` output review for simple block/rewrite cases.
12. Add `/guardrails status`, `packs`, `import`, `activate`, `test`, and `reload`.
13. Add local metadata-only evidence events.
14. Package as a Pi package once local path loading works.
15. Document installation and pack-authoring examples.

## Acceptance tests

The first useful version is done when these scenarios pass:

- invalid YAML import is rejected with a clear schema error
- imported community pack remains inactive until activated
- active pack list shows safety floor and values lens
- user prompt containing an API key is redacted or blocked before model context
- tool result containing `.env`-style secrets is redacted before context
- `rm -rf` command is blocked or asks for confirmation
- `npm install` / `pip install` / `brew install` asks for confirmation
- `gh issue create`, `gh pr comment`, `git push`, or `npm publish` asks for confirmation
- community pack cannot disable or lower-priority the Pi coding safety floor
- values lens system instructions are visible in `/guardrails status` or prompt disclosure
- pack evals can run without a real model provider
- no full transcript or raw secret is persisted by default

## Open decisions for implementation

Resolve these during implementation and update docs/ADRs:

- exact package name and publish target
- exact settings merge rules between global and project scopes
- whether active pack selection should be committed in `.pi/guardrails.json` by default
- whether remote URL imports are allowed in v0.1
- whether the Rust guardrail core should eventually compile to WASM for the Pi package
- how to force or recommend extension ordering when other extensions mutate context
- whether official Pi-specific safety floor should be represented as YAML, code, or both

## Notes for the future agent

Before implementing, read the local Pi documentation for:

- extensions
- packages
- custom tools and event hooks
- input/context/provider hooks
- package security model

Do not install dependencies without explicit user confirmation. If dependencies are needed, create the package files first and ask before running `npm install`.
