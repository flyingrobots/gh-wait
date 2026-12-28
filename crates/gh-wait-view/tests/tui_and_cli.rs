//! Integration tests for `gh-wait-view` CLI synopsis and Ratatui TUI rendering
//! and keyboard controls using `ratatui::backend::TestBackend`.
//!
//! Oracle: `docs/topics/viewer/README.md` (Listing 1, Table 1, Table 2),
//! `packages/gh-wait-view/src/{main,app,surface}.ts`, and `flyingrobots/gh-wait#52`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gh_wait_adapters::view_fs::Feed;
use gh_wait_domain::view::{history, parse_graph};
use gh_wait_view::tui::{Action, ViewModel, render};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::process::Command;

const LISTING_1_DAG: &str = r#"{
  "nodes": [
    { "id": "example/widgets#1", "title": "Write guide", "state": "wip", "status": "open" },
    { "id": "example/widgets#2", "title": "Publish guide", "state": "blocked", "status": "open" }
  ],
  "edges": {
    "declared": [
      { "from": "example/widgets#1", "to": "example/widgets#2" }
    ]
  }
}"#;

const DEEP_DAG: &str = r#"{
  "nodes": [
    { "id": "o/r#1", "title": "Root task", "state": "done" },
    { "id": "o/r#2", "title": "Active task", "state": "wip" },
    { "id": "o/r#3", "title": "Left child", "state": "blocked" },
    { "id": "o/r#4", "title": "Right child", "state": "blocked" },
    { "id": "o/r#5", "title": "Grandchild", "state": "blocked" }
  ],
  "edges": {
    "declared": [
      { "from": "o/r#1", "to": "o/r#2" },
      { "from": "o/r#2", "to": "o/r#3" },
      { "from": "o/r#2", "to": "o/r#4" },
      { "from": "o/r#3", "to": "o/r#5" }
    ]
  }
}"#;

