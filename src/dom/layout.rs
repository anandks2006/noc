//! Shared layout engine over the Rust DOM core.
//!
//! This is Phase 6/7 of the shared DOM/layout rewrite. It consumes a Rust
//! `Document` and a `Stylesheet` and produces a mode-independent geometry tree.
//! Text, visual, and reader modes consume this output rather than re-deriving
//! text from the document.
//!
//! The current implementation is intentionally small: block/inline formatting,
//! the basic box model, monospace text measurement, semantic text projection,
//! and revision-based invalidation. Flexbox, Grid, advanced positioning, and
//! fragmentation are later milestones.

use std::collections::HashMap;

use super::css::{compute_style, pseudo_content, Stylesheet};
use super::document::Document;
use super::node::{NodeId, NodeKind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub left: i32,
}

impl Edges {
    pub fn horizontal(self) -> i32 {
        self.left + self.right
    }

    pub fn vertical(self) -> i32 {
        self.top + self.bottom
    }
}

#[derive(Clone, Debug)]
pub struct LayoutNode {
    pub node: Option<NodeId>,
    pub tag: Option<String>,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub margin: Edges,
    pub border: Edges,
    pub padding: Edges,
    pub display: String,
    pub visible: bool,
    pub text: Option<String>,
    pub color: String,
    pub background_color: String,
    pub font_weight: String,
    pub text_align: String,
    pub text_decoration: String,
    pub position: String,
    pub left: Option<i32>,
    pub top: Option<i32>,
    pub right: Option<i32>,
    pub bottom: Option<i32>,
    pub specified_width: i32,
    pub specified_height: i32,
    /// `<ol start>` or `<li value>` when explicitly provided.
    pub list_value: Option<i32>,
    pub children: Vec<LayoutNode>,
}

