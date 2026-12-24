use crate::error::SyncError;

// NamingStrategy：定义源镜像多级路径映射到目标仓库镜像名时的转换策略（单一职责）。
// 依赖：无外部依赖；不负责网络请求或命令执行。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NamingStrategy {
    // 根据目标仓库特性自动选择（单层受限仓库使用 Flatten，其他使用 Flatten 防止多源同名冲突）
    #[default]
    Auto,
    // 将多级路径用 `-` 展平为单层名称，如 `apache/kafka` -> `apache-kafka`
    Flatten,
    // 仅保留最末级镜像短名，如 `ghcr.io/oryd/hydra` -> `hydra`
    Leaf,
    // 保留原始多级仓库路径，如 `team/sub/app` -> `team/sub/app`（适用于 Harbor / GHCR 等）
    Preserve,
}

impl NamingStrategy {
    // parse：从配置字符串解析路径转换策略（单一职责）。
    pub fn parse(raw: &str) -> Result<Self, SyncError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Ok(Self::Auto),
            "flatten" | "flat" => Ok(Self::Flatten),
            "leaf" | "short" | "basename" => Ok(Self::Leaf),
            "preserve" | "keep" | "nested" => Ok(Self::Preserve),
            other => Err(SyncError::Config(format!(
                "invalid naming strategy `{other}` (expected: auto, flatten, leaf, preserve)"
            ))),
        }
    }

    // as_str：返回规范化策略名称字符串，用于 CLI / GitHub Actions 参数传递。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Flatten => "flatten",
            Self::Leaf => "leaf",
            Self::Preserve => "preserve",
        }
    }

    // resolve_for_registry：结合目标仓库域名对 Auto 策略做落地决策。
    // 注意：对于 Docker Hub、阿里云 ACR、华为云 SWR、Quay 等仅允许 `<namespace>/<single_repo>` 的仓库，
    // 若用户显式选了 Preserve 但源路径含多级 `/`，校验阶段也会自动给出清晰错误提示。
    pub fn resolve_for_registry(self, _registry: &str) -> Self {
        match self {
            Self::Auto => Self::Flatten,
            explicit => explicit,
        }
    }
}

// SourceImage：表示解析并校验后的源镜像引用（单一职责）。
// 依赖：SyncError；不负责目标镜像拼接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceImage {
    // 原始（去除首尾空白）引用，供 `docker pull` 直接使用
    pub raw: String,
    // 可选源仓库域名（如 `ghcr.io`、`docker.io`、`localhost:5000`）
    pub registry: Option<String>,
    // 去除域名后的仓库路径（对 `docker.io/library/nginx` 规范化为 `nginx` 以保持与 `nginx` 一致）
    pub repository_path: String,
    // 显式 tag（若源镜像未写 `:tag` 则为 None）
    pub tag: Option<String>,
    // 可选内容寻址摘要（如 `sha256:abcdef...`）
    pub digest: Option<String>,
}

