//! Pure viewer domain tests porting V-01..V-04 from `tests/view.test.ts` and
//! edge cases from `flyingrobots/gh-wait#51` and `docs/topics/viewer/README.md`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use gh_wait_domain::view::{
    FocusOutcome, GraphParseError, MAX_GRAPH_EDGES, MAX_GRAPH_NODES, MAX_HISTORY_ROWS,
    MAX_VISIBLE_SLICE_NODES, history, move_focus, parse_graph, sanitize_terminal_text,
    sanitize_title, slice,
};
use serde_json::{Value, json};

fn issue_id(n: usize) -> String {
    format!("owner/repo#{n}")
}

fn sample_graph_json() -> String {
    let nodes: Vec<Value> = (1..=6)
        .map(|n| {
            let state = match n {
                1 => "done",
                2 => "wip",
                _ => "blocked",
            };
            json!({
                "id": issue_id(n),
                "title": format!("Issue {n}"),
                "state": state,
                "status": "open",
            })
        })
        .collect();
    let edges: Vec<Value> = [(1, 2), (2, 3), (2, 4), (5, 4), (3, 6)]
        .into_iter()
        .map(|(from, to)| json!({ "from": issue_id(from), "to": issue_id(to) }))
        .collect();
    json!({
        "nodes": nodes,
        "edges": { "declared": edges },
    })
    .to_string()
}

// V-01 (oracle: tests/view.test.ts "labels one hop without granting readiness from a partial graph")
#[test]
fn slice_labels_one_hop_badges_and_ghosts_without_granting_readiness() {
    let graph = parse_graph(&sample_graph_json()).expect("sample graph must parse");

    let one_hop = slice(&graph, &issue_id(2), 1);
    assert!(!one_hop.collapsed_to_focus);
    let n3 = one_hop
        .nodes
        .iter()
        .find(|node| node.id == issue_id(3))
        .expect("#3 must be in depth-1 slice");
    assert_eq!(n3.badge.as_deref(), Some("unlocks"));
    assert_eq!(n3.label, "#3");

    let n4 = one_hop
        .nodes
        .iter()
        .find(|node| node.id == issue_id(4))
        .expect("#4 must be in depth-1 slice");
    assert_eq!(n4.badge.as_deref(), Some("1 more"));

    assert!(
        !one_hop.nodes.iter().any(|node| node.id == issue_id(6)),
        "#6 is two hops away and must not appear in depth-1 slice"
    );
    assert!(
        one_hop.nodes.iter().any(|node| node.ghost),
        "depth-1 slice must include a ghost node for truncated descendant #6"
    );

    let two_hops = slice(&graph, &issue_id(2), 2);
    assert!(
        two_hops.nodes.iter().any(|node| node.id == issue_id(6)),
        "#6 must appear in depth-2 slice"
    );
}

#[test]
fn slice_respects_parked_and_blocked_status_overrides_and_ancestor_ghosts() {
    let input = json!({
        "nodes": [
            { "id": "owner/repo#1", "title": "Root", "state": "done", "status": "open" },
            { "id": "owner/repo#2", "title": "Parent", "state": "done", "status": "open" },
            { "id": "owner/repo#3", "title": "Focus", "state": "wip", "status": "open" },
            { "id": "owner/repo#4", "title": "Parked", "state": "blocked", "status": "parked" },
            { "id": "owner/repo#5", "title": "Held", "state": "blocked", "status": "blocked" },
            { "id": "other/repo#9", "title": "Cross repo", "state": "blocked", "status": "open" }
        ],
        "edges": {
            "declared": [
                { "from": "owner/repo#1", "to": "owner/repo#2" },
                { "from": "owner/repo#2", "to": "owner/repo#3" },
                { "from": "owner/repo#3", "to": "owner/repo#4" },
                { "from": "owner/repo#3", "to": "owner/repo#5" },
                { "from": "owner/repo#3", "to": "other/repo#9" }
            ]
        }
    })
    .to_string();

    let graph = parse_graph(&input).expect("valid graph");
    let view = slice(&graph, "owner/repo#3", 1);

    let parked = view
        .nodes
        .iter()
        .find(|n| n.id == "owner/repo#4")
        .expect("#4 present");
    assert_eq!(parked.badge.as_deref(), Some("parked"));

    let held = view
        .nodes
        .iter()
        .find(|n| n.id == "owner/repo#5")
        .expect("#5 present");
    assert_eq!(held.badge.as_deref(), Some("blocked"));

    let cross = view
        .nodes
        .iter()
        .find(|n| n.id == "other/repo#9")
        .expect("cross-repo node present");
    assert_eq!(cross.label, "other/repo#9");
    assert_eq!(cross.badge.as_deref(), Some("unlocks"));

    let anc_ghost = view
        .nodes
        .iter()
        .find(|n| n.ghost && n.label.contains("ancestor"))
        .expect("ancestor ghost must mark truncated #1");
    assert_eq!(anc_ghost.label, "... 1 ancestor");
    assert_eq!(anc_ghost.edges, vec!["owner/repo#2".to_owned()]);
    assert_eq!(anc_ghost.badge, None);
}

