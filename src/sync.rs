use std::collections::BTreeSet;
use std::thread;
use std::time::{Duration, Instant};

use crate::config::{Credentials, SyncConfig};
use crate::error::SyncError;
use crate::manifest::{PlatformSelection, PlatformSpec, parse_manifest_platforms};
use crate::reference::{SyncSpec, normalize_registry_domain};
use crate::runner::CommandRunner;

// ImageSyncOutcome：记录单个镜像的同步执行结果，供最终汇总报告输出（单一职责）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageSyncOutcome {
    pub source: String,
    pub target: String,
    pub platforms: Vec<String>,
    pub result: Result<(), SyncError>,
}

// SyncSummary：承载整批镜像同步的统计结果（单一职责）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncSummary {
    pub outcomes: Vec<ImageSyncOutcome>,
    pub succeeded: usize,
    pub failed: usize,
}

// SyncEngine：核心镜像同步编排引擎，负责认证、平台探测、带退避重试的拉取/推送、多架构 Manifest 合并与磁盘清理（单一职责）。
// 依赖：CommandRunner 抽象接口（DIP）；不直接实例化具体 OS 子进程，可无缝注入 MockRunner 测试。
pub struct SyncEngine<'a, R: CommandRunner> {
    runner: &'a R,
    retry_delay: Duration,
}

impl<'a, R: CommandRunner> SyncEngine<'a, R> {
    // new：创建使用标准退避等待间隔的同步引擎。
    pub const fn new(runner: &'a R) -> Self {
        Self {
            runner,
            retry_delay: Duration::from_secs(2),
        }
    }

    #[cfg(test)]
    pub const fn with_retry_delay(runner: &'a R, retry_delay: Duration) -> Self {
        Self {
            runner,
            retry_delay,
        }
    }

    // execute：执行预演（dry-run）或正式批量同步，并在存在失败项时返回 SyncError::BatchFailed。
    pub fn execute(&self, config: &SyncConfig) -> Result<SyncSummary, SyncError> {
        print_plan_table(&config.specs, &config.platforms, config.dry_run);

        if config.dry_run {
            let outcomes = config
                .specs
                .iter()
                .map(|spec| ImageSyncOutcome {
                    source: spec.source.raw.clone(),
                    target: spec.target.full_reference(),
                    platforms: config
                        .platforms
                        .requested
                        .iter()
                        .map(PlatformSpec::cli_flag)
                        .collect(),
                    result: Ok(()),
                })
                .collect();
            let succeeded = config.specs.len();
            return Ok(SyncSummary {
                outcomes,
                succeeded,
                failed: 0,
            });
        }

        let started_at = Instant::now();

        // 1. 可选登录私有源仓库
        if let Some(ref src_auth) = config.source_auth {
            let server = match config.source_registry.as_deref() {
                Some(raw) => normalize_registry_domain(raw)?,
                None => config
                    .specs
                    .first()
                    .and_then(|s| s.source.registry.clone())
                    .unwrap_or_else(|| "docker.io".to_string()),
            };
            self.docker_login(&server, src_auth)?;
        }

        // 2. 自动按目标仓库域名去重登录（支持同一批次混合推送多个目标域名）
        if let Some(ref dst_auth) = config.target_auth {
            let mut servers = BTreeSet::new();
            for spec in &config.specs {
                servers.insert(spec.target.login_server().to_string());
            }
            for server in servers {
                self.docker_login(&server, dst_auth)?;
            }
        }

        // 3. 逐条执行镜像同步
        let mut outcomes = Vec::with_capacity(config.specs.len());
        let mut succeeded = 0usize;
        let mut failed = 0usize;

        for (index, spec) in config.specs.iter().enumerate() {
            println!(
                "\n[{}/{}] Syncing {} -> {}",
                index + 1,
                config.specs.len(),
                spec.source.raw,
                spec.target.full_reference()
            );

            match self.sync_single_spec(spec, config) {
                Ok(synced_platforms) => {
                    succeeded += 1;
                    println!(
                        "✔ Synced {} -> {} ({})",
                        spec.source.raw,
                        spec.target.full_reference(),
                        synced_platforms.join(", ")
                    );
                    outcomes.push(ImageSyncOutcome {
                        source: spec.source.raw.clone(),
                        target: spec.target.full_reference(),
                        platforms: synced_platforms,
                        result: Ok(()),
                    });
                }
                Err(err) => {
                    failed += 1;
                    eprintln!("✖ Failed syncing {}: {err}", spec.source.raw);
                    outcomes.push(ImageSyncOutcome {
                        source: spec.source.raw.clone(),
                        target: spec.target.full_reference(),
                        platforms: Vec::new(),
                        result: Err(err.clone()),
                    });
                    if config.fail_fast {
                        return Err(err);
                    }
                }
            }
        }

        print_summary(&outcomes, succeeded, failed, started_at.elapsed());

        if failed > 0 {
            Err(SyncError::BatchFailed { succeeded, failed })
        } else {
            Ok(SyncSummary {
                outcomes,
                succeeded,
                failed,
            })
        }
    }