impl LayoutNode {
    pub fn new(node: Option<NodeId>, display: impl Into<String>) -> Self {
        Self {
            node,
            tag: None,
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            margin: Edges::default(),
            border: Edges::default(),
            padding: Edges::default(),
            display: display.into(),
            visible: true,
            text: None,
            color: String::new(),
            background_color: String::new(),
            font_weight: String::new(),
            text_align: String::new(),
            text_decoration: String::new(),
            position: "static".to_string(),
            left: None,
            top: None,
            right: None,
            bottom: None,
            specified_width: 0,
            specified_height: 0,
            list_value: None,
            children: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct LayoutTree {
    pub root: LayoutNode,
    pub viewport: (u32, u32),
    pub document_revision: u64,
    pub stylesheet_revision: u64,
}

impl LayoutTree {
    pub fn is_valid(
        &self,
        document: &Document,
        stylesheet: &Stylesheet,
        viewport: (u32, u32),
    ) -> bool {
        self.document_revision == document.revision()
            && self.stylesheet_revision == stylesheet.revision()
            && self.viewport == viewport
    }

    /// Flatten the layout tree into terminal lines in document order. Blocks
    /// are separated by one empty line; list items, headings, table rows and
    /// image alt text use the same semantic markers as Text Mode's snapshot
    /// renderer.
    pub fn to_text_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        render_layout_node(&self.root, &mut lines, 0);
        while lines.last().map(|line| line.is_empty()).unwrap_or(false) {
            lines.pop();
        }
        lines
    }
}

pub fn layout_document(
    document: &Document,
    stylesheet: &Stylesheet,
    viewport: (u32, u32),
) -> LayoutTree {
    let root = layout_node(
        document,
        stylesheet,
        document.root(),
        viewport.0 as i32,
        viewport,
    );
    LayoutTree {
        root,
        viewport,
        document_revision: document.revision(),
        stylesheet_revision: stylesheet.revision(),
    }
}

fn layout_node(
    document: &Document,
    stylesheet: &Stylesheet,
    node_id: NodeId,
    available_width: i32,
    viewport: (u32, u32),
) -> LayoutNode {
    let style = compute_style(document, stylesheet, node_id, viewport);
    let display = style.get("display").unwrap_or("inline").to_string();
    if display == "none" {
        let mut hidden = LayoutNode::new(Some(node_id), display);
        hidden.width = 0;
        hidden.height = 0;
        hidden.visible = false;
        return hidden;
    }
    let visible = style.get("visibility").unwrap_or("visible") != "hidden";

    let mut node = LayoutNode::new(Some(node_id), display.clone());
    node.visible = visible;
    node.margin = parse_edges(style.get("margin"), 0);
    node.padding = parse_edges(style.get("padding"), 0);
    node.border = parse_edges(style.get("border-width"), 0);
    node.color = style
        .get("color")
        .filter(|value| !value.eq_ignore_ascii_case("initial"))
        .unwrap_or("")
        .to_string();
    node.background_color = style
        .get("background-color")
        .or_else(|| style.get("background"))
        .filter(|value| {
            !value.eq_ignore_ascii_case("initial")
                && !value.eq_ignore_ascii_case("transparent")
                && !value.eq_ignore_ascii_case("none")
                && !value.eq_ignore_ascii_case("inherit")
        })
        .unwrap_or("")
        .to_string();
    node.font_weight = style.get("font-weight").unwrap_or("").to_string();
    node.text_align = style.get("text-align").unwrap_or("").to_string();
    node.text_decoration = style.get("text-decoration").unwrap_or("").to_string();
    node.position = style
        .get("position")
        .unwrap_or("static")
        .to_ascii_lowercase();
    node.left = parse_optional_px(style.get("left"));
    node.top = parse_optional_px(style.get("top"));
    node.right = parse_optional_px(style.get("right"));
    node.bottom = parse_optional_px(style.get("bottom"));

    let specified_width = parse_length(style.get("width"), available_width);
    let specified_height = parse_length(style.get("height"), viewport.1 as i32);
    let border_box = style
        .get("box-sizing")
        .is_some_and(|value| value.eq_ignore_ascii_case("border-box"));
    node.specified_width = specified_width;
    node.specified_height = specified_height;
    let content_width = if specified_width > 0 {
        if border_box {
            (specified_width - node.border.horizontal() - node.padding.horizontal()).max(0)
        } else {
            specified_width
        }
    } else {
        (available_width
            - node.margin.horizontal()
            - node.border.horizontal()
            - node.padding.horizontal())
        .max(0)
    };

    let Ok(node_ref) = document.node(node_id) else {
        return node;
    };
    match node_ref.kind() {
        NodeKind::Text(text) => {
            let mut text_node = LayoutNode::new(Some(node_id), display);
            text_node.visible = visible;
            let normalized = collapse_whitespace(text);
            text_node.width = normalized.chars().count().min(content_width as usize) as i32;
            text_node.height = 1;
            text_node.text = Some(normalized);
            text_node
        }
        NodeKind::Element(element) => {
            let tag = element.tag_name.clone();
            node.tag = Some(tag.clone());
            if matches!(tag.as_str(), "ol" | "li") {
                let attr = if tag == "ol" { "start" } else { "value" };
                node.list_value = document
                    .get_attribute(node_id, attr)
                    .ok()
                    .flatten()
                    .and_then(|value| value.trim().parse::<i32>().ok());
            }
            if tag == "img" {
                if visible {
                    let alt = document
                        .get_attribute(node_id, "alt")
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let text = image_placeholder(&alt);
                    node.text = Some(text.clone());
                    node.width = text.chars().count() as i32;
                }
                node.height = 1;
                return node;
            }
            if tag == "br" {
                if visible {
                    node.text = Some("\n".to_string());
                }
                node.width = 0;
                node.height = 1;
                return node;
            }
            if tag == "tr" {
                node.width = available_width;
                node.height = 1;
                if visible {
                    let row = table_row_text(document, stylesheet, node_id, viewport);
                    if !row.is_empty() {
                        node.text = Some(row);
                    }
                }
                return node;
            }
            let preformatted = tag == "pre";
            let children = document.flattened_children(node_id).unwrap_or_default();
            let is_flex = matches!(display.as_str(), "flex" | "inline-flex");
            let is_grid = matches!(display.as_str(), "grid" | "inline-grid");
            let mut block_children = Vec::new();
            let content_x = node.padding.left + node.border.left;
            let content_y = node.padding.top + node.border.top;
            let content_height;

            if is_flex {
                for child_id in children {
                    match document
                        .node(child_id)
                        .map(|child| child.kind().clone())
                        .ok()
                    {
                        Some(NodeKind::Text(text)) => {
                            if !visible || text.trim().is_empty() {
                                continue;
                            }
                            block_children.push(layout_node(
                                document,
                                stylesheet,
                                child_id,
                                content_width,
                                viewport,
                            ));
                        }
                        Some(NodeKind::Element(child_element)) => {
                            let child_style =
                                compute_style(document, stylesheet, child_id, viewport);
                            if child_style.get("display") == Some("none") {
                                continue;
                            }
                            let _ = child_element;
                            block_children.push(layout_node(
                                document,
                                stylesheet,
                                child_id,
                                content_width,
                                viewport,
                            ));
                        }
                        _ => {}
                    }
                }
                let direction = style
                    .get("flex-direction")
                    .unwrap_or("row")
                    .to_ascii_lowercase();
                let row = direction.starts_with("row");
                let column_gap = parse_gap(style.get("gap"), style.get("column-gap"));
                let row_gap = parse_gap(style.get("gap"), style.get("row-gap"));
                let reverse = direction.ends_with("reverse");
                if row {
                    let mut widths = vec![0i32; block_children.len()];
                    let mut flow_count = 0usize;
                    for (index, child) in block_children.iter_mut().enumerate() {
                        if matches!(child.position.as_str(), "absolute" | "fixed") {
                            place_absolute(child, content_x, content_y);
                            continue;
                        }
                        let width = if child.specified_width > 0 {
                            child.width
                        } else {
                            intrinsic_outer_width(child).max(1)
                        };
                        child.width = width;
                        widths[index] = width;
                        flow_count += 1;
                    }
                    let total_width: i32 = widths.iter().sum::<i32>()
                        + column_gap * flow_count.saturating_sub(1) as i32;
                    let extra = (content_width - total_width).max(0);
                    let justify = style
                        .get("justify-content")
                        .unwrap_or("flex-start")
                        .to_ascii_lowercase();
                    let (start_offset, extra_gap) = match justify.as_str() {
                        "center" => (extra / 2, 0),
                        "flex-end" | "end" | "right" => (extra, 0),
                        "space-between" if flow_count > 1 => (0, extra / (flow_count - 1) as i32),
                        "space-around" if flow_count > 0 => {
                            (extra / (flow_count as i32 * 2), extra / flow_count as i32)
                        }
                        _ => (0, 0),
                    };
                    let effective_gap = column_gap + extra_gap;
                    let mut cursor_x = content_x + start_offset;
                    let mut max_height = 0;
                    for (index, child) in block_children.iter_mut().enumerate() {
                        if matches!(child.position.as_str(), "absolute" | "fixed") {
                            continue;
                        }
                        child.x = cursor_x + child.margin.left;
                        cursor_x += widths[index] + effective_gap;
                        max_height = max_height.max(child.height + child.margin.vertical());
                    }
                    let line_height = if specified_height > 0 {
                        specified_height
                    } else {
                        max_height
                    };
                    let align = style
                        .get("align-items")
                        .unwrap_or("stretch")
                        .to_ascii_lowercase();
                    for child in &mut block_children {
                        if matches!(child.position.as_str(), "absolute" | "fixed") {
                            continue;
                        }
                        let offset = match align.as_str() {
                            "center" => {
                                ((line_height - child.height - child.margin.vertical()) / 2).max(0)
                            }
                            "flex-end" | "end" | "self-end" => {
                                (line_height - child.height - child.margin.vertical()).max(0)
                            }
                            _ => 0,
                        };
                        child.y = content_y + child.margin.top + offset;
                        apply_relative_offset(child);
                    }
                    if reverse && !block_children.is_empty() {
                        let start = content_x + start_offset;
                        let end = (cursor_x - effective_gap).max(start);
                        for child in &mut block_children {
                            if matches!(child.position.as_str(), "absolute" | "fixed") {
                                continue;
                            }
                            let right_edge = child.x - child.margin.left + child.width;
                            child.x = start + end - right_edge + child.margin.left;
                        }
                    }
                    content_height = line_height.max(1);
                } else {
                    if reverse {
                        block_children.reverse();
                    }
                    let mut cursor_y = content_y;
                    for child in &mut block_children {
                        if matches!(child.position.as_str(), "absolute" | "fixed") {
                            place_absolute(child, content_x, content_y);
                            continue;
                        }
                        child.x = content_x + child.margin.left;
                        child.y = cursor_y + child.margin.top;
                        apply_relative_offset(child);
                        cursor_y += child.margin.top + child.height + child.margin.bottom + row_gap;
                    }
                    content_height = (cursor_y - row_gap - content_y).max(1);
                }
            } else if is_grid {
                let column_gap = parse_gap(style.get("gap"), style.get("column-gap"));
                let row_gap = parse_gap(style.get("gap"), style.get("row-gap"));
                let tracks = parse_grid_tracks(
                    style.get("grid-template-columns"),
                    content_width,
                    column_gap,
                );
                let cols = tracks.len().max(1);
                let mut child_ids = Vec::new();
                for child_id in children {
                    match document
                        .node(child_id)
                        .map(|child| child.kind().clone())
                        .ok()
                    {
                        Some(NodeKind::Text(text)) => {
                            if !visible || text.trim().is_empty() {
                                continue;
                            }
                            child_ids.push(child_id);
                        }
                        Some(NodeKind::Element(_)) => {
                            let child_style =
                                compute_style(document, stylesheet, child_id, viewport);
                            if child_style.get("display") == Some("none") {
                                continue;
                            }
                            child_ids.push(child_id);
                        }
                        _ => {}
                    }
                }
                let area_rects = grid_area_rects(style.get("grid-template-areas"));
                #[derive(Clone, Copy)]
                struct GridPlan {
                    child_id: NodeId,
                    row: Option<usize>,
                    col: Option<usize>,
                    row_span: usize,
                    col_span: usize,
                    absolute: bool,
                }
                let dense = style
                    .get("grid-auto-flow")
                    .map(|value| value.to_ascii_lowercase().contains("dense"))
                    .unwrap_or(false);
                let mut plans: Vec<GridPlan> = Vec::new();
                let mut occupied: Vec<Vec<bool>> = Vec::new();
                let mut max_row = 0usize;
                let mut auto_row = 0usize;
                let mut auto_col = 0usize;
                for child_id in child_ids {
                    let child_style = compute_style(document, stylesheet, child_id, viewport);
                    let position = child_style.get("position").unwrap_or("static");
                    if matches!(position, "absolute" | "fixed") {
                        plans.push(GridPlan {
                            child_id,
                            row: None,
                            col: None,
                            row_span: 1,
                            col_span: 1,
                            absolute: true,
                        });
                        continue;
                    }
                    let (mut col_start, mut col_span) =
                        parse_grid_line(child_style.get("grid-column"), cols);
                    let (mut row_start, mut row_span) =
                        parse_grid_line(child_style.get("grid-row"), usize::MAX);
                    if let Some(area) = child_style
                        .get("grid-area")
                        .and_then(|value| value.split_whitespace().next())
                    {
                        if let Some(&(rect_row, rect_col, rect_rows, rect_cols)) =
                            area_rects.get(area)
                        {
                            row_start = Some(rect_row);
                            col_start = Some(rect_col);
                            row_span = rect_rows;
                            col_span = rect_cols;
                        }
                    }
                    col_span = col_span.max(1).min(cols);
                    row_span = row_span.max(1);
                    let auto_item = col_start.is_none() && row_start.is_none();
                    let (mut row, mut col) = if auto_item && !dense {
                        (auto_row, auto_col.min(cols.saturating_sub(col_span)))
                    } else {
                        (
                            row_start.unwrap_or(0),
                            col_start.unwrap_or(0).min(cols.saturating_sub(col_span)),
                        )
                    };
                    loop {
                        while occupied.len() < row + row_span {
                            occupied.push(vec![false; cols]);
                        }
                        let fits = !occupied[row..row + row_span]
                            .iter()
                            .any(|cells| cells[col..col + col_span].iter().any(|cell| *cell));
                        if fits {
                            break;
                        }
                        if col_start.is_none() {
                            col += 1;
                            if col + col_span > cols {
                                col = 0;
                                row += 1;
                            }
                        } else {
                            row += 1;
                        }
                    }
                    for cells in &mut occupied[row..row + row_span] {
                        for cell in &mut cells[col..col + col_span] {
                            *cell = true;
                        }
                    }
                    if auto_item && !dense {
                        auto_row = row;
                        auto_col = col + col_span;
                        if auto_col >= cols {
                            auto_col = 0;
                            auto_row += 1;
                        }
                    }
                    max_row = max_row.max(row + row_span);
                    plans.push(GridPlan {
                        child_id,
                        row: Some(row),
                        col: Some(col),
                        row_span,
                        col_span,
                        absolute: false,
                    });
                }
                let row_count = max_row;
                for plan in &plans {
                    let track_width = if plan.absolute {
                        content_width
                    } else {
                        let col = plan.col.unwrap_or(0);
                        let span = plan.col_span.min(cols);
                        let mut width = 0;
                        for offset in 0..span {
                            width += tracks.get(col + offset).copied().unwrap_or(0);
                        }
                        width + column_gap * (span.saturating_sub(1) as i32)
                    };
                    block_children.push(layout_node(
                        document,
                        stylesheet,
                        plan.child_id,
                        track_width,
                        viewport,
                    ));
                }
                let mut row_heights = vec![0i32; row_count];
                for (plan, child) in plans.iter().zip(block_children.iter()) {
                    if plan.absolute {
                        continue;
                    }
                    let row = plan.row.unwrap_or(0);
                    let span = plan.row_span.min(row_count.saturating_sub(row)).max(1);
                    let needed = child.height + child.margin.vertical();
                    let existing: i32 = row_heights[row..row + span].iter().sum::<i32>()
                        + row_gap * (span.saturating_sub(1) as i32);
                    if needed > existing {
                        row_heights[row + span - 1] += needed - existing;
                    }
                }
                let mut x_offsets = Vec::with_capacity(cols);
                let mut cursor_x = content_x;
                for width in &tracks {
                    x_offsets.push(cursor_x);
                    cursor_x += width + column_gap;
                }
                let mut y_offsets = Vec::with_capacity(row_count);
                let mut cursor_y = content_y;
                for height in &row_heights {
                    y_offsets.push(cursor_y);
                    cursor_y += height + row_gap;
                }
                for (plan, child) in plans.iter().zip(block_children.iter_mut()) {
                    if plan.absolute {
                        place_absolute(child, content_x, content_y);
                        continue;
                    }
                    let row = plan.row.unwrap_or(0);
                    let col = plan.col.unwrap_or(0);
                    child.x = x_offsets.get(col).copied().unwrap_or(content_x) + child.margin.left;
                    child.y = y_offsets.get(row).copied().unwrap_or(content_y) + child.margin.top;
                    apply_relative_offset(child);
                }
                content_height = if row_count == 0 {
                    1
                } else {
                    (y_offsets[row_count - 1] + row_heights[row_count - 1] - content_y).max(1)
                };
            } else {
                let mut inline_buffer = String::new();
                if visible {
                    if let Some(content) = style
                        .before()
                        .filter(|pseudo| {
                            pseudo.get("display") != Some("none")
                                && pseudo.get("visibility") != Some("hidden")
                        })
                        .and_then(|pseudo| pseudo_content(document, node_id, pseudo))
                    {
                        if preformatted {
                            inline_buffer.push_str(&content);
                        } else {
                            push_collapsed_text(&mut inline_buffer, &content);
                        }
                    }
                }
                for child_id in children {
                    match document
                        .node(child_id)
                        .map(|child| child.kind().clone())
                        .ok()
                    {
                        Some(NodeKind::Text(text)) => {
                            if visible {
                                if preformatted {
                                    inline_buffer.push_str(&text);
                                } else {
                                    push_collapsed_text(&mut inline_buffer, &text);
                                }
                            }
                        }
                        Some(NodeKind::Element(child_element)) => {
                            let child_style =
                                compute_style(document, stylesheet, child_id, viewport);
                            let child_display = child_style.get("display").unwrap_or("inline");
                            if child_display == "none" {
                                continue;
                            }
                            if child_display == "inline" && child_element.tag_name != "tr" {
                                collect_inline_content(
                                    document,
                                    stylesheet,
                                    child_id,
                                    viewport,
                                    &mut inline_buffer,
                                    preformatted,
                                );
                            } else {
                                flush_inline_buffer(
                                    &mut inline_buffer,
                                    &mut block_children,
                                    content_width,
                                    preformatted,
                                );
                                block_children.push(layout_node(
                                    document,
                                    stylesheet,
                                    child_id,
                                    content_width,
                                    viewport,
                                ));
                            }
                        }
                        _ => {}
                    }
                }
                if visible {
                    if let Some(content) = style
                        .after()
                        .filter(|pseudo| {
                            pseudo.get("display") != Some("none")
                                && pseudo.get("visibility") != Some("hidden")
                        })
                        .and_then(|pseudo| pseudo_content(document, node_id, pseudo))
                    {
                        if preformatted {
                            inline_buffer.push_str(&content);
                        } else {
                            push_collapsed_text(&mut inline_buffer, &content);
                        }
                    }
                }
                flush_inline_buffer(
                    &mut inline_buffer,
                    &mut block_children,
                    content_width,
                    preformatted,
                );

                let mut cursor_y = content_y;
                for child in &mut block_children {
                    if matches!(child.position.as_str(), "absolute" | "fixed") {
                        place_absolute(child, content_x, content_y);
                        continue;
                    }
                    child.x = content_x + child.margin.left;
                    child.y = cursor_y + child.margin.top;
                    apply_relative_offset(child);
                    cursor_y += child.margin.top + child.height + child.margin.bottom;
                }
                content_height =
                    (cursor_y + node.padding.bottom + node.border.bottom - content_y).max(0);
            }
            let content_height = if specified_height > 0 {
                specified_height
            } else {
                content_height
            };
            node.width = if specified_width > 0 {
                if border_box {
                    specified_width + node.margin.horizontal()
                } else {
                    specified_width
                        + node.padding.horizontal()
                        + node.border.horizontal()
                        + node.margin.horizontal()
                }
            } else {
                available_width
            };
            node.height = (content_height
                + node.padding.vertical()
                + node.border.vertical()
                + node.margin.vertical())
            .max(1);
            node.children = block_children;
            node
        }
        _ => {
            // Document, fragments, shadow roots and doctypes: lay out children
            // as a transparent block container.
            let children = document.flattened_children(node_id).unwrap_or_default();
            let mut block_children = Vec::new();
            for child_id in children {
                block_children.push(layout_node(
                    document,
                    stylesheet,
                    child_id,
                    content_width,
                    viewport,
                ));
            }
            let mut cursor_y = 0;
            for child in &mut block_children {
                if matches!(child.position.as_str(), "absolute" | "fixed") {
                    place_absolute(child, 0, 0);
                    continue;
                }
                child.x = child.margin.left;
                child.y = cursor_y + child.margin.top;
                apply_relative_offset(child);
                cursor_y += child.margin.top + child.height + child.margin.bottom;
            }
            node.width = available_width;
            node.height = cursor_y.max(1);
            node.children = block_children;
            node
        }
    }
}

fn flush_inline_buffer(
    buffer: &mut String,
    block_children: &mut Vec<LayoutNode>,
    content_width: i32,
    preformatted: bool,
) {
    if buffer.trim().is_empty() {
        buffer.clear();
        return;
    }
    let text = if preformatted {
        buffer.trim_matches('\n').to_string()
    } else {
        buffer.trim().to_string()
    };
    buffer.clear();
    block_children.push(layout_inline_block(&text, content_width));
}

fn collect_inline_content(
    document: &Document,
    stylesheet: &Stylesheet,
    node_id: NodeId,
    viewport: (u32, u32),
    buffer: &mut String,
    preformatted: bool,
) {
    let Ok(node) = document.node(node_id) else {
        return;
    };
    let style = compute_style(document, stylesheet, node_id, viewport);
    if style.get("display") == Some("none") {
        return;
    }
    let node_visible = style.get("visibility").unwrap_or("visible") != "hidden";
    let pseudo_before = if node_visible {
        style
            .before()
            .filter(|pseudo| {
                pseudo.get("display") != Some("none") && pseudo.get("visibility") != Some("hidden")
            })
            .and_then(|pseudo| pseudo_content(document, node_id, pseudo))
    } else {
        None
    };
    let pseudo_after = if node_visible {
        style
            .after()
            .filter(|pseudo| {
                pseudo.get("display") != Some("none") && pseudo.get("visibility") != Some("hidden")
            })
            .and_then(|pseudo| pseudo_content(document, node_id, pseudo))
    } else {
        None
    };
    match node.kind() {
        NodeKind::Text(text) => {
            if node_visible {
                if preformatted {
                    buffer.push_str(text);
                } else {
                    push_collapsed_text(buffer, text);
                }
            }
        }
        NodeKind::Element(element) => match element.tag_name.as_str() {
            "img" => {
                if node_visible {
                    let alt = document
                        .get_attribute(node_id, "alt")
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    append_inline_piece(buffer, &image_placeholder(&alt));
                }
            }
            "br" => {
                if node_visible {
                    buffer.push('\n');
                }
            }
            "script" | "style" | "template" | "noscript" => {}
            "input" | "select" | "textarea" => {
                if node_visible {
                    if let Some(placeholder) =
                        control_placeholder(document, node_id, &element.tag_name)
                    {
                        append_inline_piece(buffer, &placeholder);
                    }
                }
            }
            _ => {
                if let Some(content) = &pseudo_before {
                    append_inline_piece(buffer, content);
                }
                for child in document.flattened_children(node_id).unwrap_or_default() {
                    collect_inline_content(
                        document,
                        stylesheet,
                        child,
                        viewport,
                        buffer,
                        preformatted,
                    );
                }
                if let Some(content) = &pseudo_after {
                    append_inline_piece(buffer, content);
                }
            }
        },
        _ => {}
    }
}

fn inline_text_of(
    document: &Document,
    stylesheet: &Stylesheet,
    node_id: NodeId,
    viewport: (u32, u32),
) -> String {
    let mut buffer = String::new();
    collect_inline_content(document, stylesheet, node_id, viewport, &mut buffer, false);
    collapse_whitespace(&buffer)
}

fn table_row_text(
    document: &Document,
    stylesheet: &Stylesheet,
    row_id: NodeId,
    viewport: (u32, u32),
) -> String {
    let mut cells = Vec::new();
    for child in document.children(row_id).unwrap_or(&[]) {
        let Ok(node) = document.node(*child) else {
            continue;
        };
        let NodeKind::Element(element) = node.kind() else {
            continue;
        };
        if element.tag_name != "td" && element.tag_name != "th" {
            continue;
        }
        let style = compute_style(document, stylesheet, *child, viewport);
        if style.get("display") == Some("none") || style.get("visibility") == Some("hidden") {
            continue;
        }
        let text = inline_text_of(document, stylesheet, *child, viewport);
        if !text.is_empty() {
            cells.push(text);
        }
    }
    cells.join(" | ")
}

/// Text projection of a form control so semantic text and visual layout show
/// the same value the interactive Text mode exposes.
fn control_placeholder(document: &Document, node_id: NodeId, tag: &str) -> Option<String> {
    let prefix = document
        .interactive_index(node_id)
        .map(|index| format!("[{index}] "))
        .unwrap_or_default();
    let attr = |name: &str| {
        document
            .get_attribute(node_id, name)
            .ok()
            .flatten()
            .unwrap_or_default()
    };
    let placeholder = match tag {
        "input" => {
            let input_type = attr("type").to_ascii_lowercase();
            if input_type == "hidden" {
                return None;
            }
            if input_type == "checkbox" || input_type == "radio" {
                let checked = document
                    .live_checked(node_id)
                    .unwrap_or_else(|| document.has_attribute(node_id, "checked").unwrap_or(false));
                let marker = if checked { "[x]" } else { "[ ]" };
                let label = attr("aria-label");
                if label.is_empty() {
                    marker.to_string()
                } else {
                    format!("{marker} {label}")
                }
            } else if input_type == "file" {
                let selected = document
                    .live_value(node_id)
                    .map(str::to_string)
                    .unwrap_or_default();
                let shown = if selected.is_empty() {
                    "file".to_string()
                } else {
                    selected
                };
                format!("[file: {shown}]")
            } else {
                let value = document
                    .live_value(node_id)
                    .map(str::to_string)
                    .unwrap_or_else(|| attr("value"));
                let placeholder = attr("placeholder");
                let shown = if !value.is_empty() {
                    value
                } else if !placeholder.is_empty() {
                    placeholder
                } else {
                    String::new()
                };
                format!("[{shown}]")
            }
        }
        "textarea" => {
            let live = document.live_value(node_id).map(str::to_string);
            let text = document.text_content(node_id).unwrap_or_default();
            let trimmed = text.trim();
            let shown = if let Some(live) = live.filter(|value| !value.is_empty()) {
                live
            } else if !trimmed.is_empty() {
                trimmed.to_string()
            } else {
                attr("placeholder")
            };
            format!("[{shown}]")
        }
        "select" => {
            if let Some(live) = document
                .live_value(node_id)
                .filter(|value| !value.is_empty())
            {
                format!("[{live}]")
            } else {
                let mut options = Vec::new();
                for option in document
                    .query_selector_all(node_id, "option")
                    .unwrap_or_default()
                {
                    if let Ok(option_node) = document.node(option) {
                        if let NodeKind::Element(element) = option_node.kind() {
                            if element.tag_name == "option" {
                                let text = collapse_whitespace(
                                    &document.text_content(option).unwrap_or_default(),
                                );
                                if !text.is_empty() {
                                    options.push((
                                        text,
                                        document.has_attribute(option, "selected").unwrap_or(false),
                                    ));
                                }
                            }
                        }
                    }
                }
                let selected = options
                    .iter()
                    .find(|(_, selected)| *selected)
                    .or_else(|| options.first())
                    .map(|(text, _)| text.clone())
                    .unwrap_or_default();
                format!("[{selected}]")
            }
        }
        _ => return None,
    };
    Some(format!("{prefix}{placeholder}"))
}
fn image_placeholder(alt: &str) -> String {
    let alt = alt.trim();
    if alt.is_empty() {
        "[image]".to_string()
    } else {
        format!("[image: {alt}]")
    }
}

fn push_collapsed_text(buffer: &mut String, raw: &str) {
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !buffer.is_empty() && !buffer.ends_with(' ') && !buffer.ends_with('\n') {
                buffer.push(' ');
            }
        } else {
            buffer.push(ch);
        }
    }
}

