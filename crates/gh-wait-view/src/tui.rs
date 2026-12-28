//! Pure Ratatui TUI model, keyboard update logic, and screen renderer for
//! `gh-wait-view`.
//!
//! This module ports `packages/gh-wait-view/src/app.ts` and `surface.ts` onto
//! Ratatui with zero terminal I/O so every view state and keybinding is
//! deterministically testable via `ratatui::backend::TestBackend`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gh_wait_adapters::view_fs::Feed;
use gh_wait_domain::view::{GraphSlice, SliceNode, move_focus, sanitize_title, slice};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::collections::{BTreeMap, BTreeSet};

const MIN_DEPTH: usize = 1;
const MAX_DEPTH: usize = 3;
const GRAPH_HELP: &str = "↑↓←→ move   Enter focus   +/- hops   [ ] history   q quit";
const HISTORY_HELP: &str = "[ ] history   q quit";

/// Loop control decision returned by [`ViewModel::handle_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Keep running the event loop.
    Continue,
    /// Exit the TUI cleanly.
    Quit,
}

/// Complete observable UI state for `gh-wait-view`.
#[derive(Debug, Clone)]
pub struct ViewModel {
    cols: u16,
    rows: u16,
    feed: Feed,
    home: String,
    focus: String,
    selected: String,
    depth: usize,
    lost: bool,
    offset: usize,
    graph_slice: Option<GraphSlice>,
    layers: Vec<Vec<usize>>,
}

impl ViewModel {
    /// Initializes the viewer model from the initial [`Feed`] and optional
    /// `--focus` home node.
    pub fn new(feed: Feed, home: String, cols: u16, rows: u16) -> Self {
        let mut model = Self {
            cols,
            rows,
            feed,
            focus: home.clone(),
            home,
            selected: String::new(),
            depth: MIN_DEPTH,
            lost: false,
            offset: 0,
            graph_slice: None,
            layers: Vec::new(),
        };
        model.recompute_graph(None);
        model
    }

    /// Borrows the latest [`Feed`].
    pub const fn feed(&self) -> &Feed {
        &self.feed
    }

    /// Active graph focus node ID (empty when no graph is loaded).
    pub fn focus(&self) -> &str {
        &self.focus
    }

    /// Currently highlighted node ID in the DAG pane.
    pub fn selected(&self) -> &str {
        &self.selected
    }

    /// Active hop radius (`1..=3`).
    pub const fn depth(&self) -> usize {
        self.depth
    }

    /// Current history scrollback offset (`0` means following latest rows).
    pub const fn offset(&self) -> usize {
        self.offset
    }

    /// Applies a refreshed [`Feed`], recomputing the graph slice only when the
    /// graph content changed and clamping the history scroll offset.
    pub fn apply_feed(&mut self, feed: Feed) {
        let graph_changed = feed.graph != self.feed.graph;
        let prev_selected = (!self.selected.is_empty()).then(|| self.selected.clone());
        self.feed = feed;
        self.clamp_offset();
        if graph_changed {
            self.recompute_graph(prev_selected.as_deref());
        }
    }

    /// Updates the terminal viewport dimensions.
    pub const fn resize(&mut self, cols: u16, rows: u16) {
        self.cols = cols;
        self.rows = rows;
    }

