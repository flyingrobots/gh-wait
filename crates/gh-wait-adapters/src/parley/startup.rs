//! Startup validation, `startup.failed` emission, and pre-bootstrap context setup.
//!
//! This module owns validating pre-bootstrap invariants (secret-free ULID
//! generation with 17-attempt placeholder fallback, secret-free session IDs,
//! command resolution, receipt reservation, and daily history opening) and
//! emitting schema-valid `parley-vous.startup.failed@1.0.0` lines (exit `3`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use gh_wait_domain::ParleyDiagnostic;
use gh_wait_schema::SchemaRef;
use serde_json::{Map, Value, json};

use crate::human::{format_local_eta, format_record_human};

use super::config::{LineSink, OutputMode, ParleyRunConfig};
use super::discovery::CommandSpec;
use super::history::{
    FileHistorySink, history_bookkeeping, history_days, open_history, resolve_history,
};
use super::location::{BookkeepingEntry, ChosenLocation, bookkeeping_for, choose_location};
use super::redact::{ScrubOptions, SecretNames, SecretSet, redact_argv, scrub_value};
use super::schema_check::is_startup_code;
use super::sha256::compute_inv;
use super::ulid::{PLACEHOLDER_RUN_ID, encode_ulid, os_random_bytes, read_valid_clock};

/// Process exit code for `startup.failed` before bootstrap.
pub const EXIT_STARTUP_FAILED: u8 = 3;

pub(super) const SCHEMA_STARTUP_FAILED: (&str, &str) = ("parley-vous.startup.failed", "1.0.0");

/// Structured startup failure emitted to stderr (`seq: 0`, exit status `3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupFailure {
    /// Always `3` ([`EXIT_STARTUP_FAILED`]).
    pub exit_code: u8,
    /// `parley-vous-startup-code` identifier.
    pub code: String,
    /// Scrubbed human-readable problem statement.
    pub problem: String,
    /// Actionable remedy.
    pub remedy: String,
    /// Run ID recorded on the `startup.failed` line (or [`PLACEHOLDER_RUN_ID`]).
    pub run_id: String,
}

/// Inputs for emitting a standalone `parley-vous.startup.failed@1.0.0` record
/// (`seq: 0`) before [`super::ParleyWriter::start`] runs.
#[derive(Debug, Clone)]
pub struct StartupFailureRequest<'a> {
    /// Tool name recorded on the startup failure line.
    pub tool_name: &'a str,
    /// Tool version string (`v`).
    pub tool_version: &'a str,
    /// `parley-vous-startup-code` identifier.
    pub code: &'a str,
    /// Plain-language description of why startup failed.
    pub problem: &'a str,
    /// Actionable next step for the operator.
    pub remedy: &'a str,
    /// POSIX-millisecond timestamp.
    pub now_ms: i64,
    /// Output rendering mode (`JsonLines` or `Human`).
    pub output_mode: OutputMode,
    /// Declared secret values to scrub from `problem` and `remedy`.
    pub declared_secret_values: &'a [String],
}

/// Emits a standalone `parley-vous.startup.failed@1.0.0` record (`seq: 0`) to
/// `stderr` when CLI validation fails before [`super::ParleyWriter::start`] runs.
pub fn emit_startup_failure<Err: LineSink>(
    request: &StartupFailureRequest<'_>,
    stderr: &mut Err,
) -> StartupFailure {
    let secrets = SecretSet::from_values(request.declared_secret_values.iter().map(String::as_str));
    let mut rng = os_random_bytes;
    let t = read_valid_clock(request.now_ms);
    let (run_id, unfree) = choose_run_id(&mut rng, t, &secrets);
    let effective_run = if unfree {
        PLACEHOLDER_RUN_ID.to_owned()
    } else {
        run_id
    };
    write_startup_failed_record(
        request.tool_name,
        request.tool_version,
        &effective_run,
        t,
        request.code,
        request.problem,
        request.remedy,
        request.output_mode,
        &secrets,
        stderr,
    )
}

#[derive(Debug)]
pub(super) enum HistoryState {
    Disabled,
    Active(FileHistorySink),
    Failed,
}

impl HistoryState {
    pub(super) fn active_path(&self) -> Option<&Path> {
        match self {
            Self::Active(sink) => Some(sink.path.as_path()),
            Self::Disabled | Self::Failed => None,
        }
    }