impl SourceImage {
    // parse：按 OCI / Docker Distribution 引用规则解析并校验源镜像（单一职责）。
    pub fn parse(input: &str) -> Result<Self, SyncError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(SyncError::Validation(
                "source image reference cannot be empty".to_string(),
            ));
        }
        if trimmed.chars().any(char::is_whitespace) {
            return Err(SyncError::Validation(format!(
                "source image `{trimmed}` must not contain whitespace"
            )));
        }

        // 先分离 `@digest`
        let (before_digest, digest) = match trimmed.split_once('@') {
            Some((left, right)) => {
                validate_digest(right)?;
                (left, Some(right.to_string()))
            }
            None => (trimmed, None),
        };

        if before_digest.is_empty() {
            return Err(SyncError::Validation(format!(
                "source image `{trimmed}` is missing repository name"
            )));
        }

        // 分离 `:tag`（必须位于最后一个 `/` 之后，避免误切 `localhost:5000/repo` 的端口）
        let last_slash = before_digest.rfind('/');
        let last_colon = before_digest.rfind(':');
        let (name_with_optional_registry, tag) = match last_colon {
            Some(colon) if last_slash.is_none_or(|slash| colon > slash) => {
                let repo_part = &before_digest[..colon];
                let tag_part = &before_digest[colon + 1..];
                validate_tag(tag_part)?;
                (repo_part, Some(tag_part.to_string()))
            }
            _ => (before_digest, None),
        };

        // 只有在至少存在一个 `/` 时，首段才可能是 registry 主机名（修复单段含点名称变空串的缺陷）
        let (registry, raw_repo_path) = match name_with_optional_registry.split_once('/') {
            Some((first, rest)) if looks_like_registry_domain(first) => {
                let normalized_domain = normalize_registry_domain(first)?;
                (Some(normalized_domain), rest)
            }
            _ => (None, name_with_optional_registry),
        };

        validate_repository_path(raw_repo_path, "source repository")?;

        // 对 Docker Hub 官方镜像 `docker.io/library/nginx` 统一提取 `nginx`，与简写 `nginx` 保持一致
        let repository_path = if registry.as_deref() == Some("docker.io") {
            raw_repo_path
                .strip_prefix("library/")
                .unwrap_or(raw_repo_path)
                .to_string()
        } else {
            raw_repo_path.to_string()
        };

        Ok(Self {
            raw: trimmed.to_string(),
            registry,
            repository_path,
            tag,
            digest,
        })
    }

    // effective_tag：计算目标镜像在省略 tag 时应复用的规范化 tag（单一职责）。
    // 若源镜像显式带 `:tag` 则直接复用；若无 `:tag` 但锁定了 `@sha256:...`，派生确定性 tag 防止误覆盖 `:latest`；否则默认 `latest`。
    pub fn effective_tag(&self) -> String {
        if let Some(tag) = &self.tag {
            return tag.clone();
        }
        if let Some(digest) = &self.digest {
            let hex = digest.split_once(':').map_or(digest.as_str(), |(_, h)| h);
            let short = &hex[..hex.len().min(12)];
            return format!("sha256-{short}");
        }
        "latest".to_string()
    }

    // leaf_name：返回源镜像最末级镜像短名（例如 `apache/kafka` -> `kafka`）。
    pub fn leaf_name(&self) -> &str {
        self.repository_path
            .rsplit_once('/')
            .map_or(self.repository_path.as_str(), |(_, leaf)| leaf)
    }

    // derived_repository_name：按指定的路径转换策略生成默认的小写目标镜像名。
    pub fn derived_repository_name(
        &self,
        strategy: NamingStrategy,
        target_registry: &str,
    ) -> String {
        let resolved = strategy.resolve_for_registry(target_registry);
        let mapped = match resolved {
            NamingStrategy::Auto | NamingStrategy::Flatten => {
                self.repository_path.replace('/', "-")
            }
            NamingStrategy::Leaf => self.leaf_name().to_string(),
            NamingStrategy::Preserve => self.repository_path.clone(),
        };
        mapped.to_ascii_lowercase()
    }
}

// TargetDefaults：承载全局目标仓库配置（域名、可选命名空间、可选全局镜像名/Tag 覆盖、命名策略）（单一职责）。
// 依赖：NamingStrategy 与 SyncError；不负责执行同步。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetDefaults {
    pub registry: Option<String>,
    pub namespace: Option<String>,
    pub repository: Option<String>,
    pub tag: Option<String>,
    pub naming: NamingStrategy,
}

impl Default for TargetDefaults {
    fn default() -> Self {
        Self {
            registry: None,
            namespace: None,
            repository: None,
            tag: None,
            naming: NamingStrategy::Auto,
        }
    }
}

// TargetImage：表示完全规范化并校验通过的目标镜像四元组（域名、命名空间、镜像名、Tag）（单一职责）。
// 依赖：SyncError；不负责外部进程调用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetImage {
    pub registry: String,
    pub namespace: Option<String>,
    pub repository: String,
    pub tag: String,
}

impl TargetImage {
    // full_reference：生成传给 `docker tag / push / manifest` 的完整规范镜像地址。
    pub fn full_reference(&self) -> String {
        match &self.namespace {
            Some(ns) if !ns.is_empty() => {
                format!("{}/{}/{}:{}", self.registry, ns, self.repository, self.tag)
            }
            _ => format!("{}/{}:{}", self.registry, self.repository, self.tag),
        }
    }

    // login_server：返回传给 `docker login` 的目标服务器地址（Docker Hub 使用 `docker.io`）。
    pub fn login_server(&self) -> &str {
        self.registry.as_str()
    }

