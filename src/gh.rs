use crate::config::DispatchConfig;
use crate::error::SyncError;
use crate::reference::normalize_registry_domain;
use crate::runner::CommandRunner;
use crate::sync::print_plan_table;

// GhDispatcher：封装基于本地 `gh` CLI 的一键加密 Secret 更新与远程 GitHub Actions 触发流程（单一职责）。
// 依赖：CommandRunner 抽象接口（DIP）；不负责本地 Docker 镜像拉推，确保公开仓库下密码零明文暴露。
pub struct GhDispatcher<'a, R: CommandRunner> {
    runner: &'a R,
}

impl<'a, R: CommandRunner> GhDispatcher<'a, R> {
    pub const fn new(runner: &'a R) -> Self {
        Self { runner }
    }

    // dispatch：先展示本地预检通过的映射计划，再通过 `gh secret set` 加密上传凭据并触发 `gh workflow run`。
    pub fn dispatch(&self, config: &DispatchConfig) -> Result<(), SyncError> {
        let normalized_registry = normalize_registry_domain(&config.registry_input)?;

        if config.preview_specs.is_empty() {
            println!("=== Dispatch Target: {normalized_registry} (using remote `images.txt`) ===");
        } else {
            print_plan_table(&config.preview_specs, &config.platforms, config.dry_run);
        }

        let (user_secret_key, pass_secret_key) = secret_key_pair(&config.secret_profile);

        if config.dry_run {
            println!("\n[Dry-Run] Would execute via GitHub CLI (`gh`):");
            if config.target_auth.is_some() {
                println!(
                    "  1. Set encrypted secrets `{user_secret_key}` and `{pass_secret_key}` via `gh secret set`"
                );
            }
            println!(
                "  2. Trigger workflow `{}` with registry=`{normalized_registry}`, profile=`{}`",
                config.workflow, config.secret_profile
            );
            return Ok(());
        }

        // 检查本机 gh CLI 是否可用且已登录
        let auth_check = self.runner.capture("gh", &["auth", "status"])?;
        if !auth_check.success {
            return Err(SyncError::Command {
                program: "gh".to_string(),
                args: vec!["auth".to_string(), "status".to_string()],
                detail: "GitHub CLI is not authenticated (run `gh auth login` first)".to_string(),
            });
        }

        // 1. 若用户提供了账号密码，通过 `gh secret set` 客户端加密写入对应 Profile 的 Secrets
        if let Some(ref creds) = config.target_auth {
            println!(
                "\nUpdating encrypted GitHub Actions secrets (`{user_secret_key}`, `{pass_secret_key}`)..."
            );
            self.set_github_secret(
                &user_secret_key,
                &creds.username,
                config.github_repo.as_deref(),
            )?;
            self.set_github_secret(
                &pass_secret_key,
                &creds.password,
                config.github_repo.as_deref(),
            )?;
        }

        // 2. 组装 `gh workflow run` 参数，传递所有规范化目标仓库字段
        println!(
            "\nTriggering GitHub Actions workflow `{}`...",
            config.workflow
        );
        let mut owned_args: Vec<String> = vec![
            "workflow".to_string(),
            "run".to_string(),
            config.workflow.clone(),
        ];

        if let Some(ref repo) = config.github_repo {
            owned_args.push("-R".to_string());
            owned_args.push(repo.clone());
        }
        if let Some(ref git_ref) = config.git_ref {
            owned_args.push("--ref".to_string());
            owned_args.push(git_ref.clone());
        }

        push_workflow_field(&mut owned_args, "registry", &normalized_registry);
        if let Some(ref ns) = config.namespace_input {
            push_workflow_field(&mut owned_args, "namespace", ns.trim());
        }
        if let Some(ref repo_name) = config.repository_input {
            push_workflow_field(&mut owned_args, "repository", repo_name.trim());
        }
        if let Some(ref tag) = config.tag_input {
            push_workflow_field(&mut owned_args, "tag", tag.trim());
        }
        push_workflow_field(&mut owned_args, "naming", config.naming.as_str());
        push_workflow_field(
            &mut owned_args,
            "platforms",
            &config.platforms.as_cli_value(),
        );
        push_workflow_field(&mut owned_args, "secret_profile", &config.secret_profile);

        if !config.raw_rules.is_empty() {
            push_workflow_field(&mut owned_args, "images", &config.raw_rules.join("; "));
        }

        let borrowed_args: Vec<&str> = owned_args.iter().map(String::as_str).collect();
        self.runner.run("gh", &borrowed_args)?;

        println!("✔ Dispatched `{}` successfully.", config.workflow);
        if config.watch {
            let mut watch_args = vec!["run", "watch"];
            if let Some(ref repo) = config.github_repo {
                watch_args.push("-R");
                watch_args.push(repo.as_str());
            }
            self.runner.run("gh", &watch_args)?;
        } else {
            println!("Tip: monitor progress anytime with `gh run list` or `gh run watch`.");
        }

        Ok(())
    }

