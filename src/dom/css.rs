//! CSS style computation over the Rust DOM core.
//!
//! This is Phase 5 of the shared DOM/layout rewrite. It computes a
//! mode-independent `ComputedStyle` from a Rust `Document` and one or more
//! stylesheets. It does not implement the full CSS specification; it covers
//! the properties and selectors needed for the first layout milestones and
//! deterministic regression tests.

use std::collections::{BTreeMap, HashMap};

use super::document::Document;
use super::node::NodeId;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComputedStyle {
    properties: BTreeMap<String, String>,
}

impl ComputedStyle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, property: &str) -> Option<&str> {
        self.properties.get(property).map(String::as_str)
    }

    pub fn set(&mut self, property: impl Into<String>, value: impl Into<String>) {
        self.properties.insert(property.into(), value.into());
    }

    pub fn contains(&self, property: &str) -> bool {
        self.properties.contains_key(property)
    }

    pub fn properties(&self) -> &BTreeMap<String, String> {
        &self.properties
    }

    pub fn is_empty(&self) -> bool {
        self.properties.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaCondition {
    pub min_width: Option<u32>,
    pub max_width: Option<u32>,
    pub min_height: Option<u32>,
    pub max_height: Option<u32>,
}

impl MediaCondition {
    pub fn matches(&self, viewport: (u32, u32)) -> bool {
        if let Some(min) = self.min_width {
            if viewport.0 < min {
                return false;
            }
        }
        if let Some(max) = self.max_width {
            if viewport.0 > max {
                return false;
            }
        }
        if let Some(min) = self.min_height {
            if viewport.1 < min {
                return false;
            }
        }
        if let Some(max) = self.max_height {
            if viewport.1 > max {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Debug)]
pub struct CssRule {
    pub selectors: Vec<String>,
    pub declarations: Vec<(String, String)>,
    pub important: bool,
    pub media: Option<MediaCondition>,
    pub specificity: (u8, u8, u8),
    pub source_order: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Stylesheet {
    pub rules: Vec<CssRule>,
    revision: u64,
}

impl Stylesheet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn parse(css: &str) -> Self {
        parse_stylesheet(css)
    }

    /// Append another stylesheet's rules, preserving cascade order.
    pub fn extend(&mut self, other: Stylesheet) {
        let offset = self.rules.len();
        for mut rule in other.rules {
            rule.source_order = rule.source_order.saturating_add(offset);
            self.rules.push(rule);
        }
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn rules_for(
        &self,
        document: &Document,
        node: NodeId,
        viewport: (u32, u32),
    ) -> Vec<&CssRule> {
        self.rules
            .iter()
            .filter(|rule| {
                rule.media
                    .as_ref()
                    .map(|m| m.matches(viewport))
                    .unwrap_or(true)
                    && rule
                        .selectors
                        .iter()
                        .any(|selector| document.matches_selector(node, selector).unwrap_or(false))
            })
            .collect()
    }
}

pub fn parse_stylesheet(css: &str) -> Stylesheet {
    let mut stylesheet = Stylesheet::new();
    let mut source_order = 0usize;
    let css = strip_css_comments(css);
    parse_blocks(
        &css,
        None,
        &mut stylesheet,
        &mut source_order,
        (None, None, None, None),
    );
    stylesheet.revision = 1;
    stylesheet
}

fn parse_blocks(
    css: &str,
    media: Option<MediaCondition>,
    stylesheet: &mut Stylesheet,
    source_order: &mut usize,
    _viewport: (Option<u32>, Option<u32>, Option<u32>, Option<u32>),
) {
    let mut pos = 0usize;
    let bytes = css.as_bytes();
    let len = css.len();
    while pos < len {
        // Skip whitespace.
        while pos < len && css[pos..].starts_with(char::is_whitespace) {
            pos += 1;
        }
        if pos >= len {
            break;
        }
        if bytes[pos] == b'@' {
            // Find the next top-level block or semicolon.
            if let Some((at_rule, end)) = parse_at_rule(css, pos) {
                if at_rule.starts_with("@media") {
                    let condition = parse_media_condition(&at_rule);
                    // Extract the block body between braces.
                    if let Some(body) = block_body(css, end) {
                        parse_blocks(body, Some(condition), stylesheet, source_order, _viewport);
                        pos = skip_block(css, end).unwrap_or(len);
                        continue;
                    }
                }
                // Skip other at-rules.
                pos = skip_at_rule(css, pos).unwrap_or(len);
                continue;
            }
            pos += 1;
            continue;
        }
        // Find the opening brace for this rule.
        let Some(brace) = css[pos..].find('{') else {
            break;
        };
        let brace = pos + brace;
        let selector_text = css[pos..brace].trim();
        let close = matching_brace(css, brace).unwrap_or(len);
        let body = &css[brace + 1..close];
        if !selector_text.is_empty() {
            let selectors: Vec<String> = split_selector_list(selector_text)
                .into_iter()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            let (declarations, important) = parse_declarations(body);
            if !declarations.is_empty() {
                stylesheet.rules.push(CssRule {
                    selectors,
                    declarations,
                    important,
                    media: media.clone(),
                    specificity: specificity(selector_text),
                    source_order: *source_order,
                });
                *source_order += 1;
            }
        }
        pos = close + 1;
    }
}

fn parse_at_rule(css: &str, pos: usize) -> Option<(String, usize)> {
    let end = css[pos..].find(['{', ';']).map(|n| pos + n)?;
    Some((css[pos..end].trim().to_string(), end))
}

fn block_body(css: &str, brace_pos: usize) -> Option<&str> {
    let close = matching_brace(css, brace_pos)?;
    Some(&css[brace_pos + 1..close])
}

fn skip_block(css: &str, brace_pos: usize) -> Option<usize> {
    matching_brace(css, brace_pos).map(|close| close + 1)
}

fn skip_at_rule(css: &str, pos: usize) -> Option<usize> {
    if let Some(semi) = css[pos..].find(';') {
        Some(pos + semi + 1)
    } else {
        css[pos..]
            .find('{')
            .and_then(|brace| skip_block(css, pos + brace))
    }
}

fn matching_brace(css: &str, open: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut quote = None;
    for (i, ch) in css[open..].char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '{' => depth += 1,
            None if ch == '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + i);
                }
            }
            _ => {}
        }
    }
    None
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut i = 0usize;
    while i < css.len() {
        if css[i..].starts_with("/*") {
            if let Some(end) = css[i..].find("*/") {
                i += end + 2;
                continue;
            }
            break;
        }
        let ch = css[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_media_condition(rule: &str) -> MediaCondition {
    let mut condition = MediaCondition::default();
    // Extract parenthesized conditions.
    for segment in rule.split('(').skip(1) {
        let Some(close) = segment.find(')') else {
            continue;
        };
        let condition_text = segment[..close].trim();
        let mut parts = condition_text.split(':');
        let name = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        let value = parts.collect::<Vec<_>>().join(":").trim().to_string();
        let number = value.trim_end_matches("px").trim().parse::<u32>().ok();
        match name.as_str() {
            "min-width" => condition.min_width = number,
            "max-width" => condition.max_width = number,
            "min-height" => condition.min_height = number,
            "max-height" => condition.max_height = number,
            _ => {}
        }
    }
    condition
}

fn split_selector_list(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut paren = 0i32;
    let mut bracket = 0i32;
    let mut quote: Option<char> = None;
    for (i, ch) in text.char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '(' => paren += 1,
            None if ch == ')' => paren -= 1,
            None if ch == '[' => bracket += 1,
            None if ch == ']' => bracket -= 1,
            None if ch == ',' && paren == 0 && bracket == 0 => {
                out.push(&text[start..i]);
                start = i + ch.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&text[start..]);
    out
}

fn parse_declarations(body: &str) -> (Vec<(String, String)>, bool) {
    let mut declarations = Vec::new();
    let mut important = false;
    for part in body.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some(colon) = part.find(':') else {
            continue;
        };
        let property = part[..colon].trim().to_ascii_lowercase();
        let mut value = part[colon + 1..].trim().to_string();
        let mut is_important = false;
        if value.to_ascii_lowercase().ends_with("!important") {
            is_important = true;
            value = value[..value.len() - "!important".len()]
                .trim()
                .trim_end_matches('!')
                .trim()
                .to_string();
            important = true;
        }
        if !property.is_empty() && !value.is_empty() {
            declarations.push((property, value));
            if is_important {
                // Mark important declarations by appending a sentinel in the
                // property name is not needed; importance is rule-level here.
            }
        }
    }
    (declarations, important)
}

fn specificity(selector: &str) -> (u8, u8, u8) {
    // Heuristic specificity: id count, class/attribute/pseudo count, type count.
    let mut a = 0u8;
    let mut b = 0u8;
    let mut c = 0u8;
    for ch in selector.chars() {
        if ch == '#' {
            a = a.saturating_add(1);
        } else if ch == '.' || ch == '[' || ch == ':' {
            b = b.saturating_add(1);
        }
    }
    for token in selector.split(|ch: char| !ch.is_alphanumeric() && ch != '-') {
        if !token.is_empty()
            && !token.starts_with('#')
            && !token.starts_with('.')
            && !token.starts_with('[')
            && !token.starts_with(':')
        {
            c = c.saturating_add(1);
        }
    }
    (a, b, c)
}

const INHERITED_PROPERTIES: &[&str] = &[
    "color",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "line-height",
    "text-align",
    "visibility",
    "cursor",
    "letter-spacing",
    "word-spacing",
    "white-space",
    "list-style-type",
    "border-collapse",
];

const INITIAL_VALUES: &[(&str, &str)] = &[
    ("visibility", "visible"),
    ("position", "static"),
    ("overflow", "visible"),
    ("text-align", "start"),
    ("white-space", "normal"),
    ("opacity", "1"),
];

fn collect_style_text(document: &Document, root: NodeId) -> String {
    let mut out = String::new();
    let mut stack = vec![root];
    while let Some(current) = stack.pop() {
        let Ok(node) = document.node(current) else {
            continue;
        };
        if let super::node::NodeKind::Element(element) = node.kind() {
            if element.tag_name == "style" {
                if let Ok(text) = document.text_content(current) {
                    out.push('\n');
                    out.push_str(&text);
                }
                continue;
            }
        }
        for child in node.children().iter().rev() {
            stack.push(*child);
        }
    }
    out
}

fn match_rules_for_tree(
    document: &Document,
    stylesheet: &Stylesheet,
    root: NodeId,
    host: Option<NodeId>,
    viewport: (u32, u32),
) -> HashMap<NodeId, Vec<usize>> {
    let mut rule_matches: HashMap<NodeId, Vec<usize>> = HashMap::new();
    for (index, rule) in stylesheet.rules.iter().enumerate() {
        if !rule
            .media
            .as_ref()
            .map(|media| media.matches(viewport))
            .unwrap_or(true)
        {
            continue;
        }
        for selector in &rule.selectors {
            if let Ok(nodes) = document.query_selector_all(root, selector) {
                for node_id in nodes {
                    let entry = rule_matches.entry(node_id).or_default();
                    if !entry.contains(&index) {
                        entry.push(index);
                    }
                }
            }
            if selector.to_ascii_lowercase().contains(":host") {
                if let Some(host_id) = host {
                    if document
                        .matches_selector(host_id, selector)
                        .unwrap_or(false)
                    {
                        let entry = rule_matches.entry(host_id).or_default();
                        if !entry.contains(&index) {
                            entry.push(index);
                        }
                    }
                }
            }
        }
    }
    rule_matches
}

pub fn compute_styles(
    document: &Document,
    stylesheet: &Stylesheet,
    viewport: (u32, u32),
) -> HashMap<NodeId, ComputedStyle> {
    // Match each selector once, then reuse the node -> rule-index map while
    // walking the tree. The previous per-node querySelectorAll made style
    // computation quadratic on large real-world documents.
    let mut document_sheet = stylesheet.clone();
    if let Some(adopted) = document.adopted_styles(document.root()) {
        document_sheet.extend(parse_stylesheet(adopted));
    }
    let mut styles = HashMap::new();
    let document_matches =
        match_rules_for_tree(document, &document_sheet, document.root(), None, viewport);
    compute_node_style(
        document,
        document.root(),
        None,
        &document_sheet,
        &document_matches,
        &mut styles,
    );
    // Shadow trees are styled by their own `<style>` elements and adopted
    // stylesheets only (document styles do not leak across the shadow
    // boundary); the host is the inheritance parent.
    for (host, shadow_root) in document.shadow_root_pairs() {
        let mut scoped_css = collect_style_text(document, shadow_root);
        if let Some(adopted) = document.adopted_styles(shadow_root) {
            scoped_css.push('\n');
            scoped_css.push_str(adopted);
        }
        let mut scoped_sheet = parse_stylesheet(&scoped_css);
        let mut part_sheet = Stylesheet::new();
        for rule in &document_sheet.rules {
            if rule
                .selectors
                .iter()
                .any(|selector| selector.to_ascii_lowercase().contains("::part"))
            {
                part_sheet.rules.push(rule.clone());
            }
        }
        if !part_sheet.rules.is_empty() {
            scoped_sheet.extend(part_sheet);
        }
        let scoped_matches =
            match_rules_for_tree(document, &scoped_sheet, shadow_root, Some(host), viewport);
        compute_node_style(
            document,
            shadow_root,
            Some(host),
            &scoped_sheet,
            &scoped_matches,
            &mut styles,
        );
    }
    styles
}

pub fn compute_style(
    document: &Document,
    stylesheet: &Stylesheet,
    node: NodeId,
    viewport: (u32, u32),
) -> ComputedStyle {
    compute_styles(document, stylesheet, viewport)
        .remove(&node)
        .unwrap_or_default()
}

fn compute_node_style(
    document: &Document,
    node: NodeId,
    parent: Option<NodeId>,
    stylesheet: &Stylesheet,
    rule_matches: &HashMap<NodeId, Vec<usize>>,
    styles: &mut HashMap<NodeId, ComputedStyle>,
) {
    let parent_style = parent.and_then(|parent_id| styles.get(&parent_id));
    let mut specified_normal: BTreeMap<String, String> = BTreeMap::new();
    let mut specified_important: BTreeMap<String, String> = BTreeMap::new();

    // Stylesheet rules, sorted by specificity and source order.
    let mut matching: Vec<&CssRule> = rule_matches
        .get(&node)
        .map(|indices| {
            indices
                .iter()
                .map(|index| &stylesheet.rules[*index])
                .collect()
        })
        .unwrap_or_default();
    matching.sort_by(|a, b| {
        if a.important != b.important {
            return a.important.cmp(&b.important);
        }
        a.specificity
            .cmp(&b.specificity)
            .then(a.source_order.cmp(&b.source_order))
    });
    for rule in matching {
        for (property, value) in &rule.declarations {
            if rule.important {
                specified_important.insert(property.clone(), value.clone());
            } else {
                specified_normal.insert(property.clone(), value.clone());
            }
        }
    }

    // Inline style.
    if let Ok(Some(style_attr)) = document.get_attribute(node, "style") {
        for (property, value, important) in parse_inline_declarations(&style_attr) {
            if important {
                specified_important.insert(property, value);
            } else {
                specified_normal.insert(property, value);
            }
        }
    }

    let mut computed = ComputedStyle::new();
    // Custom properties inherit and are available to var() resolution.
    let mut custom_properties: BTreeMap<String, String> = BTreeMap::new();
    if let Some(parent_style) = parent_style {
        for (name, value) in parent_style.properties() {
            if name.starts_with("--") {
                custom_properties.insert(name.clone(), value.clone());
            }
        }
    }
    for (name, value) in &specified_normal {
        if name.starts_with("--") {
            custom_properties.insert(name.clone(), value.clone());
        }
    }
    for (name, value) in &specified_important {
        if name.starts_with("--") {
            custom_properties.insert(name.clone(), value.clone());
        }
    }
    for (name, value) in &custom_properties {
        computed.set(name.clone(), resolve_css_vars(value, &custom_properties, 0));
    }
    // Inherited values.
    for property in INHERITED_PROPERTIES {
        if !specified_normal.contains_key(*property) && !specified_important.contains_key(*property)
        {
            if let Some(parent_style) = parent_style {
                if let Some(value) = parent_style.get(property) {
                    computed.set(*property, value);
                }
            }
        }
    }
    // Normal specified values.
    for (property, value) in &specified_normal {
        if property.starts_with("--") {
            continue;
        }
        computed.set(property, resolve_css_vars(value, &custom_properties, 0));
    }
    // Important values.
    for (property, value) in &specified_important {
        if property.starts_with("--") {
            continue;
        }
        computed.set(property, resolve_css_vars(value, &custom_properties, 0));
    }
    // Default display depends on the element type, matching browser UA sheets.
    if !computed.contains("display") || computed.get("display") == Some("") {
        let hidden_attr = document.has_attribute(node, "hidden").unwrap_or(false);
        let default_display = document
            .node(node)
            .ok()
            .and_then(|node| match node.kind() {
                crate::dom::node::NodeKind::Element(element) => Some(element.tag_name.as_str()),
                _ => None,
            })
            .map(|tag| {
                if hidden_attr {
                    return "none";
                }
                match tag {
                    "head" | "script" | "style" | "title" | "meta" | "link" | "noscript"
                    | "template" => "none",
                    "div" | "p" | "html" | "body" | "section" | "article" | "main" | "header"
                    | "footer" | "nav" | "aside" | "ul" | "ol" | "li" | "h1" | "h2" | "h3"
                    | "h4" | "h5" | "h6" | "pre" | "blockquote" | "figure" | "figcaption"
                    | "address" | "dl" | "dt" | "dd" | "details" | "summary" | "dialog"
                    | "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" | "form"
                    | "fieldset" | "hr" => "block",
                    _ => "inline",
                }
            })
            .unwrap_or("inline");
        computed.set("display", default_display);
    }
    // Initial values for properties that are neither inherited nor specified.
    for (property, value) in INITIAL_VALUES {
        if !computed.contains(property) {
            computed.set(*property, *value);
        }
    }

    styles.insert(node, computed);

    if let Ok(children) = document.children(node) {
        for child in children {
            compute_node_style(
                document,
                *child,
                Some(node),
                stylesheet,
                rule_matches,
                styles,
            );
        }
    }
}

fn resolve_css_vars(value: &str, custom: &BTreeMap<String, String>, depth: u8) -> String {
    if depth > 16 || !value.contains("var(") {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let mut i = 0usize;
    while i < value.len() {
        let Some(rel) = value[i..].find("var(") else {
            out.push_str(&value[i..]);
            break;
        };
        let start = i + rel;
        out.push_str(&value[i..start]);
        let inside_start = start + 4;
        let mut paren_depth = 1i32;
        let mut quote: Option<char> = None;
        let mut close = None;
        for (offset, ch) in value[inside_start..].char_indices() {
            match quote {
                Some(q) if ch == q => quote = None,
                Some(_) => {}
                None if ch == '"' || ch == '\'' => quote = Some(ch),
                None if ch == '(' => paren_depth += 1,
                None if ch == ')' => {
                    paren_depth -= 1;
                    if paren_depth == 0 {
                        close = Some(inside_start + offset);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close) = close else {
            out.push_str(&value[start..]);
            break;
        };
        let inside = &value[inside_start..close];
        let (name, fallback) = match inside.split_once(',') {
            Some((name, fallback)) => (name.trim(), Some(fallback.trim())),
            None => (inside.trim(), None),
        };
        let mut replacement = custom
            .get(name)
            .map(|raw| resolve_css_vars(raw, custom, depth + 1))
            .unwrap_or_default();
        if replacement.is_empty() {
            if let Some(fallback) = fallback {
                replacement = resolve_css_vars(fallback, custom, depth + 1);
            }
        }
        out.push_str(&replacement);
        i = close + 1;
    }
    out
}

fn parse_inline_declarations(style: &str) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    for part in style.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some(colon) = part.find(':') else {
            continue;
        };
        let property = part[..colon].trim().to_ascii_lowercase();
        let mut value = part[colon + 1..].trim().to_string();
        let mut important = false;
        let lower = value.to_ascii_lowercase();
        if lower.ends_with("!important") {
            important = true;
            value = value[..value.len() - "!important".len()]
                .trim()
                .trim_end_matches('!')
                .trim()
                .to_string();
        }
        if !property.is_empty() && !value.is_empty() {
            out.push((property, value, important));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::parse::parse_html;

    #[test]
    fn parses_rules_declarations_and_media() {
        let stylesheet = parse_stylesheet(
            "body { color: red; display: block; } @media (max-width: 600px) { .x { color: blue !important; } }",
        );
        assert_eq!(stylesheet.rules.len(), 2);
        assert_eq!(stylesheet.rules[0].declarations.len(), 2);
        assert!(stylesheet.rules[1].important);
        assert_eq!(
            stylesheet.rules[1].media.as_ref().unwrap().max_width,
            Some(600)
        );
    }

    #[test]
    fn cascade_specificity_and_inline_style() {
        let document =
            parse_html("<div id=\"x\" class=\"a\" style=\"color: green\"></div>").expect("parse");
        let div = document
            .query_selector(document.root(), "div")
            .unwrap()
            .unwrap();
        let stylesheet =
            parse_stylesheet("div { color: red; } #x { color: blue; } .a { color: yellow; }");
        let style = compute_style(&document, &stylesheet, div, (1024, 768));
        assert_eq!(style.get("color"), Some("green"));
        assert_eq!(style.get("display"), Some("block"));
    }

    #[test]
    fn media_query_gates_rules() {
        let document = parse_html("<div class=\"x\"></div>").expect("parse");
        let div = document
            .query_selector(document.root(), "div")
            .unwrap()
            .unwrap();
        let stylesheet = parse_stylesheet(
            "@media (max-width: 500px) { .x { color: red; } } @media (min-width: 501px) { .x { color: blue; } }",
        );
        let narrow = compute_style(&document, &stylesheet, div, (400, 768));
        let wide = compute_style(&document, &stylesheet, div, (1024, 768));
        assert_eq!(narrow.get("color"), Some("red"));
        assert_eq!(wide.get("color"), Some("blue"));
    }

    #[test]
    fn inheritance_uses_parent_computed_value() {
        let document = parse_html("<div><span>text</span></div>").expect("parse");
        let div = document
            .query_selector(document.root(), "div")
            .unwrap()
            .unwrap();
        let span = document.children(div).unwrap()[0];
        let stylesheet = parse_stylesheet("div { color: purple; }");
        let styles = compute_styles(&document, &stylesheet, (1024, 768));
        assert_eq!(styles.get(&div).unwrap().get("color"), Some("purple"));
        assert_eq!(styles.get(&span).unwrap().get("color"), Some("purple"));
    }

    #[test]
    fn important_overrides_inline_normal() {
        let document = parse_html("<div style=\"color: red\"></div>").expect("parse");
        let div = document
            .query_selector(document.root(), "div")
            .unwrap()
            .unwrap();
        let stylesheet = parse_stylesheet("div { color: blue !important; }");
        let style = compute_style(&document, &stylesheet, div, (1024, 768));
        assert_eq!(style.get("color"), Some("blue"));
    }
}
