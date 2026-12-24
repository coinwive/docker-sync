# ocisail

English | [简体中文](./README.zh-CN.md) | [Official Website](https://ocisail.github.io/) | [AI Prompt (`llm.txt`)](./llm.txt)

[![CI](https://github.com/ocisail/ocisail/actions/workflows/ci.yml/badge.svg)](https://github.com/ocisail/ocisail/actions/workflows/ci.yml)
[![Sync Workflow](https://github.com/ocisail/ocisail/actions/workflows/sync.yml/badge.svg)](https://github.com/ocisail/ocisail/actions/workflows/sync.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024%20%7C%20zero--deps-orange.svg)](./Cargo.toml)

**`ocisail`** is a zero-dependency Rust CLI and GitHub Actions engine for synchronizing multi-architecture OCI container images across **any** registry—Docker Hub, GitHub Container Registry (GHCR), Quay.io, Harbor, Alibaba Cloud ACR, Huawei Cloud SWR, AWS ECR, Google Artifact Registry, Tencent Cloud TCR, and self-hosted registries.

It solves two daily operational pain points:
1. **Zero-UI Target Switching (`ocisail dispatch` / `gh`)**: Switch target registries, namespaces, and credentials on the fly from your terminal or GitHub Actions `workflow_dispatch` form—no more clicking through GitHub Settings → Secrets every time your destination changes.
2. **Strict Normalization with Ergonomic Shorthands**: Cleanly separate **Registry Domain**, **Namespace**, **Image Name**, and **Tag** with strict OCI validation, while letting you omit redundant fields so image names and tags are automatically inherited from the source image.

---

## Key Capabilities

- **Universal Registry Support**: Pull from and push to Docker Hub (`docker.io`), GHCR (`ghcr.io`), Quay, MCR, GCR/GAR, AWS ECR, Alibaba Cloud ACR, Huawei Cloud SWR, Tencent TCR, Harbor, or any OCI Distribution v2 endpoint.
- **Adaptive Multi-Architecture Sync**: Automatically inspects upstream manifests (`linux/amd64`, `linux/arm64`, `linux/arm/v7`, etc.). Multi-arch images are merged into a unified manifest list (`docker manifest create --amend`); single-arch upstream images degrade gracefully without crashing on missing architectures.
- **One-Command GitHub Actions Dispatch**: Built-in `ocisail dispatch` (and `./scripts/gh-sync.sh`) pre-validates mappings locally, encrypts credentials via `gh secret set` over `stdin`, and triggers remote GitHub Actions runs in one command.
- **Structured `workflow_dispatch` Form**: Trigger ad-hoc syncs from the GitHub Actions web UI with dedicated fields for `registry`, `namespace`, `repository`, `tag`, `naming`, `platforms`, `secret_profile`, and auto-masked temporary credentials.
- **Production Hardened**: Automatic exponential backoff retries on transient network errors, per-image local disk cleanup (`--cleanup`) to prevent CI runner disk exhaustion, batch fault isolation with summary reports, and `--dry-run` (`plan`) previews.
- **Zero External Crate Dependencies**: Pure Rust `std` implementation—compiles in under a second with zero supply-chain bloat.

---

## Quick Start

> All examples below use **self-explanatory long flags** (`--registry`, `--namespace`, `--username`, `--password-stdin`, `--github-repo`, `--file`) for readability. Short aliases (`-r`, `-n`, `-u`, `-p`, `-R`, `-f`) remain supported for quick interactive typing.

### 1. Trigger Remote Sync via GitHub CLI (`gh`) — Recommended

Never open the GitHub Secrets web page again. Switch destinations and credentials in a single terminal command:

```bash
# Example A: Sync to Docker Hub, reusing source image short names and tags
printf '%s' "$DOCKERHUB_TOKEN" | cargo run --release -- dispatch \
  --github-repo ocisail/ocisail \
  --registry dockerhub \
  --namespace myuser \
  --naming leaf \
  --username myuser \
  --password-stdin \
  --watch \
  clickhouse:26.9 apache/kafka:4.4.0

# Example B: Sync to Alibaba Cloud ACR (Shanghai / online namespace) using a named profile
printf '%s' "$ACR_PASSWORD" | cargo run --release -- dispatch \
  --github-repo ocisail/ocisail \
  --registry acr:cn-shanghai \
  --namespace online \
  --naming leaf \
  --profile ALIYUN \
  --username "$ACR_USER" \
  --password-stdin \
  --watch \
  registry.k8s.io/kubectl:v1.32.0

# Example C: Without compiling Rust locally, use the bundled gh wrapper script
printf '%s' "$SWR_PASSWORD" | ./scripts/gh-sync.sh \
  --github-repo ocisail/ocisail \
  --registry swr:cn-east-3 \
  --namespace prod-org \
  --username "cn-east-3@AK_EXAMPLE" \
  --password-stdin \
  --watch \
  "apache/kafka:4.4.0 => kafka"
```

> **Why `dispatch` is safer on public repositories**: Credentials are encrypted locally on your machine via `gh secret set` (LibSodium) before reaching GitHub, and only normalized image parameters are sent to `gh workflow run`.
> Note: `--password '<secret>'` is also accepted directly if preferred, though piping via `--password-stdin` avoids leaving secrets in shell history.

### 2. Trigger Manually in GitHub Actions Web UI (`workflow_dispatch`)

Open **Actions → Sync Container Images → Run workflow** and fill out the structured fields:

| Input Field | Required | Example | Behavior When Omitted |
| :--- | :---: | :--- | :--- |
| `images` | No | `clickhouse:26.9; apache/kafka:4.4.0 => kafka` | Reads repository [`images.txt`](./images.txt) |
| `registry` | Yes* | `dockerhub`, `ghcr`, `acr:cn-shanghai`, `swr:cn-east-3`, `harbor.company.com` | Falls back to `REGISTRY_DOMAIN` variable/secret |
| `namespace` | Registry-dependent | `online` | Falls back to `REGISTRY_NAMESPACE` |
| `repository` | No | `custom-kafka` | **Reuses source image name** (via `naming` strategy) |
| `tag` | No | `4.4.0-prod` | **Reuses source image tag** (`latest` if untagged) |
| `naming` | No | `auto` / `flatten` / `leaf` / `preserve` | `auto` (`flatten`: `apache/kafka` → `apache-kafka`) |
| `platforms` | No | `auto` / `linux/amd64,linux/arm64` / `all` | `auto` (syncs available `amd64` + `arm64`) |
| `secret_profile` | No | `DEFAULT`, `DOCKERHUB`, `GHCR`, `ALIYUN`, `HUAWEI`, `HARBOR` | `DEFAULT` (`REGISTRY_USERNAME` / `REGISTRY_PASSWORD`) |
| `username` / `password` | No | Temporary registry credentials | Uses the selected `secret_profile` secrets |

### 3. Run Locally via CLI

```bash
# Preview normalized Source -> Target mappings without pulling or pushing
cargo run --release -- plan \
  --registry dockerhub \
  --namespace ocisail \
  --naming leaf \
  clickhouse:26.9 ghcr.io/oryd/hydra:v2.3.0

# Execute local multi-arch sync
printf '%s' "$REGISTRY_PASSWORD" | cargo run --release -- sync \
  --registry ghcr \
  --namespace ocisail \
  --username ocisail \
  --password-stdin \
  --cleanup
```

---

## Registry Shorthand Presets

You can pass any standard domain (`harbor.example.com:8443`) or use built-in presets:

| Preset Shorthand | Expanded Canonical Registry Domain | Hierarchy Rule |
| :--- | :--- | :--- |
| `dockerhub` / `hub` / `docker` | `docker.io` | `<namespace>/<single-repo>:<tag>` |
| `ghcr` | `ghcr.io` | `<namespace>/<repo-path>:<tag>` |
| `quay` | `quay.io` | `<namespace>/<single-repo>:<tag>` |
| `acr:<region>` / `aliyun:<region>` | `registry.<region>.aliyuncs.com` | `<namespace>/<single-repo>:<tag>` |
| `swr:<region>` / `huawei:<region>` | `swr.<region>.myhuaweicloud.com` | `<organization>/<single-repo>:<tag>` |
| `ecr:<account>.<region>` | `<account>.dkr.ecr.<region>.amazonaws.com` | `[<namespace>/]<repo-path>:<tag>` |
| `gar:<location>` | `<location>-docker.pkg.dev` | `<project>/<repo>/<image>:<tag>` |
| `tcr` | `ccr.ccs.tencentyun.com` | `<namespace>/<single-repo>:<tag>` |

---

## Image Name & Tag Shorthand Rules

Assume global flags `--registry swr:cn-east-3 --namespace ocisail`:

| Rule (`images.txt` or CLI argument) | Resolved Target Image | What Was Reused? |
| :--- | :--- | :--- |
| `nginx` | `swr.cn-east-3.myhuaweicloud.com/ocisail/nginx:latest` | Registry, namespace, name (`nginx`), implicit `latest` |
| `apache/kafka:4.4.0` | `swr.cn-east-3.myhuaweicloud.com/ocisail/apache-kafka:4.4.0` | Registry, namespace, flattened name, source tag `4.4.0` |
| `apache/kafka:4.4.0` *(with `--naming leaf`)* | `swr.cn-east-3.myhuaweicloud.com/ocisail/kafka:4.4.0` | Registry, namespace, short leaf name `kafka`, tag `4.4.0` |
| `apache/kafka:4.4.0 => kafka` | `swr.cn-east-3.myhuaweicloud.com/ocisail/kafka:4.4.0` | Registry, namespace, source tag `4.4.0` |
| `apache/kafka:4.4.0 => :4.4.0-prod` | `swr.cn-east-3.myhuaweicloud.com/ocisail/apache-kafka:4.4.0-prod` | Registry, namespace, source image name |
| `apache/kafka:4.4.0 => infra/kafka:prod` | `swr.cn-east-3.myhuaweicloud.com/infra/kafka:prod` | Registry only |
| `apache/kafka:4.4.0 => dockerhub/myuser/` | `docker.io/myuser/apache-kafka:4.4.0` | Trailing `/` reuses both source image name and source tag |
| `ghcr.io/org/app@sha256:0123456789ab...` | `swr.cn-east-3.myhuaweicloud.com/ocisail/org-app:sha256-0123456789ab` | Deterministic digest tag (never clobbers `:latest`) |

---

## Named Secret Profiles (Multi-Registry Switching Without Re-Entering Credentials)

Store credentials once in GitHub Actions Secrets for your frequent registries, then switch profiles with `--profile <NAME>` or the `secret_profile` dropdown:

| Profile Name | Username Secret | Password / Token Secret |
| :--- | :--- | :--- |
| `DEFAULT` | `REGISTRY_USERNAME` | `REGISTRY_PASSWORD` |
| `DOCKERHUB` | `DOCKERHUB_USERNAME` (or `DOCKER_USERNAME`) | `DOCKERHUB_PASSWORD` (or `DOCKER_PASSWORD`) |
| `GHCR` | `GHCR_USERNAME` (defaults to `github.actor`) | `GHCR_PASSWORD` (or `GHCR_TOKEN`) |
| `ALIYUN` | `ALIYUN_USERNAME` | `ALIYUN_PASSWORD` |
| `HUAWEI` | `HUAWEI_USERNAME` (or `SWR_USERNAME`) | `HUAWEI_PASSWORD` (or `SWR_PASSWORD`) |
| `HARBOR` | `HARBOR_USERNAME` | `HARBOR_PASSWORD` |
| `CUSTOM` | `CUSTOM_USERNAME` | `CUSTOM_PASSWORD` |

Legacy environment variables (`HUAWEI_REGION`, `HUAWEI_ORGANIZATION`, `SWR_REGION`, `SWR_ORGANIZATION`, `ALIYUN_REGION`, `ALIYUN_NAMESPACE`) remain **100% backward-compatible**.

---

## Installation & Verification

```bash
# Install binary locally
cargo install --path .

# Run full formatting, pedantic lint, and unit test suite
cargo fmt --all -- --check
cargo clippy --all-targets -- -W clippy::all -W clippy::pedantic -D warnings
cargo test
```

## AI & LLM Integration

An AI-ready reference prompt and command specification is bundled in [`llm.txt`](./llm.txt) (and [`llms.txt`](./llms.txt)). Paste it or point your AI coding assistant to it so it can generate validated `ocisail` commands and shorthand rules automatically.

## License

Released under the [MIT License](./LICENSE).
