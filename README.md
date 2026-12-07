# josjis

A minimal streaming CLI agent written in Rust (edition 2024). It talks to any
OpenAI-compatible chat-completions endpoint, streams the response to stdout, and
ships with an offline mock provider for development.

## Requirements

- Rust `1.88` or newer (the repository pins `1.100.0` in `rust-toolchain.toml`).

## Setup

```bash
cp .env.example .env
# edit .env and set NVIDIA_API_KEY
chmod 600 .env
```

In debug builds the binary loads `.env` automatically. Release builds read the
process environment only; pass `--env-file PATH` to opt in explicitly.

The following variables are read:

| Variable | Default | Purpose |
| --- | --- | --- |
| `NVIDIA_API_KEY` | — | API key used for the `Authorization: Bearer` header |
| `NVIDIA_BASE_URL` | `https://integrate.api.nvidia.com/v1` | Base URL of the API |
| `NVIDIA_MODEL` | `z-ai/glm-5.3-flash` | Default model name |

Command-line flags take precedence over environment variables.

## Usage

```bash
# Offline round-trip, no API key required
cargo run -- --mock "halo"

# Real request
cargo run -- --model z-ai/glm-5.3-flash "Explain cancellation safety"

# Point at a local OpenAI-compatible server
cargo run -- --base-url http://127.0.0.1:8080/v1 "hello"
```

Run `cargo run -- --help` for the full flag list. Notable options:

- `--base-url` — base URL or full `/chat/completions` URL.
- `--temperature`, `--max-tokens` — sampling controls.
- `--top-p`, `--top-k`, `--frequency-penalty`, `--presence-penalty` — additional
  sampling controls passed through to the provider.
- `--seed` — request reproducible sampling where the model supports it.
- `--stop` — stop sequence; repeat the flag to provide more than one.
- `--connect-timeout`, `--read-timeout`, `--max-retries` — transport policy.
- `--timeout` — overall wall-clock deadline including retries and streaming
  (default 300s, maximum 86400, `0` disables).
- `--env-file` — explicit dotenv file (release builds).
- `--no-color` — disable ANSI output; `NO_COLOR` is also honoured.
- `--show-reasoning` / `--no-reasoning` — force reasoning traces on or off.
  Reasoning is streamed to stderr by default only when stderr is a terminal;
  stdout always carries just the final answer.
- `--mock` — use the offline provider.

Base URLs must be `https`, except for `http` on `localhost`, `127.0.0.1`, and
`::1`. Embedded credentials are rejected.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Success, including a closed stdout pipe (`josjis ... \| head`) |
| `1` | Unexpected I/O or internal error |
| `2` | Usage or configuration error (bad flag, URL, model, timeout) |
| `3` | `NVIDIA_API_KEY` is missing |
| `4` | Provider rejected the credentials (HTTP 401/403) |
| `5` | Network or HTTP-client failure after retries, or request timeout |
| `6` | Any other provider error |
| `130` | Interrupted with Ctrl-C |

## Development

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
cargo doc --no-deps
cargo deny check       # licenses, advisories, bans, sources
cargo audit            # RustSec advisories
```

CI runs the same checks on every push and pull request, plus an MSRV build.

## Project layout

```
src/
  main.rs            thin entry point: env loading, tracing, exit codes
  lib.rs             public module tree
  app.rs             orchestration, output handling, error/exit-code mapping
  cli.rs             clap argument definitions
  config.rs          environment configuration and URL validation
  domain/            Message, Conversation, ContentBlock
  provider/          Provider trait, OpenAI stream client, SSE decoder, mock
tests/               integration tests
```

## Documentation

- [`docs/ROADMAP.md`](docs/ROADMAP.md) — planned phases.
- [`docs/FINDING.md`](docs/FINDING.md) — reference analysis of the Goose project.

## Security

- API keys are held in `secrecy::SecretString` and redacted from `Debug` output.
- `.env` is ignored by git; keep it at mode `600`.
- Reasoning traces are written to stderr only; stdout carries just the answer.
- Error response bodies are capped at 8 KiB; SSE lines/events and the total
  stream size are capped as well.
- Successful responses must be `text/event-stream`; an explicit non-SSE type is
  rejected, while a missing header is tolerated for compatibility.
- The agent writes only to stdout; it does not execute tools yet.
