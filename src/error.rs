use std::error::Error;
use std::fmt;

// SyncError：统一封装配置解析、镜像引用规范校验与外部命令执行错误（单一职责）。
// 依赖：仅依赖标准库 fmt 与 error 抽象；不负责任何业务逻辑或进程退出决策。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncError {
    // 配置缺失或不合法
    Config(String),
    // 镜像引用或目标仓库参数不符合 OCI / Docker 规范
    Validation(String),
    // 文件读取失败
    Io(String),
    // 外部子进程（docker / gh）执行失败
    Command {
        program: String,
        args: Vec<String>,
        detail: String,
    },
    // 多镜像批量同步汇总存在失败项
    BatchFailed {
        succeeded: usize,
        failed: usize,
    },
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(msg) => write!(f, "Configuration error: {msg}"),
            Self::Validation(msg) => write!(f, "Validation error: {msg}"),
            Self::Io(msg) => write!(f, "I/O error: {msg}"),
            Self::Command {
                program,
                args,
                detail,
            } => {
                if args.is_empty() {
                    write!(f, "Command `{program}` failed: {detail}")
                } else {
                    write!(f, "Command `{program} {}` failed: {detail}", args.join(" "))
                }
            }
            Self::BatchFailed { succeeded, failed } => {
                write!(
                    f,
                    "Batch sync completed with errors ({succeeded} succeeded, {failed} failed)"
                )
            }
        }
    }
}

impl Error for SyncError {}
