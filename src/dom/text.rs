//! Rust Text-mode projection over the shared Rust DOM/CSS.
//!
//! Text mode is semantic rather than geometric: headings, lists, table rows,
//! images, links and form controls are flattened into control-marked lines.
//! The same `Document` and `Stylesheet` feed Visual and Reader projections; this
//! module removes the previous JavaScript line-formatting walk.

use std::collections::HashMap;

use super::css::{compute_styles, pseudo_content, ComputedStyle, Stylesheet};
use super::document::Document;
use super::node::{NodeId, NodeKind};

#[derive(Clone, Debug, Default)]
pub struct TextProjection {
    pub text: String,
    /// Stable interactive control index -> 0-based output line.
    pub control_lines: HashMap<usize, usize>,
}

pub fn project_text(
    document: &Document,
    stylesheet: &Stylesheet,
    viewport: (u32, u32),
) -> TextProjection {
    let styles = compute_styles(document, stylesheet, viewport);
    let mut projector = Projector {
        document,
        styles: &styles,
        text: String::new(),
        line: 0,
        control_lines: HashMap::new(),
    };
    let root = document
        .query_selector(document.root(), "body")
        .ok()
        .flatten()
        .or_else(|| document.document_element())
        .unwrap_or_else(|| document.root());
    projector.walk(root, "visible");
    TextProjection {
        text: projector.text,
        control_lines: projector.control_lines,
    }
}

struct Projector<'a> {
    document: &'a Document,
    styles: &'a HashMap<NodeId, ComputedStyle>,
    text: String,
    line: usize,
    control_lines: HashMap<usize, usize>,
}

