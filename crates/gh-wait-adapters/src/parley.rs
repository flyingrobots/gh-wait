//! Schema-validated Parley-vous NDJSON writer adapter behind [`ParleySinkPort`].
//!
//! This module owns the Option B Parley-vous writer specified in ADR-0001:
//!
//! - 26-character uppercase Crockford Base32 ULID run IDs and monotonic `seq`
//! - `run` bootstrap (`seq: 0`, stdout only), `receipt.head` (`seq: 1`),
//!   `result` (`gh-wait.snapshot@1.1.0`), `error`, `warning`, `redaction`,
//!   `receipt.step`, `command`, `schema`, `end`, and `startup.failed` (exit `3`)
//! - Per-run receipt storage (`.parley-vous/.gitignore` hygiene + XDG state
//!   fallback) and 100-run per-tool retention (skipped under `--dry-run`)
//! - Daily `PARLEY_VOUS_HISTORY` JSONL mirroring with whole-line `O_APPEND`
//!   writes and failure isolation
//! - Two-layer secret redaction (declared env/flags + `@flyingrobots/secret-shapes@0.1.0`)
//!   with post-redaction schema-conflict refusal (exit `4`)
//! - Required-sink failure latching (exit `4`) and `--human` / `--humanize` prose mode

mod config;
mod discovery;
mod history;
mod location;
mod redact;
mod retention;
mod schema_check;
mod secret_shapes;
mod sha256;
mod startup;
mod ulid;

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use gh_wait_domain::{ParleyDiagnostic, ParleySinkPort, SnapshotPayload};
use gh_wait_schema::{GhWaitSnapshot, SNAPSHOT_SCHEMA_REF, snapshot_schema_ref};
use serde_json::{Map, Value, json};

use crate::human::{format_local_eta, format_local_eta_with_offset, format_record_human};
use config::ClockFn;
use discovery::schema_document;
use history::retain_history;
use location::BookkeepingEntry;
use redact::{REDACTED, ScrubOptions, SecretSet, scrub_pointer, scrub_value};
use retention::run_receipt_retention;
use schema_check::{
    is_parley_code, validate_error_payload, validate_snapshot_payload, validate_step_payload,
};
use startup::{
    HistoryState, SCHEMA_STARTUP_FAILED, build_envelope, prepare_run_context, serialize_json_line,
};
use ulid::read_valid_clock;

pub use config::{
    BufferSink, LineSink, OutputMode, ParleyRunConfig, RunMode, StderrSink, StdoutSink,
};
pub use discovery::{
    CommandEffectsSpec, CommandSpec, DiscoveryMode, ParsedWriterFlags, ToolSpec, gh_wait_tool_spec,
    parse_writer_flags,
};
pub use history::{HISTORY_DAYS_ENV, HISTORY_DEFAULT_DAYS, HISTORY_ENV, HISTORY_MAX_DAYS};
pub use redact::redact_secret_shapes;
pub use retention::{DEFAULT_RETENTION_COUNT, INCOMPLETE_GRACE_MS};
pub use startup::{
    EXIT_STARTUP_FAILED, StartupFailure, StartupFailureRequest, emit_startup_failure,
};
pub use ulid::{MAX_ULID_TIME, PLACEHOLDER_RUN_ID, is_valid_ulid};

/// Process exit code for required-sink failure or post-redaction schema refusal.
pub const EXIT_PROTOCOL_FAILED: u8 = 4;

/// Literal replacement marker emitted wherever a secret span is scrubbed.
pub const REDACTED_MARKER: &str = REDACTED;

const SCHEMA_BOOTSTRAP: (&str, &str) = ("parley-vous.run.bootstrap", "1.0.0");
const SCHEMA_HEAD: (&str, &str) = ("parley-vous.receipt.head", "1.0.0");
const SCHEMA_STEP: (&str, &str) = ("parley-vous.receipt.step", "1.0.0");
const SCHEMA_ERROR: (&str, &str) = ("parley-vous.error", "1.0.0");
const SCHEMA_WARNING: (&str, &str) = ("parley-vous.warning", "1.0.0");
const SCHEMA_END: (&str, &str) = ("parley-vous.end", "1.0.0");
const SCHEMA_REDACTION: (&str, &str) = ("parley-vous.redaction", "1.0.0");
const SCHEMA_COMMAND: (&str, &str) = ("parley-vous.command", "1.0.0");
const SCHEMA_SCHEMA: (&str, &str) = ("parley-vous.schema", "1.0.0");

const REDACTION_CONFLICT_CODE: &str = "redaction.schema_conflict";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SinkKind {
    Stdout,
    Stderr,
    Receipt,
}