    pub(super) fn active_dir_and_name(&self) -> Option<(PathBuf, Option<String>)> {
        match self {
            Self::Active(sink) => Some((
                sink.dir.clone(),
                sink.path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned),
            )),
            Self::Disabled | Self::Failed => None,
        }
    }

    pub(super) fn close(&mut self) {
        if let Self::Active(sink) = self {
            sink.close();
        }
    }
}

pub(super) struct BootstrappedContext {
    pub(super) run_id: String,
    pub(super) session: Option<String>,
    pub(super) command_spec: Option<CommandSpec>,
    pub(super) secrets: SecretSet,
    pub(super) location: ChosenLocation,
    pub(super) history_state: HistoryState,
    pub(super) history_warning: Option<ParleyDiagnostic>,
    pub(super) history_window_days: u32,
    pub(super) resolved_scrubbed: Value,
    pub(super) argv_redacted: Vec<String>,
    pub(super) redacted_meta: Option<Value>,
    pub(super) inv: Option<String>,
    pub(super) bookkeeping: Vec<BookkeepingEntry>,
}

struct IdentityChecks {
    run_id: String,
    session: Option<String>,
    command_spec: Option<CommandSpec>,
    all_secret_names: SecretNames,
    secrets: SecretSet,
}

pub(super) fn prepare_run_context<Err: LineSink>(
    config: &mut ParleyRunConfig,
    stderr: &mut Err,
) -> Result<BootstrappedContext, StartupFailure> {
    let identity = validate_identity(config, stderr)?;
    let now = read_valid_clock((config.clock)());

    if !config.cwd.is_absolute() {
        let resolved = fs::canonicalize(&config.cwd).or_else(|_| std::path::absolute(&config.cwd));
        match resolved {
            Ok(abs) => config.cwd = abs,
            Err(err) => {
                return Err(write_startup_failed_record(
                    &config.tool.name,
                    &config.tool.version,
                    &identity.run_id,
                    now,
                    "startup.receipt_unavailable",
                    &format!(
                        "could not resolve relative working directory {} to an absolute path: {err}",
                        config.cwd.display()
                    ),
                    "pass an absolute working directory or run from an accessible current directory",
                    config.output_mode,
                    &identity.secrets,
                    stderr,
                ));
            }
        }
    }

    let location = match choose_location(
        &config.cwd,
        &identity.run_id,
        &config.env,
        config.home.as_deref(),
        &identity.secrets,
    ) {
        Ok(loc) => loc,
        Err(fail) => {
            return Err(write_startup_failed_record(
                &config.tool.name,
                &config.tool.version,
                &identity.run_id,
                now,
                fail.code,
                &fail.problem,
                &fail.remedy,
                config.output_mode,
                &identity.secrets,
                stderr,
            ));
        }
    };

    let (mut history_state, history_warning, history_window_days) =
        match resolve_history(&config.env, config.home.as_deref(), now) {
            Some(plan) => match open_history(&plan, &identity.secrets) {
                Ok(sink) => (HistoryState::Active(sink), None, plan.days),
                Err(warn) => (
                    HistoryState::Disabled,
                    Some(warn),
                    history_days(&config.env),
                ),
            },
            None => (HistoryState::Disabled, None, history_days(&config.env)),
        };

    if !config.resolved.is_object() {
        drop(location.file);
        let _ = fs::remove_file(&location.receipt_path);
        history_state.close();
        return Err(write_startup_failed_record(
            &config.tool.name,
            &config.tool.version,
            &identity.run_id,
            now,
            "startup.arguments_invalid",
            "the arguments could not be interpreted: resolved is not an object once written as JSON",
            "fix the arguments; see the command's --help",
            config.output_mode,
            &identity.secrets,
            stderr,
        ));
    }

    Ok(assemble_context(
        config,
        identity,
        location,
        history_state,
        history_warning,
        history_window_days,
    ))
}