    // architecture_reference：生成特定平台架构临时子镜像 tag（如 `<target>-amd64`）。
    pub fn architecture_reference(&self, arch_suffix: &str) -> String {
        format!("{}-{arch_suffix}", self.full_reference())
    }
}

// SyncSpec：表示一条完整的「源镜像 -> 目标镜像」同步计划项（单一职责）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncSpec {
    pub source: SourceImage,
    pub target: TargetImage,
}

// normalize_registry_domain：将用户输入的域名或简写预设（如 `dockerhub`, `ghcr`, `acr:cn-shanghai`, `swr:cn-east-3`）
// 转换为规范化小写 Registry 域名并校验合法性（单一职责，OCP 易于扩展新云厂商预设）。
pub fn normalize_registry_domain(raw: &str) -> Result<String, SyncError> {
    let mut cleaned = raw.trim();
    if cleaned.is_empty() {
        return Err(SyncError::Validation(
            "target registry domain cannot be empty".to_string(),
        ));
    }

    // 温和剥离用户可能误填的协议前缀和尾部斜杠
    if let Some(rest) = cleaned.strip_prefix("https://") {
        cleaned = rest;
    } else if let Some(rest) = cleaned.strip_prefix("http://") {
        cleaned = rest;
    }
    cleaned = cleaned.trim_end_matches('/');

    let lowered = cleaned.to_ascii_lowercase();

    // 解析内置仓库简写预设（Shorthands）
    let expanded = match lowered.as_str() {
        "dockerhub"
        | "hub"
        | "docker"
        | "docker.io"
        | "index.docker.io"
        | "registry-1.docker.io" => "docker.io".to_string(),
        "ghcr" | "ghcr.io" => "ghcr.io".to_string(),
        "quay" | "quay.io" => "quay.io".to_string(),
        "mcr" | "mcr.microsoft.com" => "mcr.microsoft.com".to_string(),
        "gcr" | "gcr.io" => "gcr.io".to_string(),
        "tcr" | "ccr" => "ccr.ccs.tencentyun.com".to_string(),
        _ => {
            if let Some(region) = lowered
                .strip_prefix("acr:")
                .or_else(|| lowered.strip_prefix("aliyun:"))
            {
                validate_cloud_token(region, "Aliyun ACR region")?;
                format!("registry.{region}.aliyuncs.com")
            } else if let Some(region) = lowered
                .strip_prefix("swr:")
                .or_else(|| lowered.strip_prefix("huawei:"))
            {
                validate_cloud_token(region, "Huawei Cloud SWR region")?;
                format!("swr.{region}.myhuaweicloud.com")
            } else if let Some(region) = lowered
                .strip_prefix("gar:")
                .or_else(|| lowered.strip_prefix("pkgdev:"))
            {
                validate_cloud_token(region, "Google Artifact Registry location")?;
                format!("{region}-docker.pkg.dev")
            } else if let Some(spec) = lowered.strip_prefix("ecr:") {
                let (account, region) = spec.split_once('.').ok_or_else(|| {
                    SyncError::Validation(format!(
                        "invalid ECR shorthand `{raw}` (expected `ecr:<account_id>.<region>`)"
                    ))
                })?;
                validate_cloud_token(account, "AWS account ID")?;
                validate_cloud_token(region, "AWS region")?;
                format!("{account}.dkr.ecr.{region}.amazonaws.com")
            } else {
                lowered
            }
        }
    };

    validate_registry_host_port(&expanded)?;
    Ok(expanded)
}

// resolve_sync_line：解析单行规则（支持纯源镜像、`source => shorthand`、`source -> shorthand` 或 `source full_target`）
// 并与全局 TargetDefaults 合并，产出强校验的 SyncSpec（单一职责）。
pub fn resolve_sync_line(line: &str, defaults: &TargetDefaults) -> Result<SyncSpec, SyncError> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Err(SyncError::Validation("empty sync rule line".to_string()));
    }

    // 支持行尾 `#` 注释（前提是 `#` 前有空白字符）
    let without_inline_comment = strip_inline_comment(trimmed);

    let (source_raw, inline_target_opt) = split_rule_expression(without_inline_comment)?;
    let source = SourceImage::parse(source_raw)?;

    let target = build_target_image(&source, inline_target_opt, defaults)?;
    Ok(SyncSpec { source, target })
}