    fn docker_login(&self, server: &str, creds: &Credentials) -> Result<(), SyncError> {
        println!(
            "Authenticating with registry `{server}` as `{}`...",
            creds.username
        );
        // Docker Hub 官方服务端既接受无服务器参数也接受 docker.io；对 docker.io 使用无主机或 docker.io 均被现代 Docker CLI 支持
        if server == "docker.io" {
            self.runner.run_with_stdin(
                "docker",
                &["login", "--username", &creds.username, "--password-stdin"],
                &creds.password,
            )
        } else {
            self.runner.run_with_stdin(
                "docker",
                &[
                    "login",
                    "--username",
                    &creds.username,
                    "--password-stdin",
                    server,
                ],
                &creds.password,
            )
        }
    }

    fn sync_single_spec(
        &self,
        spec: &SyncSpec,
        config: &SyncConfig,
    ) -> Result<Vec<String>, SyncError> {
        let resolved = self.resolve_effective_platforms(&spec.source.raw, &config.platforms)?;

        match resolved {
            EffectivePlatforms::HostDefaultSingle => self.sync_direct_image(spec, None, config),
            EffectivePlatforms::Explicit(platforms) if platforms.len() == 1 => {
                self.sync_direct_image(spec, Some(&platforms[0]), config)
            }
            EffectivePlatforms::Explicit(platforms) => {
                self.sync_multi_arch_image(spec, &platforms, config)
            }
        }
    }

    // sync_direct_image：同步单架构镜像并直接推送最终目标 tag，不产生多余 `-arch` 后缀标签（单一职责）。
    fn sync_direct_image(
        &self,
        spec: &SyncSpec,
        platform: Option<&PlatformSpec>,
        config: &SyncConfig,
    ) -> Result<Vec<String>, SyncError> {
        let label = if let Some(only) = platform {
            let platform_flag = only.cli_flag();
            self.run_with_retries(
                "docker",
                &["pull", "--platform", &platform_flag, &spec.source.raw],
                config.retries,
            )?;
            platform_flag
        } else {
            self.run_with_retries("docker", &["pull", &spec.source.raw], config.retries)?;
            "single-arch".to_string()
        };

        let target_full = spec.target.full_reference();
        self.runner
            .run("docker", &["tag", &spec.source.raw, &target_full])?;
        self.run_with_retries("docker", &["push", &target_full], config.retries)?;

        if config.cleanup {
            self.cleanup_images(&[&target_full, &spec.source.raw]);
        }
        Ok(vec![label])
    }

