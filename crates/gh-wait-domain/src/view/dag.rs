//! This module owns Taskalisk DAG snapshot parsing, validation, cycle
//! detection, and focus reconciliation.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use serde::Deserialize;

/// Maximum number of nodes permitted in a Taskalisk DAG snapshot.
pub const MAX_GRAPH_NODES: usize = 10_000;

/// Maximum number of declared edges permitted in a Taskalisk DAG snapshot.
pub const MAX_GRAPH_EDGES: usize = 50_000;

/// One validated node in a [`TaskGraph`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskNode {
    /// Canonical issue identifier (`OWNER/REPO#NUMBER`).
    pub id: String,
    /// Optional raw task title from the snapshot.
    pub title: Option<String>,
    /// Lowercase workflow state (`[a-z_-]+`, e.g. `done`, `wip`, `blocked`).
    pub state: String,
    /// Optional status metadata (e.g. `open`, `parked`, `blocked`).
    pub status: Option<String>,
}

/// Validated, acyclic Taskalisk dependency graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskGraph {
    nodes: BTreeMap<String, TaskNode>,
    node_order: Vec<String>,
    parents: BTreeMap<String, BTreeSet<String>>,
    children: BTreeMap<String, BTreeSet<String>>,
    first: String,
}

impl TaskGraph {
    /// Returns the number of nodes in the graph.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Returns `true` if the graph contains no nodes (always `false` for a
    /// validated [`TaskGraph`]).
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Returns `true` if the graph contains a node with `id`.
    pub fn contains_node(&self, id: &str) -> bool {
        self.nodes.contains_key(id)
    }

    /// Looks up a node by its canonical identifier.
    pub fn node(&self, id: &str) -> Option<&TaskNode> {
        self.nodes.get(id)
    }

    /// Returns the node IDs in snapshot declaration order.
    pub fn node_order(&self) -> &[String] {
        &self.node_order
    }

    /// Returns the direct prerequisites (parents) of `id`, if `id` exists.
    pub fn parents(&self, id: &str) -> Option<&BTreeSet<String>> {
        self.parents.get(id)
    }

    /// Returns the direct dependents (children) of `id`, if `id` exists.
    pub fn children(&self, id: &str) -> Option<&BTreeSet<String>> {
        self.children.get(id)
    }

    /// Returns the default initial focus node: the first `wip` node in input
    /// order, or otherwise the first topological root.
    pub fn first(&self) -> &str {
        &self.first
    }
}

/// Typed failure returned by [`parse_graph`] when a Taskalisk JSON snapshot is
/// malformed or violates graph invariants.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum GraphParseError {
    /// Input is not valid JSON or does not match the expected snapshot shape.
    InvalidJson(String),
    /// Graph contains zero nodes.
    EmptyGraph,
    /// Graph exceeds [`MAX_GRAPH_NODES`].
    TooManyNodes {
        /// Observed node count.
        count: usize,
        /// Maximum allowed node count.
        limit: usize,
    },
    /// Graph exceeds [`MAX_GRAPH_EDGES`].
    TooManyEdges {
        /// Observed edge count.
        count: usize,
        /// Maximum allowed edge count.
        limit: usize,
    },
    /// A node identifier failed `OWNER/REPO#NUMBER` validation.
    InvalidNodeId {
        /// The offending identifier.
        id: String,
    },
    /// A node state failed `^[a-z_-]+$` validation.
    InvalidNodeState {
        /// Identifier of the offending node.
        id: String,
        /// The offending state value.
        state: String,
    },
    /// Two or more nodes share the same identifier.
    DuplicateNodeId {
        /// The duplicated identifier.
        id: String,
    },
    /// A node is marked `untrusted: true`.
    UntrustedNode {
        /// Identifier of the untrusted node.
        id: String,
    },
    /// An edge references a node ID not declared in `nodes`.
    UndeclaredEdgeEndpoint {
        /// Edge source identifier.
        from: String,
        /// Edge target identifier.
        to: String,
        /// Missing endpoint identifier.
        missing: String,
    },
    /// The declared edges contain at least one directed cycle.
    CycleDetected,
}

