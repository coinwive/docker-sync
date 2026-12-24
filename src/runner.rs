use std::io::Write;
use std::process::{Command, Stdio};

use crate::error::SyncError;

// CommandOutput：承载外部子进程捕获的标准输出、标准错误与退出状态（单一职责）。
// 依赖：仅依赖标准库基础类型；不负责解析业务协议（如 JSON manifest）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub success: bool,
    pub status_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

// CommandRunner：定义外部命令（docker / gh）的抽象执行契约（DIP 依赖倒置 + ISP 接口隔离）。
// 依赖：SyncError；不负责具体同步编排或重试策略，便于注入 MockRunner 实现无守护进程单元测试。
pub trait CommandRunner {
    // 执行命令并直接继承终端输出，失败时返回 SyncError::Command
    fn run(&self, program: &str, args: &[&str]) -> Result<(), SyncError>;

    // 执行命令并捕获 stdout / stderr，供架构探测等只读检查使用
    fn capture(&self, program: &str, args: &[&str]) -> Result<CommandOutput, SyncError>;

    // 通过标准输入安全传入敏感凭据（如密码），避免凭据出现在命令行参数或日志中
    fn run_with_stdin(
        &self,
        program: &str,
        args: &[&str],
        stdin_secret: &str,
    ) -> Result<(), SyncError>;
}

// ProcessRunner：基于操作系统真实子进程（std::process::Command）的命令执行器实现（单一职责）。
// 依赖：CommandRunner 抽象与 std::process；不负责重试或业务状态维护。
#[derive(Debug, Default, Clone, Copy)]
pub struct ProcessRunner;

impl CommandRunner for ProcessRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<(), SyncError> {
        println!("  $ {program} {}", args.join(" "));
        let status =
            Command::new(program)
                .args(args)
                .status()
                .map_err(|err| SyncError::Command {
                    program: program.to_string(),
                    args: args.iter().map(|item| (*item).to_string()).collect(),
                    detail: err.to_string(),
                })?;

        if status.success() {
            Ok(())
        } else {
            Err(SyncError::Command {
                program: program.to_string(),
                args: args.iter().map(|item| (*item).to_string()).collect(),
                detail: format!("exited with {status}"),
            })
        }
    }

    fn capture(&self, program: &str, args: &[&str]) -> Result<CommandOutput, SyncError> {
        let output =
            Command::new(program)
                .args(args)
                .output()
                .map_err(|err| SyncError::Command {
                    program: program.to_string(),
                    args: args.iter().map(|item| (*item).to_string()).collect(),
                    detail: err.to_string(),
                })?;

        Ok(CommandOutput {
            success: output.status.success(),
            status_code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    fn run_with_stdin(
        &self,
        program: &str,
        args: &[&str],
        stdin_secret: &str,
    ) -> Result<(), SyncError> {
        println!("  $ {program} {} (stdin: ***)", args.join(" "));
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|err| SyncError::Command {
                program: program.to_string(),
                args: args.iter().map(|item| (*item).to_string()).collect(),
                detail: err.to_string(),
            })?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(stdin_secret.as_bytes())
                .and_then(|()| stdin.write_all(b"\n"))
                .map_err(|err| SyncError::Command {
                    program: program.to_string(),
                    args: args.iter().map(|item| (*item).to_string()).collect(),
                    detail: format!("failed writing to stdin: {err}"),
                })?;
        }

        let status = child.wait().map_err(|err| SyncError::Command {
            program: program.to_string(),
            args: args.iter().map(|item| (*item).to_string()).collect(),
            detail: err.to_string(),
        })?;

        if status.success() {
            Ok(())
        } else {
            Err(SyncError::Command {
                program: program.to_string(),
                args: args.iter().map(|item| (*item).to_string()).collect(),
                detail: format!("exited with {status}"),
            })
        }
    }
}
