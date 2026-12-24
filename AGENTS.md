# AGENTS.md

This file provides guidance for agentic coding assistants working on `docker-sync`.

## Architecture Overview

`docker-sync` follows a zero-dependency (`std`-only), high-cohesion / low-coupling modular Rust architecture:

- `src/error.rs`: Domain error enum (`SyncError`) implementing `Display` and `std::error::Error`.
- `src/reference.rs`: OCI / Docker image reference parser (`SourceImage`, `TargetImage`, `SyncSpec`), registry preset expansion (`dockerhub`, `ghcr`, `acr:<region>`, `swr:<region>`, `ecr:...`, `gar:...`), hierarchy constraint validation, and inline shorthand mapping (`source => target_shorthand`).
- `src/manifest.rs`: Target platform modeling (`PlatformSpec`, `PlatformSelection`) and zero-dependency `docker manifest inspect --verbose` JSON platform extraction.
- `src/runner.rs`: `CommandRunner` trait (Dependency Inversion Principle) decoupling subprocess execution (`docker`, `gh`, including stdin credential piping) from domain services, plus `ProcessRunner`.
- `src/sync.rs`: `SyncEngine` handling registry login, adaptive single-arch vs multi-arch manifest list sync (`--amend`), exponential backoff retries, disk cleanup (`--cleanup`), `--dry-run`, and batch summary reporting.
- `src/gh.rs`: `GhDispatcher` wrapping encrypted `gh secret set` and `gh workflow run` for zero-UI remote GitHub Actions execution.
- `src/config.rs`: CLI argument parser (`sync`, `plan`, `dispatch`), `images.txt` loader, and environment variable resolution (including backward-compatible `HUAWEI_*` / `SWR_*` / `ALIYUN_*` fallbacks).
- `src/main.rs`: Minimal entry point returning `std::process::ExitCode`.

## Build, Test, and Lint Commands

```bash
# Build debug / release
cargo build
cargo build --release

# Format check & strict pedantic Clippy
cargo fmt --all -- --check
cargo clippy --all-targets -- -W clippy::all -W clippy::pedantic -D warnings

# Run all unit tests
cargo test --all-targets
```

## Code Style & Security Guidelines

- **Zero External Dependencies**: Keep `[dependencies]` in `Cargo.toml` empty unless strictly justified.
- **Imports**: Group `use std::...` at the top of each module, followed by `use crate::...`.
- **Naming**: `snake_case` for functions/variables/modules, `PascalCase` for structs/enums/traits, `SCREAMING_SNAKE_CASE` for constants.
- **Error Handling**: Return `Result<T, SyncError>` for all fallible user input, I/O, and subprocess operations. Use `expect("descriptive invariant")` only where logically guaranteed by prior checks.
- **Credential Hygiene**: Never pass passwords on subprocess argv or interpolate inputs into shell strings. Always pipe secrets via `stdin` (`--password-stdin` / `run_with_stdin`) and redact secrets in `Debug` implementations.
- **Comments**: Keep module/type/function responsibility comments concise in Chinese (`//`) above the item they describe.
- **Testing**: Inject `MockRunner` implementing `CommandRunner` for deterministic unit tests without requiring a running Docker daemon or network access.