#[derive(Debug)]
struct DeferredSinkFailure {
    sink: SinkKind,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunPhase {
    Open,
    Ended(u8),
}

/// Concrete Parley-vous writer implementing [`ParleySinkPort`].
pub struct ParleyWriter<Out: LineSink, Err: LineSink> {
    tool: ToolSpec,
    run_id: String,
    receipt_path: PathBuf,
    receipt_file: Option<File>,
    history: HistoryState,
    bookkeeping: Vec<BookkeepingEntry>,
    stdout: Out,
    stderr: Err,
    output_mode: OutputMode,
    local_eta_offset: Option<(i32, String)>,
    secrets: SecretSet,
    clock: ClockFn,
    seq: i64,
    phase: RunPhase,
    error_reported: bool,
    redacted_any: bool,
    failed_sinks: BTreeSet<SinkKind>,
    output_refused: bool,
    deferred_failures: Vec<DeferredSinkFailure>,
}

impl<Out: LineSink, Err: LineSink> ParleyWriter<Out, Err> {
    /// Bootstraps a Parley-vous run, writes `run` (`seq: 0`) and `receipt.head`
    /// (`seq: 1`), emits any location/history warnings, and runs receipt and
    /// daily history retention.
    ///
    /// # Errors
    ///
    /// Emits a single `parley-vous.startup.failed@1.0.0` record on `stderr`
    /// and returns [`StartupFailure`] (with `exit_code == 3`) when startup
    /// preconditions fail.
    pub fn start(
        mut config: ParleyRunConfig,
        stdout: Out,
        mut stderr: Err,
    ) -> Result<Self, StartupFailure> {
        let ctx = prepare_run_context(&mut config, &mut stderr)?;
        let dry_run = config.run_mode == RunMode::DryRun;
        let head_redacted = ctx.redacted_meta.is_some();
        let receipt_dir = ctx.location.receipt_dir.clone();
        let retention_count = config.tool.retention_count;
        let tool_name = config.tool.name.clone();

        let mut writer = Self {
            tool: config.tool,
            run_id: ctx.run_id,
            receipt_path: ctx.location.receipt_path,
            receipt_file: Some(ctx.location.file),
            history: ctx.history_state,
            bookkeeping: ctx.bookkeeping.clone(),
            stdout,
            stderr,
            output_mode: config.output_mode,
            local_eta_offset: config.local_eta_offset,
            secrets: ctx.secrets,
            clock: config.clock,
            seq: -1,
            phase: RunPhase::Open,
            error_reported: false,
            redacted_any: head_redacted,
            failed_sinks: BTreeSet::new(),
            output_refused: false,
            deferred_failures: Vec::new(),
        };

        writer.emit_bootstrap(ctx.inv.as_deref(), ctx.session.as_deref(), dry_run);
        writer.emit_head(HeadFields {
            inv: ctx.inv.as_deref(),
            session: ctx.session.as_deref(),
            argv: &ctx.argv_redacted,
            resolved: &ctx.resolved_scrubbed,
            redacted: ctx.redacted_meta,
            effects: ctx.command_spec.as_ref().map(|cmd| &cmd.effects),
            bookkeeping: &ctx.bookkeeping,
            dry_run,
        });
        writer.flush_deferred_failures();
        writer.run_post_head_housekeeping(
            ctx.location.warning.as_ref(),
            ctx.history_warning.as_ref(),
            &receipt_dir,
            &tool_name,
            retention_count,
            ctx.history_window_days,
            dry_run,
        );

        Ok(writer)
    }

    /// Returns the 26-character Crockford Base32 ULID assigned to this run.
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Returns the absolute path of this run's per-run receipt file.
    pub fn receipt_path(&self) -> &Path {
        &self.receipt_path
    }

    /// Returns the active daily history segment path when history is enabled.
    pub fn history_path(&self) -> Option<&Path> {
        self.history.active_path()
    }

    /// Returns `true` once `end` has been emitted.
    pub fn is_ended(&self) -> bool {
        matches!(self.phase, RunPhase::Ended(_))
    }

    /// Returns `true` if any required sink (`stdout`, `stderr`, `receipt`) failed.
    pub fn sink_failed(&self) -> bool {
        !self.failed_sinks.is_empty()
    }

    /// Returns `true` if a tool record was refused due to a post-redaction schema conflict.
    pub fn redaction_refused(&self) -> bool {
        self.output_refused
    }

    /// Consumes the writer and returns the underlying stdout and stderr sinks.
    pub fn into_sinks(self) -> (Out, Err) {
        (self.stdout, self.stderr)
    }

