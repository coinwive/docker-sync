use std::env;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

use crate::error::SyncError;
use crate::manifest::PlatformSelection;
use crate::reference::{NamingStrategy, SyncSpec, TargetDefaults, resolve_sync_line};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_IMAGES_FILE: &str = "images.txt";
pub const DEFAULT_WORKFLOW_FILE: &str = "sync.yml";

// Credentials：封装目标或源镜像仓库登录凭据（单一职责）。
// 依赖：无外部依赖；Debug 实现主动脱敏 password 防止日志泄露。
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("username", &self.username)
            .field("password", &"***")
            .finish()
    }
}

// SyncConfig：本地或 CI 执行镜像同步所需的完整强类型配置（单一职责）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncConfig {
    pub specs: Vec<SyncSpec>,
    pub platforms: PlatformSelection,
    pub target_auth: Option<Credentials>,
    pub source_registry: Option<String>,
    pub source_auth: Option<Credentials>,
    pub retries: u32,
    pub cleanup: bool,
    pub fail_fast: bool,
    pub dry_run: bool,
}

// DispatchConfig：通过本地 `gh` CLI 安全设置加密 Secret 并远程触发 GitHub Actions 的配置（单一职责）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchConfig {
    pub raw_rules: Vec<String>,
    pub preview_specs: Vec<SyncSpec>,
    pub registry_input: String,
    pub namespace_input: Option<String>,
    pub repository_input: Option<String>,
    pub tag_input: Option<String>,
    pub naming: NamingStrategy,
    pub platforms: PlatformSelection,
    pub target_auth: Option<Credentials>,
    pub secret_profile: String,
    pub github_repo: Option<String>,
    pub git_ref: Option<String>,
    pub workflow: String,
    pub watch: bool,
    pub dry_run: bool,
}

// AppCommand：顶层子命令分发枚举（单一职责）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppCommand {
    Sync(SyncConfig),
    Dispatch(DispatchConfig),
    Help,
    Version,
}

// parse_cli_and_env：统一解析命令行参数、环境变量与 `images.txt`，构建强校验的 AppCommand（单一职责）。
pub fn parse_cli_and_env<I, S>(args_iter: I) -> Result<AppCommand, SyncError>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let args: Vec<String> = args_iter.into_iter().map(Into::into).collect();
    let tokens = if args.is_empty() { &[][..] } else { &args[1..] };

    if tokens.len() == 1 {
        match tokens[0].as_str() {
            "-h" | "--help" | "help" => return Ok(AppCommand::Help),
            "-V" | "--version" | "version" => return Ok(AppCommand::Version),
            _ => {}
        }
    }

    let (mode, rest) = match tokens.first().map(String::as_str) {
        Some("dispatch" | "gh") => ("dispatch", &tokens[1..]),
        Some("plan" | "check") => ("plan", &tokens[1..]),
        Some("sync") => ("sync", &tokens[1..]),
        _ => ("sync", tokens),
    };

    if rest
        .iter()
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        return Ok(AppCommand::Help);
    }
    if rest
        .iter()
        .any(|arg| matches!(arg.as_str(), "-V" | "--version"))
    {
        return Ok(AppCommand::Version);
    }

    let mut raw_opts = RawOptions::from_env();
    if mode == "plan" {
        raw_opts.flags.dry_run = true;
    }
    raw_opts.apply_cli_tokens(rest)?;
    raw_opts.populate_stdin_password()?;

    build_command_from_options(mode, raw_opts)
}