impl fmt::Display for GraphParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson(msg) => write!(f, "invalid graph json: {msg}"),
            Self::EmptyGraph => write!(f, "graph must contain at least one node"),
            Self::TooManyNodes { count, limit } => {
                write!(f, "graph has {count} nodes, exceeding limit of {limit}")
            }
            Self::TooManyEdges { count, limit } => {
                write!(f, "graph has {count} edges, exceeding limit of {limit}")
            }
            Self::InvalidNodeId { id } => write!(f, "invalid node id: {id}"),
            Self::InvalidNodeState { id, state } => {
                write!(f, "invalid state {state:?} on node {id}")
            }
            Self::DuplicateNodeId { id } => write!(f, "duplicate node id: {id}"),
            Self::UntrustedNode { id } => write!(f, "untrusted node rejected: {id}"),
            Self::UndeclaredEdgeEndpoint { from, to, missing } => {
                write!(
                    f,
                    "edge {from} -> {to} references undeclared node {missing}"
                )
            }
            Self::CycleDetected => write!(f, "graph contains a cycle"),
        }
    }
}

impl std::error::Error for GraphParseError {}

/// Result of reconciling a selected node against a refreshed [`TaskGraph`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusOutcome {
    /// Active focus node identifier after reconciliation.
    pub focus: String,
    /// `true` when the previously selected node was absent from the snapshot.
    pub lost: bool,
}

#[derive(Deserialize)]
struct RawGraph {
    nodes: Vec<RawNode>,
    edges: RawEdges,
}

#[derive(Deserialize)]
struct RawNode {
    id: String,
    #[serde(default)]
    title: Option<String>,
    state: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    untrusted: Option<bool>,
}

#[derive(Deserialize)]
struct RawEdges {
    declared: Vec<RawEdge>,
}

#[derive(Deserialize)]
struct RawEdge {
    from: String,
    to: String,
}

/// Parses and validates a Taskalisk DAG JSON snapshot.
///
/// # Errors
///
/// Returns a [`GraphParseError`] if the JSON is malformed, contains untrusted
/// nodes, duplicate IDs, undeclared edge endpoints, cycles, zero nodes, more
/// than [`MAX_GRAPH_NODES`] nodes, or more than [`MAX_GRAPH_EDGES`] edges.
pub fn parse_graph(input: &str) -> Result<TaskGraph, GraphParseError> {
    let raw: RawGraph =
        serde_json::from_str(input).map_err(|err| GraphParseError::InvalidJson(err.to_string()))?;

    if raw.nodes.is_empty() {
        return Err(GraphParseError::EmptyGraph);
    }
    if raw.nodes.len() > MAX_GRAPH_NODES {
        return Err(GraphParseError::TooManyNodes {
            count: raw.nodes.len(),
            limit: MAX_GRAPH_NODES,
        });
    }
    if raw.edges.declared.len() > MAX_GRAPH_EDGES {
        return Err(GraphParseError::TooManyEdges {
            count: raw.edges.declared.len(),
            limit: MAX_GRAPH_EDGES,
        });
    }

    let mut nodes = BTreeMap::new();
    let mut node_order = Vec::with_capacity(raw.nodes.len());
    let mut parents: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut children: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for raw_node in raw.nodes {
        validate_node(&raw_node, &nodes)?;
        let id = raw_node.id;
        parents.insert(id.clone(), BTreeSet::new());
        children.insert(id.clone(), BTreeSet::new());
        node_order.push(id.clone());
        nodes.insert(
            id.clone(),
            TaskNode {
                id,
                title: raw_node.title,
                state: raw_node.state,
                status: raw_node.status,
            },
        );
    }

    for edge in raw.edges.declared {
        insert_edge(edge, &nodes, &mut parents, &mut children)?;
    }

    let topo = topological_order(&node_order, &parents, &children)?;
    let first = node_order
        .iter()
        .find(|id| nodes.get(id.as_str()).is_some_and(|n| n.state == "wip"))
        .or_else(|| topo.first())
        .cloned()
        .unwrap_or_default();

    Ok(TaskGraph {
        nodes,
        node_order,
        parents,
        children,
        first,
    })
}