    /// Emits a `parley-vous.warning@1.0.0` record on stderr and receipt.
    pub fn warning(&mut self, diagnostic: &ParleyDiagnostic) {
        if self.is_ended() {
            return;
        }
        let body = build_diagnostic_body(diagnostic, false);
        self.emit_tool_or_writer_record(
            "warning",
            SCHEMA_WARNING,
            &body,
            EmitTargets::STDERR_AND_RECEIPT,
            false,
            &[],
            false,
        );
    }

    /// Emits a `parley-vous.receipt.step@1.0.0` record to receipt (+ history).
    pub fn step(&mut self, decision: &str, because: &str, detail: Option<Value>) {
        if self.is_ended() {
            return;
        }
        let mut body = Map::new();
        body.insert("decision".to_owned(), Value::String(decision.to_owned()));
        body.insert("because".to_owned(), Value::String(because.to_owned()));
        if let Some(det) = detail
            && det.is_object()
        {
            body.insert("detail".to_owned(), det);
        }
        self.emit_tool_or_writer_record(
            "receipt.step",
            SCHEMA_STEP,
            &Value::Object(body),
            EmitTargets::RECEIPT_ONLY,
            false,
            &[],
            false,
        );
    }

    /// Emits `parley-vous.command@1.0.0` and `parley-vous.schema@1.0.0`
    /// discovery records for `--schema` or `--help` and closes the run with `0`.
    pub fn emit_discovery(&mut self, mode: DiscoveryMode, command_filter: Option<&str>) -> u8 {
        if let RunPhase::Ended(code) = self.phase {
            return code;
        }
        let commands: Vec<CommandSpec> = match (mode, command_filter) {
            (DiscoveryMode::Help, Some(name)) => self
                .tool
                .command(name)
                .cloned()
                .map_or_else(|| self.tool.commands.clone(), |spec| vec![spec]),
            _ => self.tool.commands.clone(),
        };

        let emits_refs = vec![
            json!({ "id": SNAPSHOT_SCHEMA_REF.0, "version": SNAPSHOT_SCHEMA_REF.1 }),
            json!({ "id": SCHEMA_ERROR.0, "version": SCHEMA_ERROR.1 }),
            json!({ "id": SCHEMA_STARTUP_FAILED.0, "version": SCHEMA_STARTUP_FAILED.1 }),
        ];

        for cmd in &commands {
            let body = json!({
                "name": cmd.name,
                "intent": cmd.intent,
                "effects": {
                    "reads": cmd.effects.reads,
                    "writes": cmd.effects.writes,
                    "network": cmd.effects.network,
                    "idempotent": cmd.effects.idempotent,
                    "bookkeeping": self.bookkeeping,
                },
                "secrets": cmd.secrets,
                "emits": emits_refs,
            });
            self.emit_tool_or_writer_record(
                "command",
                SCHEMA_COMMAND,
                &body,
                EmitTargets::STDOUT_AND_RECEIPT,
                true,
                &[],
                false,
            );
        }

        let mut schema_pairs: Vec<(&str, &str)> =
            vec![SNAPSHOT_SCHEMA_REF, SCHEMA_ERROR, SCHEMA_STARTUP_FAILED];
        if mode == DiscoveryMode::Schema {
            for &(id, ver, _) in discovery::PINNED_WRITER_SCHEMAS {
                if !schema_pairs.contains(&(id, ver)) {
                    schema_pairs.push((id, ver));
                }
            }
        }

        for (id, version) in schema_pairs {
            if let Some(doc) = schema_document(id, version) {
                let body = json!({
                    "id": id,
                    "version": version,
                    "schema": doc,
                });
                self.emit_tool_or_writer_record(
                    "schema",
                    SCHEMA_SCHEMA,
                    &body,
                    EmitTargets::STDOUT_AND_RECEIPT,
                    true,
                    &["schema"],
                    false,
                );
            }
        }

        self.end(0)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "post-head housekeeping runs warnings, receipt retention, and history retention in protocol order"
    )]
    fn run_post_head_housekeeping(
        &mut self,
        location_warning: Option<&ParleyDiagnostic>,
        history_warning: Option<&ParleyDiagnostic>,
        receipt_dir: &Path,
        tool_name: &str,
        retention_count: usize,
        history_window_days: u32,
        dry_run: bool,
    ) {
        if self.sink_failed() {
            return;
        }
        if let Some(warn) = location_warning {
            self.emit_writer_warning(warn);
        }
        if let Some(warn) = history_warning {
            self.emit_writer_warning(warn);
        }
        if let Some(step) = run_receipt_retention(
            receipt_dir,
            &self.run_id,
            tool_name,
            retention_count,
            dry_run,
            self.now(),
        ) {
            self.emit_writer_step(&step.decision, &step.because, step.detail);
        }
        self.run_history_retention(history_window_days, dry_run);
    }