    // sync_multi_arch_image：同步多架构子镜像并幂等合成 OCI / Docker Manifest List（单一职责）。
    fn sync_multi_arch_image(
        &self,
        spec: &SyncSpec,
        platforms: &[PlatformSpec],
        config: &SyncConfig,
    ) -> Result<Vec<String>, SyncError> {
        let mut pushed_arch_tags: Vec<(PlatformSpec, String)> = Vec::with_capacity(platforms.len());

        for platform in platforms {
            let platform_flag = platform.cli_flag();
            let arch_target = spec.target.architecture_reference(&platform.tag_suffix());
            println!(
                "  -> Platform {}: {} -> {}",
                platform_flag, spec.source.raw, arch_target
            );

            match self.run_with_retries(
                "docker",
                &["pull", "--platform", &platform_flag, &spec.source.raw],
                config.retries,
            ) {
                Ok(()) => {}
                Err(err) if config.platforms.auto_filter => {
                    eprintln!(
                        "  ! Skipping platform {platform_flag} (unavailable in auto mode: {err})"
                    );
                    continue;
                }
                Err(err) => return Err(err),
            }

            self.runner
                .run("docker", &["tag", &spec.source.raw, &arch_target])?;
            self.run_with_retries("docker", &["push", &arch_target], config.retries)?;
            pushed_arch_tags.push((platform.clone(), arch_target));
        }

        if pushed_arch_tags.is_empty() {
            return Err(SyncError::Command {
                program: "docker".to_string(),
                args: vec!["pull".to_string(), spec.source.raw.clone()],
                detail: "no requested platforms could be pulled for source image".to_string(),
            });
        }

        let target_full = spec.target.full_reference();
        let mut create_args = vec!["manifest", "create", "--amend", &target_full];
        for (_, arch_img) in &pushed_arch_tags {
            create_args.push(arch_img.as_str());
        }
        self.runner.run("docker", &create_args)?;

        for (platform, arch_img) in &pushed_arch_tags {
            let mut annotate_args = vec![
                "manifest",
                "annotate",
                &target_full,
                arch_img.as_str(),
                "--os",
                platform.os.as_str(),
                "--arch",
                platform.architecture.as_str(),
            ];
            if let Some(ref variant) = platform.variant {
                annotate_args.push("--variant");
                annotate_args.push(variant.as_str());
            }
            self.runner.run("docker", &annotate_args)?;
        }

        self.run_with_retries(
            "docker",
            &["manifest", "push", "--purge", &target_full],
            config.retries,
        )?;

        if config.cleanup {
            let mut to_remove: Vec<&str> = pushed_arch_tags
                .iter()
                .map(|(_, img)| img.as_str())
                .collect();
            to_remove.push(&spec.source.raw);
            self.cleanup_images(&to_remove);
        }

        Ok(pushed_arch_tags
            .into_iter()
            .map(|(p, _)| p.cli_flag())
            .collect())
    }

    // resolve_effective_platforms：通过 `docker manifest inspect --verbose` 预探测上游镜像支持的平台集合，
    // 解决旧版对单架构镜像硬拉 `linux/arm64` 直接崩溃的核心缺陷（单一职责）。
    fn resolve_effective_platforms(
        &self,
        source_raw: &str,
        selection: &PlatformSelection,
    ) -> Result<EffectivePlatforms, SyncError> {
        let inspect = self
            .runner
            .capture("docker", &["manifest", "inspect", "--verbose", source_raw]);

        match inspect {
            Ok(out) if out.success => {
                let upstream = parse_manifest_platforms(&out.stdout);
                if upstream.is_empty() {
                    // 经典单架构 v2 manifest（Descriptor 未携带 platform 元数据）
                    if selection.auto_filter {
                        return Ok(EffectivePlatforms::HostDefaultSingle);
                    }
                    return Ok(EffectivePlatforms::Explicit(selection.requested.clone()));
                }

                if selection.requested.is_empty() {
                    // `--platforms all`：同步上游提供的全部架构
                    return Ok(EffectivePlatforms::Explicit(upstream));
                }

                let mut matched = Vec::new();
                let mut missing = Vec::new();
                for req in &selection.requested {
                    if upstream.iter().any(|up| up.matches(req)) {
                        matched.push(req.clone());
                    } else {
                        missing.push(req.cli_flag());
                    }
                }

                if !missing.is_empty() && !selection.auto_filter {
                    return Err(SyncError::Validation(format!(
                        "source image `{source_raw}` does not support requested platform(s): {}",
                        missing.join(", ")
                    )));
                }

                if matched.is_empty() {
                    // 请求的平台（例如 amd64/arm64）上游均无，但上游有其他平台：在 auto 模式下给出明确报错
                    let available = upstream
                        .iter()
                        .map(PlatformSpec::cli_flag)
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(SyncError::Validation(format!(
                        "source image `{source_raw}` has no matching platforms for `{}` (upstream offers: {available})",
                        selection.as_cli_value()
                    )));
                }

                Ok(EffectivePlatforms::Explicit(matched))
            }
            _ => {
                // 若 manifest inspect 失败（例如离线或旧版守护进程），回退到按请求列表拉取
                if selection.requested.is_empty() {
                    Ok(EffectivePlatforms::Explicit(
                        PlatformSpec::linux_default_pair(),
                    ))
                } else {
                    Ok(EffectivePlatforms::Explicit(selection.requested.clone()))
                }
            }
        }
    }

