mod config;
mod error;
mod gh;
mod manifest;
mod reference;
mod runner;
mod sync;

use std::env;
use std::process::ExitCode;

use crate::config::{AppCommand, VERSION, help_text, parse_cli_and_env};
use crate::gh::GhDispatcher;
use crate::runner::ProcessRunner;
use crate::sync::SyncEngine;

// execute_app：应用程序顶层协调函数，负责将解析后的命令委托给对应领域服务（单一职责）。
// 依赖：config、sync::SyncEngine、gh::GhDispatcher 与 runner::ProcessRunner；不混杂底层协议解析。
fn execute_app() -> Result<(), error::SyncError> {
    match parse_cli_and_env(env::args())? {
        AppCommand::Help => {
            print!("{}", help_text());
            Ok(())
        }
        AppCommand::Version => {
            println!("docker-sync {VERSION}");
            Ok(())
        }
        AppCommand::Sync(sync_cfg) => {
            let runner = ProcessRunner;
            let engine = SyncEngine::new(&runner);
            engine.execute(&sync_cfg).map(|_| ())
        }
        AppCommand::Dispatch(dispatch_cfg) => {
            let runner = ProcessRunner;
            let dispatcher = GhDispatcher::new(&runner);
            dispatcher.dispatch(&dispatch_cfg)
        }
    }
}

fn main() -> ExitCode {
    if let Err(err) = execute_app() {
        eprintln!("Error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
