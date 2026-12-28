//! Composition root for the `gh-wait` CLI binary.
//!
//! Parses Parley-vous writer-owned flags and Wesley CLI arguments, constructs
//! the production adapters (`ParleyWriter`, `GhPullRequestAdapter`, `GhRunCli`,
//! `GhCommitCli`, `GhTagCli`, `OsClock`, `OsSignal`), dispatches to the pure
//! hexagonal wait orchestrators, and exits with the mapped status code.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::env;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use gh_wait_adapters::gh_poll::{GhCommitCli, GhRunCli, GhTagCli};
use gh_wait_adapters::gh_pr::GhPullRequestAdapter;
use gh_wait_adapters::os::{OsClock, OsSignal};
use gh_wait_adapters::parley::{
    DiscoveryMode, EXIT_STARTUP_FAILED, OutputMode, ParleyRunConfig, ParleyWriter, RunMode,
    StartupFailureRequest, StderrSink, StdoutSink, emit_startup_failure, parse_writer_flags,
};
use gh_wait_domain::wait::PrTarget;
use gh_wait_domain::{
    CommitTarget, ParleyDiagnostic, ParleySinkPort, RunTarget, TagTarget, wait_commit, wait_pr,
    wait_run, wait_tag,
};
use gh_wait_schema::{CliAction, CliArgs, TOOL, parse_cli};
use serde_json::{Value, json};

const DECLARED_COMMANDS: &[&str] = &["checks", "review", "run", "commit", "tag"];
const PKG_VERSION: &str = env!("CARGO_PKG_VERSION");

enum DispatchTarget {
    Pr(PrTarget),
    Run(RunTarget),
    Commit(CommitTarget),
    Tag(TagTarget),
}

struct ParsedCommand {
    command: String,
    target: DispatchTarget,
    resolved: Value,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    run().await
}

async fn run() -> ExitCode {
    let mut raw_args = env::args();
    let _bin = raw_args.next();
    let mut argv = vec![TOOL.to_owned()];
    argv.extend(raw_args);

    if argv.len() == 2 && matches!(argv.get(1).map(String::as_str), Some("--version" | "-V")) {
        return print_version(PKG_VERSION);
    }

    let env_map: BTreeMap<String, String> = env::vars().collect();
    let home = env_map.get("HOME").map(PathBuf::from);
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let secret_values = declared_secret_values(&env_map);

    let flags = parse_writer_flags(&argv, DECLARED_COMMANDS);
    let output_mode = if flags.human {
        OutputMode::Human
    } else {
        OutputMode::JsonLines
    };
    let run_mode = if flags.dry_run {
        RunMode::DryRun
    } else {
        RunMode::Execute
    };

    if let Some(discovery) = flags.discovery {
        return run_discovery(
            argv,
            flags.command.as_deref(),
            discovery,
            cwd,
            env_map,
            home,
            output_mode,
            run_mode,
        );
    }

    let Some(command_name) = flags.command else {
        return fail_startup(
            "startup.unknown_command",
            &format!(
                "no command named; commands are {}",
                DECLARED_COMMANDS.join(", ")
            ),
            &format!("name one of: {}", DECLARED_COMMANDS.join(", ")),
            output_mode,
            &secret_values,
        );
    };

    let parsed = match parse_and_validate_command(&command_name, &flags.command_args) {
        Ok(Some(cmd)) => cmd,
        Ok(None) => return print_version(PKG_VERSION),
        Err(message) => {
            return fail_startup(
                "startup.arguments_invalid",
                &format!("the arguments could not be interpreted: {message}"),
                "fix the arguments; see the command's --help",
                output_mode,
                &secret_values,
            );
        }
    };

    let mut config = ParleyRunConfig::new(argv, Some(parsed.command), parsed.resolved, cwd)
        .with_env(env_map)
        .with_output_mode(output_mode)
        .with_run_mode(run_mode);
    if let Some(home_dir) = home {
        config = config.with_home(home_dir);
    }

    let mut writer = match ParleyWriter::start(config, StdoutSink, StderrSink) {
        Ok(writer) => writer,
        Err(failure) => return ExitCode::from(failure.exit_code),
    };

    let signals = match OsSignal::install() {
        Ok(signals) => signals,
        Err(err) => {
            writer.error(&ParleyDiagnostic {
                code: "signal.install_failed".to_owned(),
                problem: format!("failed to install OS signal handlers: {err}"),
                remedy: Some("retry in a standard POSIX process environment".to_owned()),
                remedy_target: None,
                retryable: Some(false),
            });
            let status = writer.end(2);
            return ExitCode::from(status);
        }
    };

    let clock = OsClock::new();
    let exit_code = dispatch(parsed.target, &mut writer, &clock, &signals).await;
    ExitCode::from(exit_code)
}

