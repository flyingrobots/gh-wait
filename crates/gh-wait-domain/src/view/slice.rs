//! This module owns bounded bidirectional neighborhood slicing, `unlocks` /
//! `<N> more` badge computation, boundary ghost markers, and large-slice
//! focus-only collapse.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::dag::{TaskGraph, TaskNode};

/// Maximum number of nodes rendered in a neighborhood slice before collapsing
/// to the focus node alone.
pub const MAX_VISIBLE_SLICE_NODES: usize = 80;

/// ID prefix for ghost nodes indicating truncated ancestor branches.
pub const GHOST_ANCESTORS_PREFIX: &str = "__ghost_ancestors_";

/// ID prefix for ghost nodes indicating truncated descendant branches.
pub const GHOST_DESCENDANTS_PREFIX: &str = "__ghost_descendants_";

/// One rendered node (real or boundary ghost) inside a [`GraphSlice`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SliceNode {
    /// Node identifier (or `__ghost_ancestors_<id>` / `__ghost_descendants_<id>`).
    pub id: String,
    /// Short label (`#N` within the focus repo, full ID cross-repo, or ghost summary).
    pub label: String,
    /// Computed badge (`unlocks`, `<N> more`, `parked`, `blocked`, or node state).
    /// Always `None` for ghost nodes.
    pub badge: Option<String>,
    /// Outgoing child IDs present in the slice (including any descendant ghost).
    pub edges: Vec<String>,
    /// `true` when this node is a synthetic depth-boundary ghost marker.
    pub ghost: bool,
}

/// Bounded neighborhood slice centered on a focus node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphSlice {
    /// Visible nodes in the slice; collapsed to the focus node alone (with no
    /// edges) when `total_nodes > MAX_VISIBLE_SLICE_NODES`.
    pub nodes: Vec<SliceNode>,
    /// Total neighborhood node count (including ghosts) before any collapse.
    pub total_nodes: usize,
    /// `true` when `total_nodes > MAX_VISIBLE_SLICE_NODES` triggered focus-only collapse.
    pub collapsed_to_focus: bool,
}

struct GhostData {
    label: String,
    edges: Vec<String>,
}

struct SliceAccumulator {
    included_order: Vec<String>,
    included_set: BTreeSet<String>,
    ghosts: BTreeMap<String, GhostData>,
}

impl SliceAccumulator {
    fn new() -> Self {
        Self {
            included_order: Vec::new(),
            included_set: BTreeSet::new(),
            ghosts: BTreeMap::new(),
        }
    }

    fn include(&mut self, id: String) {
        if self.included_set.insert(id.clone()) {
            self.included_order.push(id);
        }
    }
}

/// Computes a bounded bidirectional neighborhood slice around `focus` up to `depth` hops.
///
/// When the resulting neighborhood (including boundary ghost markers) exceeds
/// [`MAX_VISIBLE_SLICE_NODES`], the returned [`GraphSlice`] collapses `nodes`
/// to the focus node alone with no edges and sets `collapsed_to_focus = true`.
pub fn slice(graph: &TaskGraph, focus: &str, depth: usize) -> GraphSlice {
    if !graph.contains_node(focus) {
        return GraphSlice {
            nodes: Vec::new(),
            total_nodes: 0,
            collapsed_to_focus: false,
        };
    }

    let mut acc = SliceAccumulator::new();
    let ancestor_boundary = collect_ancestors(graph, focus, depth, &mut acc);
    let descendant_boundary = collect_descendants(graph, focus, depth, &mut acc);
    add_ancestor_ghosts(graph, &ancestor_boundary, &mut acc);
    add_descendant_ghosts(graph, &descendant_boundary, &mut acc);

    let prefix = focus_repo_prefix(focus);
    let all_nodes: Vec<SliceNode> = acc
        .included_order
        .iter()
        .filter_map(|id| materialize_slice_node(graph, focus, &prefix, id, &acc))
        .collect();

    let total_nodes = all_nodes.len();
    if total_nodes > MAX_VISIBLE_SLICE_NODES {
        let focus_only = all_nodes
            .into_iter()
            .filter(|node| node.id == focus)
            .map(|mut node| {
                node.edges.clear();
                node
            })
            .collect();
        return GraphSlice {
            nodes: focus_only,
            total_nodes,
            collapsed_to_focus: true,
        };
    }

    GraphSlice {
        nodes: all_nodes,
        total_nodes,
        collapsed_to_focus: false,
    }
}

fn collect_ancestors(
    graph: &TaskGraph,
    focus: &str,
    max_depth: usize,
    acc: &mut SliceAccumulator,
) -> Vec<String> {
    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    let mut boundary = Vec::new();
    queue.push_back((focus.to_owned(), 0));

    while let Some((id, depth)) = queue.pop_front() {
        if !visited.insert(id.clone()) {
            continue;
        }
        acc.include(id.clone());
        let Some(parent_ids) = graph.parents(&id) else {
            continue;
        };
        if depth < max_depth {
            let next_depth = depth.saturating_add(1);
            for parent in parent_ids {
                if !visited.contains(parent) && graph.contains_node(parent) {
                    queue.push_back((parent.clone(), next_depth));
                }
            }
        } else {
            boundary.push(id);
        }
    }
    boundary
}