// build_target_image：将源镜像信息、行内简写目标与全局默认目标配置合成为规范化 TargetImage（单一职责）。
pub fn build_target_image(
    source: &SourceImage,
    inline_target: Option<&str>,
    defaults: &TargetDefaults,
) -> Result<TargetImage, SyncError> {
    let mut registry_opt = defaults
        .registry
        .as_deref()
        .map(normalize_registry_domain)
        .transpose()?;
    let mut namespace_opt = defaults
        .namespace
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(normalize_namespace)
        .transpose()?;
    let mut repo_opt = defaults
        .repository
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(normalize_repository_name)
        .transpose()?;
    let mut tag_opt = defaults
        .tag
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| {
            let t = s.trim();
            validate_tag(t)?;
            Ok::<String, SyncError>(t.to_string())
        })
        .transpose()?;

    if let Some(raw_override) = inline_target {
        apply_inline_target_shorthand(
            raw_override,
            &mut registry_opt,
            &mut namespace_opt,
            &mut repo_opt,
            &mut tag_opt,
        )?;
    }

    let registry = registry_opt.ok_or_else(|| {
        SyncError::Config(
            "target registry is not specified (use `--registry <domain|preset>`, `REGISTRY_DOMAIN`, or full target mapping)"
                .to_string(),
        )
    })?;

    let repository = match repo_opt {
        Some(explicit_repo) => explicit_repo,
        None => source.derived_repository_name(defaults.naming, &registry),
    };
    validate_repository_path(&repository, "target repository")?;

    // 对仅支持单层仓库名的平台（Docker Hub / 阿里云 ACR / 华为云 SWR / Quay），校验命名空间与仓库名层级约束
    validate_registry_hierarchy_constraints(&registry, namespace_opt.as_deref(), &repository)?;

    let tag = match tag_opt {
        Some(explicit_tag) => explicit_tag,
        None => source.effective_tag(),
    };
    validate_tag(&tag)?;

    Ok(TargetImage {
        registry,
        namespace: namespace_opt,
        repository,
        tag,
    })
}