    fn run_history_retention(&mut self, history_window_days: u32, dry_run: bool) {
        let Some((hist_dir, open_name)) = self.history.active_dir_and_name() else {
            return;
        };
        let segments = retain_history(
            &hist_dir,
            history_window_days,
            self.now(),
            dry_run,
            open_name.as_deref(),
        );
        if segments.is_empty() {
            return;
        }
        let count = segments.len();
        let detail = json!({ "segments": segments });
        if dry_run {
            self.emit_writer_step(
                &format!("history retention: would delete {count} segment(s)"),
                &format!(
                    "the shared history stream keeps {history_window_days} daily segment(s), today's included; a dry run performs no retention deletion (§4.3)"
                ),
                Some(detail),
            );
        } else {
            self.emit_writer_step(
                &format!("history retention: deleted {count} segment(s)"),
                &format!(
                    "the shared history stream keeps {history_window_days} daily segment(s), today's included; older segments are deleted whole, since an append-only file with concurrent writers cannot be rewritten safely (§5.1, §8)"
                ),
                Some(detail),
            );
        }
    }

    fn now(&self) -> i64 {
        read_valid_clock((self.clock)())
    }

    fn next_seq(&mut self) -> i64 {
        self.seq = self.seq.saturating_add(1);
        self.seq
    }

    fn emit_bootstrap(&mut self, inv: Option<&str>, session: Option<&str>, dry_run: bool) {
        let mut paths = Map::new();
        paths.insert(
            "receipt".to_owned(),
            Value::String(self.receipt_path.display().to_string()),
        );
        if let Some(hist_path) = self.history.active_path() {
            paths.insert(
                "history".to_owned(),
                Value::String(hist_path.display().to_string()),
            );
        }

        let mut body = Map::new();
        body.insert("tool".to_owned(), Value::String(self.tool.name.clone()));
        body.insert("v".to_owned(), Value::String(self.tool.version.clone()));
        if let Some(inv_id) = inv {
            body.insert("inv".to_owned(), Value::String(inv_id.to_owned()));
        }
        if let Some(sess) = session {
            body.insert("session".to_owned(), Value::String(sess.to_owned()));
        }
        body.insert("paths".to_owned(), Value::Object(paths));
        if dry_run {
            body.insert("dry_run".to_owned(), Value::Bool(true));
        }

        self.emit_tool_or_writer_record(
            "run",
            SCHEMA_BOOTSTRAP,
            &Value::Object(body),
            EmitTargets::STDOUT_ONLY,
            true,
            &[],
            true,
        );
    }

    fn emit_head(&mut self, fields: HeadFields<'_>) {
        let effects_val = match fields.effects {
            Some(eff) => json!({
                "reads": eff.reads,
                "writes": eff.writes,
                "network": eff.network,
                "idempotent": eff.idempotent,
                "bookkeeping": fields.bookkeeping,
            }),
            None => json!({
                "reads": [],
                "writes": [],
                "network": false,
                "idempotent": true,
                "bookkeeping": fields.bookkeeping,
            }),
        };

        let mut body = Map::new();
        body.insert("tool".to_owned(), Value::String(self.tool.name.clone()));
        body.insert("v".to_owned(), Value::String(self.tool.version.clone()));
        if let Some(inv_id) = fields.inv {
            body.insert("inv".to_owned(), Value::String(inv_id.to_owned()));
        }
        if let Some(sess) = fields.session {
            body.insert("session".to_owned(), Value::String(sess.to_owned()));
        }
        body.insert(
            "argv".to_owned(),
            Value::Array(fields.argv.iter().cloned().map(Value::String).collect()),
        );
        body.insert("resolved".to_owned(), fields.resolved.clone());
        if let Some(redacted) = fields.redacted {
            body.insert("redacted".to_owned(), redacted);
        }
        body.insert("inputs".to_owned(), Value::Array(Vec::new()));
        body.insert("effects".to_owned(), effects_val);
        if fields.dry_run {
            body.insert("dry_run".to_owned(), Value::Bool(true));
        }

        self.emit_tool_or_writer_record(
            "receipt.head",
            SCHEMA_HEAD,
            &Value::Object(body),
            EmitTargets::RECEIPT_ONLY,
            true,
            &["redacted", "resolved"],
            false,
        );
    }

    fn emit_writer_warning(&mut self, diagnostic: &ParleyDiagnostic) {
        let body = build_diagnostic_body(diagnostic, false);
        self.emit_tool_or_writer_record(
            "warning",
            SCHEMA_WARNING,
            &body,
            EmitTargets::STDERR_AND_RECEIPT,
            true,
            &[],
            false,
        );
    }