// V-02 (oracle: tests/view.test.ts "preserves selected identity across reordered snapshots...")
#[test]
fn move_focus_preserves_selection_across_reordered_snapshots_and_marks_lost_when_removed() {
    let mut parsed: Value = serde_json::from_str(&sample_graph_json()).expect("valid json");
    parsed
        .get_mut("nodes")
        .and_then(Value::as_array_mut)
        .expect("nodes array")
        .reverse();
    let graph = parse_graph(&parsed.to_string()).expect("reordered graph must parse");

    assert_eq!(
        move_focus(&graph, &issue_id(4), &issue_id(2)),
        FocusOutcome {
            focus: issue_id(4),
            lost: false,
        }
    );
    assert_eq!(
        move_focus(&graph, &issue_id(7), &issue_id(2)),
        FocusOutcome {
            focus: issue_id(2),
            lost: true,
        }
    );
    assert_eq!(
        move_focus(&graph, &issue_id(7), &issue_id(99)),
        FocusOutcome {
            focus: issue_id(2),
            lost: true,
        }
    );
}

// V-03 (oracle: tests/view.test.ts "refuses invalid endpoints and duplicate IDs")
#[test]
fn parse_graph_rejects_undeclared_endpoints_and_duplicate_ids() {
    let mut missing_nodes: Value = serde_json::from_str(&sample_graph_json()).expect("valid json");
    missing_nodes
        .get_mut("nodes")
        .and_then(Value::as_array_mut)
        .expect("nodes array")
        .truncate(2);
    let err = parse_graph(&missing_nodes.to_string()).expect_err("undeclared endpoint must fail");
    assert!(
        matches!(err, GraphParseError::UndeclaredEdgeEndpoint { .. }),
        "expected UndeclaredEdgeEndpoint, got {err:?}"
    );

    let mut dup_nodes: Value = serde_json::from_str(&sample_graph_json()).expect("valid json");
    let nodes = dup_nodes
        .get_mut("nodes")
        .and_then(Value::as_array_mut)
        .expect("nodes array");
    let cloned = nodes.clone();
    nodes.extend(cloned);
    let dup_err = parse_graph(&dup_nodes.to_string()).expect_err("duplicate node IDs must fail");
    assert!(
        matches!(dup_err, GraphParseError::DuplicateNodeId { .. }),
        "expected DuplicateNodeId, got {dup_err:?}"
    );
}

#[test]
fn parse_graph_rejects_untrusted_nodes_and_cycles() {
    let untrusted = json!({
        "nodes": [
            { "id": "owner/repo#1", "state": "wip", "untrusted": true }
        ],
        "edges": { "declared": [] }
    })
    .to_string();
    assert_eq!(
        parse_graph(&untrusted),
        Err(GraphParseError::UntrustedNode {
            id: "owner/repo#1".to_owned(),
        })
    );

    let cyclic = json!({
        "nodes": [
            { "id": "owner/repo#1", "state": "blocked" },
            { "id": "owner/repo#2", "state": "blocked" }
        ],
        "edges": {
            "declared": [
                { "from": "owner/repo#1", "to": "owner/repo#2" },
                { "from": "owner/repo#2", "to": "owner/repo#1" }
            ]
        }
    })
    .to_string();
    assert_eq!(parse_graph(&cyclic), Err(GraphParseError::CycleDetected));

    let self_loop = json!({
        "nodes": [
            { "id": "owner/repo#1", "state": "blocked" }
        ],
        "edges": {
            "declared": [
                { "from": "owner/repo#1", "to": "owner/repo#1" }
            ]
        }
    })
    .to_string();
    assert_eq!(parse_graph(&self_loop), Err(GraphParseError::CycleDetected));
}