// apply_inline_target_shorthand：解析丰富的目标简写语法（单一职责）：
// - `:prod`                        -> 仅改 tag，复用全局 registry/namespace 与源镜像名
// - `my-app`                       -> 仅改镜像名，复用全局 registry/namespace 与源 tag
// - `my-app:prod`                  -> 改镜像名与 tag，复用全局 registry/namespace
// - `team/my-app[:prod]`           -> 改 namespace 与镜像名（可选 tag），复用全局 registry
// - `ghcr.io/org/` 或 `dockerhub/u/` -> 以 `/` 结尾，指定 registry/namespace 并自动复用源镜像名与源 tag
// - `ghcr.io/org/my-app[:prod]`    -> 完整指定 registry/namespace/镜像名（若省略 `:tag` 仍自动复用源 tag）
fn apply_inline_target_shorthand(
    raw: &str,
    registry_opt: &mut Option<String>,
    namespace_opt: &mut Option<String>,
    repo_opt: &mut Option<String>,
    tag_opt: &mut Option<String>,
) -> Result<(), SyncError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(SyncError::Validation(
            "target shorthand after `=>` cannot be empty".to_string(),
        ));
    }

    // 形态 1：`:custom-tag` 仅覆盖 tag
    if let Some(only_tag) = trimmed.strip_prefix(':') {
        validate_tag(only_tag)?;
        *tag_opt = Some(only_tag.to_string());
        return Ok(());
    }

    // 检查是否以 `/` 结尾（表示仅指定前缀，镜像名复用源镜像）
    let reuse_source_repo = trimmed.ends_with('/');
    let core = trimmed.trim_end_matches('/');

    // 分离末尾 `:tag`（注意避开首段 `host:port` 或预设 `swr:cn-east-3` 中的冒号）
    let first_slash = core.find('/');
    let last_slash = core.rfind('/');
    let last_colon = core.rfind(':');

    let has_trailing_tag = match last_colon {
        None => false,
        Some(colon) => match last_slash {
            // 冒号在最后一个 `/` 之后 -> 一定是 `:tag`
            Some(slash) if colon > slash => !reuse_source_repo,
            // 没有任何 `/`，但也不是仓库预设（如 `swr:cn-east-3` 单独写且以 `/` 结尾会走下面分支）
            None => !reuse_source_repo && !is_registry_shorthand_token(core),
            _ => false,
        },
    };

    let path_part = if has_trailing_tag {
        let colon = last_colon.expect("checked Some above");
        let tag_str = &core[colon + 1..];
        validate_tag(tag_str)?;
        *tag_opt = Some(tag_str.to_string());
        &core[..colon]
    } else {
        core
    };

    if reuse_source_repo {
        // 形如 `dockerhub/myuser/` 或 `swr:cn-east-3/myorg/` 或 `my-namespace/`
        match first_slash {
            Some(slash) => {
                let first = &path_part[..slash];
                let rest = &path_part[slash + 1..];
                if looks_like_registry_or_preset(first) {
                    *registry_opt = Some(normalize_registry_domain(first)?);
                    *namespace_opt = if rest.is_empty() {
                        None
                    } else {
                        Some(normalize_namespace(rest)?)
                    };
                } else {
                    *namespace_opt = Some(normalize_namespace(path_part)?);
                }
            }
            None => {
                if looks_like_registry_or_preset(path_part) {
                    *registry_opt = Some(normalize_registry_domain(path_part)?);
                } else {
                    *namespace_opt = Some(normalize_namespace(path_part)?);
                }
            }
        }
        *repo_opt = None;
        return Ok(());
    }

    // 非 `/` 结尾：包含目标镜像名
    let segments: Vec<&str> = path_part.split('/').collect();
    match segments.as_slice() {
        [single_repo] => {
            *repo_opt = Some(normalize_repository_name(single_repo)?);
        }
        [first, second] => {
            if looks_like_registry_or_preset(first) {
                // 如 `localhost:5000/my-app`（无命名空间）
                *registry_opt = Some(normalize_registry_domain(first)?);
                *namespace_opt = None;
                *repo_opt = Some(normalize_repository_name(second)?);
            } else {
                // 如 `my-namespace/my-app`
                *namespace_opt = Some(normalize_namespace(first)?);
                *repo_opt = Some(normalize_repository_name(second)?);
            }
        }
        [first, middle @ .., last] if !middle.is_empty() => {
            if looks_like_registry_or_preset(first) {
                *registry_opt = Some(normalize_registry_domain(first)?);
                *namespace_opt = Some(normalize_namespace(&middle.join("/"))?);
                *repo_opt = Some(normalize_repository_name(last)?);
            } else {
                *namespace_opt = Some(normalize_namespace(
                    &std::iter::once(*first)
                        .chain(middle.iter().copied())
                        .collect::<Vec<_>>()
                        .join("/"),
                )?);
                *repo_opt = Some(normalize_repository_name(last)?);
            }
        }
        _ => {
            return Err(SyncError::Validation(format!(
                "invalid target shorthand `{raw}`"
            )));
        }
    }

    Ok(())
}

// normalize_namespace：规范化并校验命名空间 / 组织名称（自动转小写并检查每段符合 OCI 命名规范）。
pub fn normalize_namespace(raw: &str) -> Result<String, SyncError> {
    let cleaned = raw.trim().trim_matches('/').to_ascii_lowercase();
    if cleaned.is_empty() {
        return Err(SyncError::Validation(
            "target namespace cannot be empty".to_string(),
        ));
    }
    validate_repository_path(&cleaned, "target namespace")?;
    Ok(cleaned)
}

// normalize_repository_name：规范化并校验目标镜像仓库名（自动转小写并校验字符合法性）。
pub fn normalize_repository_name(raw: &str) -> Result<String, SyncError> {
    let cleaned = raw.trim().trim_matches('/').to_ascii_lowercase();
    if cleaned.is_empty() {
        return Err(SyncError::Validation(
            "target repository name cannot be empty".to_string(),
        ));
    }
    validate_repository_path(&cleaned, "target repository")?;
    Ok(cleaned)
}

fn strip_inline_comment(line: &str) -> &str {
    // 仅当 `#` 前紧邻空白字符时视作行内注释
    let bytes = line.as_bytes();
    for (idx, &ch) in bytes.iter().enumerate() {
        if ch == b'#' && idx > 0 && bytes[idx - 1].is_ascii_whitespace() {
            return line[..idx].trim();
        }
    }
    line
}