    fn emit_stderr_only_warning(&mut self, diagnostic: &ParleyDiagnostic) {
        let body = build_diagnostic_body(diagnostic, false);
        self.emit_tool_or_writer_record(
            "warning",
            SCHEMA_WARNING,
            &body,
            EmitTargets {
                stdout: false,
                stderr: true,
                receipt: false,
            },
            true,
            &[],
            false,
        );
    }

    fn emit_writer_step(&mut self, decision: &str, because: &str, detail: Option<Value>) {
        let mut body = Map::new();
        body.insert("decision".to_owned(), Value::String(decision.to_owned()));
        body.insert("because".to_owned(), Value::String(because.to_owned()));
        if let Some(det) = detail
            && det.is_object()
        {
            body.insert("detail".to_owned(), det);
        }
        self.emit_tool_or_writer_record(
            "receipt.step",
            SCHEMA_STEP,
            &Value::Object(body),
            EmitTargets::RECEIPT_ONLY,
            true,
            &[],
            false,
        );
    }

    fn emit_redaction_event(&mut self, in_seq: i64, pointer: &str) {
        self.redacted_any = true;
        let seq = self.next_seq();
        let t = self.now();
        let mut body = Map::new();
        body.insert("in".to_owned(), Value::Number(in_seq.into()));
        body.insert("at".to_owned(), Value::String(pointer.to_owned()));
        let record = build_envelope("redaction", t, seq, &self.run_id, SCHEMA_REDACTION, body);
        let line = serialize_json_line(&record);
        let _ = self.write_sink(SinkKind::Receipt, &line, false);
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal record emitter keeps all framing invariants in one place"
    )]
    fn emit_tool_or_writer_record(
        &mut self,
        event: &str,
        schema_ref: (&str, &str),
        body: &Value,
        targets: EmitTargets,
        writer_built: bool,
        verbatim_top_keys: &'static [&'static str],
        defer_failures: bool,
    ) -> Option<i64> {
        let mut found = Vec::new();
        let scrub_opts = if writer_built {
            ScrubOptions::writer_record(verbatim_top_keys)
        } else {
            ScrubOptions::TOOL_PAYLOAD
        };
        let scrubbed = scrub_value(body, &self.secrets, scrub_opts, &mut found);

        if !writer_built && !found.is_empty() {
            let conflict_pointers = detect_redaction_conflict(schema_ref, body, &scrubbed);
            if !conflict_pointers.is_empty() {
                self.emit_redaction_conflict(event, schema_ref, &found, &conflict_pointers);
                return None;
            }
        }

        let seq = self.next_seq();
        let t = self.now();
        let body_map = match scrubbed {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        let record = build_envelope(event, t, seq, &self.run_id, schema_ref, body_map);
        let json_line = serialize_json_line(&record);

        if targets.stdout {
            let text = self.format_stream_output(&record, &json_line);
            if !text.is_empty() {
                let _ = self.write_sink(SinkKind::Stdout, &text, true);
            }
        }
        if targets.stderr {
            let text = self.format_stream_output(&record, &json_line);
            if !text.is_empty() {
                let _ = self.write_sink(SinkKind::Stderr, &text, true);
            }
        }
        if targets.receipt {
            let _ = self.write_sink(SinkKind::Receipt, &json_line, true);
        }
        if !defer_failures {
            self.flush_deferred_failures();
        }

        let unique_pointers: BTreeSet<String> = found.into_iter().collect();
        if !unique_pointers.is_empty() {
            self.redacted_any = true;
        }
        // `parley-vous.redaction@1.0.0` requires `in >= 1`, and the receipt must
        // begin with `receipt.head` (`seq: 1`). Bootstrap (`seq: 0`) is stdout-only
        // and its redacted fields are recorded on `receipt.head` (`seq: 1`).
        if seq >= 1 {
            for pointer in unique_pointers {
                self.emit_redaction_event(seq, &pointer);
            }
        }
        Some(seq)
    }

    fn emit_redaction_conflict(
        &mut self,
        event: &str,
        schema_ref: (&str, &str),
        redacted_pointers: &[String],
        raw_conflict_pointers: &[String],
    ) {
        let scrubbed_pointers: Vec<String> = raw_conflict_pointers
            .iter()
            .map(|ptr| scrub_pointer(ptr, &self.secrets))
            .collect();
        let mut extra_redactions = Vec::new();
        for (idx, (orig, clean)) in raw_conflict_pointers
            .iter()
            .zip(scrubbed_pointers.iter())
            .enumerate()
        {
            if orig != clean {
                extra_redactions.push("/problem".to_owned());
                extra_redactions.push(format!("/detail/at/{idx}"));
            }
        }

        let pair = format!("{}@{}", schema_ref.0, schema_ref.1);
        let problem = format!(
            "the {event} record was not published: replacing a declared secret at {} left it invalid under {pair} at {}",
            redacted_pointers.join(", "),
            scrubbed_pointers.join(", ")
        );
        self.output_refused = true;
        self.error_reported = true;
        let body = json!({
            "code": REDACTION_CONFLICT_CODE,
            "problem": problem,
            "remedy": "keep a declared secret out of any field whose schema the literal [redacted] cannot satisfy: leave the field out, or declare it as an unconstrained string; the run will close with status 4",
            "detail": {
                "schema": { "id": schema_ref.0, "version": schema_ref.1 },
                "at": scrubbed_pointers,
                "redacted": redacted_pointers,
            }
        });
        if let Some(err_seq) = self.emit_tool_or_writer_record(
            "error",
            SCHEMA_ERROR,
            &body,
            EmitTargets::STDERR_AND_RECEIPT,
            true,
            &[],
            false,
        ) {
            let unique_extra: BTreeSet<String> = extra_redactions.into_iter().collect();
            for pointer in unique_extra {
                self.emit_redaction_event(err_seq, &pointer);
            }
        }
    }

    fn format_stream_output(&self, record: &Value, json_line: &str) -> String {
        match self.output_mode {
            OutputMode::JsonLines => json_line.to_owned(),
            OutputMode::Human => {
                let raw_without_nl = json_line.strip_suffix('\n').unwrap_or(json_line);
                if let Some((offset_secs, ref label)) = self.local_eta_offset {
                    format_record_human(record, raw_without_nl, &|iso| {
                        format_local_eta_with_offset(iso, offset_secs, label)
                    })
                } else {
                    format_record_human(record, raw_without_nl, &format_local_eta)
                }
            }
        }
    }

    fn write_sink(&mut self, sink: SinkKind, text: &str, defer: bool) -> bool {
        if self.failed_sinks.contains(&sink) {
            return false;
        }
        let result = match sink {
            SinkKind::Stdout => self.stdout.write_line(text),
            SinkKind::Stderr => self.stderr.write_line(text),
            SinkKind::Receipt => match self.receipt_file.as_mut() {
                Some(file) => {
                    let write_res = file.write_all(text.as_bytes());
                    if write_res.is_ok() {
                        self.mirror_to_history(text);
                    }
                    write_res
                }
                None => return false,
            },
        };
        match result {
            Ok(()) => true,
            Err(err) => {
                self.failed_sinks.insert(sink);
                let message = err.to_string();
                if defer {
                    self.deferred_failures
                        .push(DeferredSinkFailure { sink, message });
                } else if !self.is_ended() {
                    self.report_sink_failure(sink, &message);
                }
                false
            }
        }
    }

    fn build_end_record(&self, t: i64, seq: i64, status: u8) -> (Value, String) {
        let mut raw_body = Map::new();
        raw_body.insert("status".to_owned(), Value::Number(status.into()));
        raw_body.insert(
            "receipt".to_owned(),
            Value::String(self.receipt_path.display().to_string()),
        );
        raw_body.insert("redacted".to_owned(), Value::Bool(self.redacted_any));
        let mut ignored_found = Vec::new();
        let scrubbed_body = match scrub_value(
            &Value::Object(raw_body),
            &self.secrets,
            ScrubOptions::writer_record(&[]),
            &mut ignored_found,
        ) {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        let record = build_envelope("end", t, seq, &self.run_id, SCHEMA_END, scrubbed_body);
        let json_line = serialize_json_line(&record);
        (record, json_line)
    }

    fn flush_deferred_failures(&mut self) {
        let held = core::mem::take(&mut self.deferred_failures);
        for item in held {
            if !self.is_ended() {
                self.report_sink_failure(item.sink, &item.message);
            }
        }
    }

    fn report_sink_failure(&mut self, sink: SinkKind, message: &str) {
        let sink_name = match sink {
            SinkKind::Stdout => "stdout",
            SinkKind::Stderr => "stderr",
            SinkKind::Receipt => "receipt",
        };
        let targets = EmitTargets {
            stdout: false,
            stderr: sink != SinkKind::Stderr,
            receipt: sink != SinkKind::Receipt,
        };
        let body = json!({
            "code": "sink.write_failed",
            "problem": format!("writing to {sink_name} failed: {message}"),
            "remedy": "the run will close with status 4; whatever other sinks received is preserved",
        });
        self.error_reported = true;
        let _ = self.emit_tool_or_writer_record(
            "error",
            SCHEMA_ERROR,
            &body,
            targets,
            true,
            &[],
            false,
        );
    }

    fn mirror_to_history(&mut self, line: &str) {
        let append_failure = match &mut self.history {
            HistoryState::Active(hist) => match hist.append(line) {
                Ok(()) => None,
                Err(err) => {
                    let path = hist.path.display().to_string();
                    let dir = hist.dir.display().to_string();
                    hist.close();
                    Some((path, dir, err.to_string()))
                }
            },
            HistoryState::Disabled | HistoryState::Failed => None,
        };
        if let Some((path, dir, err_msg)) = append_failure {
            self.history = HistoryState::Failed;
            let warning = ParleyDiagnostic {
                code: "history.write_failed".to_owned(),
                problem: format!(
                    "appending to the shared history stream at {path} failed: {err_msg}; the receipt is unaffected and the rest of this run is not in the stream"
                ),
                remedy: Some(format!(
                    "free space or fix permissions on {dir}, or set {HISTORY_ENV}=off; the receipt is the record and the stream is a convenience"
                )),
                remedy_target: None,
                retryable: None,
            };
            if self.is_ended() {
                // Never append records to the receipt after `end`, but still
                // surface the history append warning on stderr per ADR-0001.
                self.emit_stderr_only_warning(&warning);
            } else {
                self.emit_writer_warning(&warning);
            }
        }
    }
}

impl<Out: LineSink, Err: LineSink> ParleySinkPort for ParleyWriter<Out, Err> {
    fn result(&mut self, payload: &SnapshotPayload) {
        if self.is_ended() {
            return;
        }
        let snapshot = GhWaitSnapshot {
            event: "result".to_owned(),
            t: 0,
            seq: 1,
            run: self.run_id.clone(),
            schema: snapshot_schema_ref(),
            outcome: payload.outcome,
            pr: payload.pr.clone(),
            head: payload.head.clone(),
            actual: payload.actual.clone(),
            trigger: payload.trigger,
            count: payload.count,
            pending: payload.pending,
            waiting_for: payload.waiting_for.clone(),
            eta: payload.eta.clone(),
            extra: Map::new(),
        };
        let Ok(Value::Object(mut map)) = serde_json::to_value(&snapshot) else {
            return;
        };
        map.remove("event");
        map.remove("t");
        map.remove("seq");
        map.remove("run");
        map.remove("_schema");

        let _ = self.emit_tool_or_writer_record(
            "result",
            SNAPSHOT_SCHEMA_REF,
            &Value::Object(map),
            EmitTargets::STDOUT_AND_RECEIPT,
            false,
            &[],
            false,
        );
    }

    fn error(&mut self, diagnostic: &ParleyDiagnostic) {
        if self.is_ended() {
            return;
        }
        let body = build_diagnostic_body(diagnostic, true);
        if self
            .emit_tool_or_writer_record(
                "error",
                SCHEMA_ERROR,
                &body,
                EmitTargets::STDERR_AND_RECEIPT,
                false,
                &[],
                false,
            )
            .is_some()
        {
            self.error_reported = true;
        }
    }

    fn end(&mut self, exit_code: u8) -> u8 {
        if let RunPhase::Ended(code) = self.phase {
            return code;
        }
        let mut status = if exit_code == EXIT_STARTUP_FAILED {
            EXIT_PROTOCOL_FAILED
        } else {
            exit_code
        };
        if status == 0 && self.error_reported {
            status = 2;
        }
        if self.sink_failed() || self.output_refused {
            status = EXIT_PROTOCOL_FAILED;
        }

        let seq = self.next_seq();
        let t = self.now();
        let (record, mut json_line) = self.build_end_record(t, seq, status);

        self.phase = RunPhase::Ended(status);
        let out_text = self.format_stream_output(&record, &json_line);
        let ok_out = if out_text.is_empty() {
            true
        } else {
            self.write_sink(SinkKind::Stdout, &out_text, false)
        };
        if !ok_out && status != EXIT_PROTOCOL_FAILED {
            status = EXIT_PROTOCOL_FAILED;
            (_, json_line) = self.build_end_record(t, seq, status);
        }
        let ok_rec = self.write_sink(SinkKind::Receipt, &json_line, false);
        let close_ok = self
            .receipt_file
            .take()
            .is_none_or(|mut file| file.flush().is_ok());
        self.history.close();
        let effective = if ok_out && ok_rec && close_ok {
            status
        } else {
            EXIT_PROTOCOL_FAILED
        };
        self.phase = RunPhase::Ended(effective);
        effective
    }
}

struct HeadFields<'a> {
    inv: Option<&'a str>,
    session: Option<&'a str>,
    argv: &'a [String],
    resolved: &'a Value,
    redacted: Option<Value>,
    effects: Option<&'a CommandEffectsSpec>,
    bookkeeping: &'a [BookkeepingEntry],
    dry_run: bool,
}

