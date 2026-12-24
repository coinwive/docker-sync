use crate::error::SyncError;

// PlatformSpec：表示单个目标运行平台（os / architecture / 可选 variant）（单一职责）。
// 依赖：SyncError；不负责调用外部 docker 命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformSpec {
    pub os: String,
    pub architecture: String,
    pub variant: Option<String>,
}

impl PlatformSpec {
    // linux_default_pair：返回开源容器场景最常用的默认双架构列表（linux/amd64 与 linux/arm64）。
    pub fn linux_default_pair() -> Vec<Self> {
        vec![
            Self {
                os: "linux".to_string(),
                architecture: "amd64".to_string(),
                variant: None,
            },
            Self {
                os: "linux".to_string(),
                architecture: "arm64".to_string(),
                variant: None,
            },
        ]
    }

    // parse：解析形如 `linux/amd64`、`linux/arm/v7` 或简写 `amd64`（默认 os 为 `linux`）的平台标识。
    pub fn parse(raw: &str) -> Result<Self, SyncError> {
        let trimmed = raw.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            return Err(SyncError::Config(
                "platform entry cannot be empty".to_string(),
            ));
        }

        let parts: Vec<&str> = trimmed.split('/').collect();
        let (os, arch, variant) = match parts.as_slice() {
            [arch_only] => ("linux", *arch_only, None),
            [os_part, arch_part] => (*os_part, *arch_part, None),
            [os_part, arch_part, var_part] => (*os_part, *arch_part, Some((*var_part).to_string())),
            _ => {
                return Err(SyncError::Config(format!(
                    "invalid platform `{raw}` (expected `os/arch` or `os/arch/variant`)"
                )));
            }
        };

        if !is_valid_token(os) || !is_valid_token(arch) {
            return Err(SyncError::Config(format!("invalid platform `{raw}`")));
        }
        if let Some(ref v) = variant
            && !is_valid_token(v)
        {
            return Err(SyncError::Config(format!(
                "invalid platform variant in `{raw}`"
            )));
        }

        // 将 `arm64/v8` 规范化为与 `arm64` 等价，避免与 OCI manifest 中的 `arm64`（无 variant）失配
        let normalized_variant = match (arch, variant.as_deref()) {
            ("arm64", Some("v8")) | ("amd64", Some("v1")) => None,
            _ => variant,
        };

        Ok(Self {
            os: os.to_string(),
            architecture: arch.to_string(),
            variant: normalized_variant,
        })
    }

    // cli_flag：生成传给 `docker pull --platform` 的规范字符串。
    pub fn cli_flag(&self) -> String {
        match &self.variant {
            Some(v) => format!("{}/{}/{v}", self.os, self.architecture),
            None => format!("{}/{}", self.os, self.architecture),
        }
    }

    // tag_suffix：生成多架构子镜像 tag 使用的无歧义后缀（例如 `amd64`、`arm64`、`arm-v7`）。
    pub fn tag_suffix(&self) -> String {
        match &self.variant {
            Some(v) => format!("{}-{v}", self.architecture),
            None => self.architecture.clone(),
        }
    }

    // matches：判断两个平台定义是否等价（已归一化 `arm64/v8` -> `arm64`）。
    pub fn matches(&self, other: &Self) -> bool {
        self.os == other.os
            && self.architecture == other.architecture
            && self.variant == other.variant
    }
}

// PlatformMode：定义平台选择策略（自适应探测 vs 显式平台集合）（单一职责）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformSelection {
    // auto_filter 为 true 时自动过滤掉源镜像未发布的架构，避免单架构镜像同步崩溃
    pub auto_filter: bool,
    // 目标候选平台列表（为空表示同步上游发现的全部架构）
    pub requested: Vec<PlatformSpec>,
}

impl Default for PlatformSelection {
    fn default() -> Self {
        Self {
            auto_filter: true,
            requested: PlatformSpec::linux_default_pair(),
        }
    }
}