impl Projector<'_> {
    fn add(&mut self, value: &str) {
        self.text.push_str(value);
        self.line += value.bytes().filter(|byte| *byte == b'\n').count();
    }

    fn block_break(&mut self) {
        if self.text.is_empty() || self.text.ends_with("\n\n") {
            return;
        }
        if self.text.ends_with('\n') {
            self.add("\n");
        } else {
            self.add("\n\n");
        }
    }

    fn style(&self, id: NodeId) -> Option<&ComputedStyle> {
        self.styles.get(&id)
    }

    fn attr(&self, id: NodeId, name: &str) -> String {
        self.document
            .get_attribute(id, name)
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    fn pseudo_text(&self, id: NodeId, after: bool) -> Option<String> {
        let style = self.style(id)?;
        let pseudo = if after { style.after() } else { style.before() }?;
        if pseudo.get("display") == Some("none") || pseudo.get("visibility") == Some("hidden") {
            return None;
        }
        pseudo_content(self.document, id, pseudo)
    }

    fn has_attr(&self, id: NodeId, name: &str) -> bool {
        self.document.has_attribute(id, name).unwrap_or(false)
    }

    fn walk(&mut self, id: NodeId, inherited_visibility: &str) {
        let Ok(node) = self.document.node(id) else {
            return;
        };
        match node.kind() {
            NodeKind::Text(text) => {
                if inherited_visibility != "hidden" {
                    let text = text.clone();
                    self.add(&text);
                }
            }
            NodeKind::Element(element) => {
                let tag = element.tag_name.clone();
                if is_skipped_tag(&tag) {
                    return;
                }
                let display = self
                    .style(id)
                    .and_then(|style| style.get("display"))
                    .unwrap_or("inline")
                    .to_string();
                if display == "none" {
                    return;
                }
                let visibility = self
                    .style(id)
                    .and_then(|style| style.get("visibility"))
                    .unwrap_or(inherited_visibility)
                    .to_string();
                if visibility == "hidden" {
                    return;
                }
                if tag == "tr" {
                    self.block_break();
                    let row_line = self.line;
                    let mut cells = Vec::new();
                    let child_ids: Vec<NodeId> = self.document.children(id).unwrap_or(&[]).into();
                    {
                        for cell in child_ids {
                            let Ok(cell_node) = self.document.node(cell) else {
                                continue;
                            };
                            if let NodeKind::Element(cell_element) = cell_node.kind() {
                                if matches!(cell_element.tag_name.as_str(), "td" | "th") {
                                    let text = self.cell_text(cell, row_line);
                                    if !text.is_empty() {
                                        cells.push(text);
                                    }
                                }
                            }
                        }
                    }
                    if !cells.is_empty() {
                        let row = cells.join(" | ");
                        self.add(&row);
                    }
                    self.block_break();
                    return;
                }
                let is_block = is_block_tag(&tag);
                if is_block {
                    self.block_break();
                }
                if tag == "li" {
                    let marker = self.list_marker(id);
                    self.add(&marker);
                } else if let Some(level) = heading_level(&tag) {
                    let hashes = "#".repeat(level);
                    self.add(&hashes);
                    self.add(" ");
                }
                if let Some(content) = self.pseudo_text(id, false) {
                    self.add(&content);
                }
                if tag == "img" {
                    let alt = self.attr(id, "alt");
                    let alt = alt.trim();
                    if alt.is_empty() {
                        self.add("[image]");
                    } else {
                        let placeholder = format!("[image: {alt}]");
                        self.add(&placeholder);
                    }
                    if let Some(content) = self.pseudo_text(id, true) {
                        self.add(&content);
                    }
                    return;
                }
                if let Some(kind) = self.control_kind(id, &tag, &visibility) {
                    let label = self.control_label(id, &tag, kind);
                    let line = self.line;
                    if let Some(index) = self.document.interactive_index(id) {
                        self.control_lines.insert(index, line);
                    }
                    let text = self.control_text(id, &tag, kind, &label, &visibility);
                    self.add(&text);
                    if let Some(content) = self.pseudo_text(id, true) {
                        self.add(&content);
                    }
                    return;
                }
                let children = self.document.flattened_children(id).unwrap_or_default();
                if !children.is_empty() {
                    for child in children {
                        self.walk(child, &visibility);
                    }
                }
                if tag == "br" {
                    self.add("\n");
                }
                if let Some(content) = self.pseudo_text(id, true) {
                    self.add(&content);
                }
                if is_block {
                    self.block_break();
                }
            }
            _ => {}
        }
    }

    fn cell_text(&mut self, id: NodeId, control_line: usize) -> String {
        let mut parts = String::new();
        self.collect_cell_parts(id, control_line, &mut parts);
        collapse_whitespace(&parts)
    }

    fn collect_cell_parts(&mut self, id: NodeId, control_line: usize, parts: &mut String) {
        let Ok(node) = self.document.node(id) else {
            return;
        };
        match node.kind() {
            NodeKind::Text(text) => parts.push_str(text),
            NodeKind::Element(element) => {
                let tag = element.tag_name.clone();
                if is_skipped_tag(&tag) {
                    return;
                }
                let hidden = self
                    .style(id)
                    .map(|style| {
                        style.get("display") == Some("none")
                            || style.get("visibility") == Some("hidden")
                    })
                    .unwrap_or(false);
                if hidden {
                    return;
                }
                if let Some(content) = self.pseudo_text(id, false) {
                    parts.push_str(&content);
                }
                if let Some(kind) = self.control_kind(id, &tag, "visible") {
                    let label = self.control_label(id, &tag, kind);
                    if let Some(index) = self.document.interactive_index(id) {
                        self.control_lines.insert(index, control_line);
                    }
                    parts.push_str(&self.control_text(id, &tag, kind, &label, "visible"));
                    if let Some(content) = self.pseudo_text(id, true) {
                        parts.push_str(&content);
                    }
                    return;
                }
                let children = self.document.flattened_children(id).unwrap_or_default();
                for child in children {
                    self.collect_cell_parts(child, control_line, parts);
                }
                if tag == "br" {
                    parts.push(' ');
                }
                if let Some(content) = self.pseudo_text(id, true) {
                    parts.push_str(&content);
                }
            }
            _ => {}
        }
    }

    fn list_marker(&self, id: NodeId) -> String {
        let mut depth = 0usize;
        let mut current = self.document.parent(id).ok().flatten();
        while let Some(parent) = current {
            if let Ok(node) = self.document.node(parent) {
                if let NodeKind::Element(element) = node.kind() {
                    if matches!(element.tag_name.as_str(), "ul" | "ol") {
                        depth += 1;
                    }
                }
            }
            current = self.document.parent(parent).ok().flatten();
        }
        let indent = "  ".repeat(depth.saturating_sub(1));
        let parent = self.document.parent(id).ok().flatten();
        let ordered = parent
            .and_then(|parent| self.document.node(parent).ok())
            .and_then(|node| match node.kind() {
                NodeKind::Element(element) => Some(element.tag_name == "ol"),
                _ => None,
            })
            .unwrap_or(false);
        if ordered {
            let start = parent
                .map(|parent| self.attr(parent, "start"))
                .and_then(|value| value.trim().parse::<i32>().ok())
                .unwrap_or(1);
            let mut number = start - 1;
            if let Some(parent) = parent {
                if let Ok(children) = self.document.children(parent) {
                    for child in children {
                        let Ok(node) = self.document.node(*child) else {
                            continue;
                        };
                        if let NodeKind::Element(element) = node.kind() {
                            if element.tag_name == "li" {
                                if let Ok(Some(value)) =
                                    self.document.get_attribute(*child, "value")
                                {
                                    if let Ok(parsed) = value.trim().parse::<i32>() {
                                        number = parsed;
                                    } else {
                                        number += 1;
                                    }
                                } else {
                                    number += 1;
                                }
                                if *child == id {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            format!("{indent}{number}. ")
        } else {
            format!("{indent}- ")
        }
    }

    fn control_kind(&self, id: NodeId, tag: &str, _visibility: &str) -> Option<&'static str> {
        if self.has_attr(id, "disabled") {
            return None;
        }
        if self.is_content_editable(id) {
            return Some("contenteditable");
        }
        match tag {
            "a" if self.has_attr(id, "href") => Some("link"),
            "label" if !self.visible_text(id).trim().is_empty() => Some("label"),
            "button" => Some("button"),
            "textarea" => Some("textarea"),
            "select" => Some("select"),
            "input" => {
                let input_type = self.attr(id, "type").to_ascii_lowercase();
                if input_type == "hidden" {
                    None
                } else {
                    Some("input")
                }
            }
            _ => None,
        }
    }

    fn is_content_editable(&self, id: NodeId) -> bool {
        let mut current = Some(id);
        while let Some(node_id) = current {
            let Ok(node) = self.document.node(node_id) else {
                break;
            };
            let NodeKind::Element(element) = node.kind() else {
                break;
            };
            if matches!(
                element.tag_name.as_str(),
                "input" | "textarea" | "select" | "option" | "button"
            ) {
                return false;
            }
            if let Some(value) = self
                .document
                .get_attribute(node_id, "contenteditable")
                .ok()
                .flatten()
            {
                let lowered = value.to_ascii_lowercase();
                return lowered.is_empty() || lowered == "true" || lowered == "plaintext-only";
            }
            current = self.document.parent(node_id).ok().flatten();
        }
        false
    }

    fn control_label(&self, id: NodeId, tag: &str, kind: &str) -> String {
        if let Some(label) = self.document.interactive_label(id) {
            if !label.is_empty() {
                return label.to_string();
            }
        }
        let aria = self.attr(id, "aria-label");
        if !aria.is_empty() {
            return aria;
        }
        let title = self.attr(id, "title");
        if !title.is_empty() {
            return title;
        }
        if tag == "input" {
            let input_type = self.attr(id, "type").to_ascii_lowercase();
            if matches!(input_type.as_str(), "checkbox" | "radio") {
                let mut parent = self.document.parent(id).ok().flatten();
                while let Some(parent_id) = parent {
                    if let Ok(node) = self.document.node(parent_id) {
                        if let NodeKind::Element(element) = node.kind() {
                            if element.tag_name == "label" {
                                return collapse_whitespace(&self.visible_text(parent_id));
                            }
                        }
                    }
                    parent = self.document.parent(parent_id).ok().flatten();
                }
                if let Some(parent) = self.document.parent(id).ok().flatten() {
                    let text = collapse_whitespace(&self.visible_text(parent));
                    if !text.is_empty() {
                        return text;
                    }
                }
                return String::new();
            }
            let placeholder = self.attr(id, "placeholder");
            if !placeholder.is_empty() {
                return placeholder;
            }
            let name = self.attr(id, "name");
            if !name.is_empty() {
                return name;
            }
            return if input_type.is_empty() {
                "text".to_string()
            } else {
                input_type
            };
        }
        if kind == "contenteditable" {
            return collapse_whitespace(&self.visible_text(id));
        }
        let text = collapse_whitespace(&self.visible_text(id));
        if !text.is_empty() {
            return text;
        }
        let placeholder = self.attr(id, "placeholder");
        if !placeholder.is_empty() {
            return placeholder;
        }
        String::new()
    }

    fn control_text(
        &self,
        id: NodeId,
        tag: &str,
        _kind: &str,
        label: &str,
        _visibility: &str,
    ) -> String {
        let mut parts = String::new();
        if let Some(index) = self.document.interactive_index(id) {
            parts.push_str(&format!("[{index}] "));
        }
        let input_type = if tag == "input" {
            let value = self.attr(id, "type").to_ascii_lowercase();
            if value.is_empty() {
                "text".to_string()
            } else {
                value
            }
        } else {
            String::new()
        };
        if tag == "input" {
            if input_type == "checkbox" || input_type == "radio" {
                let checked = self
                    .document
                    .live_checked(id)
                    .unwrap_or_else(|| self.has_attr(id, "checked"));
                parts.push_str(if checked { "[x] " } else { "[ ] " });
            } else if input_type == "file" {
                let selected = self
                    .document
                    .live_value(id)
                    .map(str::to_string)
                    .unwrap_or_default();
                let shown = if selected.is_empty() {
                    "file".to_string()
                } else {
                    selected
                };
                parts.push_str(&format!("[file: {shown}]"));
            } else if matches!(input_type.as_str(), "submit" | "button" | "reset") {
                let value = self.attr(id, "value");
                let shown = if !label.is_empty() {
                    label.to_string()
                } else if !value.is_empty() {
                    value
                } else {
                    input_type.clone()
                };
                parts.push('[');
                parts.push_str(&shown);
                parts.push(']');
            } else {
                let value = self
                    .document
                    .live_value(id)
                    .map(str::to_string)
                    .unwrap_or_else(|| self.attr(id, "value"));
                let placeholder = self.attr(id, "placeholder");
                let shown = if !value.is_empty() {
                    value
                } else if !placeholder.is_empty() {
                    placeholder
                } else if !label.is_empty() {
                    label.to_string()
                } else {
                    "text".to_string()
                };
                parts.push('[');
                parts.push_str(&shown);
                parts.push(']');
            }
        } else if tag == "textarea" || tag == "select" {
            let value = if tag == "select" {
                self.select_value(id)
            } else {
                self.document
                    .live_value(id)
                    .map(str::to_string)
                    .or_else(|| Some(self.document.text_content(id).unwrap_or_default()))
                    .unwrap_or_default()
            };
            parts.push('[');
            parts.push_str(&value);
            parts.push(']');
        } else {
            parts.push_str(label);
        }
        parts
    }

    fn select_value(&self, id: NodeId) -> String {
        if let Some(live) = self.document.live_value(id) {
            if !live.is_empty() {
                return live.to_string();
            }
        }
        let options = self
            .document
            .query_selector_all(id, "option")
            .unwrap_or_default();
        let mut selected: Option<String> = None;
        let mut first: Option<String> = None;
        for option in options {
            let value = self
                .document
                .get_attribute(option, "value")
                .ok()
                .flatten()
                .unwrap_or_else(|| self.document.text_content(option).unwrap_or_default());
            if first.is_none() {
                first = Some(value.clone());
            }
            if self.has_attr(option, "selected") && selected.is_none() {
                selected = Some(value);
            }
        }
        selected.or(first).unwrap_or_default()
    }

    fn visible_text(&self, id: NodeId) -> String {
        let mut out = String::new();
        self.collect_visible_text(id, true, &mut out);
        out
    }

    fn collect_visible_text(&self, id: NodeId, root: bool, out: &mut String) {
        let Ok(node) = self.document.node(id) else {
            return;
        };
        match node.kind() {
            NodeKind::Text(text) => out.push_str(text),
            NodeKind::Element(element) => {
                let tag = element.tag_name.as_str();
                if is_skipped_tag(tag) {
                    return;
                }
                if !root {
                    if let Some(style) = self.style(id) {
                        if style.get("display") == Some("none")
                            || style.get("visibility") == Some("hidden")
                        {
                            return;
                        }
                    }
                }
                if let Some(style) = self.style(id) {
                    if style.get("display") == Some("none")
                        || style.get("visibility") == Some("hidden")
                    {
                        return;
                    }
                }
                if tag == "img" {
                    let alt = self.attr(id, "alt");
                    let alt = alt.trim();
                    if alt.is_empty() {
                        out.push_str("[image]");
                    } else {
                        out.push_str(&format!("[image: {alt}]"));
                    }
                    return;
                }
                if let Ok(children) = self.document.flattened_children(id) {
                    for child in children {
                        self.collect_visible_text(child, false, out);
                    }
                }
            }
            _ => {}
        }
    }
}

fn is_skipped_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "style" | "noscript" | "template" | "head" | "title" | "meta" | "link"
    )
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "body"
            | "div"
            | "p"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "main"
            | "nav"
            | "aside"
            | "ul"
            | "ol"
            | "li"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "form"
            | "fieldset"
            | "table"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "td"
            | "th"
            | "blockquote"
            | "pre"
            | "figure"
            | "figcaption"
            | "address"
            | "hr"
            | "dl"
            | "dt"
            | "dd"
            | "details"
            | "summary"
            | "dialog"
    )
}

fn heading_level(tag: &str) -> Option<usize> {
    match tag {
        "h1" => Some(1),
        "h2" => Some(2),
        "h3" => Some(3),
        "h4" => Some(4),
        "h5" => Some(5),
        "h6" => Some(6),
        _ => None,
    }
}

fn collapse_whitespace(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::css::parse_stylesheet;
    use crate::dom::parse::parse_html;

    #[test]
    fn text_projection_formats_semantics_and_controls() {
        let html = r#"<html><body>
          <h1>Title</h1>
          <p>Hello <a href="/next">Next</a></p>
          <ul><li>One</li><li>Two</li></ul>
          <ol><li>First</li><li>Second</li></ol>
          <table><tr><th>Name</th><th>Age</th></tr><tr><td>Ada</td><td>36</td></tr></table>
          <form><input name="q" value="hello"><input type="checkbox" checked><button>Go</button></form>
        </body></html>"#;
        let mut document = parse_html(html).expect("parse");
        let stylesheet = parse_stylesheet("");
        let body = document
            .query_selector(document.root(), "body")
            .unwrap()
            .unwrap();
        let ids: Vec<NodeId> = document
            .query_selector_all(body, "a, input, button")
            .unwrap();
        for id in ids {
            let tag = match document.node(id).unwrap().kind() {
                NodeKind::Element(element) => element.tag_name.clone(),
                _ => String::new(),
            };
            let label = match tag.as_str() {
                "input" => "q",
                "button" => "Go",
                _ => "Next",
            };
            document
                .register_interactive(id, if tag == "a" { "link" } else { &tag }, label)
                .unwrap();
        }
        let projection = project_text(&document, &stylesheet, (1200, 800));
        assert!(projection.text.contains("# Title"), "{}", projection.text);
        assert!(projection.text.contains("[1] Next"), "{}", projection.text);
        assert!(projection.text.contains("- One"), "{}", projection.text);
        assert!(projection.text.contains("1. First"), "{}", projection.text);
        assert!(
            projection.text.contains("Name | Age"),
            "{}",
            projection.text
        );
        assert!(
            projection.text.contains("[2] [hello]"),
            "{}",
            projection.text
        );
        assert!(projection.text.contains("[3] [x]"), "{}", projection.text);
        assert!(projection.text.contains("[4] Go"), "{}", projection.text);
        assert!(projection.control_lines.contains_key(&1));
    }

    #[test]
    fn text_projection_respects_display_none_and_title_like_lists() {
        let html = "<html><body><div id='hidden' style='display:none'>hidden</div><p>visible</p></body></html>";
        let document = parse_html(html).expect("parse");
        let stylesheet = parse_stylesheet("");
        let projection = project_text(&document, &stylesheet, (80, 24));
        assert!(projection.text.contains("visible"), "{}", projection.text);
        assert!(!projection.text.contains("hidden"), "{}", projection.text);
    }

    #[test]
    fn text_projection_renders_shadow_dom_and_slots() {
        use crate::dom::node::ShadowRootMode;
        let mut document =
            parse_html("<html><body><div id='host'></div></body></html>").expect("parse");
        let host = document
            .query_selector(document.root(), "#host")
            .unwrap()
            .unwrap();
        let root = document
            .create_shadow_root(host, ShadowRootMode::Open)
            .unwrap();
        let slot = document.create_element("slot").unwrap();
        let span = document.create_element("span").unwrap();
        document.set_attribute(span, "part", "label").unwrap();
        document.set_text_content(span, "shadow-text").unwrap();
        let light = document.create_element("b").unwrap();
        document.set_text_content(light, "light-text").unwrap();
        document.append_child(root, slot).unwrap();
        document.append_child(root, span).unwrap();
        let style = document.create_element("style").unwrap();
        document
            .set_text_content(
                style,
                "span { font-weight: bold; } :host { display: block; }",
            )
            .unwrap();
        document.append_child(root, style).unwrap();
        document.append_child(host, light).unwrap();
        let body = document
            .query_selector(document.root(), "body")
            .unwrap()
            .unwrap();
        document.set_attribute(body, "class", "dark").unwrap();
        // Document-level span rule must not leak into the shadow tree, while
        // ::part and :host-context selectors apply across the boundary.
        let stylesheet = parse_stylesheet(
            "span { color: #123456; } ::part(label) { color: #00ff00; } :host-context(.dark) { margin-top: 4px; }",
        );
        let projection = project_text(&document, &stylesheet, (1200, 800));
        assert!(
            projection.text.contains("light-text"),
            "{}",
            projection.text
        );
        assert!(
            projection.text.contains("shadow-text"),
            "{}",
            projection.text
        );
        let computed = crate::dom::compute_style(&document, &stylesheet, span, (1200, 800));
        assert_eq!(computed.get("color"), Some("#00ff00"));
        assert_eq!(computed.get("font-weight"), Some("bold"));
        let host_style = crate::dom::compute_style(&document, &stylesheet, host, (1200, 800));
        assert_eq!(host_style.get("display"), Some("block"));
        assert_eq!(host_style.get("margin-top"), Some("4px"));
        assert!(document.matches_selector(light, "::slotted(b)").unwrap());
    }

    #[test]
    fn text_projection_ordered_list_start_and_values() {
        let html = "<ol start='3'><li>third</li><li value='7'>seven</li><li>eight</li></ol>";
        let document = parse_html(html).expect("parse");
        let projection = project_text(&document, &parse_stylesheet(""), (80, 24));
        assert!(projection.text.contains("3. third"), "{}", projection.text);
        assert!(projection.text.contains("7. seven"), "{}", projection.text);
        assert!(projection.text.contains("8. eight"), "{}", projection.text);
    }

    #[test]
    fn pseudo_element_content_renders_in_text_projection() {
        let html = "<html><head><style>p::before { content: \"Note: \"; } p::after { content: \" (end)\"; }</style></head><body><p>body</p></body></html>";
        let document = parse_html(html).expect("parse");
        let sheet = parse_stylesheet(
            "p::before { content: \"Note: \"; } p::after { content: \" (end)\"; }",
        );
        let projection = project_text(&document, &sheet, (80, 24));
        assert!(
            projection.text.contains("Note: body (end)"),
            "{}",
            projection.text
        );
    }

    #[test]
    fn focus_and_hover_pseudo_classes_affect_computed_style() {
        let mut document =
            parse_html("<html><body><div id='wrap'><input id='q'></div></body></html>")
                .expect("parse");
        let input = document
            .query_selector(document.root(), "#q")
            .unwrap()
            .unwrap();
        let wrap = document
            .query_selector(document.root(), "#wrap")
            .unwrap()
            .unwrap();
        let sheet = parse_stylesheet(
            "input:focus { color: #ff0000; } div:focus-within { margin-top: 2px; } input:hover { font-weight: bold; }",
        );
        assert_eq!(
            crate::dom::compute_style(&document, &sheet, input, (80, 24)).get("color"),
            None
        );
        document.set_focus_node(Some(input)).unwrap();
        document.set_hover_node(Some(input)).unwrap();
        let input_style = crate::dom::compute_style(&document, &sheet, input, (80, 24));
        assert_eq!(input_style.get("color"), Some("#ff0000"));
        assert_eq!(input_style.get("font-weight"), Some("bold"));
        let wrap_style = crate::dom::compute_style(&document, &sheet, wrap, (80, 24));
        assert_eq!(wrap_style.get("margin-top"), Some("2px"));
        document.set_focus_node(None).unwrap();
        document.set_hover_node(None).unwrap();
        assert_eq!(
            crate::dom::compute_style(&document, &sheet, input, (80, 24)).get("color"),
            None
        );
    }

    #[test]
    fn text_projection_shows_live_form_values() {
        let html = "<html><body><input id='q' value='initial'><input id='c' type='checkbox'></body></html>";
        let mut document = parse_html(html).expect("parse");
        let q = document
            .query_selector(document.root(), "#q")
            .unwrap()
            .unwrap();
        let c = document
            .query_selector(document.root(), "#c")
            .unwrap()
            .unwrap();
        document.register_interactive(q, "input", "q").unwrap();
        document.register_interactive(c, "input", "c").unwrap();
        document.set_live_value(q, "edited".to_string()).unwrap();
        document.set_live_checked(c, true).unwrap();
        let stylesheet = parse_stylesheet("");
        let projection = project_text(&document, &stylesheet, (80, 24));
        assert!(
            projection.text.contains("[1] [edited]"),
            "{}",
            projection.text
        );
        assert!(projection.text.contains("[2] [x]"), "{}", projection.text);
    }
}