#[derive(Debug, Clone, Copy)]
struct EmitTargets {
    stdout: bool,
    stderr: bool,
    receipt: bool,
}

impl EmitTargets {
    const STDOUT_ONLY: Self = Self {
        stdout: true,
        stderr: false,
        receipt: false,
    };
    const RECEIPT_ONLY: Self = Self {
        stdout: false,
        stderr: false,
        receipt: true,
    };
    const STDOUT_AND_RECEIPT: Self = Self {
        stdout: true,
        stderr: false,
        receipt: true,
    };
    const STDERR_AND_RECEIPT: Self = Self {
        stdout: false,
        stderr: true,
        receipt: true,
    };
}

fn build_diagnostic_body(diagnostic: &ParleyDiagnostic, include_retryable: bool) -> Value {
    let code = if is_parley_code(&diagnostic.code) {
        diagnostic.code.clone()
    } else {
        "error.invalid_code".to_owned()
    };
    let problem = if diagnostic.problem.is_empty() {
        "unspecified diagnostic".to_owned()
    } else {
        diagnostic.problem.clone()
    };
    let mut map = Map::new();
    map.insert("code".to_owned(), Value::String(code));
    map.insert("problem".to_owned(), Value::String(problem));
    if let Some(ref remedy) = diagnostic.remedy {
        map.insert("remedy".to_owned(), Value::String(remedy.clone()));
    }
    if let Some(ref target) = diagnostic.remedy_target {
        map.insert("remedy_target".to_owned(), Value::String(target.clone()));
    }
    if include_retryable && let Some(retryable) = diagnostic.retryable {
        map.insert("retryable".to_owned(), Value::Bool(retryable));
    }
    Value::Object(map)
}