fn render_to_string(model: &ViewModel, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("create test terminal");
    terminal
        .draw(|frame| render(frame, model))
        .expect("draw frame");
    let buf = terminal.backend().buffer();
    let mut lines = Vec::with_capacity(usize::from(height));
    for y in 0..height {
        let mut row = String::new();
        for x in 0..width {
            row.push_str(buf[(x, y)].symbol());
        }
        lines.push(row.trim_end().to_owned());
    }
    lines.join("\n")
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn cli_help_prints_expected_synopsis_and_exits_zero() {
    let output = Command::new(env!("CARGO_BIN_EXE_gh-wait-view"))
        .arg("--help")
        .output()
        .expect("run gh-wait-view --help");
    assert!(
        output.status.success(),
        "expected exit 0, got {:?}: stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("utf-8 stdout");
    assert_eq!(
        stdout.trim(),
        "gh-wait-view [--history DIR] [--dag FILE] [--focus OWNER/REPO#N]"
    );
}

#[test]
fn cli_version_prints_version_and_exits_zero() {
    let output = Command::new(env!("CARGO_BIN_EXE_gh-wait-view"))
        .arg("--version")
        .output()
        .expect("run gh-wait-view --version");
    assert!(
        output.status.success(),
        "expected exit 0 for --version, got {:?}: stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("utf-8 stdout");
    assert_eq!(
        stdout,
        format!("gh-wait-view {}\n", env!("CARGO_PKG_VERSION")),
        "unexpected --version stdout: {stdout:?}"
    );
}

#[test]
fn viewport_tracks_selected_node_vertically_and_horizontally() {
    // 3-layer slice (#1 -> #2 -> #3/#4 + descendant ghost) exceeds 9-line DAG budget at 80x24.
    let graph = parse_graph(DEEP_DAG).expect("valid deep dag");
    let mut model = ViewModel::new(
        Feed {
            graph: Some(graph),
            stamp: "12:00:00".to_owned(),
            rows: Vec::new(),
            warnings: Vec::new(),
        },
        "o/r#2".to_owned(),
        80,
        24,
    );
    // Navigate down to child #3; viewport must scroll so #3 is rendered.
    model.handle_key(key(KeyCode::Down));
    assert_eq!(model.selected(), "o/r#3");
    let screen_down = render_to_string(&model, 80, 24);
    assert!(
        screen_down.contains("#3 unlocks"),
        "selected child #3 must be visible in 80x24 viewport:\n{screen_down}"
    );

    // Wide sibling layer (8 children > 80 cols): navigating right keeps selected rightmost child visible.
    let wide_dag = r#"{
      "nodes": [
        { "id": "o/r#1", "title": "Focus", "state": "wip" },
        { "id": "o/r#10", "title": "C10", "state": "blocked" },
        { "id": "o/r#11", "title": "C11", "state": "blocked" },
        { "id": "o/r#12", "title": "C12", "state": "blocked" },
        { "id": "o/r#13", "title": "C13", "state": "blocked" },
        { "id": "o/r#14", "title": "C14", "state": "blocked" },
        { "id": "o/r#15", "title": "C15", "state": "blocked" },
        { "id": "o/r#16", "title": "C16", "state": "blocked" },
        { "id": "o/r#17", "title": "C17", "state": "blocked" }
      ],
      "edges": {
        "declared": [
          { "from": "o/r#1", "to": "o/r#10" },
          { "from": "o/r#1", "to": "o/r#11" },
          { "from": "o/r#1", "to": "o/r#12" },
          { "from": "o/r#1", "to": "o/r#13" },
          { "from": "o/r#1", "to": "o/r#14" },
          { "from": "o/r#1", "to": "o/r#15" },
          { "from": "o/r#1", "to": "o/r#16" },
          { "from": "o/r#1", "to": "o/r#17" }
        ]
      }
    }"#;
    let wide_graph = parse_graph(wide_dag).expect("valid wide dag");
    let mut wide_model = ViewModel::new(
        Feed {
            graph: Some(wide_graph),
            stamp: "12:00:00".to_owned(),
            rows: Vec::new(),
            warnings: Vec::new(),
        },
        "o/r#1".to_owned(),
        80,
        24,
    );
    wide_model.handle_key(key(KeyCode::Down));
    for _ in 0..7 {
        wide_model.handle_key(key(KeyCode::Right));
    }
    assert_eq!(wide_model.selected(), "o/r#17");
    let screen_wide = render_to_string(&wide_model, 80, 24);
    assert!(
        screen_wide.contains("#17 unlocks"),
        "selected rightmost child #17 must be visible in 80x24 viewport:\n{screen_wide}"
    );
}

#[test]
fn dag_connectors_follow_actual_edges_including_branches_and_skipped_layers() {
    // #1 -> #3, #2 -> #4, #3 -> #4 (focus #4, depth 2).
    // Layers are [#2, #1], [#3], [#4]; #2 must NOT connect into #3,
    // and both #2 (skipped layer) and #3 connect into #4.
    let skip_dag = r#"{
      "nodes": [
        { "id": "o/r#1", "title": "One", "state": "done" },
        { "id": "o/r#2", "title": "Two", "state": "done" },
        { "id": "o/r#3", "title": "Three", "state": "done" },
        { "id": "o/r#4", "title": "Four", "state": "wip" }
      ],
      "edges": {
        "declared": [
          { "from": "o/r#1", "to": "o/r#3" },
          { "from": "o/r#2", "to": "o/r#4" },
          { "from": "o/r#3", "to": "o/r#4" }
        ]
      }
    }"#;
    let graph = parse_graph(skip_dag).expect("valid skip dag");
    let mut model = ViewModel::new(
        Feed {
            graph: Some(graph),
            stamp: "12:00:00".to_owned(),
            rows: Vec::new(),
            warnings: Vec::new(),
        },
        "o/r#4".to_owned(),
        80,
        32,
    );
    model.handle_key(key(KeyCode::Char('+'))); // depth 2
    let screen = render_to_string(&model, 80, 32);
    assert!(screen.contains("#1 done"), "screen:\n{screen}");
    assert!(screen.contains("#2 done"), "screen:\n{screen}");
    assert!(screen.contains("#3 done"), "screen:\n{screen}");
    assert!(screen.contains("#4 wip"), "screen:\n{screen}");

    // Branching fan-out: #1 -> #2 and #1 -> #3 must render two '▼' arrows above the child layer.
    let branch_dag = r#"{
      "nodes": [
        { "id": "o/r#1", "title": "Root", "state": "wip" },
        { "id": "o/r#2", "title": "Left", "state": "blocked" },
        { "id": "o/r#3", "title": "Right", "state": "blocked" }
      ],
      "edges": {
        "declared": [
          { "from": "o/r#1", "to": "o/r#2" },
          { "from": "o/r#1", "to": "o/r#3" }
        ]
      }
    }"#;
    let bgraph = parse_graph(branch_dag).expect("valid branch dag");
    let bmodel = ViewModel::new(
        Feed {
            graph: Some(bgraph),
            stamp: "12:00:00".to_owned(),
            rows: Vec::new(),
            warnings: Vec::new(),
        },
        "o/r#1".to_owned(),
        80,
        24,
    );
    let bscreen = render_to_string(&bmodel, 80, 24);
    let arrow_count = bscreen.matches('▼').count();
    assert_eq!(
        arrow_count, 2,
        "branching to 2 children must render 2 '▼' connectors:\n{bscreen}"
    );
}

