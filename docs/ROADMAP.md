# ROADMAP — Building Mini-Goose from Scratch

> Project: `josjis` (Cargo, edition 2024)
> Architecture reference: [`docs/FINDING.md`](./FINDING.md) — analysis of the original Goose project
> Working agreement: **you write the code, I guide, review, and debug.**

## How We Work

Every milestone follows the same loop:

1. I explain the **goal + concepts** and what you need to write.
2. You write the code in the `josjis` project.
3. You share the result (or the compiler error).
4. I review: what is correct, what is not idiomatic yet, and why.
5. Only then do we move on to the next milestone.

At each step we also compare our decisions with the real Goose (for example
`async-trait` + `dyn`, the operation/effect pipeline) so you learn from their
design without copying the whole codebase.

## Roadmap

| Phase | What you build | Rust/architecture concepts covered |
|---|---|---|
| **0. Foundations** | Crate structure, dependencies, config, CLI skeleton | Cargo workspace vs single crate, feature flags, `clap`, `anyhow`/`thiserror`, `tracing` |
| **1. Domain model** | `Message`, `Conversation`, `ContentBlock`, `ToolCall` | Enums + tagged `serde`, newtypes, `From` conversions, snapshot tests |
| **2. Provider** | `Provider` trait + OpenAI-compatible SSE streaming | `async fn` in traits, `Stream`, `Box<dyn>`, `Send + 'static`, backpressure |
| **3. Tools** | `Tool` trait, registry, first local tool (e.g. read file) | JSON schema, `serde_json::Value`, per-tool error handling |
| **4. Agent loop** | The simplest loop: infer → tool call → execute → append → repeat | Imperative state machine, ownership in async loops, cancellation |
| **5. Refactor to Operation/Effect** | Operation pipeline à la `oi-kit-agent` | Trait objects, effects as enums, host-applied `Vec<Effect>`, testability |
| **6. MCP** | MCP client via `rmcp` for external tools | Protocol, child-process stdio, lifecycle, timeouts |
| **7. Session** | SQLite persistence + resume | `sqlx`, migrations, WAL, conversation as source of truth |
| **8. CLI/TUI** | Interactive REPL, tool approval, streaming output | `ratatui`/`rustyline`, event loop, `tokio::select!` |
| **9. Production** | Retries, compaction, permissions, keyring, multi-provider | Resilience, security, feature matrix, testing with `wiremock`/`insta` |

## Current Status

Phases 0–2 are implemented:

- Crate split into a library (`src/lib.rs`, `src/app.rs`) and a thin binary.
- `Message`, `Conversation`, and `ContentBlock` domain models with snapshot tests.
- `Provider` trait plus an OpenAI-compatible streaming provider, bounded SSE
  decoder, retries with backoff, timeouts, and an offline mock provider.
- Hardened CLI: validated configuration, explicit exit codes, Ctrl-C handling,
  and broken-pipe-safe output.

Next phase: **Phase 3 — Tools** (tool trait, registry, first local tool).

## Resolved Questions

1. Rust level: comfortable enough to continue directly with `async`/traits.
2. End goal: CLI agent first; a TUI can come later.
3. First provider: OpenAI-compatible (NVIDIA), with a mock for offline work.
4. API key: provided through `NVIDIA_API_KEY`; `.env` is development-only.