impl PlatformSelection {
    // parse：解析 `--platforms` 参数（支持 `auto`、`all` 或逗号分隔的平台列表如 `linux/amd64,linux/arm64`）。
    pub fn parse(raw: &str, strict: bool) -> Result<Self, SyncError> {
        let trimmed = raw.trim().to_ascii_lowercase();
        if trimmed.is_empty() || trimmed == "auto" {
            return Ok(Self {
                auto_filter: !strict,
                requested: PlatformSpec::linux_default_pair(),
            });
        }
        if trimmed == "all" {
            return Ok(Self {
                auto_filter: true,
                requested: Vec::new(),
            });
        }

        let mut specs = Vec::new();
        for token in trimmed.split(',') {
            let spec = PlatformSpec::parse(token)?;
            if !specs
                .iter()
                .any(|existing: &PlatformSpec| existing.matches(&spec))
            {
                specs.push(spec);
            }
        }

        if specs.is_empty() {
            return Err(SyncError::Config(
                "at least one platform must be specified".to_string(),
            ));
        }

        Ok(Self {
            auto_filter: !strict,
            requested: specs,
        })
    }

    // as_cli_value：序列化为 CLI / GitHub Actions 参数字符串。
    pub fn as_cli_value(&self) -> String {
        if self.requested.is_empty() {
            return "all".to_string();
        }
        self.requested
            .iter()
            .map(PlatformSpec::cli_flag)
            .collect::<Vec<_>>()
            .join(",")
    }
}

// parse_manifest_platforms：零外部依赖解析 `docker manifest inspect --verbose` 返回的 JSON，
// 提取所有有效 `"platform": { ... }` 对象并自动剔除 BuildKit attestation 的 `unknown` 项（单一职责）。
pub fn parse_manifest_platforms(json: &str) -> Vec<PlatformSpec> {
    let mut results = Vec::new();
    let tokens = tokenize_json(json);
    let mut idx = 0;

    while idx + 2 < tokens.len() {
        if matches!(&tokens[idx], JsonToken::Str(key) if key.eq_ignore_ascii_case("platform"))
            && tokens[idx + 1] == JsonToken::Colon
            && tokens[idx + 2] == JsonToken::LBrace
            && let Some((platform_opt, next_idx)) = extract_platform_object(&tokens, idx + 2)
        {
            if let Some(spec) = platform_opt
                && !results
                    .iter()
                    .any(|existing: &PlatformSpec| existing.matches(&spec))
            {
                results.push(spec);
            }
            idx = next_idx;
            continue;
        }
        idx += 1;
    }

    results
}

#[derive(Debug, PartialEq, Eq)]
enum JsonToken {
    LBrace,
    RBrace,
    Colon,
    Comma,
    Str(String),
    Other,
}

fn tokenize_json(input: &str) -> Vec<JsonToken> {
    let mut tokens = Vec::new();
    let mut chars = input.chars().peekable();

    while let Some(&ch) = chars.peek() {
        match ch {
            c if c.is_ascii_whitespace() => {
                chars.next();
            }
            '{' => {
                chars.next();
                tokens.push(JsonToken::LBrace);
            }
            '}' => {
                chars.next();
                tokens.push(JsonToken::RBrace);
            }
            ':' => {
                chars.next();
                tokens.push(JsonToken::Colon);
            }
            ',' => {
                chars.next();
                tokens.push(JsonToken::Comma);
            }
            '"' => {
                chars.next();
                let mut value = String::new();
                while let Some(c) = chars.next() {
                    if c == '\\' {
                        if let Some(escaped) = chars.next() {
                            value.push(escaped);
                        }
                    } else if c == '"' {
                        break;
                    } else {
                        value.push(c);
                    }
                }
                tokens.push(JsonToken::Str(value));
            }
            _ => {
                chars.next();
                while let Some(&next_ch) = chars.peek() {
                    if next_ch.is_ascii_whitespace()
                        || matches!(next_ch, '{' | '}' | ':' | ',' | '"' | '[' | ']')
                    {
                        break;
                    }
                    chars.next();
                }
                tokens.push(JsonToken::Other);
            }
        }
    }

    tokens
}