// build_command_from_options：将原始选项组装并校验为领域配置 SyncConfig 或 DispatchConfig（单一职责）。
fn build_command_from_options(mode: &str, raw_opts: RawOptions) -> Result<AppCommand, SyncError> {
    let naming = NamingStrategy::parse(raw_opts.naming.as_deref().unwrap_or("auto"))?;
    let platforms = PlatformSelection::parse(
        raw_opts.platforms.as_deref().unwrap_or("auto"),
        raw_opts.flags.strict_platforms,
    )?;

    let defaults = TargetDefaults {
        registry: raw_opts.registry.clone(),
        namespace: raw_opts.namespace.clone(),
        repository: raw_opts.repository.clone(),
        tag: raw_opts.tag.clone(),
        naming,
    };

    let raw_rules = collect_raw_rules(
        &raw_opts.images,
        raw_opts.file.as_deref(),
        mode == "dispatch",
    )?;
    if raw_rules.len() > 1 && defaults.repository.is_some() {
        return Err(SyncError::Validation(
            "global `--repo` overrides every image to the same repository name; pass a single image or use inline `source => repo` mapping per line".to_string(),
        ));
    }

    let mut specs = Vec::with_capacity(raw_rules.len());
    for rule in &raw_rules {
        specs.push(resolve_sync_line(rule, &defaults)?);
    }

    let target_auth = build_credentials(
        raw_opts.username.as_deref(),
        raw_opts.password.as_deref(),
        "target registry",
    )?;
    let source_auth = build_credentials(
        raw_opts.source_username.as_deref(),
        raw_opts.source_password.as_deref(),
        "source registry",
    )?;

    if mode == "dispatch" {
        let registry_input = raw_opts.registry.ok_or_else(|| {
            SyncError::Config(
                "`dispatch` requires `--registry <domain|preset>` (e.g. `--registry dockerhub` or `--registry swr:cn-east-3`)"
                    .to_string(),
            )
        })?;
        let profile =
            normalize_secret_profile(raw_opts.secret_profile.as_deref().unwrap_or("DEFAULT"))?;

        return Ok(AppCommand::Dispatch(DispatchConfig {
            raw_rules,
            preview_specs: specs,
            registry_input,
            namespace_input: raw_opts.namespace,
            repository_input: raw_opts.repository,
            tag_input: raw_opts.tag,
            naming,
            platforms,
            target_auth,
            secret_profile: profile,
            github_repo: raw_opts.github_repo,
            git_ref: raw_opts.git_ref,
            workflow: raw_opts
                .workflow
                .unwrap_or_else(|| DEFAULT_WORKFLOW_FILE.to_string()),
            watch: raw_opts.watch,
            dry_run: raw_opts.flags.dry_run,
        }));
    }

    if specs.is_empty() {
        return Err(SyncError::Config(
            "no images to sync (provide positional images, `--image`, `SYNC_IMAGES`, or populate `images.txt`)"
                .to_string(),
        ));
    }

    Ok(AppCommand::Sync(SyncConfig {
        specs,
        platforms,
        target_auth,
        source_registry: raw_opts.source_registry,
        source_auth,
        retries: raw_opts.retries,
        cleanup: raw_opts.cleanup,
        fail_fast: raw_opts.flags.fail_fast,
        dry_run: raw_opts.flags.dry_run,
    }))
}

