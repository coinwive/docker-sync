# ocisail

[English](./README.md) | 简体中文 | [官方网站](https://ocisail.github.io/) | [AI 提示词 (`llm.txt`)](./llm.txt)

[![CI](https://github.com/ocisail/ocisail/actions/workflows/ci.yml/badge.svg)](https://github.com/ocisail/ocisail/actions/workflows/ci.yml)
[![Sync Workflow](https://github.com/ocisail/ocisail/actions/workflows/sync.yml/badge.svg)](https://github.com/ocisail/ocisail/actions/workflows/sync.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024%20%7C%20零第三方依赖-orange.svg)](./Cargo.toml)

**`ocisail`** 是一个零第三方依赖的高性能 Rust CLI 与 GitHub Actions 多架构容器镜像同步引擎，支持向**任意**符合 OCI / Docker Distribution v2 标准的镜像仓库同步镜像——涵盖 **Docker Hub、GitHub Container Registry (GHCR)、Quay.io、Harbor、阿里云 ACR、华为云 SWR、腾讯云 TCR、AWS ECR、Google Artifact Registry** 以及各类私有自建仓库。

它专为解决两个高频痛点而设计：
1. **免改网页 Secret 的极速换仓能力（`ocisail dispatch` / `gh`）**：频繁切换目标仓库时，无需再去 GitHub 网页端反复点开 Settings → Secrets 手工编辑；一条终端命令即可加密更新凭据并触发同步，或在 GitHub Actions 手动触发页面直接按结构化表单填写。
2. **严格规范化字段 + 智能简写复用**：将目标拆分为清晰的 **域名（Registry）**、**命名空间（Namespace）**、**镜像名（Repository）**、**标签（Tag）** 四元组并执行严格 OCI 规范校验；省略镜像名或 Tag 时自动复用源镜像对应属性。

---

## 核心特性

- **全仓库通吃**：支持从任意公共或私有源仓库拉取，并推送至 Docker Hub、GHCR、Quay、Harbor、阿里云 ACR、华为云 SWR、腾讯云 TCR、AWS ECR、GCP GAR 或自建 Registry。
- **自适应多架构同步**：自动通过 `docker manifest inspect --verbose` 探测上游镜像实际支持的架构（`linux/amd64`、`linux/arm64`、`linux/arm/v7` 等）。多架构镜像自动通过 `--amend` 幂等合并为统一 Manifest List；遇到仅发布单架构的上游镜像自动优雅降级直推，彻底告别 `no matching manifest for linux/arm64` 崩溃。
- **一键 `gh` 安全远程触发**：内置 `ocisail dispatch` 子命令与免编译脚本 `./scripts/gh-sync.sh`，先在本地毫秒级预检映射规则，再通过 `gh secret set`（客户端加密）上传密码并调用 `gh workflow run`。
- **结构化 GitHub Actions 手动表单**：支持在网页端填写 `registry`、`namespace`、`repository`、`tag`、`naming`、`platforms`、`secret_profile` 及临时账号密码（直接从 `$GITHUB_EVENT_PATH` 内存提取遮罩并擦除落盘文件，杜绝步骤头 `env:` 明文泄露）。
- **生产级可靠性**：网络抖动指数退避自动重试（`--retries`）、CI 磁盘空间自动回收（`--cleanup`）、批处理单条失败隔离与完整汇总报表、`plan` / `--dry-run` 映射预览。
- **零外部 Crate 依赖**：纯 Rust 标准库（`std`）构建，1 秒内完成编译，零供应链安全负担。

---

## 快速开始

> 以下示例默认使用**语义化长参数**（`--registry`、`--namespace`、`--username`、`--password-stdin`、`--github-repo`、`--file`），一目了然；同时也兼容单字母短参数（`-r`、`-n`、`-u`、`-p`、`-R`、`-f`）。

### 方式一：使用 `gh` / `ocisail dispatch` 一键换仓触发（推荐）

频繁更换目标仓库或账号密码时，在本地终端执行一条命令即可完成「本地规范校验 → 客户端加密写入 GitHub Secret → 触发远程 GitHub Actions 同步」：

```bash
# 示例 A：同步到 Docker Hub，自动复用源镜像短名（leaf）与源 Tag
printf '%s' "$DOCKERHUB_TOKEN" | cargo run --release -- dispatch \
  --github-repo ocisail/ocisail \
  --registry dockerhub \
  --namespace myuser \
  --naming leaf \
  --username myuser \
  --password-stdin \
  --watch \
  clickhouse:26.9 apache/kafka:4.4.0

# 示例 B：同步 kubectl 到阿里云 ACR 上海 online 命名空间（使用 ALIYUN 凭据档案）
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

# 示例 C：本机未编译 Rust 时，直接使用内置的纯 gh 包装脚本并实时跟踪日志
printf '%s' "$SWR_PASSWORD" | ./scripts/gh-sync.sh \
  --github-repo ocisail/ocisail \
  --registry swr:cn-east-3 \
  --namespace prod-org \
  --username "cn-east-3@AK_EXAMPLE" \
  --password-stdin \
  --watch \
  "apache/kafka:4.4.0 => kafka"
```

> **公开仓库安全提示**：通过 `dispatch` / `gh-sync.sh` 传入的密码由本机 `gh secret set` 使用公钥加密后存入 GitHub Secrets，不会进入公开的 `workflow_dispatch` 参数负载，在公开仓库（Public Repo）下也 100% 安全。
> 也支持直接传 `--password '你的密码'`，但更推荐 `--password-stdin` 以避免密码留在 shell 历史记录中。

### 方式二：在 GitHub Actions 网页端手动触发（`workflow_dispatch`）

进入仓库 **Actions → Sync Container Images → Run workflow**，按规范表单填写：

| 表单字段 | 必填 | 填写示例 | 留空时的默认行为 |
| :--- | :---: | :--- | :--- |
| `images` | 否 | `clickhouse:26.9; apache/kafka:4.4.0 => kafka` | 自动读取仓库根目录的 [`images.txt`](./images.txt) |
| `registry` | 是* | `dockerhub`、`ghcr`、`acr:cn-shanghai`、`swr:cn-east-3`、`harbor.company.com` | 回退读取 `REGISTRY_DOMAIN` 变量或旧版云厂商变量 |
| `namespace` | 视仓库而定 | `online` | 回退读取 `REGISTRY_NAMESPACE` |
| `repository` | 否 | `custom-kafka` | **自动复用被复制源镜像的名字**（按 `naming` 策略） |
| `tag` | 否 | `4.4.0-prod` | **自动复用被复制源镜像的 Tag**（未带 Tag 默认 `latest`） |
| `naming` | 否 | `auto` / `flatten` / `leaf` / `preserve` | `auto`（展平为单层安全名：`apache/kafka` → `apache-kafka`） |
| `platforms` | 否 | `auto` / `linux/amd64,linux/arm64` / `all` | `auto`（自动同步源镜像具备的 `amd64` / `arm64`） |
| `secret_profile` | 否 | `DEFAULT`、`DOCKERHUB`、`GHCR`、`ALIYUN`、`HUAWEI`、`HARBOR` | `DEFAULT`（读取 `REGISTRY_USERNAME` / `REGISTRY_PASSWORD`） |
| `username` / `password` | 否 | 临时仓库登录用户名与密码/Token | 自动使用所选 `secret_profile` 下的加密凭据 |

### 方式三：本地命令行直接同步或预演

```bash
# 仅做规范化校验并预览「源镜像 => 目标镜像」完整地址（不拉取不推送）
cargo run --release -- plan \
  --registry dockerhub \
  --namespace ocisail \
  --naming leaf \
  clickhouse:26.9 ghcr.io/oryd/hydra:v2.3.0

# 本地直接执行多架构同步并在每张镜像完成后自动清理本地磁盘缓存
printf '%s' "$REGISTRY_PASSWORD" | cargo run --release -- sync \
  --registry ghcr \
  --namespace ocisail \
  --username ocisail \
  --password-stdin \
  --cleanup
```

---

## 目标仓库域名简写预设（Presets）

既可以直接填写完整标准域名（如 `harbor.example.com:8443`），也可以使用内置简写：

| 简写语法 | 自动展开的标准域名 | 层级规范约束 |
| :--- | :--- | :--- |
| `dockerhub` / `hub` / `docker` | `docker.io` | `<用户名或组织>/<单层镜像名>:<tag>` |
| `ghcr` | `ghcr.io` | `<用户名或组织>/<单层或多层路径>:<tag>` |
| `quay` | `quay.io` | `<命名空间>/<单层镜像名>:<tag>` |
| `acr:<region>` / `aliyun:<region>` | `registry.<region>.aliyuncs.com` | `<命名空间>/<单层镜像名>:<tag>` |
| `swr:<region>` / `huawei:<region>` | `swr.<region>.myhuaweicloud.com` | `<组织名>/<单层镜像名>:<tag>` |
| `ecr:<account>.<region>` | `<account>.dkr.ecr.<region>.amazonaws.com` | `[<前缀>/]<镜像路径>:<tag>` |
| `gar:<location>` | `<location>-docker.pkg.dev` | `<项目>/<仓库>/<镜像名>:<tag>` |
| `tcr` | `ccr.ccs.tencentyun.com` | `<命名空间>/<单层镜像名>:<tag>` |

---

## 镜像名与 Tag 简写复用规则一览

假设全局指定了 `--registry swr:cn-east-3 --namespace ocisail`：

| 规则写法（`images.txt` 或命令行参数） | 解析后的规范目标镜像地址 | 自动复用了哪些部分？ |
| :--- | :--- | :--- |
| `nginx` | `swr.cn-east-3.myhuaweicloud.com/ocisail/nginx:latest` | 域名、命名空间、镜像名 `nginx`、默认 `latest` |
| `apache/kafka:4.4.0` | `swr.cn-east-3.myhuaweicloud.com/ocisail/apache-kafka:4.4.0` | 域名、命名空间、展平镜像名、源 Tag `4.4.0` |
| `apache/kafka:4.4.0` *（配合 `--naming leaf`）* | `swr.cn-east-3.myhuaweicloud.com/ocisail/kafka:4.4.0` | 域名、命名空间、纯短名 `kafka`、源 Tag `4.4.0` |
| `apache/kafka:4.4.0 => kafka` | `swr.cn-east-3.myhuaweicloud.com/ocisail/kafka:4.4.0` | 域名、命名空间、源 Tag `4.4.0` |
| `apache/kafka:4.4.0 => :4.4.0-prod` | `swr.cn-east-3.myhuaweicloud.com/ocisail/apache-kafka:4.4.0-prod` | 域名、命名空间、源镜像名 |
| `apache/kafka:4.4.0 => infra/kafka:prod` | `swr.cn-east-3.myhuaweicloud.com/infra/kafka:prod` | 仅复用全局域名 |
| `apache/kafka:4.4.0 => dockerhub/myuser/` | `docker.io/myuser/apache-kafka:4.4.0` | 末尾 `/` 表示同时自动复用源镜像名与源 Tag |
| `ghcr.io/org/app@sha256:0123456789ab...` | `swr.cn-east-3.myhuaweicloud.com/ocisail/org-app:sha256-0123456789ab` | 纯 Digest 源自动派生确定性 Tag，防止误覆盖 `:latest` |

---

## 多仓库凭据档案（Secret Profiles）

如果有几个固定常用的目标仓库，可以一次性在仓库 Secrets 中配置对应前缀，之后通过 `--profile` 或下拉框秒级切换：

| Profile 名称 | 用户名 Secret | 密码 / Token Secret |
| :--- | :--- | :--- |
| `DEFAULT` | `REGISTRY_USERNAME` | `REGISTRY_PASSWORD` |
| `DOCKERHUB` | `DOCKERHUB_USERNAME`（兼容 `DOCKER_USERNAME`） | `DOCKERHUB_PASSWORD`（兼容 `DOCKER_PASSWORD`） |
| `GHCR` | `GHCR_USERNAME`（缺省自动取 `github.actor`） | `GHCR_PASSWORD`（兼容 `GHCR_TOKEN`） |
| `ALIYUN` | `ALIYUN_USERNAME` | `ALIYUN_PASSWORD` |
| `HUAWEI` | `HUAWEI_USERNAME`（兼容 `SWR_USERNAME`） | `HUAWEI_PASSWORD`（兼容 `SWR_PASSWORD`） |
| `HARBOR` | `HARBOR_USERNAME` | `HARBOR_PASSWORD` |
| `CUSTOM` | `CUSTOM_USERNAME` | `CUSTOM_PASSWORD` |

同时 **100% 向下兼容**原有环境变量（`HUAWEI_REGION`、`HUAWEI_ORGANIZATION`、`SWR_REGION`、`SWR_ORGANIZATION`、`ALIYUN_REGION`、`ALIYUN_NAMESPACE`）。

---

## 构建、安装与测试

```bash
# 安装到本机 Cargo bin
cargo install --path .

# 运行格式检查、严格 Clippy 静态分析与全部单元测试
cargo fmt --all -- --check
cargo clippy --all-targets -- -W clippy::all -W clippy::pedantic -D warnings
cargo test
```

## AI 助手上下文提示词（`llm.txt`）

仓库根目录内置了专为大语言模型与 AI 编程助手准备的上下文规范文件 [`llm.txt`](./llm.txt)（同时提供 [`llms.txt`](./llms.txt)）。将其提供给任意 AI 助手，即可让 AI 自动为你生成经过校验的 `ocisail` 同步指令与映射配置。

## 开源协议

本项目基于 [MIT License](./LICENSE) 开源。