fn detect_redaction_conflict(
    schema_ref: (&str, &str),
    before: &Value,
    after: &Value,
) -> Vec<String> {
    let (before_errs, after_errs) = if schema_ref == SNAPSHOT_SCHEMA_REF {
        (
            validate_snapshot_payload(before),
            validate_snapshot_payload(after),
        )
    } else if schema_ref == SCHEMA_ERROR || schema_ref == SCHEMA_WARNING {
        (
            validate_error_payload(before),
            validate_error_payload(after),
        )
    } else if schema_ref == SCHEMA_STEP {
        (validate_step_payload(before), validate_step_payload(after))
    } else {
        return Vec::new();
    };
    let already: BTreeSet<String> = before_errs.into_iter().collect();
    let mut new_conflicts = Vec::new();
    for ptr in after_errs {
        if !already.contains(&ptr) && !new_conflicts.contains(&ptr) {
            new_conflicts.push(ptr);
        }
    }
    new_conflicts
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};

    use serde_json::json;

    use super::*;

    #[test]
    fn history_append_failure_during_end_emits_stderr_warning_without_writing_after_receipt_end() {
        let temp = tempfile::TempDir::new().unwrap();
        let work = temp.path().join("work");
        let hist_dir = temp.path().join("history");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&hist_dir).unwrap();

        let mut env = std::collections::BTreeMap::new();
        env.insert(HISTORY_ENV.to_owned(), hist_dir.display().to_string());
        let cfg = ParleyRunConfig::new(
            vec!["gh-wait".to_owned(), "tag".to_owned()],
            Some("tag".to_owned()),
            json!({ "command": "tag" }),
            &work,
        )
        .with_env(env)
        .with_home(temp.path().join("home"))
        .with_clock(|| 1_766_908_800_000);

        let mut writer = ParleyWriter::start(cfg, BufferSink::new(), BufferSink::new()).unwrap();
        let receipt_path = writer.receipt_path().to_path_buf();
        let hist_path = writer.history_path().unwrap().to_path_buf();

        // Replace the open history handle with a read-only File so appending
        // the terminal `end` record fails deterministically with EBADF.
        let ro_file = File::open(&hist_path).unwrap();
        if let HistoryState::Active(ref mut sink) = writer.history {
            sink.replace_file_for_test(ro_file);
        }

        assert_eq!(writer.end(0), 0);
        let (_, stderr) = writer.into_sinks();
        let stderr_lines: Vec<Value> = stderr
            .as_str()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert!(
            stderr_lines
                .iter()
                .any(|r| r["event"] == "warning" && r["code"] == "history.write_failed"),
            "stderr must emit history.write_failed warning when end() history append fails: {stderr_lines:?}"
        );

        let receipt_lines: Vec<Value> = fs::read_to_string(&receipt_path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            receipt_lines.last().unwrap()["event"],
            "end",
            "receipt must not contain any records after `end`"
        );
    }
}