// help_text：生成详尽规范的英文 CLI 帮助说明。
pub fn help_text() -> String {
    format!(
        "\
docker-sync v{VERSION}
Universal multi-architecture OCI / Docker image synchronizer with first-class GitHub Actions dispatch.

USAGE:
  docker-sync [sync] [OPTIONS] [SOURCE_OR_MAPPING...]
  docker-sync plan   [OPTIONS] [SOURCE_OR_MAPPING...]
  docker-sync dispatch [OPTIONS] [SOURCE_OR_MAPPING...]

TARGET REGISTRY OPTIONS (Normalized & Shorthand-Ready):
  -r, --registry <DOMAIN|PRESET>   Target registry domain or shorthand preset:
                                     dockerhub | ghcr | quay | mcr | gcr | tcr
                                     acr:<region>          -> registry.<region>.aliyuncs.com
                                     swr:<region>          -> swr.<region>.myhuaweicloud.com
                                     ecr:<account>.<region>-> <account>.dkr.ecr.<region>.amazonaws.com
                                     gar:<location>        -> <location>-docker.pkg.dev
                                     or custom domain      -> harbor.example.com:8443
  -n, --namespace <NAMESPACE>      Target namespace / organization / Docker Hub username
      --repo <NAME>                Override target image name (default: reuse source image name)
  -t, --tag <TAG>                  Override target tag (default: reuse source image tag)
      --naming <MODE>              Repository path mapping: auto | flatten | leaf | preserve

AUTHENTICATION OPTIONS:
  -u, --username <USER>            Target registry username (env: REGISTRY_USERNAME)
  -p, --password <PASS>            Target registry password/token (env: REGISTRY_PASSWORD)
      --password-stdin             Read target registry password securely from stdin
      --source-registry <DOMAIN>   Optional private source registry domain for login
      --source-username <USER>     Optional private source registry username
      --source-password <PASS>     Optional private source registry password

SYNC & PLATFORM OPTIONS:
  -f, --file <PATH>                Path to image list file (default: images.txt when no CLI images given)
  -i, --image <RULE>               Add image or inline shorthand rule (repeatable, e.g. 'nginx:1.27 => :prod')
      --platforms <LIST>           auto (default: linux/amd64,linux/arm64), all, or comma list
      --strict-platforms           Fail if any requested platform is missing upstream
      --retries <N>                Retry count for transient pull/push errors (default: 3)
      --cleanup / --no-cleanup     Remove synced local images after push (default: enabled in CI)
      --fail-fast                  Abort batch immediately on first image failure
      --dry-run                    Validate and preview normalized Source -> Target mappings only

GITHUB ACTIONS DISPATCH OPTIONS (`docker-sync dispatch`):
      --profile <NAME>             Encrypted GitHub Secret prefix (default: DEFAULT -> REGISTRY_*)
  -R, --github-repo <OWNER/REPO>   Target GitHub repository (default: current git remote)
      --ref <BRANCH>               Git branch/ref for workflow run
      --workflow <FILE>            Workflow filename (default: sync.yml)
      --watch                      Watch workflow run in terminal after triggering

INLINE MAPPING SHORTHANDS:
  apache/kafka:4.4.0                       -> reuse global registry/namespace + name + tag
  apache/kafka:4.4.0 => kafka              -> custom image name, reuse source tag (4.4.0)
  apache/kafka:4.4.0 => :4.4.0-prod        -> reuse source image name, custom tag
  apache/kafka:4.4.0 => team/kafka:prod    -> custom namespace, name, and tag
  apache/kafka:4.4.0 => dockerhub/myuser/  -> trailing '/' reuses both source image name and tag
"
    )
}

#[derive(Debug, Default)]
struct ExecutionFlags {
    strict_platforms: bool,
    fail_fast: bool,
    dry_run: bool,
}

#[derive(Debug, Default)]
struct RawOptions {
    registry: Option<String>,
    namespace: Option<String>,
    repository: Option<String>,
    tag: Option<String>,
    naming: Option<String>,
    platforms: Option<String>,
    username: Option<String>,
    password: Option<String>,
    password_stdin: bool,
    source_registry: Option<String>,
    source_username: Option<String>,
    source_password: Option<String>,
    file: Option<String>,
    images: Vec<String>,
    retries: u32,
    cleanup: bool,
    flags: ExecutionFlags,
    secret_profile: Option<String>,
    github_repo: Option<String>,
    git_ref: Option<String>,
    workflow: Option<String>,
    watch: bool,
}