fn collect_descendants(
    graph: &TaskGraph,
    focus: &str,
    max_depth: usize,
    acc: &mut SliceAccumulator,
) -> Vec<String> {
    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    let mut boundary = Vec::new();
    queue.push_back((focus.to_owned(), 0));

    while let Some((id, depth)) = queue.pop_front() {
        if !visited.insert(id.clone()) {
            continue;
        }
        acc.include(id.clone());
        let Some(child_ids) = graph.children(&id) else {
            continue;
        };
        if depth < max_depth {
            let next_depth = depth.saturating_add(1);
            for child in child_ids {
                if !visited.contains(child) && graph.contains_node(child) {
                    queue.push_back((child.clone(), next_depth));
                }
            }
        } else {
            boundary.push(id);
        }
    }
    boundary
}

fn add_ancestor_ghosts(graph: &TaskGraph, boundary: &[String], acc: &mut SliceAccumulator) {
    for id in boundary {
        let Some(parent_ids) = graph.parents(id) else {
            continue;
        };
        let count = parent_ids
            .iter()
            .filter(|parent| !acc.included_set.contains(*parent) && graph.contains_node(parent))
            .count();
        if count > 0 {
            let ghost_id = format!("{GHOST_ANCESTORS_PREFIX}{id}");
            acc.include(ghost_id.clone());
            acc.ghosts.insert(
                ghost_id,
                GhostData {
                    label: format!("... {count} ancestor{}", if count == 1 { "" } else { "s" }),
                    edges: vec![id.clone()],
                },
            );
        }
    }
}

fn add_descendant_ghosts(graph: &TaskGraph, boundary: &[String], acc: &mut SliceAccumulator) {
    for id in boundary {
        let Some(child_ids) = graph.children(id) else {
            continue;
        };
        let count = child_ids
            .iter()
            .filter(|child| !acc.included_set.contains(*child) && graph.contains_node(child))
            .count();
        if count > 0 {
            let ghost_id = format!("{GHOST_DESCENDANTS_PREFIX}{id}");
            acc.include(ghost_id.clone());
            acc.ghosts.insert(
                ghost_id,
                GhostData {
                    label: format!(
                        "... {count} descendant{}",
                        if count == 1 { "" } else { "s" }
                    ),
                    edges: Vec::new(),
                },
            );
        }
    }
}

fn materialize_slice_node(
    graph: &TaskGraph,
    focus: &str,
    prefix: &str,
    id: &str,
    acc: &SliceAccumulator,
) -> Option<SliceNode> {
    if let Some(ghost) = acc.ghosts.get(id) {
        return Some(SliceNode {
            id: id.to_owned(),
            label: ghost.label.clone(),
            badge: None,
            edges: ghost.edges.clone(),
            ghost: true,
        });
    }

    let node = graph.node(id)?;
    let label = node
        .id
        .strip_prefix(prefix)
        .map_or_else(|| node.id.clone(), |num| format!("#{num}"));
    let badge = compute_badge(graph, node, focus);

    let mut edges: Vec<String> = graph
        .children(id)
        .into_iter()
        .flatten()
        .filter(|child| acc.included_set.contains(*child))
        .cloned()
        .collect();
    let desc_ghost_id = format!("{GHOST_DESCENDANTS_PREFIX}{id}");
    if acc.ghosts.contains_key(&desc_ghost_id) {
        edges.push(desc_ghost_id);
    }

    Some(SliceNode {
        id: node.id.clone(),
        label,
        badge: Some(badge),
        edges,
        ghost: false,
    })
}

fn compute_badge(graph: &TaskGraph, node: &TaskNode, focus: &str) -> String {
    let Some(parent_ids) = graph.parents(&node.id) else {
        return node.state.clone();
    };
    if !parent_ids.contains(focus) || node.state != "blocked" {
        return node.state.clone();
    }
    if let Some(status) = node.status.as_deref()
        && (status == "parked" || status == "blocked")
    {
        return status.to_owned();
    }
    let remaining = parent_ids
        .iter()
        .filter(|parent| {
            parent.as_str() != focus && graph.node(parent).is_none_or(|p| p.state != "done")
        })
        .count();
    if remaining > 0 {
        format!("{remaining} more")
    } else {
        "unlocks".to_owned()
    }
}

fn focus_repo_prefix(focus: &str) -> String {
    focus
        .split_once('#')
        .map_or_else(|| format!("{focus}#"), |(repo, _)| format!("{repo}#"))
}