fn append_inline_piece(buffer: &mut String, piece: &str) {
    if !buffer.is_empty() && !buffer.ends_with(' ') && !buffer.ends_with('\n') {
        buffer.push(' ');
    }
    buffer.push_str(piece);
}

fn collapse_whitespace(raw: &str) -> String {
    let mut out = String::new();
    push_collapsed_text(&mut out, raw);
    out.trim().to_string()
}

fn layout_inline_block(text: &str, available_width: i32) -> LayoutNode {
    let width = available_width.max(1);
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch == '\n' {
            lines.push(current.clone());
            current.clear();
            continue;
        }
        if current.chars().count() >= width as usize {
            lines.push(current.clone());
            current.clear();
        }
        current.push(ch);
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }

    let mut container = LayoutNode::new(None, "block");
    container.width = available_width;
    container.height = lines.len() as i32;
    container.text = Some(lines.join("\n"));
    container
}

fn apply_relative_offset(node: &mut LayoutNode) {
    if node.position != "relative" && node.position != "sticky" {
        return;
    }
    if let Some(left) = node.left {
        node.x += left;
    } else if let Some(right) = node.right {
        node.x -= right;
    }
    if let Some(top) = node.top {
        node.y += top;
    } else if let Some(bottom) = node.bottom {
        node.y -= bottom;
    }
}

