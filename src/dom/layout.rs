//! Shared layout engine over the Rust DOM core.
//!
//! This is Phase 6 of the shared DOM/layout rewrite. It consumes a Rust
//! `Document` and a `Stylesheet` and produces a mode-independent geometry
//! tree. Text, visual, and reader modes are expected to consume this output
//! rather than re-deriving text from the document.
//!
//! The first implementation is intentionally small: block and inline
//! formatting, the basic box model, monospace text measurement, and
//! revision-based invalidation. Flexbox, Grid, advanced positioning, and
//! fragmentation are later milestones.

use super::css::{Stylesheet, compute_style};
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
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub margin: Edges,
    pub border: Edges,
    pub padding: Edges,
    pub display: String,
    pub text: Option<String>,
    pub children: Vec<LayoutNode>,
}

impl LayoutNode {
    pub fn new(node: Option<NodeId>, display: impl Into<String>) -> Self {
        Self {
            node,
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            margin: Edges::default(),
            border: Edges::default(),
            padding: Edges::default(),
            display: display.into(),
            text: None,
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
    pub fn is_valid(&self, document: &Document, stylesheet: &Stylesheet, viewport: (u32, u32)) -> bool {
        self.document_revision == document.revision()
            && self.stylesheet_revision == stylesheet.revision()
            && self.viewport == viewport
    }

    /// Flatten the layout tree into terminal lines in document order. This is a
    /// first consumer for Text Mode; it is intentionally simple and will be
    /// replaced by the real terminal renderer.
    pub fn to_text_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        collect_text_lines(&self.root, &mut lines);
        lines
    }
}

pub fn layout_document(
    document: &Document,
    stylesheet: &Stylesheet,
    viewport: (u32, u32),
) -> LayoutTree {
    let root = layout_node(document, stylesheet, document.root(), viewport.0 as i32, viewport);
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
        return hidden;
    }

    let mut node = LayoutNode::new(Some(node_id), display.clone());
    node.margin = parse_edges(style.get("margin"), 0);
    node.padding = parse_edges(style.get("padding"), 0);
    node.border = parse_edges(style.get("border-width"), 0);

    let specified_width = parse_px(style.get("width"));
    let specified_height = parse_px(style.get("height"));
    let content_width = if specified_width > 0 {
        specified_width
    } else {
        (available_width - node.margin.horizontal() - node.border.horizontal() - node.padding.horizontal()).max(0)
    };

    // Children.
    let children = document.children(node_id).unwrap_or(&[]).to_vec();
    let mut inline_buffer = String::new();
    let mut block_children = Vec::new();
    for child_id in children {
        let child_style = compute_style(document, stylesheet, child_id, viewport);
        let child_display = child_style.get("display").unwrap_or("inline").to_string();
        if child_display == "none" {
            continue;
        }
        let is_inline = child_display == "inline";
        if is_inline {
            let text = document.text_content(child_id).unwrap_or_default();
            if !text.is_empty() {
                if !inline_buffer.is_empty() {
                    inline_buffer.push(' ');
                }
                inline_buffer.push_str(&text);
            }
        } else {
            if !inline_buffer.is_empty() {
                block_children.push(layout_inline_block(&inline_buffer, content_width));
                inline_buffer.clear();
            }
            block_children.push(layout_node(document, stylesheet, child_id, content_width, viewport));
        }
    }
    if !inline_buffer.is_empty() {
        block_children.push(layout_inline_block(&inline_buffer, content_width));
    }

    // Position block children.
    let mut cursor_y = node.padding.top + node.border.top;
    for child in &mut block_children {
        child.x = node.padding.left + node.border.left + child.margin.left;
        child.y = cursor_y + child.margin.top;
        cursor_y += child.margin.top + child.height + child.margin.bottom;
    }
    let content_height = if specified_height > 0 {
        specified_height
    } else {
        cursor_y + node.padding.bottom + node.border.bottom
            - (node.padding.top + node.border.top)
    };
    // If no children, keep at least one line for text nodes? Handled below.

    // Text nodes that are direct children and not wrapped above: if this node
    // is itself a text node, render its content as a single text layout.
    if let Ok(node_record) = document.node(node_id) {
        if let NodeKind::Text(text) = node_record.kind() {
            let mut text_node = LayoutNode::new(Some(node_id), display.clone());
            text_node.text = Some(text.clone());
            text_node.width = text.chars().count().min(content_width as usize) as i32;
            text_node.height = 1;
            // Override the whole node representation for a text leaf.
            return text_node;
        }
    }

    node.width = if specified_width > 0 {
        specified_width + node.padding.horizontal() + node.border.horizontal() + node.margin.horizontal()
    } else {
        available_width
    };
    node.height = content_height + node.padding.vertical() + node.border.vertical() + node.margin.vertical();
    if node.height < 1 {
        node.height = 1;
    }
    node.children = block_children;
    node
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
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }

    let mut container = LayoutNode::new(None, "block");
    container.width = available_width;
    container.height = lines.len() as i32;
    for line in lines {
        let mut line_node = LayoutNode::new(None, "inline");
        line_node.text = Some(line.clone());
        line_node.width = line.chars().count() as i32;
        line_node.height = 1;
        container.children.push(line_node);
    }
    container
}

fn parse_px(value: Option<&str>) -> i32 {
    value
        .map(str::trim)
        .and_then(|value| value.strip_suffix("px").unwrap_or(value).trim().parse::<i32>().ok())
        .unwrap_or(0)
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

fn collect_text_lines(node: &LayoutNode, out: &mut Vec<String>) {
    if let Some(text) = &node.text {
        if !text.is_empty() {
            out.push(text.clone());
        }
    }
    for child in &node.children {
        collect_text_lines(child, out);
    }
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
        let document = parse_html("<div><span class=\"gone\">hidden</span><span>visible</span></div>").expect("parse");
        let stylesheet = parse_stylesheet(".gone { display: none; }");
        let tree = layout_document(&document, &stylesheet, (40, 20));
        eprintln!("LINES: {:?}", tree.to_text_lines());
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
        let document = parse_html("<div style=\"margin: 2px; padding: 3px; border-width: 1px\">x</div>").expect("parse");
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
}