    fn run_with_retries(
        &self,
        program: &str,
        args: &[&str],
        max_retries: u32,
    ) -> Result<(), SyncError> {
        let mut attempt = 0u32;
        loop {
            match self.runner.run(program, args) {
                Ok(()) => return Ok(()),
                Err(err) if attempt < max_retries => {
                    attempt += 1;
                    let backoff = self.retry_delay.saturating_mul(attempt);
                    eprintln!(
                        "  ! Attempt {attempt}/{max_retries} failed ({err}); retrying in {}ms...",
                        backoff.as_millis()
                    );
                    if !backoff.is_zero() {
                        thread::sleep(backoff);
                    }
                }
                Err(err) => return Err(err),
            }
        }
    }

    fn cleanup_images(&self, refs: &[&str]) {
        for image_ref in refs {
            let _ = self
                .runner
                .capture("docker", &["image", "rm", "-f", image_ref]);
        }
    }
}

#[derive(Debug)]
enum EffectivePlatforms {
    HostDefaultSingle,
    Explicit(Vec<PlatformSpec>),
}

// print_plan_table：打印清晰对齐的「源镜像 -> 规范化目标仓库/命名空间/镜像名:Tag」映射预览表。
pub fn print_plan_table(specs: &[SyncSpec], platforms: &PlatformSelection, dry_run: bool) {
    let header = if dry_run {
        "=== Dry-Run Sync Plan (Validated & Normalized) ==="
    } else {
        "=== Validated Sync Plan ==="
    };
    println!("{header}");
    println!(
        "Platforms: {} (mode: {})",
        platforms.as_cli_value(),
        if platforms.auto_filter {
            "auto-detect"
        } else {
            "strict"
        }
    );
    for (idx, spec) in specs.iter().enumerate() {
        println!(
            "  {:>2}. {:<36} => {}",
            idx + 1,
            spec.source.raw,
            spec.target.full_reference()
        );
    }
}