/// Reconciles `selected` against `graph`, falling back to `home` or `graph.first()`.
pub fn move_focus(graph: &TaskGraph, selected: &str, home: &str) -> FocusOutcome {
    if graph.contains_node(selected) {
        return FocusOutcome {
            focus: selected.to_owned(),
            lost: false,
        };
    }
    let fallback = if graph.contains_node(home) {
        home
    } else {
        graph.first()
    };
    FocusOutcome {
        focus: fallback.to_owned(),
        lost: true,
    }
}

fn validate_node(
    raw_node: &RawNode,
    existing: &BTreeMap<String, TaskNode>,
) -> Result<(), GraphParseError> {
    if !is_valid_node_id(&raw_node.id) {
        return Err(GraphParseError::InvalidNodeId {
            id: raw_node.id.clone(),
        });
    }
    if !is_valid_node_state(&raw_node.state) {
        return Err(GraphParseError::InvalidNodeState {
            id: raw_node.id.clone(),
            state: raw_node.state.clone(),
        });
    }
    if raw_node.untrusted == Some(true) {
        return Err(GraphParseError::UntrustedNode {
            id: raw_node.id.clone(),
        });
    }
    if existing.contains_key(&raw_node.id) {
        return Err(GraphParseError::DuplicateNodeId {
            id: raw_node.id.clone(),
        });
    }
    Ok(())
}

fn insert_edge(
    edge: RawEdge,
    nodes: &BTreeMap<String, TaskNode>,
    parents: &mut BTreeMap<String, BTreeSet<String>>,
    children: &mut BTreeMap<String, BTreeSet<String>>,
) -> Result<(), GraphParseError> {
    if !is_valid_node_id(&edge.from) {
        return Err(GraphParseError::InvalidNodeId { id: edge.from });
    }
    if !is_valid_node_id(&edge.to) {
        return Err(GraphParseError::InvalidNodeId { id: edge.to });
    }
    if !nodes.contains_key(&edge.from) {
        return Err(GraphParseError::UndeclaredEdgeEndpoint {
            missing: edge.from.clone(),
            from: edge.from,
            to: edge.to,
        });
    }
    if !nodes.contains_key(&edge.to) {
        return Err(GraphParseError::UndeclaredEdgeEndpoint {
            missing: edge.to.clone(),
            from: edge.from,
            to: edge.to,
        });
    }
    if let Some(child_set) = children.get_mut(&edge.from) {
        child_set.insert(edge.to.clone());
    }
    if let Some(parent_set) = parents.get_mut(&edge.to) {
        parent_set.insert(edge.from);
    }
    Ok(())
}

fn topological_order(
    node_order: &[String],
    parents: &BTreeMap<String, BTreeSet<String>>,
    children: &BTreeMap<String, BTreeSet<String>>,
) -> Result<Vec<String>, GraphParseError> {
    let mut in_degree: BTreeMap<&str, usize> = BTreeMap::new();
    let mut queue: VecDeque<&str> = VecDeque::new();

    for id in node_order {
        let deg = parents.get(id.as_str()).map_or(0, BTreeSet::len);
        in_degree.insert(id.as_str(), deg);
        if deg == 0 {
            queue.push_back(id.as_str());
        }
    }

    let mut order = Vec::with_capacity(node_order.len());
    while let Some(key) = queue.pop_front() {
        order.push(key.to_owned());
        let Some(next_children) = children.get(key) else {
            continue;
        };
        for child in next_children {
            if let Some(deg) = in_degree.get_mut(child.as_str()) {
                *deg = deg.saturating_sub(1);
                if *deg == 0 {
                    queue.push_back(child.as_str());
                }
            }
        }
    }

    if order.len() != node_order.len() {
        return Err(GraphParseError::CycleDetected);
    }
    Ok(order)
}

pub(super) fn is_repo_segment(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

pub(super) fn is_ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_valid_node_id(id: &str) -> bool {
    let Some((repo_part, num_part)) = id.split_once('#') else {
        return false;
    };
    let Some((owner, repo)) = repo_part.split_once('/') else {
        return false;
    };
    is_repo_segment(owner) && is_repo_segment(repo) && is_ascii_digits(num_part)
}

fn is_valid_node_state(state: &str) -> bool {
    !state.is_empty()
        && state
            .bytes()
            .all(|b| b.is_ascii_lowercase() || matches!(b, b'_' | b'-'))
}