#[expect(
    clippy::too_many_arguments,
    reason = "discovery entrypoint forwards validated process context directly into ParleyRunConfig"
)]
fn run_discovery(
    argv: Vec<String>,
    command: Option<&str>,
    discovery: DiscoveryMode,
    cwd: PathBuf,
    env_map: BTreeMap<String, String>,
    home: Option<PathBuf>,
    output_mode: OutputMode,
    run_mode: RunMode,
) -> ExitCode {
    let label = match discovery {
        DiscoveryMode::Schema => "schema",
        DiscoveryMode::Help => "help",
    };
    let resolved = match command {
        Some(cmd) => json!({ "discovery": label, "command": cmd }),
        None => json!({ "discovery": label }),
    };
    let mut config = ParleyRunConfig::new(argv, command.map(str::to_owned), resolved, cwd)
        .with_env(env_map)
        .with_output_mode(output_mode)
        .with_run_mode(run_mode)
        .with_discovery(discovery);
    if let Some(home_dir) = home {
        config = config.with_home(home_dir);
    }
    match ParleyWriter::start(config, StdoutSink, StderrSink) {
        Ok(mut writer) => ExitCode::from(writer.emit_discovery(discovery, command)),
        Err(failure) => ExitCode::from(failure.exit_code),
    }
}

fn parse_and_validate_command(
    command_name: &str,
    command_args: &[String],
) -> Result<Option<ParsedCommand>, String> {
    let mut tokens = Vec::with_capacity(command_args.len().saturating_add(1));
    tokens.push(command_name.to_owned());
    tokens.extend(command_args.iter().cloned());

    let action = parse_cli(&tokens).map_err(|err| err.message)?;
    match action {
        CliAction::Version { .. } => Ok(None),
        CliAction::Help { .. } => Err("pass --help before `--`".to_owned()),
        CliAction::Command(cli_args) => validate_cli_args(cli_args).map(Some),
    }
}