#[test]
fn parse_graph_rejects_node_and_edge_count_bounds() {
    let empty = json!({ "nodes": [], "edges": { "declared": [] } }).to_string();
    assert_eq!(parse_graph(&empty), Err(GraphParseError::EmptyGraph));

    let too_many_nodes: Vec<Value> = (1..=(MAX_GRAPH_NODES + 1))
        .map(|n| json!({ "id": issue_id(n), "state": "open" }))
        .collect();
    let over_nodes = json!({
        "nodes": too_many_nodes,
        "edges": { "declared": [] }
    })
    .to_string();
    assert_eq!(
        parse_graph(&over_nodes),
        Err(GraphParseError::TooManyNodes {
            count: MAX_GRAPH_NODES + 1,
            limit: MAX_GRAPH_NODES,
        })
    );

    let too_many_edges: Vec<Value> = (0..=MAX_GRAPH_EDGES)
        .map(|_| json!({ "from": "owner/repo#1", "to": "owner/repo#2" }))
        .collect();
    let over_edges = json!({
        "nodes": [
            { "id": "owner/repo#1", "state": "done" },
            { "id": "owner/repo#2", "state": "wip" }
        ],
        "edges": { "declared": too_many_edges }
    })
    .to_string();
    assert_eq!(
        parse_graph(&over_edges),
        Err(GraphParseError::TooManyEdges {
            count: MAX_GRAPH_EDGES + 1,
            limit: MAX_GRAPH_EDGES,
        })
    );
}

#[test]
fn slice_counts_boundary_ghosts_against_final_visible_node_set() {
    // Descendant triangle: F -> A, F -> B, A -> B at depth 1.
    // B is visible in the final slice, so A must NOT emit a descendant ghost for B.
    let desc_triangle = json!({
        "nodes": [
            { "id": "o/r#1", "state": "wip" },
            { "id": "o/r#2", "state": "blocked" },
            { "id": "o/r#3", "state": "blocked" }
        ],
        "edges": {
            "declared": [
                { "from": "o/r#1", "to": "o/r#2" },
                { "from": "o/r#1", "to": "o/r#3" },
                { "from": "o/r#2", "to": "o/r#3" }
            ]
        }
    })
    .to_string();
    let g_desc = parse_graph(&desc_triangle).expect("valid descendant triangle");
    let s_desc = slice(&g_desc, "o/r#1", 1);
    assert!(
        !s_desc.nodes.iter().any(|n| n.ghost),
        "visible sibling #3 must not produce a descendant ghost: {:?}",
        s_desc.nodes
    );

    // Ancestor triangle: A -> F, B -> F, A -> B at depth 1.
    // A is visible in the final slice, so B must NOT emit an ancestor ghost for A.
    let anc_triangle = json!({
        "nodes": [
            { "id": "o/r#1", "state": "done" },
            { "id": "o/r#2", "state": "done" },
            { "id": "o/r#3", "state": "wip" }
        ],
        "edges": {
            "declared": [
                { "from": "o/r#1", "to": "o/r#3" },
                { "from": "o/r#2", "to": "o/r#3" },
                { "from": "o/r#1", "to": "o/r#2" }
            ]
        }
    })
    .to_string();
    let g_anc = parse_graph(&anc_triangle).expect("valid ancestor triangle");
    let s_anc = slice(&g_anc, "o/r#3", 1);
    assert!(
        !s_anc.nodes.iter().any(|n| n.ghost),
        "visible parent #1 must not produce an ancestor ghost: {:?}",
        s_anc.nodes
    );

    // 41 direct children connected in a chain: 42 total visible nodes must NOT collapse.
    let mut nodes = vec![json!({ "id": "o/r#1", "state": "wip" })];
    let mut edges = Vec::new();
    for i in 2..=42 {
        nodes.push(json!({ "id": format!("o/r#{i}"), "state": "blocked" }));
        edges.push(json!({ "from": "o/r#1", "to": format!("o/r#{i}") }));
        if i > 2 {
            edges.push(json!({ "from": format!("o/r#{}", i - 1), "to": format!("o/r#{i}") }));
        }
    }
    let chain = json!({ "nodes": nodes, "edges": { "declared": edges } }).to_string();
    let g_chain = parse_graph(&chain).expect("valid 42-node chain");
    let s_chain = slice(&g_chain, "o/r#1", 1);
    assert!(
        !s_chain.collapsed_to_focus,
        "42 visible nodes must not collapse"
    );
    assert_eq!(s_chain.total_nodes, 42);
    assert!(!s_chain.nodes.iter().any(|n| n.ghost));
}