fn place_absolute(node: &mut LayoutNode, origin_x: i32, origin_y: i32) {
    node.x = origin_x + node.left.unwrap_or(0);
    node.y = origin_y + node.top.unwrap_or(0);
}

fn intrinsic_content_width(node: &LayoutNode) -> i32 {
    if let Some(text) = &node.text {
        return text
            .split('\n')
            .map(|line| line.chars().count() as i32)
            .max()
            .unwrap_or(0);
    }
    let mut max_width = 0;
    for child in &node.children {
        if matches!(child.position.as_str(), "absolute" | "fixed") {
            continue;
        }
        let width = intrinsic_content_width(child)
            + child.padding.horizontal()
            + child.border.horizontal()
            + child.margin.horizontal();
        max_width = max_width.max(width);
    }
    max_width
}

fn intrinsic_outer_width(node: &LayoutNode) -> i32 {
    intrinsic_content_width(node)
        + node.padding.horizontal()
        + node.border.horizontal()
        + node.margin.horizontal()
}

fn split_top_level_whitespace(value: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    for ch in value.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth = (depth - 1).max(0);
                current.push(ch);
            }
            ch if ch.is_whitespace() && depth == 0 => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn split_top_level_comma(value: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (index, ch) in value.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0),
            ',' if depth == 0 => {
                parts.push(value[start..index].trim());
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(value[start..].trim());
    parts
}