fn validate_identity<Err: LineSink>(
    config: &mut ParleyRunConfig,
    stderr: &mut Err,
) -> Result<IdentityChecks, StartupFailure> {
    let now = || read_valid_clock((config.clock)());
    let all_secret_names = SecretNames::classify(
        config
            .tool
            .commands
            .iter()
            .flat_map(|cmd| cmd.secrets.iter().map(String::as_str)),
    );
    let secrets = SecretSet::collect(&config.argv, &all_secret_names, &config.env);

    let (run_id, unfree) = choose_run_id(&mut config.ulid_bytes, now(), &secrets);
    if unfree {
        return Err(write_startup_failed_record(
            &config.tool.name,
            &config.tool.version,
            PLACEHOLDER_RUN_ID,
            now(),
            "startup.secret_in_path",
            "no run id free of a declared secret value could be chosen",
            "do not pass a value this short as a declared secret",
            config.output_mode,
            &secrets,
            stderr,
        ));
    }

    let session = config
        .session
        .clone()
        .or_else(|| config.env.get("PARLEY_VOUS_SESSION").cloned())
        .filter(|val| !val.is_empty());
    if let Some(ref sess) = session
        && secrets.carries_declared(sess)
    {
        return Err(write_startup_failed_record(
            &config.tool.name,
            &config.tool.version,
            &run_id,
            now(),
            "startup.secret_in_identity",
            "the session id contains a declared secret value and cannot be printed",
            "supply a session id that does not contain the secret",
            config.output_mode,
            &secrets,
            stderr,
        ));
    }

    let command_spec = config
        .command
        .as_deref()
        .and_then(|name| config.tool.command(name))
        .cloned();
    if command_spec.is_none() && config.discovery.is_none() {
        let names = config.tool.command_names().join(", ");
        return Err(write_startup_failed_record(
            &config.tool.name,
            &config.tool.version,
            &run_id,
            now(),
            "startup.unknown_command",
            &format!("no command named; commands are {names}"),
            &format!("name one of: {names}"),
            config.output_mode,
            &secrets,
            stderr,
        ));
    }

    Ok(IdentityChecks {
        run_id,
        session,
        command_spec,
        all_secret_names,
        secrets,
    })
}

fn assemble_context(
    config: &ParleyRunConfig,
    identity: IdentityChecks,
    location: ChosenLocation,
    history_state: HistoryState,
    history_warning: Option<ParleyDiagnostic>,
    history_window_days: u32,
) -> BootstrappedContext {
    let mut resolved_pointers = Vec::new();
    let resolved_scrubbed = scrub_value(
        &config.resolved,
        &identity.secrets,
        ScrubOptions::TOOL_PAYLOAD,
        &mut resolved_pointers,
    );
    let (argv_redacted, argv_indexes) = redact_argv(
        &config.argv,
        &identity.secrets,
        &identity.all_secret_names.flags,
    );
    let present_env: Vec<String> = identity
        .all_secret_names
        .env
        .iter()
        .filter(|name| config.env.contains_key(*name))
        .map(|name| {
            identity
                .secrets
                .replace_all(name)
                .unwrap_or_else(|| name.clone())
        })
        .collect();
    let redacted_meta = build_head_redacted(&argv_indexes, &resolved_pointers, &present_env);
    let inv = if config.discovery.is_none() {
        identity.command_spec.as_ref().map(|cmd| {
            compute_inv(
                &config.tool.name,
                &config.tool.version,
                &cmd.name,
                &resolved_scrubbed,
            )
        })
    } else {
        None
    };

    let mut bookkeeping = bookkeeping_for(&config.cwd, &config.env, config.home.as_deref());
    if let HistoryState::Active(ref sink) = history_state {
        bookkeeping.extend(history_bookkeeping(&sink.dir, &sink.path));
    }

    BootstrappedContext {
        run_id: identity.run_id,
        session: identity.session,
        command_spec: identity.command_spec,
        secrets: identity.secrets,
        location,
        history_state,
        history_warning,
        history_window_days,
        resolved_scrubbed,
        argv_redacted,
        redacted_meta,
        inv,
        bookkeeping,
    }
}

fn choose_run_id(
    rng: &mut dyn FnMut(&mut [u8; 16]) -> io::Result<()>,
    time_ms: i64,
    secrets: &SecretSet,
) -> (String, bool) {
    let mut last_id = PLACEHOLDER_RUN_ID.to_owned();
    for _ in 0..17 {
        let mut bytes = [0_u8; 16];
        if rng(&mut bytes).is_err() {
            return (PLACEHOLDER_RUN_ID.to_owned(), true);
        }
        last_id = encode_ulid(time_ms, bytes);
        if !secrets.carries_declared(&last_id) {
            return (last_id, false);
        }
    }
    (last_id, true)
}