    /// Processes one keyboard event and returns whether to continue or quit.
    pub fn handle_key(&mut self, key: KeyEvent) -> Action {
        if key.code == KeyCode::Char('q')
            || (key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c'))
        {
            return Action::Quit;
        }
        match key.code {
            KeyCode::Char('[') => {
                self.offset = self.offset.saturating_add(1);
                self.clamp_offset();
            }
            KeyCode::Char(']') => {
                self.offset = self.offset.saturating_sub(1);
            }
            KeyCode::Enter => self.focus_selected(),
            KeyCode::Char('+' | '=') => self.adjust_depth(1),
            KeyCode::Char('-') => self.adjust_depth(-1),
            KeyCode::Up => self.move_vertical(-1),
            KeyCode::Down => self.move_vertical(1),
            KeyCode::Left => self.move_horizontal(-1),
            KeyCode::Right => self.move_horizontal(1),
            _ => {}
        }
        Action::Continue
    }

    fn clamp_offset(&mut self) {
        let max_offset = self.feed.rows.len().saturating_sub(1);
        if self.offset > max_offset {
            self.offset = max_offset;
        }
    }

    fn focus_selected(&mut self) {
        let Some(graph) = self.feed.graph.as_ref() else {
            return;
        };
        if graph.contains_node(&self.selected) {
            self.focus.clone_from(&self.selected);
            self.recompute_graph(None);
        }
    }

    fn adjust_depth(&mut self, delta: isize) {
        if self.feed.graph.is_none() {
            return;
        }
        let next = if delta > 0 {
            self.depth.saturating_add(1).min(MAX_DEPTH)
        } else {
            self.depth.saturating_sub(1).max(MIN_DEPTH)
        };
        if next != self.depth {
            self.depth = next;
            let prev = self.selected.clone();
            self.recompute_graph(Some(&prev));
        }
    }

    fn recompute_graph(&mut self, preferred_selected: Option<&str>) {
        let Some(graph) = self.feed.graph.as_ref() else {
            self.graph_slice = None;
            self.layers.clear();
            self.selected.clear();
            self.lost = false;
            return;
        };
        let candidate = if !self.focus.is_empty() {
            self.focus.as_str()
        } else if !self.home.is_empty() {
            self.home.as_str()
        } else {
            graph.first()
        };
        let outcome = move_focus(graph, candidate, &self.home);
        let selection_lost = preferred_selected.is_some_and(|id| !graph.contains_node(id));
        let neighborhood = slice(graph, &outcome.focus, self.depth);
        let next_selected = preferred_selected
            .filter(|id| neighborhood.nodes.iter().any(|n| n.id == *id))
            .map_or_else(|| outcome.focus.clone(), str::to_owned);
        self.layers = compute_layers(&neighborhood);
        self.focus = outcome.focus;
        self.selected = next_selected;
        self.lost = outcome.lost || selection_lost;
        self.graph_slice = Some(neighborhood);
    }

    fn move_horizontal(&mut self, delta: isize) {
        let Some(slice_data) = self.graph_slice.as_ref() else {
            return;
        };
        let Some((layer_idx, col_idx)) = self.selected_coords(slice_data) else {
            return;
        };
        let Some(layer) = self.layers.get(layer_idx) else {
            return;
        };
        let next_col = if delta > 0 {
            col_idx.saturating_add(1).min(layer.len().saturating_sub(1))
        } else {
            col_idx.saturating_sub(1)
        };
        if let Some(&node_idx) = layer.get(next_col)
            && let Some(node) = slice_data.nodes.get(node_idx)
        {
            self.selected.clone_from(&node.id);
        }
    }

    fn move_vertical(&mut self, delta: isize) {
        let Some(slice_data) = self.graph_slice.as_ref() else {
            return;
        };
        let Some((layer_idx, col_idx)) = self.selected_coords(slice_data) else {
            return;
        };
        let Some(current_idx) = self
            .layers
            .get(layer_idx)
            .and_then(|layer| layer.get(col_idx))
            .copied()
        else {
            return;
        };

        // Prefer a direct neighbor along an in-slice edge (parent for Up, child for Down).
        if delta > 0 {
            if let Some(current) = slice_data.nodes.get(current_idx)
                && let Some(first_child) = current.edges.first()
            {
                self.selected.clone_from(first_child);
                return;
            }
        } else if let Some(parent) = slice_data
            .nodes
            .iter()
            .find(|node| node.edges.iter().any(|edge| edge == &self.selected))
        {
            self.selected.clone_from(&parent.id);
            return;
        }

        let target_layer = if delta > 0 {
            layer_idx.checked_add(1)
        } else {
            layer_idx.checked_sub(1)
        };
        if let Some(layer) = target_layer.and_then(|idx| self.layers.get(idx))
            && let Some(&node_idx) = layer.get(col_idx.min(layer.len().saturating_sub(1)))
            && let Some(node) = slice_data.nodes.get(node_idx)
        {
            self.selected.clone_from(&node.id);
        }
    }

    fn selected_coords(&self, slice_data: &GraphSlice) -> Option<(usize, usize)> {
        for (layer_idx, layer) in self.layers.iter().enumerate() {
            for (col_idx, &node_idx) in layer.iter().enumerate() {
                if slice_data
                    .nodes
                    .get(node_idx)
                    .is_some_and(|n| n.id == self.selected)
                {
                    return Some((layer_idx, col_idx));
                }
            }
        }
        None
    }

    fn note_line(&self) -> String {
        let Some(slice_data) = self.graph_slice.as_ref() else {
            return String::new();
        };
        if slice_data.collapsed_to_focus {
            return format!(
                "Large slice \u{2022} {} nodes \u{2022} focus only",
                slice_data.total_nodes
            );
        }
        let following = self
            .feed
            .graph
            .as_ref()
            .and_then(|g| g.children(&self.focus))
            .map_or(0, BTreeSet::len);
        match following {
            0 => "No successors in snapshot".to_owned(),
            1 => "1 direct successor".to_owned(),
            n => format!("{n} direct successors"),
        }
    }
}

/// Renders the current [`ViewModel`] onto a Ratatui [`Frame`].
pub fn render(frame: &mut Frame<'_>, model: &ViewModel) {
    let area = frame.area();
    let width = usize::from(area.width.max(1));
    let height = usize::from(area.height.max(1));

    let mut lines: Vec<Line<'static>> = Vec::new();
    let status = status_line(model);
    if !status.is_empty() {
        lines.push(Line::styled(
            clip_to_width(&status, width),
            Style::default().fg(Color::Yellow),
        ));
    }

    if let (Some(graph), Some(slice_data)) = (model.feed.graph.as_ref(), model.graph_slice.as_ref())
    {
        let header = format!(
            "TASKALISK   {}   \u{00b1}{}   {} UTC",
            model.focus, model.depth, model.feed.stamp
        );
        lines.push(Line::styled(
            clip_to_width(&header, width),
            Style::default().add_modifier(Modifier::BOLD),
        ));

        let max_dag_lines = compute_dag_budget(height, model.depth);
        let dag_lines = render_dag_viewport(
            slice_data,
            &model.layers,
            &model.selected,
            width,
            max_dag_lines,
        );
        lines.extend(dag_lines);

        let selected_title = sanitize_title(graph, &model.selected);
        lines.push(Line::raw(clip_to_width(&selected_title, width)));
        lines.push(Line::styled(
            clip_to_width(&model.note_line(), width),
            Style::default().fg(Color::DarkGray),
        ));
    }

    let history_header = if model.offset > 0 {
        format!("PARLEY-VOUS   /   UTC   \u{2191} {}", model.offset)
    } else {
        "PARLEY-VOUS   /   UTC   \u{2022} following".to_owned()
    };
    lines.push(Line::styled(
        clip_to_width(&history_header, width),
        Style::default().add_modifier(Modifier::BOLD),
    ));

    let body_capacity = height.saturating_sub(1);
    let room = body_capacity.saturating_sub(lines.len()).max(1);
    let end = model.feed.rows.len().saturating_sub(model.offset);
    let start = end.saturating_sub(room);
    let visible_rows = model.feed.rows.get(start..end).unwrap_or(&[]);
    if visible_rows.is_empty() {
        lines.push(Line::styled(
            clip_to_width("Waiting for history\u{2026}", width),
            Style::default().fg(Color::DarkGray),
        ));
    } else {
        for row in visible_rows {
            lines.push(Line::raw(clip_to_width(row, width)));
        }
    }

    lines.truncate(body_capacity);
    while lines.len() < body_capacity {
        lines.push(Line::raw(""));
    }

    let help = if model.feed.graph.is_some() {
        GRAPH_HELP
    } else {
        HISTORY_HELP
    };
    lines.push(Line::styled(
        clip_to_width(help, width),
        Style::default().fg(Color::DarkGray),
    ));

    let paragraph = Paragraph::new(lines);
    frame.render_widget(
        paragraph,
        Rect::new(area.x, area.y, area.width, area.height),
    );
}

fn status_line(model: &ViewModel) -> String {
    let mut text = model.feed.warnings.join(" \u{2022} ");
    if model.lost {
        if !text.is_empty() {
            text.push_str("  ");
        }
        text.push_str("Selection removed");
    }
    text
}

fn compute_dag_budget(height: usize, depth: usize) -> usize {
    let half = height.saturating_mul(52) / 100;
    let by_depth = 3_usize.saturating_add(6_usize.saturating_mul(depth));
    by_depth.min(half).clamp(3, 18)
}

fn compute_layers(slice_data: &GraphSlice) -> Vec<Vec<usize>> {
    let id_to_idx: BTreeMap<&str, usize> = slice_data
        .nodes
        .iter()
        .enumerate()
        .map(|(idx, node)| (node.id.as_str(), idx))
        .collect();
    let count = slice_data.nodes.len();
    let mut depths = vec![0_usize; count];

    // Longest-path layering over an acyclic slice (bounded to `count` passes).
    for _ in 0..count {
        let mut changed = false;
        for (src_idx, node) in slice_data.nodes.iter().enumerate() {
            let src_depth = depths.get(src_idx).copied().unwrap_or(0);
            for dst_id in &node.edges {
                if let Some(&dst_idx) = id_to_idx.get(dst_id.as_str())
                    && let Some(dst_depth) = depths.get_mut(dst_idx)
                {
                    let candidate = src_depth.saturating_add(1);
                    if candidate > *dst_depth {
                        *dst_depth = candidate;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }

    let max_depth = depths.iter().copied().max().unwrap_or(0);
    let mut layers = vec![Vec::new(); max_depth.saturating_add(1)];
    for (idx, depth) in depths.into_iter().enumerate() {
        if let Some(layer) = layers.get_mut(depth) {
            layer.push(idx);
        }
    }
    layers
}

fn render_dag_viewport(
    slice_data: &GraphSlice,
    layers: &[Vec<usize>],
    selected: &str,
    width: usize,
    max_lines: usize,
) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let mut selected_rows: Option<(usize, usize)> = None;
    let mut selected_cols: Option<(usize, usize)> = None;

    for (layer_idx, layer) in layers.iter().enumerate() {
        if layer.is_empty() {
            continue;
        }
        let gap = 2_usize;
        let total_gaps = gap.saturating_mul(layer.len().saturating_sub(1));
        let per_box = width
            .saturating_sub(total_gaps)
            .checked_div(layer.len())
            .unwrap_or(width)
            .clamp(14, 32);

        let mut top_spans = Vec::new();
        let mut mid_spans = Vec::new();
        let mut bot_spans = Vec::new();
        let row_start = out.len();
        let mut col_cursor = 0_usize;

        for (col, &node_idx) in layer.iter().enumerate() {
            let Some(node) = slice_data.nodes.get(node_idx) else {
                continue;
            };
            if col > 0 {
                let spacer = " ".repeat(gap);
                top_spans.push(Span::raw(spacer.clone()));
                mid_spans.push(Span::raw(spacer.clone()));
                bot_spans.push(Span::raw(spacer));
                col_cursor = col_cursor.saturating_add(gap);
            }
            let is_selected = node.id == selected;
            if is_selected {
                selected_rows = Some((row_start, row_start.saturating_add(3)));
                selected_cols = Some((col_cursor, col_cursor.saturating_add(per_box)));
            }
            let style = node_style(node, is_selected);
            let inner = per_box.saturating_sub(2);
            let bar = "\u{2500}".repeat(inner);
            let content = center_text(&node_caption(node), inner);
            top_spans.push(Span::styled(format!("\u{256d}{bar}\u{256e}"), style));
            mid_spans.push(Span::styled(format!("\u{2502}{content}\u{2502}"), style));
            bot_spans.push(Span::styled(format!("\u{2570}{bar}\u{256f}"), style));
            col_cursor = col_cursor.saturating_add(per_box);
        }

        out.push(Line::from(top_spans));
        out.push(Line::from(mid_spans));
        out.push(Line::from(bot_spans));

        if layer_idx.saturating_add(1) < layers.len() {
            let connector_col = per_box / 2;
            let pad = " ".repeat(connector_col);
            out.push(Line::raw(format!("{pad}\u{2502}")));
            out.push(Line::raw(format!("{pad}\u{25bc}")));
        }
    }

    let row_offset = compute_window_start(out.len(), max_lines, selected_rows);
    let col_offset = selected_cols.map_or(0, |(start, end)| {
        if end <= width {
            0
        } else {
            end.saturating_sub(width).min(start)
        }
    });

    out.into_iter()
        .skip(row_offset)
        .take(max_lines)
        .map(|line| slice_line_horizontal(line, col_offset, width))
        .collect()
}

fn compute_window_start(total: usize, viewport: usize, target: Option<(usize, usize)>) -> usize {
    if total <= viewport || viewport == 0 {
        return 0;
    }
    let Some((start, end)) = target else {
        return 0;
    };
    if end <= viewport {
        return 0;
    }
    let max_start = total.saturating_sub(viewport);
    let target_len = end.saturating_sub(start);
    let centered = if viewport > target_len {
        start.saturating_sub((viewport - target_len) / 2)
    } else {
        start
    };
    centered.min(max_start)
}

fn slice_line_horizontal(line: Line<'static>, start_col: usize, width: usize) -> Line<'static> {
    if start_col == 0 {
        return line;
    }
    let end_col = start_col.saturating_add(width);
    let mut col = 0_usize;
    let mut clipped_spans = Vec::new();

    for span in line.spans {
        let mut piece = String::new();
        for ch in span.content.chars() {
            if col >= start_col && col < end_col {
                piece.push(ch);
            }
            col = col.saturating_add(1);
            if col >= end_col {
                break;
            }
        }
        if !piece.is_empty() {
            clipped_spans.push(Span::styled(piece, span.style));
        }
        if col >= end_col {
            break;
        }
    }

    Line::from(clipped_spans)
}

fn node_caption(node: &SliceNode) -> String {
    match node.badge.as_deref() {
        Some(badge) => format!("{} {badge}", node.label),
        None => node.label.clone(),
    }
}

fn node_style(node: &SliceNode, is_selected: bool) -> Style {
    let color = match node.badge.as_deref() {
        Some("done" | "unlocks") => Color::Green,
        Some("wip") => Color::Cyan,
        None => Color::DarkGray,
        Some(_) => Color::Yellow,
    };
    let mut style = Style::default().fg(color);
    if is_selected {
        style = style.add_modifier(Modifier::BOLD);
    }
    style
}

fn center_text(text: &str, width: usize) -> String {
    let clipped = clip_to_width(text, width);
    let len = clipped.chars().count();
    let pad = width.saturating_sub(len);
    let left = pad / 2;
    let right = pad.saturating_sub(left);
    format!("{}{clipped}{}", " ".repeat(left), " ".repeat(right))
}

fn clip_to_width(text: &str, width: usize) -> String {
    text.chars().take(width).collect()
}
