//! Writer-owned flag parsing, tool specification, and `--schema`/`--help` discovery.
//!
//! This module owns recognizing `--human`, `--humanize`, `--dry-run`,
//! `--schema`, `--help`, and `-h` before the first `--` separator, defining
//! `gh-wait`'s canonical `ToolSpec`, and supplying the embedded pinned
//! Parley-vous `1.0.0` schema documents for discovery emission.

use serde::Serialize;
use serde_json::Value;

use super::retention::DEFAULT_RETENTION_COUNT;

/// Discovery flag recognized before `--`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveryMode {
    /// Emit all command declarations plus emitted, error, and writer schemas.
    Schema,
    /// Emit command declaration(s) and their emitted/error schemas.
    Help,
}

/// Result of stripping Parley-vous writer-owned flags from `argv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedWriterFlags {
    /// Whether `--human` or `--humanize` was passed before `--`.
    pub human: bool,
    /// Whether `--dry-run` was passed before `--`.
    pub dry_run: bool,
    /// Discovery mode (`--schema` takes precedence over `--help`/`-h`).
    pub discovery: Option<DiscoveryMode>,
    /// Declared command chosen by position before `--`, if any.
    pub command: Option<String>,
    /// Remaining command-specific arguments (including everything after `--`).
    pub command_args: Vec<String>,
}

/// Parses Parley-vous writer-owned flags from `argv` (where `argv[0]` is the
/// binary name, matching `["gh-wait", ...args]`).
pub fn parse_writer_flags(argv: &[String], declared_commands: &[&str]) -> ParsedWriterFlags {
    let raw_args = argv.get(1..).unwrap_or(&[]);
    let (own, after) = match raw_args.iter().position(|arg| arg == "--") {
        Some(dash_idx) => (
            raw_args.get(..dash_idx).unwrap_or(&[]),
            raw_args.get(dash_idx.saturating_add(1)..).unwrap_or(&[]),
        ),
        None => (raw_args, &[][..]),
    };

    let human = own
        .iter()
        .any(|arg| arg == "--human" || arg == "--humanize");
    let dry_run = own.iter().any(|arg| arg == "--dry-run");
    let discovery = if own.iter().any(|arg| arg == "--schema") {
        Some(DiscoveryMode::Schema)
    } else if own.iter().any(|arg| arg == "--help" || arg == "-h") {
        Some(DiscoveryMode::Help)
    } else {
        None
    };

    let remaining_own: Vec<&str> = own
        .iter()
        .map(String::as_str)
        .filter(|arg| !is_own_flag(arg))
        .collect();

    let (command, own_rest) = match remaining_own.first().copied() {
        Some(first) if declared_commands.contains(&first) => (
            Some(first.to_owned()),
            remaining_own.get(1..).unwrap_or(&[]),
        ),
        _ if declared_commands.len() == 1 => (
            declared_commands.first().map(|&cmd| cmd.to_owned()),
            remaining_own.as_slice(),
        ),
        _ => (None, remaining_own.as_slice()),
    };

    let mut command_args = Vec::with_capacity(own_rest.len().saturating_add(after.len()));
    command_args.extend(own_rest.iter().map(|&arg| arg.to_owned()));
    command_args.extend(after.iter().cloned());

    ParsedWriterFlags {
        human,
        dry_run,
        discovery,
        command,
        command_args,
    }
}

fn is_own_flag(arg: &str) -> bool {
    matches!(
        arg,
        "--human" | "--humanize" | "--dry-run" | "--schema" | "--help" | "-h"
    )
}

/// Subject-matter effects declared by a command (excluding writer bookkeeping).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommandEffectsSpec {
    /// Human-readable list of resources the command reads.
    pub reads: Vec<String>,
    /// Human-readable list of subject-matter writes performed by the command.
    pub writes: Vec<String>,
    /// Whether the command performs network IO.
    pub network: bool,
    /// Whether repeated invocations are idempotent.
    pub idempotent: bool,
}

/// Declaration of one Parley-vous subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    /// Subcommand identifier (`checks`, `review`, `run`, `commit`, `tag`).
    pub name: String,
    /// One-line description of what question the command answers.
    pub intent: String,
    /// Declared subject-matter effects.
    pub effects: CommandEffectsSpec,
    /// Declared secret environment variable names or flags.
    pub secrets: Vec<String>,
}

/// Complete Parley-vous tool declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSpec {
    /// Tool name recorded on `run`, `receipt.head`, and `startup.failed`.
    pub name: String,
    /// Tool version string (`v`).
    pub version: String,
    /// Declared subcommands.
    pub commands: Vec<CommandSpec>,
    /// Per-tool receipt retention window (`100` for `gh-wait`).
    pub retention_count: usize,
}

impl ToolSpec {
    /// Looks up a declared subcommand by name.
    pub fn command(&self, name: &str) -> Option<&CommandSpec> {
        self.commands.iter().find(|cmd| cmd.name == name)
    }

    /// Lists all declared command names in declaration order.
    pub fn command_names(&self) -> Vec<&str> {
        self.commands.iter().map(|cmd| cmd.name.as_str()).collect()
    }
}