impl RawOptions {
    // from_env：读取通用 `REGISTRY_*` / `TARGET_*` / `SYNC_*` 环境变量，并 100% 向下兼容华为云 SWR 与阿里云 ACR 旧变量。
    fn from_env() -> Self {
        let registry = first_non_empty_env(&["REGISTRY_DOMAIN", "TARGET_REGISTRY"])
            .or_else(|| {
                first_non_empty_env(&["HUAWEI_REGION", "SWR_REGION"])
                    .map(|region| format!("swr:{region}"))
            })
            .or_else(|| {
                first_non_empty_env(&["ALIYUN_REGION"]).map(|region| format!("acr:{region}"))
            });

        let namespace = first_non_empty_env(&[
            "REGISTRY_NAMESPACE",
            "TARGET_NAMESPACE",
            "HUAWEI_ORGANIZATION",
            "SWR_ORGANIZATION",
            "HUAWEI_NAMESPACE",
            "SWR_NAMESPACE",
            "ALIYUN_NAMESPACE",
        ]);

        let repository = first_non_empty_env(&["REGISTRY_REPO", "TARGET_REPOSITORY"]);
        let tag = first_non_empty_env(&["REGISTRY_TAG", "TARGET_TAG"]);
        let naming = first_non_empty_env(&["SYNC_NAMING"]);
        let platforms = first_non_empty_env(&["SYNC_PLATFORMS"]);

        let username = first_non_empty_env(&[
            "REGISTRY_USERNAME",
            "TARGET_USERNAME",
            "HUAWEI_USERNAME",
            "SWR_USERNAME",
            "ALIYUN_USERNAME",
        ]);
        let password = first_non_empty_env(&[
            "REGISTRY_PASSWORD",
            "TARGET_PASSWORD",
            "HUAWEI_PASSWORD",
            "SWR_PASSWORD",
            "ALIYUN_PASSWORD",
        ]);

        let source_registry = first_non_empty_env(&["SOURCE_REGISTRY"]);
        let source_username = first_non_empty_env(&["SOURCE_USERNAME"]);
        let source_password = first_non_empty_env(&["SOURCE_PASSWORD"]);

        let file = first_non_empty_env(&["SYNC_FILE"]);
        let mut images = Vec::new();
        if let Some(raw_list) = first_non_empty_env(&["SYNC_IMAGES"]) {
            images.extend(split_multi_rules(&raw_list));
        }

        let retries = first_non_empty_env(&["SYNC_RETRIES"])
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(3);

        // 在 GitHub Actions / CI 环境默认开启本地镜像自动清理，防止多架构大镜像撑爆 Runner 磁盘
        let in_ci = first_non_empty_env(&["CI", "GITHUB_ACTIONS"]).is_some();
        let cleanup = first_non_empty_env(&["SYNC_CLEANUP"]).map_or(in_ci, |v| parse_bool_flag(&v));

        let strict_platforms =
            first_non_empty_env(&["SYNC_STRICT_PLATFORMS"]).is_some_and(|v| parse_bool_flag(&v));
        let fail_fast =
            first_non_empty_env(&["SYNC_FAIL_FAST"]).is_some_and(|v| parse_bool_flag(&v));
        let dry_run = first_non_empty_env(&["SYNC_DRY_RUN"]).is_some_and(|v| parse_bool_flag(&v));

        Self {
            registry,
            namespace,
            repository,
            tag,
            naming,
            platforms,
            username,
            password,
            password_stdin: false,
            source_registry,
            source_username,
            source_password,
            file,
            images,
            retries,
            cleanup,
            flags: ExecutionFlags {
                strict_platforms,
                fail_fast,
                dry_run,
            },
            secret_profile: first_non_empty_env(&["SYNC_SECRET_PROFILE"]),
            github_repo: first_non_empty_env(&["SYNC_GITHUB_REPO"]),
            git_ref: first_non_empty_env(&["SYNC_GIT_REF"]),
            workflow: first_non_empty_env(&["SYNC_WORKFLOW"]),
            watch: false,
        }
    }

    fn populate_stdin_password(&mut self) -> Result<(), SyncError> {
        if self.password_stdin {
            let mut buf = String::new();
            io::stdin().read_to_string(&mut buf).map_err(|err| {
                SyncError::Io(format!("failed reading password from stdin: {err}"))
            })?;
            let trimmed = buf.trim_end_matches(&['\r', '\n'][..]).to_string();
            if trimmed.is_empty() {
                return Err(SyncError::Config(
                    "`--password-stdin` was set, but stdin was empty".to_string(),
                ));
            }
            self.password = Some(trimmed);
        }
        Ok(())
    }

