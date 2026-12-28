//! Pure Taskalisk DAG model and Parley-vous JSONL history parser for `gh-wait-view`.
//!
//! This module coordinates graph parsing/validation (`dag`), bounded
//! neighborhood slicing (`slice`), Parley-vous JSONL history parsing
//! (`history`), and terminal title sanitization (`sanitize`). All operations
//! are deterministic and perform zero I/O.
//!
//! # Example
//!
//! ```
//! use gh_wait_domain::view::{history, move_focus, parse_graph, sanitize_title, slice};
//!
//! let dag = r#"{
//!   "nodes": [
//!     { "id": "example/widgets#1", "title": "Write guide", "state": "wip" },
//!     { "id": "example/widgets#2", "title": "Publish guide", "state": "blocked" }
//!   ],
//!   "edges": {
//!     "declared": [{ "from": "example/widgets#1", "to": "example/widgets#2" }]
//!   }
//! }"#;
//! let graph = parse_graph(dag).expect("valid graph");
//! let focus = move_focus(&graph, "example/widgets#1", graph.first());
//! assert!(!focus.lost);
//! let neighborhood = slice(&graph, &focus.focus, 1);
//! assert_eq!(neighborhood.nodes.len(), 2);
//! assert_eq!(sanitize_title(&graph, "example/widgets#1"), "Write guide");
//! let page = history("");
//! assert!(page.rows.is_empty());
//! ```

#![deny(clippy::arithmetic_side_effects)]

mod dag;
mod history;
mod sanitize;
mod slice;

pub use dag::{
    FocusOutcome, GraphParseError, MAX_GRAPH_EDGES, MAX_GRAPH_NODES, TaskGraph, TaskNode,
    move_focus, parse_graph,
};
pub use history::{HistoryPage, MAX_HISTORY_ROWS, MAX_HISTORY_TIMESTAMP_MS, history};
pub use sanitize::{sanitize_terminal_text, sanitize_title};
pub use slice::{
    GHOST_ANCESTORS_PREFIX, GHOST_DESCENDANTS_PREFIX, GraphSlice, MAX_VISIBLE_SLICE_NODES,
    SliceNode, slice,
};