#[test]
fn sanitize_handles_repeated_unterminated_string_escapes_in_linear_time() {
    let payload = "\u{001b}P".repeat(20_000);
    let cleaned = sanitize_terminal_text(&payload);
    assert_eq!(cleaned, "");
}

#[test]
fn slice_collapses_large_neighborhood_over_80_nodes_to_focus_only() {
    // 1 focus node + 80 direct children = 81 nodes (> MAX_VISIBLE_SLICE_NODES).
    let mut nodes = vec![json!({ "id": issue_id(1), "state": "wip" })];
    let mut edges = Vec::new();
    for n in 2..=(MAX_VISIBLE_SLICE_NODES + 1) {
        nodes.push(json!({ "id": issue_id(n), "state": "blocked" }));
        edges.push(json!({ "from": issue_id(1), "to": issue_id(n) }));
    }
    let graph = parse_graph(&json!({ "nodes": nodes, "edges": { "declared": edges } }).to_string())
        .expect("81-node star graph must parse");

    let collapsed = slice(&graph, &issue_id(1), 1);
    assert!(collapsed.collapsed_to_focus);
    assert_eq!(collapsed.total_nodes, MAX_VISIBLE_SLICE_NODES + 1);
    assert_eq!(collapsed.nodes.len(), 1);
    assert_eq!(collapsed.nodes[0].id, issue_id(1));
    assert_eq!(collapsed.nodes[0].edges, Vec::<String>::new());

    // Exactly 80 nodes stays expanded.
    let mut exact_nodes = vec![json!({ "id": issue_id(1), "state": "wip" })];
    let mut exact_edges = Vec::new();
    for n in 2..=MAX_VISIBLE_SLICE_NODES {
        exact_nodes.push(json!({ "id": issue_id(n), "state": "blocked" }));
        exact_edges.push(json!({ "from": issue_id(1), "to": issue_id(n) }));
    }
    let exact_graph = parse_graph(
        &json!({ "nodes": exact_nodes, "edges": { "declared": exact_edges } }).to_string(),
    )
    .expect("80-node star graph must parse");
    let expanded = slice(&exact_graph, &issue_id(1), 1);
    assert!(!expanded.collapsed_to_focus);
    assert_eq!(expanded.nodes.len(), MAX_VISIBLE_SLICE_NODES);
}

// V-04 (oracle: tests/view.test.ts "ignores incomplete tail records and never displays arbitrary payloads")
#[test]
fn history_deduplicates_ignores_incomplete_tail_counts_invalid_and_strips_extra_fields() {
    let line = json!({
        "event": "result",
        "run": "01M9S68YTC4YXMS24V4ME7RRFD",
        "seq": 2,
        "t": 1234,
        "outcome": "passed",
        "pr": "https://github.com/org/demo/pull/42",
        "secret": "not-for-output",
    })
    .to_string();
    let raw = format!("{line}\n{line}\n{{bad}}\n{{\"event\":");
    let result = history(&raw);

    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.invalid, 1);
    assert_eq!(
        result.rows[0],
        "00:00:01  E7RRFD  \u{2014}  passed org/demo#42"
    );
    assert!(
        !result.rows[0].contains("not-for-output"),
        "arbitrary payload fields must never leak into formatted rows"
    );
}