    fn apply_cli_tokens(&mut self, tokens: &[String]) -> Result<(), SyncError> {
        let mut idx = 0;
        while idx < tokens.len() {
            let token = tokens[idx].as_str();
            if token == "--" {
                for item in &tokens[idx + 1..] {
                    self.images.extend(split_multi_rules(item));
                }
                break;
            }

            // 支持 `--flag=value` 语法
            let (flag, inline_val) = match token.split_once('=') {
                Some((k, v)) if k.starts_with('-') => (k, Some(v.to_string())),
                _ => (token, None),
            };

            let mut next_val = |flag_name: &str| -> Result<String, SyncError> {
                if let Some(ref val) = inline_val {
                    return Ok(val.clone());
                }
                idx += 1;
                tokens.get(idx).cloned().ok_or_else(|| {
                    SyncError::Config(format!("missing value for option `{flag_name}`"))
                })
            };

            match flag {
                "-r" | "--registry" => self.registry = Some(next_val(flag)?),
                "-n" | "--namespace" | "--org" | "--organization" => {
                    self.namespace = Some(next_val(flag)?);
                }
                "--repo" | "--repository" | "--name" => self.repository = Some(next_val(flag)?),
                "-t" | "--tag" => self.tag = Some(next_val(flag)?),
                "--naming" | "--path-mode" => self.naming = Some(next_val(flag)?),
                "--platforms" | "--platform" => self.platforms = Some(next_val(flag)?),
                "--strict-platforms" => self.flags.strict_platforms = true,
                "-u" | "--username" => self.username = Some(next_val(flag)?),
                "-p" | "--password" => self.password = Some(next_val(flag)?),
                "--password-stdin" => self.password_stdin = true,
                "--source-registry" => self.source_registry = Some(next_val(flag)?),
                "--source-username" => self.source_username = Some(next_val(flag)?),
                "--source-password" => self.source_password = Some(next_val(flag)?),
                "-f" | "--file" => self.file = Some(next_val(flag)?),
                "-i" | "--image" => {
                    let val = next_val(flag)?;
                    self.images.extend(split_multi_rules(&val));
                }
                "--retries" => {
                    let raw = next_val(flag)?;
                    self.retries = raw.parse::<u32>().map_err(|_| {
                        SyncError::Config(format!("invalid `--retries` number `{raw}`"))
                    })?;
                }
                "--cleanup" => self.cleanup = true,
                "--no-cleanup" => self.cleanup = false,
                "--fail-fast" => self.flags.fail_fast = true,
                "--dry-run" => self.flags.dry_run = true,
                "--profile" | "--secret-profile" => self.secret_profile = Some(next_val(flag)?),
                "-R" | "--github-repo" => self.github_repo = Some(next_val(flag)?),
                "--ref" | "--branch" => self.git_ref = Some(next_val(flag)?),
                "--workflow" => self.workflow = Some(next_val(flag)?),
                "--watch" => self.watch = true,
                other if other.starts_with('-') => {
                    return Err(SyncError::Config(format!(
                        "unknown option `{other}` (run `docker-sync --help` for usage)"
                    )));
                }
                positional => {
                    self.images.extend(split_multi_rules(positional));
                }
            }

            idx += 1;
        }
        Ok(())
    }
}