fn print_summary(
    outcomes: &[ImageSyncOutcome],
    succeeded: usize,
    failed: usize,
    elapsed: Duration,
) {
    println!("\n=== Sync Summary ({:.1}s) ===", elapsed.as_secs_f64());
    println!(
        "Total: {} | Succeeded: {succeeded} | Failed: {failed}",
        outcomes.len()
    );
    for item in outcomes {
        match &item.result {
            Ok(()) => println!(
                "  [OK]   {} -> {} [{}]",
                item.source,
                item.target,
                item.platforms.join(", ")
            ),
            Err(err) => println!("  [FAIL] {} -> {} ({err})", item.source, item.target),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::time::Duration;

    use super::SyncEngine;
    use crate::config::{Credentials, SyncConfig};
    use crate::error::SyncError;
    use crate::manifest::PlatformSelection;
    use crate::reference::{NamingStrategy, TargetDefaults, resolve_sync_line};
    use crate::runner::{CommandOutput, CommandRunner};

    #[derive(Default)]
    struct MockRunner {
        recorded: RefCell<Vec<String>>,
        captures: RefCell<VecDeque<Result<CommandOutput, SyncError>>>,
        fail_next_runs: RefCell<usize>,
    }

    impl CommandRunner for MockRunner {
        fn run(&self, program: &str, args: &[&str]) -> Result<(), SyncError> {
            self.recorded
                .borrow_mut()
                .push(format!("{program} {}", args.join(" ")));
            let mut fail_count = self.fail_next_runs.borrow_mut();
            if *fail_count > 0 {
                *fail_count -= 1;
                return Err(SyncError::Command {
                    program: program.to_string(),
                    args: args.iter().map(|s| (*s).to_string()).collect(),
                    detail: "simulated transient network timeout".to_string(),
                });
            }
            Ok(())
        }

        fn capture(&self, program: &str, args: &[&str]) -> Result<CommandOutput, SyncError> {
            self.recorded
                .borrow_mut()
                .push(format!("capture:{program} {}", args.join(" ")));
            if let Some(next) = self.captures.borrow_mut().pop_front() {
                return next;
            }
            Ok(CommandOutput {
                success: true,
                status_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            })
        }

        fn run_with_stdin(
            &self,
            program: &str,
            args: &[&str],
            stdin_secret: &str,
        ) -> Result<(), SyncError> {
            self.recorded.borrow_mut().push(format!(
                "stdin:{program} {} [secret_len={}]",
                args.join(" "),
                stdin_secret.len()
            ));
            Ok(())
        }
    }

    #[test]
    fn syncs_multi_arch_with_amend_retries_and_cleanup() {
        let runner = MockRunner::default();
        runner.captures.borrow_mut().push_back(Ok(CommandOutput {
            success: true,
            status_code: Some(0),
            stdout: r#"[
                {"Descriptor":{"platform":{"os":"linux","architecture":"amd64"}}},
                {"Descriptor":{"platform":{"os":"linux","architecture":"arm64"}}}
            ]"#
            .to_string(),
            stderr: String::new(),
        }));
        // 模拟第一次 pull 遭遇网络瞬态失败，验证自动重试成功
        *runner.fail_next_runs.borrow_mut() = 1;

        let defaults = TargetDefaults {
            registry: Some("swr:cn-east-3".to_string()),
            namespace: Some("coinwive".to_string()),
            repository: None,
            tag: None,
            naming: NamingStrategy::Auto,
        };
        let spec = resolve_sync_line("nginx:1.27", &defaults).unwrap();

        let cfg = SyncConfig {
            specs: vec![spec],
            platforms: PlatformSelection::default(),
            target_auth: Some(Credentials {
                username: "cn-east-3@user".to_string(),
                password: "secret-password".to_string(),
            }),
            source_registry: None,
            source_auth: None,
            retries: 2,
            cleanup: true,
            fail_fast: false,
            dry_run: false,
        };

        let engine = SyncEngine::with_retry_delay(&runner, Duration::ZERO);
        let summary = engine.execute(&cfg).unwrap();
        assert_eq!(summary.succeeded, 1);
        assert_eq!(summary.failed, 0);

        let log = runner.recorded.borrow();
        assert!(log[0].contains("stdin:docker login --username cn-east-3@user --password-stdin swr.cn-east-3.myhuaweicloud.com"));
        assert!(log.iter().any(|cmd| cmd.contains(
            "manifest create --amend swr.cn-east-3.myhuaweicloud.com/coinwive/nginx:1.27"
        )));
        assert!(log.iter().any(|cmd| cmd.contains(
            "manifest push --purge swr.cn-east-3.myhuaweicloud.com/coinwive/nginx:1.27"
        )));
        assert!(
            log.iter()
                .any(|cmd| cmd.contains("capture:docker image rm -f"))
        );
    }

    #[test]
    fn auto_downgrades_gracefully_for_single_arch_upstream_image() {
        let runner = MockRunner::default();
        // 上游仅提供 linux/amd64，没有 linux/arm64
        runner.captures.borrow_mut().push_back(Ok(CommandOutput {
            success: true,
            status_code: Some(0),
            stdout: r#"[{"Descriptor":{"platform":{"os":"linux","architecture":"amd64"}}}]"#
                .to_string(),
            stderr: String::new(),
        }));

        let defaults = TargetDefaults {
            registry: Some("dockerhub".to_string()),
            namespace: Some("coinwive".to_string()),
            repository: None,
            tag: None,
            naming: NamingStrategy::Leaf,
        };
        let spec = resolve_sync_line("legacy/x86-only:1.0", &defaults).unwrap();

        let cfg = SyncConfig {
            specs: vec![spec],
            platforms: PlatformSelection::default(),
            target_auth: None,
            source_registry: None,
            source_auth: None,
            retries: 1,
            cleanup: false,
            fail_fast: false,
            dry_run: false,
        };

        let engine = SyncEngine::with_retry_delay(&runner, Duration::ZERO);
        let summary = engine.execute(&cfg).unwrap();
        assert_eq!(summary.succeeded, 1);

        let log = runner.recorded.borrow();
        // 仅拉取 linux/amd64 并直接推送最终 tag，绝不尝试拉取不存在的 linux/arm64
        assert!(
            log.iter()
                .any(|cmd| cmd == "docker pull --platform linux/amd64 legacy/x86-only:1.0")
        );
        assert!(!log.iter().any(|cmd| cmd.contains("linux/arm64")));
        assert!(
            log.iter()
                .any(|cmd| cmd == "docker push docker.io/coinwive/x86-only:1.0")
        );
    }

    #[test]
    fn continues_batch_when_one_image_fails_and_returns_batch_failed() {
        let runner = MockRunner::default();
        runner.captures.borrow_mut().push_back(Ok(CommandOutput {
            success: true,
            status_code: Some(0),
            stdout: r#"[{"Descriptor":{"platform":{"os":"linux","architecture":"amd64"}}}]"#
                .to_string(),
            stderr: String::new(),
        }));
        runner.captures.borrow_mut().push_back(Ok(CommandOutput {
            success: true,
            status_code: Some(0),
            stdout: r#"[
                {"Descriptor":{"platform":{"os":"linux","architecture":"amd64"}}},
                {"Descriptor":{"platform":{"os":"linux","architecture":"arm64"}}}
            ]"#
            .to_string(),
            stderr: String::new(),
        }));

        let defaults = TargetDefaults {
            registry: Some("dockerhub".to_string()),
            namespace: Some("coinwive".to_string()),
            repository: None,
            tag: None,
            naming: NamingStrategy::Leaf,
        };
        let specs = vec![
            resolve_sync_line("only-x86:1.0", &defaults).unwrap(),
            resolve_sync_line("multi-arch:2.0", &defaults).unwrap(),
        ];

        let cfg = SyncConfig {
            specs,
            platforms: PlatformSelection::parse("linux/amd64,linux/arm64", true).unwrap(),
            target_auth: Some(Credentials {
                username: "coinwive".to_string(),
                password: "dckr_pat_xxx".to_string(),
            }),
            source_registry: None,
            source_auth: None,
            retries: 0,
            cleanup: false,
            fail_fast: false,
            dry_run: false,
        };

        let engine = SyncEngine::with_retry_delay(&runner, Duration::ZERO);
        let err = engine.execute(&cfg).unwrap_err();
        assert_eq!(
            err,
            SyncError::BatchFailed {
                succeeded: 1,
                failed: 1
            }
        );

        let log = runner.recorded.borrow();
        assert_eq!(
            log[0],
            "stdin:docker login --username coinwive --password-stdin [secret_len=12]"
        );
        assert!(
            log.iter()
                .any(|c| c == "docker manifest push --purge docker.io/coinwive/multi-arch:2.0")
        );
    }
}