#[test]
fn test_backend_renders_listing_1_layout_at_80x24() {
    let graph = parse_graph(LISTING_1_DAG).expect("valid listing 1 dag");
    let history_text = concat!(
        r#"{"event":"receipt.head","run":"01M9S68YTC4YXMS24V4M84F11R","t":1766911911000,"seq":0,"tool":"gh-wait"}"#,
        "\n",
        r#"{"event":"result","run":"01M9S68YTC4YXMS24V4M84F11R","t":1766911911000,"seq":1,"outcome":"waiting","pr":"https://github.com/example/widgets/pull/7"}"#,
        "\n",
        r#"{"event":"result","run":"01M9S68YTC4YXMS24V4M84F11R","t":1766911911000,"seq":2,"outcome":"passed","pr":"https://github.com/example/widgets/pull/7"}"#,
        "\n",
        r#"{"event":"end","run":"01M9S68YTC4YXMS24V4M84F11R","t":1766911911000,"seq":3,"status":0}"#,
        "\n"
    );
    let page = history(history_text);
    let feed = Feed {
        graph: Some(graph),
        stamp: "08:51:51".to_owned(),
        rows: page.rows,
        warnings: Vec::new(),
    };

    let model = ViewModel::new(feed, "example/widgets#1".to_owned(), 80, 24);
    let screen = render_to_string(&model, 80, 24);

    assert!(
        screen.contains("TASKALISK   example/widgets#1   ±1   08:51:51 UTC"),
        "screen:\n{screen}"
    );
    assert!(screen.contains("#1 wip"), "screen:\n{screen}");
    assert!(screen.contains("#2 unlocks"), "screen:\n{screen}");
    assert!(
        screen.contains("╭"),
        "expected rounded box border:\n{screen}"
    );
    assert!(
        screen.contains("▼"),
        "expected directed edge arrow:\n{screen}"
    );
    assert!(screen.contains("Write guide"), "screen:\n{screen}");
    assert!(screen.contains("1 direct successor"), "screen:\n{screen}");
    assert!(
        screen.contains("PARLEY-VOUS   /   UTC   • following"),
        "screen:\n{screen}"
    );
    assert!(
        screen.contains("84F11R  gh-wait  receipt.head"),
        "screen:\n{screen}"
    );
    assert!(
        screen.contains("84F11R  gh-wait  waiting example/widgets#7"),
        "screen:\n{screen}"
    );
    assert!(
        screen.contains("84F11R  gh-wait  passed example/widgets#7"),
        "screen:\n{screen}"
    );
    assert!(
        screen.contains("84F11R  gh-wait  exit 0"),
        "screen:\n{screen}"
    );
    assert!(
        screen.contains("↑↓←→ move   Enter focus   +/- hops   [ ] history   q quit"),
        "screen:\n{screen}"
    );
}