    fn set_github_secret(
        &self,
        key: &str,
        value: &str,
        github_repo: Option<&str>,
    ) -> Result<(), SyncError> {
        let mut args = vec!["secret", "set", key];
        if let Some(repo) = github_repo {
            args.push("-R");
            args.push(repo);
        }
        self.runner.run_with_stdin("gh", &args, value)
    }
}

// secret_key_pair：根据 Profile 名生成规范化的 GitHub Secret 键名对（DEFAULT 映射为 REGISTRY_USERNAME / REGISTRY_PASSWORD）。
pub fn secret_key_pair(profile: &str) -> (String, String) {
    if profile.eq_ignore_ascii_case("DEFAULT") || profile.eq_ignore_ascii_case("REGISTRY") {
        (
            "REGISTRY_USERNAME".to_string(),
            "REGISTRY_PASSWORD".to_string(),
        )
    } else {
        let prefix = profile.to_ascii_uppercase();
        (format!("{prefix}_USERNAME"), format!("{prefix}_PASSWORD"))
    }
}

fn push_workflow_field(args: &mut Vec<String>, key: &str, value: &str) {
    if !value.is_empty() {
        args.push("-f".to_string());
        args.push(format!("{key}={value}"));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::{GhDispatcher, secret_key_pair};
    use crate::config::{AppCommand, parse_cli_and_env};
    use crate::error::SyncError;
    use crate::runner::{CommandOutput, CommandRunner};

    #[derive(Default)]
    struct MockGhRunner {
        calls: RefCell<Vec<String>>,
    }

    impl CommandRunner for MockGhRunner {
        fn run(&self, program: &str, args: &[&str]) -> Result<(), SyncError> {
            self.calls
                .borrow_mut()
                .push(format!("run:{program} {}", args.join(" ")));
            Ok(())
        }

        fn capture(&self, program: &str, args: &[&str]) -> Result<CommandOutput, SyncError> {
            self.calls
                .borrow_mut()
                .push(format!("capture:{program} {}", args.join(" ")));
            Ok(CommandOutput {
                success: true,
                status_code: Some(0),
                stdout: "Logged in".to_string(),
                stderr: String::new(),
            })
        }

        fn run_with_stdin(
            &self,
            program: &str,
            args: &[&str],
            stdin_secret: &str,
        ) -> Result<(), SyncError> {
            self.calls.borrow_mut().push(format!(
                "stdin:{program} {} [len={}]",
                args.join(" "),
                stdin_secret.len()
            ));
            Ok(())
        }
    }

    #[test]
    fn maps_secret_profiles_to_standard_secret_names() {
        assert_eq!(
            secret_key_pair("DEFAULT"),
            (
                "REGISTRY_USERNAME".to_string(),
                "REGISTRY_PASSWORD".to_string()
            )
        );
        assert_eq!(
            secret_key_pair("DOCKERHUB"),
            (
                "DOCKERHUB_USERNAME".to_string(),
                "DOCKERHUB_PASSWORD".to_string()
            )
        );
    }

    #[test]
    fn sets_encrypted_secrets_and_dispatches_normalized_workflow_inputs() {
        let cmd = parse_cli_and_env([
            "docker-sync",
            "dispatch",
            "--registry",
            "acr:cn-shanghai",
            "--namespace",
            "coinwive",
            "--profile",
            "ALIYUN",
            "--username",
            "ak_user",
            "--password",
            "top_secret",
            "-R",
            "coinwive/docker-sync",
            "clickhouse:26.9",
            "apache/kafka:4.4.0 => kafka",
        ])
        .unwrap();

        let AppCommand::Dispatch(dcfg) = cmd else {
            panic!("expected Dispatch");
        };

        let runner = MockGhRunner::default();
        let dispatcher = GhDispatcher::new(&runner);
        dispatcher.dispatch(&dcfg).unwrap();

        let calls = runner.calls.borrow();
        assert_eq!(calls[0], "capture:gh auth status");
        assert_eq!(
            calls[1],
            "stdin:gh secret set ALIYUN_USERNAME -R coinwive/docker-sync [len=7]"
        );
        assert_eq!(
            calls[2],
            "stdin:gh secret set ALIYUN_PASSWORD -R coinwive/docker-sync [len=10]"
        );
        assert!(calls[3].contains("run:gh workflow run sync.yml -R coinwive/docker-sync"));
        assert!(calls[3].contains("-f registry=registry.cn-shanghai.aliyuncs.com"));
        assert!(calls[3].contains("-f namespace=coinwive"));
        assert!(calls[3].contains("-f secret_profile=ALIYUN"));
        assert!(calls[3].contains("-f images=clickhouse:26.9; apache/kafka:4.4.0 => kafka"));
    }
}