fn extract_platform_object(
    tokens: &[JsonToken],
    start_brace: usize,
) -> Option<(Option<PlatformSpec>, usize)> {
    let mut depth = 0usize;
    let mut idx = start_brace;
    let mut os: Option<String> = None;
    let mut arch: Option<String> = None;
    let mut variant: Option<String> = None;

    while idx < tokens.len() {
        match &tokens[idx] {
            JsonToken::LBrace => {
                depth += 1;
                idx += 1;
            }
            JsonToken::RBrace => {
                depth = depth.saturating_sub(1);
                idx += 1;
                if depth == 0 {
                    let built = build_valid_platform(os, arch, variant);
                    return Some((built, idx));
                }
            }
            JsonToken::Str(key)
                if depth == 1 && idx + 2 < tokens.len() && tokens[idx + 1] == JsonToken::Colon =>
            {
                if let JsonToken::Str(val) = &tokens[idx + 2] {
                    match key.to_ascii_lowercase().as_str() {
                        "os" => os = Some(val.to_ascii_lowercase()),
                        "architecture" => arch = Some(val.to_ascii_lowercase()),
                        "variant" => variant = Some(val.to_ascii_lowercase()),
                        _ => {}
                    }
                    idx += 3;
                } else {
                    idx += 1;
                }
            }
            _ => {
                idx += 1;
            }
        }
    }

    None
}

fn build_valid_platform(
    os: Option<String>,
    arch: Option<String>,
    variant: Option<String>,
) -> Option<PlatformSpec> {
    let os_val = os?;
    let arch_val = arch?;
    if os_val.is_empty() || arch_val.is_empty() || os_val == "unknown" || arch_val == "unknown" {
        return None;
    }

    let raw = match variant.filter(|v| !v.is_empty() && v != "unknown") {
        Some(v) => format!("{os_val}/{arch_val}/{v}"),
        None => format!("{os_val}/{arch_val}"),
    };
    PlatformSpec::parse(&raw).ok()
}

fn is_valid_token(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
}

#[cfg(test)]
mod tests {
    use super::{PlatformSelection, PlatformSpec, parse_manifest_platforms};

    #[test]
    fn extracts_platforms_and_ignores_attestation_unknowns() {
        let sample = r#"[
          {
            "Ref": "docker.io/library/nginx:latest@sha256:111",
            "Descriptor": {
              "mediaType": "application/vnd.oci.image.manifest.v1+json",
              "platform": { "architecture": "amd64", "os": "linux" }
            }
          },
          {
            "Descriptor": {
              "platform": { "architecture": "arm64", "os": "linux", "variant": "v8" }
            }
          },
          {
            "Descriptor": {
              "platform": { "architecture": "unknown", "os": "unknown" }
            }
          }
        ]"#;

        let platforms = parse_manifest_platforms(sample);
        assert_eq!(platforms.len(), 2);
        assert_eq!(platforms[0].cli_flag(), "linux/amd64");
        assert_eq!(platforms[1].cli_flag(), "linux/arm64");
    }

    #[test]
    fn parses_platform_selections_and_normalizes_variants() {
        let sel =
            PlatformSelection::parse("linux/amd64, linux/arm64/v8, linux/arm/v7", true).unwrap();
        assert!(!sel.auto_filter);
        assert_eq!(sel.requested.len(), 3);
        assert_eq!(
            sel.requested[1],
            PlatformSpec::parse("linux/arm64").unwrap()
        );
        assert_eq!(sel.requested[2].tag_suffix(), "arm-v7");
    }
}