fn first_non_empty_env(keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Ok(val) = env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn parse_bool_flag(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

// split_multi_rules：支持在环境变量或 GitHub Actions 单行/多行文本框中用换行、分号或逗号传入多条镜像规则。
pub fn split_multi_rules(raw: &str) -> Vec<String> {
    let mut rules = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        for chunk in trimmed.split([';', ',']) {
            let item = chunk.trim();
            if !item.is_empty() && !item.starts_with('#') {
                rules.push(item.to_string());
            }
        }
    }
    rules
}

fn collect_raw_rules(
    cli_images: &[String],
    explicit_file: Option<&str>,
    is_dispatch: bool,
) -> Result<Vec<String>, SyncError> {
    let mut rules = cli_images.to_vec();

    if let Some(path) = explicit_file {
        rules.extend(read_rules_from_file(Path::new(path))?);
    } else if rules.is_empty() {
        let default_path = Path::new(DEFAULT_IMAGES_FILE);
        if default_path.exists() {
            rules.extend(read_rules_from_file(default_path)?);
        } else if !is_dispatch {
            return Err(SyncError::Io(format!(
                "`{DEFAULT_IMAGES_FILE}` not found and no images provided via CLI or `SYNC_IMAGES`"
            )));
        }
    }

    Ok(rules)
}

fn read_rules_from_file(path: &Path) -> Result<Vec<String>, SyncError> {
    let file = File::open(path)
        .map_err(|err| SyncError::Io(format!("failed to open `{}`: {err}", path.display())))?;
    let reader = BufReader::new(file);
    let mut rules = Vec::new();

    for line_res in reader.lines() {
        let line = line_res
            .map_err(|err| SyncError::Io(format!("failed reading `{}`: {err}", path.display())))?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        rules.push(trimmed.to_string());
    }

    Ok(rules)
}

fn build_credentials(
    username: Option<&str>,
    password: Option<&str>,
    label: &str,
) -> Result<Option<Credentials>, SyncError> {
    match (
        username.map(str::trim).filter(|s| !s.is_empty()),
        password.filter(|s| !s.is_empty()),
    ) {
        (None, None) => Ok(None),
        (Some(u), Some(p)) => Ok(Some(Credentials {
            username: u.to_string(),
            password: p.to_string(),
        })),
        (Some(_), None) => Err(SyncError::Config(format!(
            "{label} username was provided without a password"
        ))),
        (None, Some(_)) => Err(SyncError::Config(format!(
            "{label} password was provided without a username"
        ))),
    }
}

fn normalize_secret_profile(raw: &str) -> Result<String, SyncError> {
    let upper = raw.trim().to_ascii_uppercase();
    if upper.is_empty() {
        return Ok("DEFAULT".to_string());
    }
    if !upper
        .chars()
        .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
        || upper.starts_with(|ch: char| ch.is_ascii_digit())
    {
        return Err(SyncError::Validation(format!(
            "invalid secret profile `{raw}` (only `[A-Z0-9_]` allowed)"
        )));
    }
    Ok(upper)
}

#[cfg(test)]
mod tests {
    use super::{AppCommand, parse_cli_and_env, split_multi_rules};

    #[test]
    fn splits_multiline_and_comma_delimited_image_inputs() {
        let parsed =
            split_multi_rules("nginx:1.27, redis:7-alpine\n# comment\napache/kafka:4.4.0 => kafka");
        assert_eq!(
            parsed,
            vec![
                "nginx:1.27",
                "redis:7-alpine",
                "apache/kafka:4.4.0 => kafka"
            ]
        );
    }

    #[test]
    fn parses_cli_flags_for_sync_and_dispatch() {
        let cmd = parse_cli_and_env([
            "docker-sync",
            "--registry",
            "dockerhub",
            "--namespace",
            "coinwive",
            "--naming",
            "leaf",
            "--dry-run",
            "ghcr.io/oryd/hydra:v2.3.0",
        ])
        .unwrap();

        match cmd {
            AppCommand::Sync(cfg) => {
                assert!(cfg.dry_run);
                assert_eq!(cfg.specs.len(), 1);
                assert_eq!(
                    cfg.specs[0].target.full_reference(),
                    "docker.io/coinwive/hydra:v2.3.0"
                );
            }
            other => panic!("expected Sync, got {other:?}"),
        }

        let dispatch = parse_cli_and_env([
            "docker-sync",
            "dispatch",
            "-r",
            "swr:cn-east-3",
            "-n",
            "myorg",
            "-u",
            "cn-east-3@ak",
            "-p",
            "secret123",
            "clickhouse:26.9",
        ])
        .unwrap();

        match dispatch {
            AppCommand::Dispatch(dcfg) => {
                assert_eq!(dcfg.secret_profile, "DEFAULT");
                assert_eq!(
                    dcfg.preview_specs[0].target.full_reference(),
                    "swr.cn-east-3.myhuaweicloud.com/myorg/clickhouse:26.9"
                );
            }
            other => panic!("expected Dispatch, got {other:?}"),
        }
    }

    #[test]
    fn rejects_global_repo_override_with_multiple_images() {
        let err = parse_cli_and_env([
            "docker-sync",
            "-r",
            "ghcr",
            "-n",
            "coinwive",
            "--repo",
            "same-name",
            "nginx:1.27",
            "redis:7",
        ])
        .unwrap_err();
        assert!(err.to_string().contains("global `--repo`"));
    }
}