#[test]
fn keyboard_controls_navigate_graph_adjust_hops_scroll_history_and_quit() {
    let graph = parse_graph(DEEP_DAG).expect("valid deep dag");
    let feed = Feed {
        graph: Some(graph),
        stamp: "12:00:00".to_owned(),
        rows: vec![
            "12:00:01  AAAAAA  gh-wait  waiting o/r#1".to_owned(),
            "12:00:02  AAAAAA  gh-wait  passed o/r#1".to_owned(),
            "12:00:03  AAAAAA  gh-wait  exit 0".to_owned(),
        ],
        warnings: Vec::new(),
    };
    let mut model = ViewModel::new(feed, "o/r#2".to_owned(), 80, 24);
    assert_eq!(model.focus(), "o/r#2");
    assert_eq!(model.selected(), "o/r#2");
    assert_eq!(model.depth(), 1);

    // Move down to child (#3), right to sibling (#4), left back (#3), up to parent (#2).
    assert_eq!(model.handle_key(key(KeyCode::Down)), Action::Continue);
    assert_eq!(model.selected(), "o/r#3");
    assert_eq!(model.handle_key(key(KeyCode::Right)), Action::Continue);
    assert_eq!(model.selected(), "o/r#4");
    assert_eq!(model.handle_key(key(KeyCode::Left)), Action::Continue);
    assert_eq!(model.selected(), "o/r#3");
    assert_eq!(model.handle_key(key(KeyCode::Up)), Action::Continue);
    assert_eq!(model.selected(), "o/r#2");

    // Enter centers focus on selected child.
    model.handle_key(key(KeyCode::Down));
    assert_eq!(model.selected(), "o/r#3");
    model.handle_key(key(KeyCode::Enter));
    assert_eq!(model.focus(), "o/r#3");

    // + / = / - clamp depth to 1..=3.
    model.handle_key(key(KeyCode::Char('+')));
    assert_eq!(model.depth(), 2);
    model.handle_key(key(KeyCode::Char('=')));
    assert_eq!(model.depth(), 3);
    model.handle_key(key(KeyCode::Char('+')));
    assert_eq!(model.depth(), 3);
    model.handle_key(key(KeyCode::Char('-')));
    assert_eq!(model.depth(), 2);
    model.handle_key(key(KeyCode::Char('-')));
    model.handle_key(key(KeyCode::Char('-')));
    assert_eq!(model.depth(), 1);

    // [ and ] scroll history older/newer and reflect in header.
    model.handle_key(key(KeyCode::Char('[')));
    assert_eq!(model.offset(), 1);
    let scrolled = render_to_string(&model, 80, 24);
    assert!(scrolled.contains("PARLEY-VOUS   /   UTC   ↑ 1"));
    model.handle_key(key(KeyCode::Char(']')));
    assert_eq!(model.offset(), 0);

    // Resize updates dimensions cleanly.
    model.resize(100, 30);
    let resized = render_to_string(&model, 100, 30);
    assert!(resized.contains("TASKALISK   o/r#3"));

    // q and Ctrl+C both request quit.
    assert_eq!(model.handle_key(key(KeyCode::Char('q'))), Action::Quit);
    assert_eq!(
        model.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        Action::Quit
    );
}

#[test]
fn renders_empty_history_warnings_and_selection_removed_gracefully() {
    let feed = Feed {
        graph: None,
        stamp: String::new(),
        rows: Vec::new(),
        warnings: vec!["History stale".to_owned()],
    };
    let model = ViewModel::new(feed, String::new(), 80, 12);
    let screen = render_to_string(&model, 80, 12);
    assert!(screen.contains("History stale"), "screen:\n{screen}");
    assert!(screen.contains("Waiting for history…"), "screen:\n{screen}");
    assert!(screen.contains("[ ] history   q quit"), "screen:\n{screen}");
    assert!(
        !screen.contains("TASKALISK"),
        "history-only mode omits DAG header"
    );

    // Selection removed when refreshed graph drops the focused node.
    let g1 = parse_graph(DEEP_DAG).expect("valid deep dag");
    let mut with_graph = ViewModel::new(
        Feed {
            graph: Some(g1),
            stamp: "10:00:00".to_owned(),
            rows: Vec::new(),
            warnings: Vec::new(),
        },
        "o/r#5".to_owned(),
        80,
        24,
    );
    let g2 = parse_graph(LISTING_1_DAG).expect("valid listing 1 dag");
    with_graph.apply_feed(Feed {
        graph: Some(g2),
        stamp: "10:01:00".to_owned(),
        rows: Vec::new(),
        warnings: Vec::new(),
    });
    let refreshed = render_to_string(&with_graph, 80, 24);
    assert!(
        refreshed.contains("Selection removed"),
        "expected Selection removed indicator:\n{refreshed}"
    );
}