#[test]
fn history_tracks_tool_formats_end_and_keeps_last_100_rows() {
    let run = "01M9S68YTC4YXMS24V4ME7RRFD";
    let mut lines = String::new();
    lines.push_str(
        &json!({
            "event": "receipt.head",
            "run": run,
            "seq": 1,
            "t": 31_911_000,
            "tool": "gh-wait"
        })
        .to_string(),
    );
    lines.push('\n');
    for seq in 2..=120_u64 {
        lines.push_str(
            &json!({
                "event": "result",
                "run": run,
                "seq": seq,
                "t": 31_911_000 + seq * 1_000,
                "outcome": "waiting",
                "pr": "https://github.com/example/widgets/pull/7"
            })
            .to_string(),
        );
        lines.push('\n');
    }
    lines.push_str(
        &json!({
            "event": "end",
            "run": run,
            "seq": 121,
            "t": 32_032_000,
            "status": 0
        })
        .to_string(),
    );
    lines.push('\n');

    let page = history(&lines);
    assert_eq!(page.invalid, 0);
    assert_eq!(page.rows.len(), MAX_HISTORY_ROWS);
    assert_eq!(
        page.rows.last().map(String::as_str),
        Some("08:53:52  E7RRFD  gh-wait  exit 0")
    );
    assert!(
        page.rows[0].contains("gh-wait  waiting example/widgets#7"),
        "tool resolved from receipt.head must persist even after head scrolls past the 100-row window"
    );
}

#[test]
fn sanitize_title_strips_ansi_sequences_control_chars_and_newlines() {
    let input = json!({
        "nodes": [
            {
                "id": "owner/repo#1",
                "title": "\u{001b}[31mDanger\u{001b}[0m \u{001b}]8;;https://evil.example\u{0007}link\u{001b}]8;;\u{0007}\r\nline2\tcol\u{0007}\u{007f}",
                "state": "wip"
            },
            {
                "id": "owner/repo#2",
                "title": null,
                "state": "blocked"
            }
        ],
        "edges": { "declared": [] }
    })
    .to_string();

    let graph = parse_graph(&input).expect("valid graph");
    assert_eq!(
        sanitize_title(&graph, "owner/repo#1"),
        "Danger link line2  col"
    );
    assert_eq!(sanitize_title(&graph, "owner/repo#2"), "owner/repo#2");
    assert_eq!(sanitize_title(&graph, "owner/repo#999"), "owner/repo#999");

    // Also verify CSI cursor clear and DCS sequences are stripped cleanly.
    assert_eq!(
        sanitize_terminal_text("\u{001b}[2J\u{001b}[H\u{001b}Pignored\u{001b}\\ok"),
        "ok"
    );
}

#[test]
fn parse_graph_selects_first_topological_root_when_no_wip_and_rejects_bad_syntax() {
    let no_wip = json!({
        "nodes": [
            { "id": "owner/repo#2", "state": "blocked" },
            { "id": "owner/repo#1", "state": "done" }
        ],
        "edges": {
            "declared": [{ "from": "owner/repo#1", "to": "owner/repo#2" }]
        }
    })
    .to_string();
    let graph = parse_graph(&no_wip).expect("valid acyclic graph");
    assert_eq!(graph.first(), "owner/repo#1");

    let bad_id = json!({
        "nodes": [{ "id": "not-an-issue", "state": "wip" }],
        "edges": { "declared": [] }
    })
    .to_string();
    assert_eq!(
        parse_graph(&bad_id),
        Err(GraphParseError::InvalidNodeId {
            id: "not-an-issue".to_owned(),
        })
    );

    let bad_state = json!({
        "nodes": [{ "id": "owner/repo#1", "state": "WIP!" }],
        "edges": { "declared": [] }
    })
    .to_string();
    assert_eq!(
        parse_graph(&bad_state),
        Err(GraphParseError::InvalidNodeState {
            id: "owner/repo#1".to_owned(),
            state: "WIP!".to_owned(),
        })
    );
}

#[test]
fn docs_example_graph_parses_and_matches_viewer_readme_listing() {
    let example = include_str!("../../../docs/examples/tasks.json");
    let graph = parse_graph(example).expect("docs/examples/tasks.json must parse");
    assert_eq!(graph.first(), "example/widgets#1");
    let view = slice(&graph, graph.first(), 1);
    assert_eq!(view.nodes.len(), 2);
    assert_eq!(view.nodes[0].label, "#1");
    assert_eq!(view.nodes[0].badge.as_deref(), Some("wip"));
    assert_eq!(view.nodes[1].label, "#2");
    assert_eq!(view.nodes[1].badge.as_deref(), Some("unlocks"));
    assert_eq!(sanitize_title(&graph, "example/widgets#1"), "Write guide");
}