fn expand_grid_track_token(token: &str) -> Vec<String> {
    let token = token.trim().to_ascii_lowercase();
    if let Some(inner) = token
        .strip_prefix("repeat(")
        .and_then(|value| value.strip_suffix(')'))
    {
        let parts = split_top_level_comma(inner);
        if parts.len() == 2 {
            if let Ok(count) = parts[0].trim().parse::<usize>() {
                let repeated = split_top_level_whitespace(parts[1])
                    .into_iter()
                    .flat_map(|part| expand_grid_track_token(&part))
                    .collect::<Vec<_>>();
                let mut out = Vec::new();
                for _ in 0..count.min(256) {
                    out.extend(repeated.iter().cloned());
                }
                if !out.is_empty() {
                    return out;
                }
            }
        }
    }
    if let Some(inner) = token
        .strip_prefix("minmax(")
        .and_then(|value| value.strip_suffix(')'))
    {
        let parts = split_top_level_comma(inner);
        if parts.len() == 2 {
            let max = parts[1].trim();
            if max.ends_with("fr") {
                return vec![max.to_string()];
            }
            if parse_optional_px(Some(max)).is_some() {
                return vec![max.to_string()];
            }
            return vec![parts[0].trim().to_string()];
        }
    }
    vec![token]
}

fn parse_grid_areas(value: Option<&str>) -> Vec<Vec<String>> {
    let Some(value) = value else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    let mut current = String::new();
    let mut in_quote = false;
    let mut quote = '"';
    for ch in value.chars() {
        if in_quote {
            if ch == quote {
                in_quote = false;
                let row: Vec<String> = current
                    .split_whitespace()
                    .map(|cell| cell.to_string())
                    .collect();
                if !row.is_empty() {
                    rows.push(row);
                }
                current.clear();
            } else {
                current.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            in_quote = true;
            quote = ch;
        }
    }
    rows
}

fn grid_area_rects(value: Option<&str>) -> HashMap<String, (usize, usize, usize, usize)> {
    let rows = parse_grid_areas(value);
    let mut bounds: HashMap<String, (usize, usize, usize, usize)> = HashMap::new();
    for (row, cells) in rows.iter().enumerate() {
        for (col, name) in cells.iter().enumerate() {
            if name == "." || name.chars().all(|ch| ch == '.') {
                continue;
            }
            bounds
                .entry(name.clone())
                .and_modify(|(min_row, min_col, max_row, max_col)| {
                    *min_row = (*min_row).min(row);
                    *min_col = (*min_col).min(col);
                    *max_row = (*max_row).max(row);
                    *max_col = (*max_col).max(col);
                })
                .or_insert((row, col, row, col));
        }
    }
    bounds
        .into_iter()
        .map(|(name, (min_row, min_col, max_row, max_col))| {
            (
                name,
                (
                    min_row,
                    min_col,
                    max_row - min_row + 1,
                    max_col - min_col + 1,
                ),
            )
        })
        .collect()
}

fn parse_grid_line(value: Option<&str>, max_span: usize) -> (Option<usize>, usize) {
    let Some(value) = value else {
        return (None, 1);
    };
    let parts: Vec<&str> = value.split('/').map(str::trim).collect();
    let mut start = None;
    let mut span = 1usize;
    if let Some(first) = parts.first() {
        if let Some(rest) = first.strip_prefix("span ") {
            if let Ok(value) = rest.trim().parse::<usize>() {
                span = value.max(1);
            }
        } else if let Ok(line) = first.parse::<usize>() {
            start = Some(line.saturating_sub(1));
        }
    }
    if parts.len() > 1 {
        if let Some(rest) = parts[1].strip_prefix("span ") {
            if let Ok(value) = rest.trim().parse::<usize>() {
                span = value.max(1);
            }
        } else if let Ok(end) = parts[1].parse::<usize>() {
            let start_line = start.unwrap_or(0);
            span = end.saturating_sub(start_line + 1).max(1);
        }
    }
    (start, span.min(max_span.max(1)))
}

fn expand_grid_track_for_width(token: &str, content_width: i32, gap: i32) -> Vec<String> {
    let lower = token.trim().to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("repeat(")
        .and_then(|value| value.strip_suffix(')'))
    {
        let parts = split_top_level_comma(inner);
        if parts.len() == 2 {
            let mode = parts[0].trim();
            if mode == "auto-fit" || mode == "auto-fill" {
                let inner_raw = split_top_level_whitespace(parts[1]);
                let inner_tokens: Vec<String> = inner_raw
                    .iter()
                    .flat_map(|part| expand_grid_track_token(part))
                    .collect();
                let min_size = inner_raw
                    .first()
                    .map(|track| {
                        if let Some(mm) = track
                            .strip_prefix("minmax(")
                            .and_then(|value| value.strip_suffix(')'))
                        {
                            split_top_level_comma(mm)
                                .first()
                                .and_then(|min| parse_optional_px(Some(min)))
                                .unwrap_or(0)
                        } else {
                            parse_optional_px(Some(track)).unwrap_or(0)
                        }
                    })
                    .unwrap_or(0);
                let count = if min_size > 0 {
                    (((content_width + gap) / (min_size + gap)).max(1)) as usize
                } else {
                    1
                };
                let mut out = Vec::new();
                for _ in 0..count.min(256) {
                    out.extend(inner_tokens.iter().cloned());
                }
                if !out.is_empty() {
                    return out;
                }
            }
        }
    }
    expand_grid_track_token(token)
}

fn parse_grid_tracks(value: Option<&str>, content_width: i32, gap: i32) -> Vec<i32> {
    let mut tokens: Vec<String> =
        split_top_level_whitespace(&value.unwrap_or("1fr").to_ascii_lowercase())
            .into_iter()
            .flat_map(|token| expand_grid_track_for_width(&token, content_width, gap))
            .filter(|token| !token.is_empty())
            .collect();
    if tokens.is_empty() {
        tokens.push("1fr".to_string());
    }
    let count = tokens.len();
    let total_gap = gap.saturating_mul(count.saturating_sub(1) as i32);
    let mut widths = vec![0i32; count];
    let mut weights = vec![0i32; count];
    let mut fixed_total = 0i32;
    for (index, token) in tokens.iter().enumerate() {
        if let Some(px) = parse_optional_px(Some(token)) {
            widths[index] = px.max(0);
            fixed_total += widths[index];
        } else if let Some(fr) = token
            .strip_suffix("fr")
            .and_then(|value| value.parse::<f64>().ok())
        {
            weights[index] = (fr.max(0.0) * 1000.0).round() as i32;
        } else {
            weights[index] = 1000;
        }
    }
    let remaining = (content_width - total_gap - fixed_total).max(0);
    let total_weight: i32 = weights.iter().sum();
    if total_weight > 0 {
        let mut used = 0;
        for index in 0..count {
            if weights[index] > 0 {
                let width = remaining.saturating_mul(weights[index]) / total_weight;
                widths[index] = width;
                used += width;
            }
        }
        if let Some(last) = weights.iter().rposition(|weight| *weight > 0) {
            widths[last] += remaining - used;
        }
    }
    widths
}

fn parse_optional_px(value: Option<&str>) -> Option<i32> {
    value.and_then(|value| {
        value
            .trim()
            .strip_suffix("px")
            .unwrap_or(value.trim())
            .trim()
            .parse::<i32>()
            .ok()
    })
}

fn parse_gap(gap: Option<&str>, specific_gap: Option<&str>) -> i32 {
    if let Some(value) = specific_gap.and_then(|value| parse_optional_px(Some(value))) {
        return value.max(0);
    }
    if let Some(gap) = gap {
        let parts: Vec<&str> = gap.split_whitespace().collect();
        if let Some(first) = parts.first() {
            if let Some(value) = parse_optional_px(Some(first)) {
                return value.max(0);
            }
        }
    }
    0
}

fn parse_px(value: Option<&str>) -> i32 {
    value
        .map(str::trim)
        .and_then(|value| {
            value
                .strip_suffix("px")
                .unwrap_or(value)
                .trim()
                .parse::<i32>()
                .ok()
        })
        .unwrap_or(0)
}

fn parse_length(value: Option<&str>, base: i32) -> i32 {
    let Some(value) = value.map(str::trim) else {
        return 0;
    };
    if let Some(percent) = value.strip_suffix('%') {
        return percent
            .trim()
            .parse::<f64>()
            .ok()
            .map(|ratio| (ratio * base as f64 / 100.0).round() as i32)
            .unwrap_or(0);
    }
    parse_px(Some(value))
}

fn parse_edges(value: Option<&str>, fallback: i32) -> Edges {
    let Some(value) = value else {
        return Edges {
            top: fallback,
            right: fallback,
            bottom: fallback,
            left: fallback,
        };
    };
    let parts: Vec<i32> = value
        .split_whitespace()
        .filter_map(|part| part.strip_suffix("px").unwrap_or(part).parse::<i32>().ok())
        .collect();
    match parts.as_slice() {
        [] => Edges {
            top: fallback,
            right: fallback,
            bottom: fallback,
            left: fallback,
        },
        [all] => Edges {
            top: *all,
            right: *all,
            bottom: *all,
            left: *all,
        },
        [vertical, horizontal] => Edges {
            top: *vertical,
            right: *horizontal,
            bottom: *vertical,
            left: *horizontal,
        },
        [top, horizontal, bottom] => Edges {
            top: *top,
            right: *horizontal,
            bottom: *bottom,
            left: *horizontal,
        },
        [top, right, bottom, left] => Edges {
            top: *top,
            right: *right,
            bottom: *bottom,
            left: *left,
        },
        _ => Edges {
            top: fallback,
            right: fallback,
            bottom: fallback,
            left: fallback,
        },
    }
}

fn push_block(lines: &mut Vec<String>, text: &str) {
    let trimmed = text.trim_matches('\n');
    if trimmed.trim().is_empty() {
        return;
    }
    if !lines.is_empty() && lines.last().map(|line| !line.is_empty()).unwrap_or(false) {
        lines.push(String::new());
    }
    for line in trimmed.split('\n') {
        lines.push(line.trim_end().to_string());
    }
}

fn own_text(node: &LayoutNode) -> String {
    if let Some(text) = &node.text {
        return text.clone();
    }
    let mut parts = Vec::new();
    for child in &node.children {
        if child.tag.is_none() {
            if let Some(text) = &child.text {
                if !text.trim().is_empty() {
                    parts.push(text.trim().to_string());
                }
            }
        }
    }
    parts.join(" ")
}

fn render_list_item(
    node: &LayoutNode,
    ordered: bool,
    index: i32,
    depth: usize,
    lines: &mut Vec<String>,
) {
    if node.display == "none" {
        return;
    }
    let marker = if ordered {
        format!("{index}. ")
    } else {
        "- ".to_string()
    };
    let indent = "  ".repeat(depth.saturating_sub(1));
    let prefix = format!("{indent}{marker}");
    let text = own_text(node);
    if !text.trim().is_empty() {
        let continuation = " ".repeat(prefix.chars().count());
        let mut block = String::new();
        for (line_index, line) in text.split('\n').enumerate() {
            if line_index > 0 {
                block.push('\n');
                block.push_str(&continuation);
            }
            if line_index == 0 {
                block.push_str(&prefix);
            }
            block.push_str(line.trim_end());
        }
        push_block(lines, &block);
    }
    for child in &node.children {
        if child.tag.is_some() {
            render_layout_node(child, lines, depth);
        }
    }
}

fn render_layout_node(node: &LayoutNode, lines: &mut Vec<String>, list_depth: usize) {
    if node.display == "none" {
        return;
    }
    if let Some(tag) = node.tag.as_deref() {
        match tag {
            "ul" | "ol" => {
                let ordered = tag == "ol";
                let depth = list_depth + 1;
                let mut index = if ordered {
                    node.list_value.unwrap_or(1)
                } else {
                    0
                };
                for child in &node.children {
                    if child.tag.as_deref() == Some("li") {
                        if ordered {
                            if let Some(value) = child.list_value {
                                index = value;
                            }
                        }
                        render_list_item(child, ordered, index, depth, lines);
                        if ordered {
                            index += 1;
                        }
                    } else if child.tag.is_some() {
                        render_layout_node(child, lines, list_depth);
                    }
                }
                return;
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = tag[1..].parse::<usize>().unwrap_or(1);
                let text = own_text(node);
                if node.visible && !text.trim().is_empty() {
                    let block = format!("{} {}", "#".repeat(level), text.trim());
                    push_block(lines, &block);
                }
                return;
            }
            "tr" => {
                if node.visible {
                    if let Some(text) = &node.text {
                        push_block(lines, text);
                    }
                }
                return;
            }
            _ => {}
        }
    }
    if tag_is_leaf(node) {
        if node.visible {
            if let Some(text) = &node.text {
                push_block(lines, text);
            }
        }
        return;
    }
    for child in &node.children {
        if child.tag.is_none() {
            if child.visible {
                if let Some(text) = &child.text {
                    push_block(lines, text);
                }
            }
        } else {
            render_layout_node(child, lines, list_depth);
        }
    }
}

fn tag_is_leaf(node: &LayoutNode) -> bool {
    (node.tag.is_none() && node.text.is_some())
        || matches!(node.tag.as_deref(), Some("img") | Some("br"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::css::parse_stylesheet;
    use crate::dom::parse::parse_html;

    #[test]
    fn block_layout_stacks_children_and_wraps_text() {
        let document = parse_html("<div><p>Hello world</p><p>Second</p></div>").expect("parse");
        let stylesheet = Stylesheet::new();
        let tree = layout_document(&document, &stylesheet, (10, 20));
        let lines = tree.to_text_lines();
        assert!(!lines.is_empty());
        assert!(lines.iter().any(|line| line.contains("Hello")));
        assert!(lines.iter().any(|line| line.contains("Second")));
    }

    #[test]
    fn display_none_removes_node_from_layout() {
        let document =
            parse_html("<div><span class=\"gone\">hidden</span><span>visible</span></div>")
                .expect("parse");
        let stylesheet = parse_stylesheet(".gone { display: none; }");
        let tree = layout_document(&document, &stylesheet, (40, 20));
        let lines = tree.to_text_lines();
        assert!(!lines.iter().any(|line| line.contains("hidden")));
        assert!(lines.iter().any(|line| line.contains("visible")));
    }

    #[test]
    fn invalidation_detects_document_or_stylesheet_or_viewport_changes() {
        let document = parse_html("<div>x</div>").expect("parse");
        let stylesheet = Stylesheet::new();
        let tree = layout_document(&document, &stylesheet, (40, 20));
        assert!(tree.is_valid(&document, &stylesheet, (40, 20)));
        assert!(!tree.is_valid(&document, &stylesheet, (80, 20)));
    }

    #[test]
    fn margins_and_padding_affect_geometry() {
        let document =
            parse_html("<div style=\"margin: 2px; padding: 3px; border-width: 1px\">x</div>")
                .expect("parse");
        let stylesheet = Stylesheet::new();
        let tree = layout_document(&document, &stylesheet, (40, 20));
        fn walk(node: &LayoutNode) -> bool {
            if node.margin.top >= 2 && node.padding.left >= 3 {
                return true;
            }
            node.children.iter().any(walk)
        }
        assert!(walk(&tree.root));
    }

    #[test]
    fn percentage_sizes_and_box_sizing_are_applied() {
        let document = parse_html(
            "<html><body><div id=\"content\" style=\"width:50%; padding:2px; border-width:1px\">x</div>\
             <div id=\"border\" style=\"box-sizing:border-box; width:20px; padding:3px; border-width:2px\">y</div></body></html>",
        )
        .expect("parse");
        let stylesheet = Stylesheet::new();
        let tree = layout_document(&document, &stylesheet, (100, 50));
        let content = document
            .query_selector(document.root(), "#content")
            .unwrap()
            .unwrap();
        let border = document
            .query_selector(document.root(), "#border")
            .unwrap()
            .unwrap();
        let content_node = find_layout(&tree.root, content).expect("content node");
        let border_node = find_layout(&tree.root, border).expect("border node");
        assert_eq!(content_node.specified_width, 50);
        assert_eq!(content_node.width, 50 + 2 + 2 + 2); // padding + border + margin
        assert_eq!(border_node.specified_width, 20);
        assert_eq!(border_node.width, 20);
        assert!(border_node
            .children
            .iter()
            .all(|child| child.width <= 20 - 6 - 4)); // border-box content area
    }

    #[test]
    fn semantic_text_projection_has_markers_and_blank_separators() {
        let html = "<html><body><h1>Top</h1><h2>Sub</h2><ul><li>alpha</li><li>beta<ul><li>nested</li></ul></li></ul><ol><li>first</li><li>second</li></ol><table><tr><th>Name</th><th>Age</th></tr><tr><td>Alice</td><td>42</td></tr></table></body></html>";
        let document = parse_html(html).expect("parse");
        let stylesheet = Stylesheet::new();
        let tree = layout_document(&document, &stylesheet, (1200, 800));
        let text = tree.to_text_lines().join("\n");
        assert_eq!(
            text,
            "# Top\n\n## Sub\n\n- alpha\n\n- beta\n\n  - nested\n\n1. first\n\n2. second\n\nName | Age\n\nAlice | 42"
        );
    }

    fn find_layout(node: &LayoutNode, id: NodeId) -> Option<&LayoutNode> {
        if node.node == Some(id) {
            return Some(node);
        }
        node.children
            .iter()
            .find_map(|child| find_layout(child, id))
    }

    #[test]
    fn flex_row_and_column_layout_position_items_with_gaps() {
        let html = r#"<html><body>
            <div id="row" style="display:flex; gap:2px; width:20px"><span id="a">AA</span><span id="b">BBB</span></div>
            <div id="col" style="display:flex; flex-direction:column; row-gap:3px"><span id="c">C</span><span id="d">D</span></div>
        </body></html>"#;
        let document = parse_html(html).expect("parse");
        let stylesheet = Stylesheet::new();
        let tree = layout_document(&document, &stylesheet, (80, 24));
        let get = |selector: &str| {
            let id = document
                .query_selector(document.root(), selector)
                .unwrap()
                .unwrap();
            find_layout(&tree.root, id).expect("layout node")
        };
        let row = get("#row");
        assert_eq!(row.children.len(), 2);
        assert_eq!(row.children[0].x, 0);
        assert_eq!(row.children[0].width, 2);
        assert_eq!(row.children[1].x, 4);
        assert_eq!(row.children[1].width, 3);

        let col = get("#col");
        assert_eq!(col.children.len(), 2);
        assert_eq!(col.children[0].y, 0);
        assert_eq!(col.children[1].y, 4);
    }

    #[test]
    fn grid_template_columns_and_gaps_layout_items() {
        let html = r#"<html><body>
            <div id="grid" style="display:grid; grid-template-columns: 4px 1fr; gap:2px; width:20px">
                <span id="g1">A</span><span id="g2">B</span>
                <span id="g3">C</span><span id="g4">D</span>
            </div>
        </body></html>"#;
        let document = parse_html(html).expect("parse");
        let tree = layout_document(&document, &Stylesheet::new(), (80, 24));
        let get = |selector: &str| {
            let id = document
                .query_selector(document.root(), selector)
                .unwrap()
                .unwrap();
            find_layout(&tree.root, id).expect("layout node")
        };
        let grid = get("#grid");
        assert_eq!(grid.children.len(), 4);
        assert_eq!((grid.children[0].x, grid.children[0].y), (0, 0));
        assert_eq!((grid.children[1].x, grid.children[1].y), (6, 0));
        assert_eq!(grid.children[0].width, 4);
        assert_eq!(grid.children[1].width, 14);
        assert_eq!((grid.children[2].x, grid.children[2].y), (0, 3));
        assert_eq!((grid.children[3].x, grid.children[3].y), (6, 3));
    }

    #[test]
    fn grid_repeat_and_minmax_tracks_expand() {
        let html = r#"<html><body>
            <div id="grid" style="display:grid; grid-template-columns: repeat(2, minmax(4px, 1fr)); gap:2px; width:18px">
                <span id="a">A</span><span id="b">B</span>
            </div>
        </body></html>"#;
        let document = parse_html(html).expect("parse");
        let tree = layout_document(&document, &Stylesheet::new(), (80, 24));
        let id = document
            .query_selector(document.root(), "#grid")
            .unwrap()
            .unwrap();
        let grid = find_layout(&tree.root, id).expect("grid");
        assert_eq!(grid.children.len(), 2);
        assert_eq!(grid.children[0].width, 8);
        assert_eq!(grid.children[1].x, 10);
    }

    #[test]
    fn grid_areas_and_column_spans_place_items() {
        let html = r#"<html><body>
            <div id="grid" style="display:grid; grid-template-columns: 10px 20px; grid-template-areas: 'head head' 'side main'; gap:1px; width:31px">
                <span id="head" style="grid-area:head">H</span>
                <span id="side" style="grid-area:side">S</span>
                <span id="main" style="grid-area:main">M</span>
            </div>
            <div id="span" style="display:grid; grid-template-columns: 10px 10px 10px; gap:2px; width:34px">
                <span id="wide" style="grid-column: span 2">W</span>
                <span id="next">N</span>
            </div>
        </body></html>"#;
        let document = parse_html(html).expect("parse");
        let tree = layout_document(&document, &Stylesheet::new(), (80, 24));
        let get = |selector: &str| {
            let id = document
                .query_selector(document.root(), selector)
                .unwrap()
                .unwrap();
            find_layout(&tree.root, id).expect("layout node")
        };
        let grid = get("#grid");
        assert_eq!((grid.children[0].x, grid.children[0].y), (0, 0));
        assert_eq!(grid.children[0].width, 31);
        assert_eq!((grid.children[1].x, grid.children[1].y), (0, 2));
        assert_eq!((grid.children[2].x, grid.children[2].y), (11, 2));
        assert_eq!(grid.children[2].width, 20);

        let span = get("#span");
        assert_eq!(span.children[0].width, 22);
        // Sparse auto-placement continues after the 2-column span.
        assert_eq!((span.children[1].x, span.children[1].y), (24, 0));
    }

    #[test]
    fn flex_justify_and_align_items_offset_children() {
        let html = r#"<html><body>
            <div id="center" style="display:flex; justify-content:center; align-items:center; width:20px; height:5px">
                <span id="a" style="width:4px">A</span>
                <span id="b" style="width:4px">BBBB</span>
            </div>
            <div id="between" style="display:flex; justify-content:space-between; gap:1px; width:20px">
                <span id="x" style="width:4px">X</span>
                <span id="y" style="width:4px">Y</span>
            </div>
        </body></html>"#;
        let document = parse_html(html).expect("parse");
        let tree = layout_document(&document, &Stylesheet::new(), (80, 24));
        let get = |selector: &str| {
            let id = document
                .query_selector(document.root(), selector)
                .unwrap()
                .unwrap();
            find_layout(&tree.root, id).expect("layout node")
        };
        let center = get("#center");
        // Two 4px items in a 20px box => 6px leading offset; align center
        // vertically inside a 5px tall line.
        assert_eq!(center.children[0].x, 6);
        assert_eq!(center.children[1].x, 10);
        assert_eq!(center.children[0].y, 2);
        let between = get("#between");
        // 20 - 8 - 1 gap = 11 extra between the two items.
        assert_eq!(between.children[0].x, 0);
        assert_eq!(between.children[1].x, 16);
    }

    #[test]
    fn ordered_list_start_and_li_value_are_honoured() {
        let html = "<ol start=\"3\"><li>third</li><li value=\"7\">seven</li><li>eight</li></ol>";
        let document = parse_html(html).expect("parse");
        let tree = layout_document(&document, &Stylesheet::new(), (80, 24));
        let text = tree.to_text_lines().join("\n");
        assert!(text.contains("3. third"), "{text}");
        assert!(text.contains("7. seven"), "{text}");
        assert!(text.contains("8. eight"), "{text}");
    }

    #[test]
    fn grid_auto_fill_and_row_span_reserve_space() {
        let html = r#"<html><body>
            <div id="auto" style="display:grid; grid-template-columns: repeat(auto-fill, minmax(10px, 1fr)); gap:2px; width:34px">
                <span id="a1">1</span><span id="a2">2</span><span id="a3">3</span>
            </div>
            <div id="tall" style="display:grid; grid-template-columns: 10px 10px; gap:1px; width:21px">
                <span id="t1" style="grid-row: span 2; height: 3px">T</span>
                <span id="t2">2</span><span id="t3">3</span>
            </div>
        </body></html>"#;
        let document = parse_html(html).expect("parse");
        let tree = layout_document(&document, &Stylesheet::new(), (80, 24));
        let get = |selector: &str| {
            let id = document
                .query_selector(document.root(), selector)
                .unwrap()
                .unwrap();
            find_layout(&tree.root, id).expect("layout node")
        };
        let auto = get("#auto");
        assert_eq!(auto.children.len(), 3);
        assert_eq!(auto.children[0].width, 10);
        assert_eq!(auto.children[1].x, 12);
        assert_eq!(auto.children[2].x, 24);
        let tall = get("#tall");
        // First item occupies column 0 across two rows; next items flow into
        // column 1 row 0, then row 1 just after the 3px row-spanning item.
        assert_eq!(tall.children[1].x, 11);
        assert_eq!(tall.children[1].y, 0);
        assert_eq!(tall.children[2].y, 2);
    }

    #[test]
    fn position_relative_and_absolute_offsets_apply() {
        let html = r#"<html><body>
            <div id="parent" style="position:relative; padding:2px">
                <div id="rel" style="position:relative; left:5px; top:3px">R</div>
                <div id="abs" style="position:absolute; left:7px; top:4px; width:9px; height:2px">A</div>
                <div id="flow">F</div>
            </div>
        </body></html>"#;
        let document = parse_html(html).expect("parse");
        let tree = layout_document(&document, &Stylesheet::new(), (80, 24));
        let get = |selector: &str| {
            let id = document
                .query_selector(document.root(), selector)
                .unwrap()
                .unwrap();
            find_layout(&tree.root, id).expect("layout node")
        };
        let rel = get("#rel");
        let abs = get("#abs");
        let flow = get("#flow");
        assert_eq!((rel.x, rel.y), (7, 5));
        assert_eq!((abs.x, abs.y), (9, 6));
        // The relative box keeps its flow slot and the absolute box is out of
        // flow, so only `rel` advances the next sibling.
        assert_eq!((flow.x, flow.y), (2, 3));
    }

    #[test]
    fn hidden_script_style_and_visibility_are_skipped() {
        let html = "<html><head><style>.x{color:red}</style><title>T</title></head><body><script>var hidden='no';</script><div style=\"display:none\">gone</div><div hidden>hiddenattr</div><div style=\"visibility:hidden\">invisible</div><p>Before <img alt=\"a red fox\"> after</p><p><img></p></body></html>";
        let document = parse_html(html).expect("parse");
        let stylesheet = Stylesheet::new();
        let tree = layout_document(&document, &stylesheet, (1200, 800));
        let text = tree.to_text_lines().join("\n");
        assert!(!text.contains("hidden='no'"), "{text}");
        assert!(!text.contains("gone"), "{text}");
        assert!(!text.contains("hiddenattr"), "{text}");
        assert!(!text.contains("invisible"), "{text}");
        assert!(text.contains("[image: a red fox]"), "{text}");
        assert!(text.contains("[image]"), "{text}");
    }
}