fn validate_cli_args(cli_args: CliArgs) -> Result<ParsedCommand, String> {
    match cli_args {
        CliArgs::Checks(args) => {
            let target = PrTarget::from_checks_args(&args).map_err(|err| err.to_string())?;
            let resolved = json!({
                "command": "checks",
                "url": target.url(),
                "repo": target.repo(),
                "number": target.number(),
                "head": target.head().as_str(),
                "timeout": target.timeout().as_secs(),
                "expect": target.expect(),
            });
            Ok(ParsedCommand {
                command: "checks".to_owned(),
                target: DispatchTarget::Pr(target),
                resolved,
            })
        }
        CliArgs::Review(args) => {
            let target = PrTarget::from_review_args(&args).map_err(|err| err.to_string())?;
            let resolved = json!({
                "command": "review",
                "url": target.url(),
                "repo": target.repo(),
                "number": target.number(),
                "head": target.head().as_str(),
                "by": target.reviewer_login().unwrap_or(""),
                "timeout": target.timeout().as_secs(),
            });
            Ok(ParsedCommand {
                command: "review".to_owned(),
                target: DispatchTarget::Pr(target),
                resolved,
            })
        }
        CliArgs::Run(args) => {
            let target = RunTarget::from_args(&args).map_err(|err| err.to_string())?;
            let resolved = json!({
                "command": "run",
                "url": target.url(),
                "repo": target.repo(),
                "runId": target.run_id(),
                "timeout": target.timeout().as_secs(),
                "intervalSeconds": target.interval().as_secs(),
            });
            Ok(ParsedCommand {
                command: "run".to_owned(),
                target: DispatchTarget::Run(target),
                resolved,
            })
        }
        CliArgs::Commit(args) => {
            let target = CommitTarget::from_args(&args).map_err(|err| err.to_string())?;
            let resolved = json!({
                "command": "commit",
                "repo": target.repo(),
                "owner": target.owner(),
                "name": target.name(),
                "sha": target.sha(),
                "timeout": target.timeout().as_secs(),
                "intervalSeconds": target.interval().as_secs(),
            });
            Ok(ParsedCommand {
                command: "commit".to_owned(),
                target: DispatchTarget::Commit(target),
                resolved,
            })
        }
        CliArgs::Tag(args) => {
            let target = TagTarget::from_args(&args).map_err(|err| err.to_string())?;
            let resolved = json!({
                "command": "tag",
                "repo": target.repo(),
                "owner": target.owner(),
                "name": target.name(),
                "tag": target.tag(),
                "timeout": target.timeout().as_secs(),
                "intervalSeconds": target.interval().as_secs(),
            });
            Ok(ParsedCommand {
                command: "tag".to_owned(),
                target: DispatchTarget::Tag(target),
                resolved,
            })
        }
        CliArgs::View(_) => Err("use the `gh-wait-view` binary for the terminal viewer".to_owned()),
    }
}

async fn dispatch(
    target: DispatchTarget,
    writer: &mut ParleyWriter<StdoutSink, StderrSink>,
    clock: &OsClock,
    signals: &OsSignal,
) -> u8 {
    match target {
        DispatchTarget::Pr(pr_target) => {
            let adapter = GhPullRequestAdapter::new();
            let report = wait_pr(writer, &pr_target, &adapter, clock, signals).await;
            adapter.flush_cleanups().await;
            report.exit_code
        }
        DispatchTarget::Run(run_target) => {
            let adapter = GhRunCli::new();
            wait_run(writer, &run_target, &adapter, clock, signals)
                .await
                .exit_code
        }
        DispatchTarget::Commit(commit_target) => {
            let adapter = GhCommitCli::new();
            wait_commit(writer, &commit_target, &adapter, clock, signals)
                .await
                .exit_code
        }
        DispatchTarget::Tag(tag_target) => {
            let adapter = GhTagCli::new();
            wait_tag(writer, &tag_target, &adapter, clock, signals)
                .await
                .exit_code
        }
    }
}

fn print_version(version: &str) -> ExitCode {
    let mut handle = io::stdout().lock();
    if writeln!(handle, "{TOOL} {version}").is_err() || handle.flush().is_err() {
        return ExitCode::from(4);
    }
    ExitCode::SUCCESS
}

fn fail_startup(
    code: &str,
    problem: &str,
    remedy: &str,
    output_mode: OutputMode,
    secret_values: &[String],
) -> ExitCode {
    let mut stderr = StderrSink;
    let failure = emit_startup_failure(
        &StartupFailureRequest {
            tool_name: TOOL,
            tool_version: PKG_VERSION,
            code,
            problem,
            remedy,
            now_ms: system_now_ms(),
            output_mode,
            declared_secret_values: secret_values,
        },
        &mut stderr,
    );
    let _ = EXIT_STARTUP_FAILED;
    ExitCode::from(failure.exit_code)
}

fn declared_secret_values(env_map: &BTreeMap<String, String>) -> Vec<String> {
    ["GH_TOKEN", "GITHUB_TOKEN"]
        .into_iter()
        .filter_map(|key| env_map.get(key))
        .filter(|val| !val.is_empty())
        .cloned()
        .collect()
}

fn system_now_ms() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    i64::try_from(millis).unwrap_or(i64::MAX)
}