fn split_rule_expression(expr: &str) -> Result<(&str, Option<&str>), SyncError> {
    if let Some((src, dst)) = expr.split_once("=>").or_else(|| expr.split_once("->")) {
        let src = src.trim();
        let dst = dst.trim();
        if src.is_empty() || dst.is_empty() {
            return Err(SyncError::Validation(format!(
                "invalid mapping expression `{expr}` (expected `<source> => <target>`)"
            )));
        }
        return Ok((src, Some(dst)));
    }

    // 兼容历史双列空格分隔写法：`<source> <target>`
    let parts: Vec<&str> = expr.split_whitespace().collect();
    match parts.as_slice() {
        [only_source] => Ok((*only_source, None)),
        [src, dst] => Ok((*src, Some(*dst))),
        _ => Err(SyncError::Validation(format!(
            "invalid sync line `{expr}` (expected `<source>` or `<source> => <target>`)"
        ))),
    }
}

fn looks_like_registry_domain(segment: &str) -> bool {
    segment == "localhost" || segment.contains('.') || segment.contains(':')
}

fn is_registry_shorthand_token(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "dockerhub" | "hub" | "docker" | "ghcr" | "quay" | "mcr" | "gcr" | "tcr" | "ccr"
    ) || lower.starts_with("acr:")
        || lower.starts_with("aliyun:")
        || lower.starts_with("swr:")
        || lower.starts_with("huawei:")
        || lower.starts_with("ecr:")
        || lower.starts_with("gar:")
        || lower.starts_with("pkgdev:")
}

fn looks_like_registry_or_preset(segment: &str) -> bool {
    looks_like_registry_domain(segment) || is_registry_shorthand_token(segment)
}

fn validate_cloud_token(token: &str, label: &str) -> Result<(), SyncError> {
    if token.is_empty()
        || !token
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        || token.starts_with('-')
        || token.ends_with('-')
    {
        return Err(SyncError::Validation(format!("invalid {label} `{token}`")));
    }
    Ok(())
}

fn validate_registry_host_port(domain: &str) -> Result<(), SyncError> {
    if domain.is_empty() || domain.contains('/') || domain.chars().any(char::is_whitespace) {
        return Err(SyncError::Validation(format!(
            "invalid registry domain `{domain}`"
        )));
    }

    let (host, port_opt) = match domain.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (domain, None),
    };

    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || !host
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-')
    {
        return Err(SyncError::Validation(format!(
            "invalid registry host `{host}` in `{domain}`"
        )));
    }

    if let Some(port_str) = port_opt {
        let port: u16 = port_str.parse().map_err(|_| {
            SyncError::Validation(format!("invalid registry port `{port_str}` in `{domain}`"))
        })?;
        if port == 0 {
            return Err(SyncError::Validation(format!(
                "registry port cannot be 0 in `{domain}`"
            )));
        }
    }

    Ok(())
}

fn validate_repository_path(path: &str, label: &str) -> Result<(), SyncError> {
    if path.is_empty() || path.starts_with('/') || path.ends_with('/') || path.contains("//") {
        return Err(SyncError::Validation(format!(
            "invalid {label} `{path}`: empty or malformed slash separators"
        )));
    }

    for segment in path.split('/') {
        let first = segment.chars().next().unwrap_or('_');
        let last = segment.chars().next_back().unwrap_or('_');
        if !first.is_ascii_alphanumeric() || !last.is_ascii_alphanumeric() {
            return Err(SyncError::Validation(format!(
                "invalid {label} segment `{segment}` in `{path}` (must start and end with alphanumeric)"
            )));
        }
        if !segment
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        {
            return Err(SyncError::Validation(format!(
                "invalid character in {label} segment `{segment}`"
            )));
        }
    }

    Ok(())
}

fn validate_registry_hierarchy_constraints(
    registry: &str,
    namespace: Option<&str>,
    repository: &str,
) -> Result<(), SyncError> {
    let requires_two_level = registry == "docker.io"
        || registry.ends_with(".aliyuncs.com")
        || registry.ends_with(".myhuaweicloud.com")
        || registry == "quay.io";

    if requires_two_level {
        let ns = namespace.unwrap_or("");
        if ns.is_empty() {
            return Err(SyncError::Validation(format!(
                "registry `{registry}` requires a namespace / organization (e.g. `--namespace <user_or_org>`)"
            )));
        }
        if ns.contains('/') {
            return Err(SyncError::Validation(format!(
                "registry `{registry}` only supports a single-level namespace, got `{ns}`"
            )));
        }
        if repository.contains('/') {
            return Err(SyncError::Validation(format!(
                "registry `{registry}` only supports a single-level repository name under `{ns}`, got `{repository}` (use `--naming flatten` or `--naming leaf`)"
            )));
        }
    }

    Ok(())
}