/// Returns the canonical `ToolSpec` for `gh-wait`, matching
/// `packages/gh-wait/src/main.ts`.
pub fn gh_wait_tool_spec() -> ToolSpec {
    let default_secrets = || vec!["GH_TOKEN".to_owned(), "GITHUB_TOKEN".to_owned()];
    let pr_effects = || CommandEffectsSpec {
        reads: vec!["GitHub pull request".to_owned()],
        writes: vec!["GitHub event subscription".to_owned()],
        network: true,
        idempotent: false,
    };
    ToolSpec {
        name: gh_wait_schema::TOOL.to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        retention_count: DEFAULT_RETENTION_COUNT,
        commands: vec![
            CommandSpec {
                name: "checks".to_owned(),
                intent: "Wait for all reported checks, and for each --expect NAME to report. checks URL --head SHA [--expect NAME]... [--timeout SECONDS]".to_owned(),
                effects: pr_effects(),
                secrets: default_secrets(),
            },
            CommandSpec {
                name: "review".to_owned(),
                intent: "Wait for a submitted review on this commit. review URL --head SHA --by LOGIN [--timeout SECONDS]".to_owned(),
                effects: pr_effects(),
                secrets: default_secrets(),
            },
            CommandSpec {
                name: "run".to_owned(),
                intent: "Wait for a GitHub Actions workflow run to complete. run URL [--timeout SECONDS] [--interval SECONDS]".to_owned(),
                effects: CommandEffectsSpec {
                    reads: vec!["GitHub Actions workflow run".to_owned()],
                    writes: Vec::new(),
                    network: true,
                    idempotent: true,
                },
                secrets: default_secrets(),
            },
            CommandSpec {
                name: "commit".to_owned(),
                intent: "Wait for all check-runs on a commit to complete. commit REPO --sha SHA [--timeout SECONDS] [--interval SECONDS]".to_owned(),
                effects: CommandEffectsSpec {
                    reads: vec!["GitHub commit check-runs".to_owned()],
                    writes: Vec::new(),
                    network: true,
                    idempotent: true,
                },
                secrets: default_secrets(),
            },
            CommandSpec {
                name: "tag".to_owned(),
                intent: "Wait for a GitHub tag reference to appear. tag OWNER/REPO TAG [--timeout SECONDS] [--interval SECONDS]".to_owned(),
                effects: CommandEffectsSpec {
                    reads: vec!["GitHub tag reference".to_owned()],
                    writes: Vec::new(),
                    network: true,
                    idempotent: true,
                },
                secrets: default_secrets(),
            },
        ],
    }
}

/// Embedded schema documents emitted by `--schema` and `--help`.
pub(crate) const PINNED_WRITER_SCHEMAS: &[(&str, &str, &str)] = &[
    (
        "parley-vous.run.bootstrap",
        "1.0.0",
        include_str!(
            "../../tests/fixtures/parley-vous-schemas/parley-vous.run.bootstrap.schema.json"
        ),
    ),
    (
        "parley-vous.receipt.head",
        "1.0.0",
        include_str!(
            "../../tests/fixtures/parley-vous-schemas/parley-vous.receipt.head.schema.json"
        ),
    ),
    (
        "parley-vous.receipt.step",
        "1.0.0",
        include_str!(
            "../../tests/fixtures/parley-vous-schemas/parley-vous.receipt.step.schema.json"
        ),
    ),
    (
        "parley-vous.error",
        "1.0.0",
        include_str!("../../tests/fixtures/parley-vous-schemas/parley-vous.error.schema.json"),
    ),
    (
        "parley-vous.warning",
        "1.0.0",
        include_str!("../../tests/fixtures/parley-vous-schemas/parley-vous.warning.schema.json"),
    ),
    (
        "parley-vous.end",
        "1.0.0",
        include_str!("../../tests/fixtures/parley-vous-schemas/parley-vous.end.schema.json"),
    ),
    (
        "parley-vous.startup.failed",
        "1.0.0",
        include_str!(
            "../../tests/fixtures/parley-vous-schemas/parley-vous.startup.failed.schema.json"
        ),
    ),
    (
        "parley-vous.redaction",
        "1.0.0",
        include_str!("../../tests/fixtures/parley-vous-schemas/parley-vous.redaction.schema.json"),
    ),
    (
        "parley-vous.command",
        "1.0.0",
        include_str!("../../tests/fixtures/parley-vous-schemas/parley-vous.command.schema.json"),
    ),
    (
        "parley-vous.schema",
        "1.0.0",
        include_str!("../../tests/fixtures/parley-vous-schemas/parley-vous.schema.schema.json"),
    ),
];

/// Parses the embedded JSON Schema document for `(id, version)`.
pub(crate) fn schema_document(id: &str, version: &str) -> Option<Value> {
    if (id, version) == gh_wait_schema::SNAPSHOT_SCHEMA_REF {
        return serde_json::from_str(gh_wait_schema::SNAPSHOT_SCHEMA_JSON).ok();
    }
    let (_, _, raw) = PINNED_WRITER_SCHEMAS
        .iter()
        .find(|&&(entry_id, entry_ver, _)| entry_id == id && entry_ver == version)?;
    serde_json::from_str(raw).ok()
}