#[expect(
    clippy::too_many_arguments,
    reason = "startup failure helper formats all required parley-vous.startup.failed fields"
)]
fn write_startup_failed_record<Err: LineSink>(
    tool_name: &str,
    tool_version: &str,
    run_id: &str,
    t: i64,
    code: &str,
    problem: &str,
    remedy: &str,
    output_mode: OutputMode,
    secrets: &SecretSet,
    stderr: &mut Err,
) -> StartupFailure {
    let valid_code = if is_startup_code(code) {
        code.to_owned()
    } else {
        "startup.arguments_invalid".to_owned()
    };
    let clean_problem = secrets
        .replace_all(problem)
        .unwrap_or_else(|| problem.to_owned());
    let non_empty_problem = if clean_problem.is_empty() {
        "startup failed".to_owned()
    } else {
        clean_problem
    };
    let clean_remedy = secrets
        .replace_all(remedy)
        .unwrap_or_else(|| remedy.to_owned());

    let mut body = Map::new();
    body.insert("tool".to_owned(), Value::String(tool_name.to_owned()));
    body.insert("v".to_owned(), Value::String(tool_version.to_owned()));
    body.insert("code".to_owned(), Value::String(valid_code.clone()));
    body.insert(
        "problem".to_owned(),
        Value::String(non_empty_problem.clone()),
    );
    if !clean_remedy.is_empty() {
        body.insert("remedy".to_owned(), Value::String(clean_remedy.clone()));
    }
    let record = build_envelope("startup.failed", t, 0, run_id, SCHEMA_STARTUP_FAILED, body);
    let json_line = serialize_json_line(&record);
    let rendered = match output_mode {
        OutputMode::JsonLines => json_line,
        OutputMode::Human => {
            let raw = json_line.strip_suffix('\n').unwrap_or(&json_line);
            format_record_human(&record, raw, &format_local_eta)
        }
    };
    let _ = stderr.write_line(&rendered);

    StartupFailure {
        exit_code: EXIT_STARTUP_FAILED,
        code: valid_code,
        problem: non_empty_problem,
        remedy: clean_remedy,
        run_id: run_id.to_owned(),
    }
}

fn build_head_redacted(
    argv_indexes: &[usize],
    resolved_pointers: &[String],
    present_env: &[String],
) -> Option<Value> {
    let mut map = Map::new();
    if !argv_indexes.is_empty() {
        map.insert(
            "argv".to_owned(),
            Value::Array(
                argv_indexes
                    .iter()
                    .map(|&idx| Value::Number(idx.into()))
                    .collect(),
            ),
        );
    }
    if !resolved_pointers.is_empty() {
        map.insert(
            "resolved".to_owned(),
            Value::Array(
                resolved_pointers
                    .iter()
                    .cloned()
                    .map(Value::String)
                    .collect(),
            ),
        );
    }
    if !present_env.is_empty() {
        map.insert(
            "env".to_owned(),
            Value::Array(present_env.iter().cloned().map(Value::String).collect()),
        );
    }
    if map.is_empty() {
        None
    } else {
        Some(Value::Object(map))
    }
}

pub(super) fn build_envelope(
    event: &str,
    t: i64,
    seq: i64,
    run_id: &str,
    schema_ref: (&str, &str),
    mut body: Map<String, Value>,
) -> Value {
    let mut out = Map::new();
    out.insert("event".to_owned(), Value::String(event.to_owned()));
    out.insert("t".to_owned(), Value::Number(t.into()));
    out.insert("seq".to_owned(), Value::Number(seq.into()));
    out.insert("run".to_owned(), Value::String(run_id.to_owned()));
    for (key, value) in core::mem::take(&mut body) {
        if !matches!(key.as_str(), "event" | "t" | "seq" | "run" | "_schema") {
            out.insert(key, value);
        }
    }
    let schema_obj = SchemaRef {
        id: schema_ref.0.to_owned(),
        version: schema_ref.1.to_owned(),
    };
    out.insert(
        "_schema".to_owned(),
        serde_json::to_value(schema_obj).unwrap_or_else(|_| {
            json!({
                "id": schema_ref.0,
                "version": schema_ref.1,
            })
        }),
    );
    Value::Object(out)
}

pub(super) fn serialize_json_line(record: &Value) -> String {
    let mut text = serde_json::to_string(record).unwrap_or_else(|_| "{}".to_owned());
    text.push('\n');
    text
}