pub fn validate_tag(tag: &str) -> Result<(), SyncError> {
    if tag.is_empty() || tag.len() > 128 {
        return Err(SyncError::Validation(format!(
            "invalid image tag `{tag}` (must be 1..=128 characters)"
        )));
    }
    let mut chars = tag.chars();
    let first = chars.next().expect("non-empty checked");
    if !(first.is_ascii_alphanumeric() || first == '_') {
        return Err(SyncError::Validation(format!(
            "invalid image tag `{tag}` (must start with alphanumeric or `_`)"
        )));
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-')) {
        return Err(SyncError::Validation(format!(
            "invalid image tag `{tag}` (only `[A-Za-z0-9_.-]` allowed)"
        )));
    }
    Ok(())
}

fn validate_digest(digest: &str) -> Result<(), SyncError> {
    let (algo, hex) = digest.split_once(':').ok_or_else(|| {
        SyncError::Validation(format!(
            "invalid image digest `{digest}` (expected `sha256:<hex>`)"
        ))
    })?;
    if !matches!(algo, "sha256" | "sha512")
        || hex.len() < 32
        || !hex.chars().all(|ch| ch.is_ascii_hexdigit())
    {
        return Err(SyncError::Validation(format!(
            "invalid image digest `{digest}`"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        NamingStrategy, SourceImage, TargetDefaults, normalize_registry_domain, resolve_sync_line,
    };

    #[test]
    fn expands_registry_shorthands_and_validates_domains() {
        assert_eq!(normalize_registry_domain("dockerhub").unwrap(), "docker.io");
        assert_eq!(normalize_registry_domain("GHCR").unwrap(), "ghcr.io");
        assert_eq!(
            normalize_registry_domain("acr:cn-shanghai").unwrap(),
            "registry.cn-shanghai.aliyuncs.com"
        );
        assert_eq!(
            normalize_registry_domain("swr:cn-east-3").unwrap(),
            "swr.cn-east-3.myhuaweicloud.com"
        );
        assert_eq!(
            normalize_registry_domain("ecr:123456789012.us-east-1").unwrap(),
            "123456789012.dkr.ecr.us-east-1.amazonaws.com"
        );
        assert_eq!(
            normalize_registry_domain("https://Harbor.Example.com:8443/").unwrap(),
            "harbor.example.com:8443"
        );
        assert!(normalize_registry_domain("bad domain/with/slash").is_err());
    }

    #[test]
    fn parses_source_images_including_single_segment_ports_and_digests() {
        let simple = SourceImage::parse("nginx").unwrap();
        assert_eq!(simple.registry, None);
        assert_eq!(simple.repository_path, "nginx");
        assert_eq!(simple.effective_tag(), "latest");

        let official = SourceImage::parse("docker.io/library/nginx:1.27-alpine").unwrap();
        assert_eq!(official.registry.as_deref(), Some("docker.io"));
        assert_eq!(official.repository_path, "nginx");
        assert_eq!(official.effective_tag(), "1.27-alpine");

        // 修复旧版缺陷：单段含点名称不能被当成 registry 剥空
        let dotted_repo = SourceImage::parse("my.app:1.0").unwrap();
        assert_eq!(dotted_repo.registry, None);
        assert_eq!(dotted_repo.repository_path, "my.app");
        assert_eq!(dotted_repo.effective_tag(), "1.0");

        let local_port = SourceImage::parse("localhost:5000/team/service").unwrap();
        assert_eq!(local_port.registry.as_deref(), Some("localhost:5000"));
        assert_eq!(local_port.repository_path, "team/service");
        assert_eq!(local_port.effective_tag(), "latest");

        // 仅含 digest 无 tag 时不能静默变成 latest
        let digest_only = SourceImage::parse(
            "ghcr.io/org/app@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        )
        .unwrap();
        assert_eq!(digest_only.effective_tag(), "sha256-0123456789ab");
    }

    #[test]
    fn resolves_shorthand_mappings_reusing_source_name_and_tag() {
        let defaults = TargetDefaults {
            registry: Some("swr:cn-east-3".to_string()),
            namespace: Some("coinwive".to_string()),
            repository: None,
            tag: None,
            naming: NamingStrategy::Auto,
        };

        // 1. 完全复用全局仓库/命名空间及源镜像名+tag
        let spec1 = resolve_sync_line("apache/kafka:4.4.0", &defaults).unwrap();
        assert_eq!(
            spec1.target.full_reference(),
            "swr.cn-east-3.myhuaweicloud.com/coinwive/apache-kafka:4.4.0"
        );

        // 2. 仅覆盖镜像名，自动复用源 tag
        let spec2 = resolve_sync_line("apache/kafka:4.4.0 => kafka", &defaults).unwrap();
        assert_eq!(
            spec2.target.full_reference(),
            "swr.cn-east-3.myhuaweicloud.com/coinwive/kafka:4.4.0"
        );

        // 3. 仅覆盖 tag，自动复用源镜像名
        let spec3 = resolve_sync_line("apache/kafka:4.4.0 => :4.4.0-prod", &defaults).unwrap();
        assert_eq!(
            spec3.target.full_reference(),
            "swr.cn-east-3.myhuaweicloud.com/coinwive/apache-kafka:4.4.0-prod"
        );

        // 4. 行内切换到 Docker Hub 并以 `/` 结尾复用镜像名和 tag
        let leaf_defaults = TargetDefaults {
            naming: NamingStrategy::Leaf,
            ..defaults.clone()
        };
        let spec4 = resolve_sync_line(
            "ghcr.io/oryd/hydra:v2.3.0 => dockerhub/myuser/",
            &leaf_defaults,
        )
        .unwrap();
        assert_eq!(
            spec4.target.full_reference(),
            "docker.io/myuser/hydra:v2.3.0"
        );

        // 5. 行内切换到私有 Harbor 多级路径且省略 tag（自动复用 v2.3.0）
        let spec5 = resolve_sync_line(
            "ghcr.io/oryd/hydra:v2.3.0 => harbor.example.com/infra/auth/hydra",
            &defaults,
        )
        .unwrap();
        assert_eq!(
            spec5.target.full_reference(),
            "harbor.example.com/infra/auth/hydra:v2.3.0"
        );
    }

    #[test]
    fn enforces_single_level_constraint_on_dockerhub_and_cloud_registries() {
        let defaults = TargetDefaults {
            registry: Some("dockerhub".to_string()),
            namespace: Some("myuser".to_string()),
            repository: None,
            tag: None,
            naming: NamingStrategy::Preserve,
        };

        // Docker Hub 不允许 `docker.io/myuser/apache/kafka:4.4.0` 三级路径
        let err = resolve_sync_line("apache/kafka:4.4.0", &defaults).unwrap_err();
        assert!(err.to_string().contains("single-level repository name"));
    }

    #[test]
    fn supports_inline_comments_legacy_two_column_and_rejects_bad_tags() {
        let defaults = TargetDefaults {
            registry: Some("ghcr".to_string()),
            namespace: Some("coinwive".to_string()),
            repository: None,
            tag: None,
            naming: NamingStrategy::Preserve,
        };

        let with_comment = resolve_sync_line(
            "apache/kafka:4.4.0 => infra/kafka # production broker",
            &defaults,
        )
        .unwrap();
        assert_eq!(
            with_comment.target.full_reference(),
            "ghcr.io/infra/kafka:4.4.0"
        );

        let nested_in_org =
            resolve_sync_line("apache/kafka:4.4.0 => coinwive/infra/kafka", &defaults).unwrap();
        assert_eq!(
            nested_in_org.target.full_reference(),
            "ghcr.io/coinwive/infra/kafka:4.4.0"
        );

        let legacy_two_col = resolve_sync_line(
            "redis:7-alpine registry.cn-hangzhou.aliyuncs.com/myrepo/redis:7-alpine",
            &defaults,
        )
        .unwrap();
        assert_eq!(
            legacy_two_col.target.full_reference(),
            "registry.cn-hangzhou.aliyuncs.com/myrepo/redis:7-alpine"
        );

        assert!(resolve_sync_line("nginx:-invalid-tag", &defaults).is_err());
        assert!(normalize_registry_domain("harbor.example.com:99999").is_err());
    }
}
