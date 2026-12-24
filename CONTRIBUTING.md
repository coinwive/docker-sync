# Contributing to docker-sync

Thank you for helping improve `docker-sync`!

## Design Principles

1. **Zero External Dependencies**: Keep `[dependencies]` in `Cargo.toml` empty (`std` only) unless there is an extraordinary reason approved by maintainers. Fast compilation in CI (< 2s) and zero supply-chain surface are core features.
2. **High Cohesion & Low Coupling (SOLID)**:
   - `src/reference.rs`: OCI / Docker image reference parsing, presets, shorthand expansion, and strict validation.
   - `src/manifest.rs`: Platform selection and zero-dependency `docker manifest inspect` JSON parsing.
   - `src/runner.rs`: `CommandRunner` trait decoupling process execution (`docker`, `gh`) from business logic.
   - `src/sync.rs`: Multi-arch / single-arch sync orchestration, retries, and disk cleanup.
   - `src/gh.rs`: `gh` CLI encrypted secret update and `workflow_dispatch` runner.
   - `src/config.rs`: CLI and environment variable parsing.
3. **Security First**: Never pass passwords as command-line arguments (`--password` on subprocesses) or interpolate inputs into shell scripts. Always pipe credentials over `stdin` (`--password-stdin` / `gh secret set`).

## Pre-PR Checklist

Before submitting a pull request, ensure all checks pass locally:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -W clippy::all -W clippy::pedantic -D warnings
cargo test --all-targets
```
