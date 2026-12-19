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
    before: Option<Box<ComputedStyle>>,
    after: Option<Box<ComputedStyle>>,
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

    pub fn before(&self) -> Option<&ComputedStyle> {
        self.before.as_deref()
    }

    pub fn after(&self) -> Option<&ComputedStyle> {
        self.after.as_deref()
    }

    fn set_before(&mut self, style: ComputedStyle) {
        self.before = Some(Box::new(style));
    }

    fn set_after(&mut self, style: ComputedStyle) {
        self.after = Some(Box::new(style));
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaCondition {
    pub min_width: Option<u32>,
    pub max_width: Option<u32>,
    pub min_height: Option<u32>,
    pub max_height: Option<u32>,
    pub min_aspect: Option<(u32, u32)>,
    pub max_aspect: Option<(u32, u32)>,
    pub min_resolution_x10: Option<u32>,
    pub max_resolution_x10: Option<u32>,
    pub media_type: Option<String>,
    pub orientation: Option<String>,
    pub prefers_color_scheme: Option<String>,
    pub prefers_reduced_motion: Option<String>,
    pub hover: Option<String>,
    pub pointer: Option<String>,
    pub negated: bool,
    /// Top-level comma-separated media query list; any alternative matching
    /// succeeds. Empty for a single query.
    pub alternatives: Vec<MediaCondition>,
}

impl MediaCondition {
    pub fn matches(&self, viewport: (u32, u32)) -> bool {
        if !self.alternatives.is_empty() {
            return self.alternatives.iter().any(|alt| alt.matches(viewport));
        }
        let base = self.matches_fields(viewport);
        if self.negated {
            !base
        } else {
            base
        }
    }

    fn matches_fields(&self, viewport: (u32, u32)) -> bool {
        if let Some(media_type) = &self.media_type {
            let media_type = media_type.to_ascii_lowercase();
            if media_type != "all" && media_type != "screen" {
                return false;
            }
        }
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
        let width = viewport.0.max(1) as u64;
        let height = viewport.1.max(1) as u64;
        if let Some((num, den)) = self.min_aspect {
            if den == 0 || width * (den as u64) < (num as u64) * height {
                return false;
            }
        }
        if let Some((num, den)) = self.max_aspect {
            if den == 0 || width * (den as u64) > (num as u64) * height {
                return false;
            }
        }
        let resolution = env_media_value("NOC_MEDIA_RESOLUTION_DPPX", "1")
            .parse::<f64>()
            .unwrap_or(1.0)
            * 10.0;
        if let Some(min) = self.min_resolution_x10 {
            if resolution + 0.001 < min as f64 {
                return false;
            }
        }
        if let Some(max) = self.max_resolution_x10 {
            if resolution - 0.001 > max as f64 {
                return false;
            }
        }
        if let Some(orientation) = &self.orientation {
            let actual = if viewport.0 >= viewport.1 {
                "landscape"
            } else {
                "portrait"
            };
            if !orientation.eq_ignore_ascii_case(actual) {
                return false;
            }
        }
        if let Some(wanted) = &self.prefers_color_scheme {
            let actual = env_media_value("NOC_MEDIA_COLOR_SCHEME", "light");
            if !wanted.eq_ignore_ascii_case(&actual) {
                return false;
            }
        }
        if let Some(wanted) = &self.prefers_reduced_motion {
            let actual = env_media_value("NOC_MEDIA_REDUCED_MOTION", "no-preference");
            if !wanted.eq_ignore_ascii_case(&actual) {
                return false;
            }
        }
        if let Some(wanted) = &self.hover {
            let actual = env_media_value("NOC_MEDIA_HOVER", "hover");
            if !wanted.eq_ignore_ascii_case(&actual) {
                return false;
            }
        }
        if let Some(wanted) = &self.pointer {
            let actual = env_media_value("NOC_MEDIA_POINTER", "fine");
            if !wanted.eq_ignore_ascii_case(&actual) {
                return false;
            }
        }
        true
    }
}

fn env_media_value(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_string())
}

#[derive(Clone, Debug)]
pub struct CssRule {
    pub selectors: Vec<String>,
    pub declarations: Vec<(String, String)>,
    /// Per-declaration `!important` flags parallel to `declarations`.
    pub declaration_important: Vec<bool>,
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
        // Skip whitespace and stray semicolons.
        while pos < len && (css[pos..].starts_with(char::is_whitespace) || bytes[pos] == b';') {
            pos += 1;
        }
        if pos >= len {
            break;
        }
        if bytes[pos] == b'@' {
            // Find the next top-level block or semicolon.
            if let Some((at_rule, end)) = parse_at_rule(css, pos) {
                let lower = at_rule.to_ascii_lowercase();
                if lower.starts_with("@media") {
                    let condition = parse_media_condition(&at_rule);
                    if let Some(body) = block_body(css, end) {
                        let combined = combine_media(media.clone(), condition);
                        parse_blocks(body, Some(combined), stylesheet, source_order, _viewport);
                        pos = skip_block(css, end).unwrap_or(len);
                        continue;
                    }
                } else if lower.starts_with("@supports") {
                    if let Some(body) = block_body(css, end) {
                        if supports_condition_matches(&at_rule) {
                            parse_blocks(body, media.clone(), stylesheet, source_order, _viewport);
                        }
                        pos = skip_block(css, end).unwrap_or(len);
                        continue;
                    }
                } else if lower.starts_with("@layer") {
                    if let Some(body) = block_body(css, end) {
                        // Layers are flattened in source order; this preserves
                        // ordinary cascade behavior for the common pattern.
                        parse_blocks(body, media.clone(), stylesheet, source_order, _viewport);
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
            let (declarations, declaration_important, important) = parse_declarations(body);
            if !declarations.is_empty() {
                stylesheet.rules.push(CssRule {
                    selectors,
                    declarations,
                    declaration_important,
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

fn supports_condition_matches(at_rule: &str) -> bool {
    let lower = at_rule.to_ascii_lowercase();
    let condition = lower.trim_start_matches("@supports").trim();
    if let Some(rest) = condition.strip_prefix("not ") {
        return !supports_condition_matches(&format!("@supports {rest}"));
    }
    // Our style engine stores unknown declarations and resolves var(), so
    // common @supports guards for grid/flex/custom properties/selectors are
    // treated as supported. A guard explicitly testing an unsupported display
    // mode is rejected so fallback blocks can still apply.
    if condition.contains("display: subgrid") || condition.contains("display:ruby") {
        return false;
    }
    true
}

fn combine_media(outer: Option<MediaCondition>, inner: MediaCondition) -> MediaCondition {
    let Some(outer) = outer else {
        return inner;
    };
    let outer_list = media_alternatives(&outer);
    let inner_list = media_alternatives(&inner);
    let mut combined = Vec::new();
    for a in &outer_list {
        for b in &inner_list {
            if let Some(part) = intersect_media(a, b) {
                combined.push(part);
            }
        }
    }
    if combined.len() == 1 {
        combined.remove(0)
    } else if combined.is_empty() {
        // An impossible conjunction. Use a false condition (print media).
        MediaCondition {
            media_type: Some("print".to_string()),
            ..Default::default()
        }
    } else {
        MediaCondition {
            alternatives: combined,
            ..Default::default()
        }
    }
}

fn media_alternatives(condition: &MediaCondition) -> Vec<MediaCondition> {
    if condition.alternatives.is_empty() {
        vec![condition.clone()]
    } else {
        condition
            .alternatives
            .iter()
            .flat_map(media_alternatives)
            .collect()
    }
}

fn intersect_media(a: &MediaCondition, b: &MediaCondition) -> Option<MediaCondition> {
    let media_type = match (&a.media_type, &b.media_type) {
        (Some(left), Some(right)) => {
            let left = left.to_ascii_lowercase();
            let right = right.to_ascii_lowercase();
            if left == right {
                Some(left)
            } else if left == "all" {
                Some(right)
            } else if right == "all" {
                Some(left)
            } else {
                return None;
            }
        }
        (Some(left), None) => Some(left.to_ascii_lowercase()),
        (None, Some(right)) => Some(right.to_ascii_lowercase()),
        (None, None) => None,
    };
    let min_opt = |x: Option<u32>, y: Option<u32>| match (x, y) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    };
    let max_opt = |x: Option<u32>, y: Option<u32>| match (x, y) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    };
    Some(MediaCondition {
        min_width: min_opt(a.min_width, b.min_width),
        max_width: max_opt(a.max_width, b.max_width),
        min_height: min_opt(a.min_height, b.min_height),
        max_height: max_opt(a.max_height, b.max_height),
        min_aspect: a.min_aspect.or(b.min_aspect),
        max_aspect: a.max_aspect.or(b.max_aspect),
        min_resolution_x10: min_opt(a.min_resolution_x10, b.min_resolution_x10),
        max_resolution_x10: max_opt(a.max_resolution_x10, b.max_resolution_x10),
        media_type,
        orientation: a.orientation.clone().or_else(|| b.orientation.clone()),
        prefers_color_scheme: a
            .prefers_color_scheme
            .clone()
            .or_else(|| b.prefers_color_scheme.clone()),
        prefers_reduced_motion: a
            .prefers_reduced_motion
            .clone()
            .or_else(|| b.prefers_reduced_motion.clone()),
        hover: a.hover.clone().or_else(|| b.hover.clone()),
        pointer: a.pointer.clone().or_else(|| b.pointer.clone()),
        negated: false,
        alternatives: Vec::new(),
    })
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
    let text = rule.trim().strip_prefix("@media").unwrap_or(rule).trim();
    let parts = split_selector_list(text);
    if parts.len() > 1 {
        let alternatives = parts
            .into_iter()
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(parse_single_media_query)
            .collect();
        return MediaCondition {
            alternatives,
            ..Default::default()
        };
    }
    parse_single_media_query(text)
}

fn parse_single_media_query(text: &str) -> MediaCondition {
    let mut condition = MediaCondition::default();
    // Strip parenthesized feature tests to inspect the media type/negation
    // prefix, while collecting each feature test below.
    let mut prefix = String::new();
    let mut feature_texts = Vec::new();
    let mut i = 0usize;
    while i < text.len() {
        let ch = text[i..].chars().next().unwrap();
        if ch == '(' {
            let mut depth = 0i32;
            let mut quote: Option<char> = None;
            let mut close = None;
            for (offset, inner) in text[i..].char_indices() {
                match quote {
                    Some(q) if inner == q => quote = None,
                    Some(_) => {}
                    None if inner == '"' || inner == '\'' => quote = Some(inner),
                    None if inner == '(' => depth += 1,
                    None if inner == ')' => {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(i + offset);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if let Some(close) = close {
                feature_texts.push(text[i + 1..close].trim().to_string());
                i = close + 1;
                continue;
            }
        }
        prefix.push(ch);
        i += ch.len_utf8();
    }
    let mut words = prefix
        .split_whitespace()
        .map(|word| word.to_ascii_lowercase())
        .filter(|word| word != "and" && word != "only" && !word.is_empty());
    for word in words.by_ref() {
        if word == "not" {
            condition.negated = true;
        } else {
            condition.media_type = Some(word);
            break;
        }
    }
    for feature in feature_texts {
        let Some((raw_name, raw_value)) = feature.split_once(':') else {
            continue;
        };
        let name = raw_name.trim().to_ascii_lowercase();
        let value = raw_value.trim().to_ascii_lowercase();
        let number = value
            .trim_end_matches("px")
            .trim()
            .parse::<f64>()
            .ok()
            .map(|number| number.max(0.0).round() as u32);
        match name.as_str() {
            "min-width" => condition.min_width = number,
            "max-width" => condition.max_width = number,
            "min-height" => condition.min_height = number,
            "max-height" => condition.max_height = number,
            "min-aspect-ratio" => condition.min_aspect = parse_aspect_ratio(&value),
            "max-aspect-ratio" => condition.max_aspect = parse_aspect_ratio(&value),
            "min-resolution" => condition.min_resolution_x10 = parse_resolution_x10(&value),
            "max-resolution" => condition.max_resolution_x10 = parse_resolution_x10(&value),
            "orientation" => condition.orientation = Some(value),
            "prefers-color-scheme" => condition.prefers_color_scheme = Some(value),
            "prefers-reduced-motion" => condition.prefers_reduced_motion = Some(value),
            "hover" | "any-hover" => condition.hover = Some(value),
            "pointer" | "any-pointer" => condition.pointer = Some(value),
            _ => {}
        }
    }
    condition
}

fn parse_aspect_ratio(value: &str) -> Option<(u32, u32)> {
    if let Some((left, right)) = value.split_once('/') {
        let num = left.trim().parse::<u32>().ok()?;
        let den = right.trim().parse::<u32>().ok()?;
        if num > 0 && den > 0 {
            return Some((num, den));
        }
        return None;
    }
    let number = value.trim().parse::<f64>().ok()?;
    if number > 0.0 {
        Some(((number * 1000.0).round() as u32, 1000))
    } else {
        None
    }
}

fn parse_resolution_x10(value: &str) -> Option<u32> {
    let value = value.trim();
    let (number, factor) = if let Some(number) = value.strip_suffix("dppx") {
        (number, 10.0)
    } else if let Some(number) = value.strip_suffix('x') {
        (number, 10.0)
    } else if let Some(number) = value.strip_suffix("dpi") {
        (number, 10.0 / 96.0)
    } else if let Some(number) = value.strip_suffix("dpcm") {
        (number, 10.0 / 37.795_275_6)
    } else {
        (value, 10.0)
    };
    number
        .trim()
        .parse::<f64>()
        .ok()
        .map(|number| (number.max(0.0) * factor).round() as u32)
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

fn parse_declarations(body: &str) -> (Vec<(String, String)>, Vec<bool>, bool) {
    let mut declarations = Vec::new();
    let mut flags = Vec::new();
    let mut any_important = false;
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
        let lower = value.to_ascii_lowercase();
        if let Some(stripped) = lower.strip_suffix("!important") {
            let cut = lower.len() - "!important".len();
            let _ = stripped;
            value = value[..cut].trim().trim_end_matches('!').trim().to_string();
            is_important = true;
            any_important = true;
        }
        if !property.is_empty() && !value.is_empty() {
            declarations.push((property, value));
            flags.push(is_important);
        }
    }
    (declarations, flags, any_important)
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

#[derive(Default)]
struct RuleMatches {
    normal: HashMap<NodeId, Vec<usize>>,
    before: HashMap<NodeId, Vec<usize>>,
    after: HashMap<NodeId, Vec<usize>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PseudoElementKind {
    Before,
    After,
}

fn split_pseudo_element_selector(selector: &str) -> Option<(String, PseudoElementKind)> {
    let lower = selector.to_ascii_lowercase();
    for (suffix, kind) in [
        ("::before", PseudoElementKind::Before),
        (":before", PseudoElementKind::Before),
        ("::after", PseudoElementKind::After),
        (":after", PseudoElementKind::After),
    ] {
        if lower.ends_with(suffix) {
            let base = &selector[..selector.len() - suffix.len()];
            let trailing_combinator = base
                .chars()
                .last()
                .map(|ch| ch.is_whitespace() || matches!(ch, '>' | '+' | '~'))
                .unwrap_or(false);
            let trimmed = base.trim();
            let base_selector = if trimmed.is_empty() {
                "*".to_string()
            } else if trailing_combinator {
                format!("{trimmed} *")
            } else {
                trimmed.to_string()
            };
            return Some((base_selector, kind));
        }
    }
    None
}

fn add_rule_index(map: &mut HashMap<NodeId, Vec<usize>>, node_id: NodeId, index: usize) {
    let entry = map.entry(node_id).or_default();
    if !entry.contains(&index) {
        entry.push(index);
    }
}

fn match_rules_for_tree(
    document: &Document,
    stylesheet: &Stylesheet,
    root: NodeId,
    host: Option<NodeId>,
    viewport: (u32, u32),
) -> RuleMatches {
    let mut matches = RuleMatches::default();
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
            let (base_selector, target_map) =
                if let Some((base, kind)) = split_pseudo_element_selector(selector) {
                    let map = match kind {
                        PseudoElementKind::Before => &mut matches.before,
                        PseudoElementKind::After => &mut matches.after,
                    };
                    (base, map)
                } else {
                    (selector.clone(), &mut matches.normal)
                };
            if let Ok(nodes) = document.query_selector_all(root, &base_selector) {
                for node_id in nodes {
                    add_rule_index(target_map, node_id, index);
                }
            }
            if base_selector.to_ascii_lowercase().contains(":host") {
                if let Some(host_id) = host {
                    if document
                        .matches_selector(host_id, &base_selector)
                        .unwrap_or(false)
                    {
                        add_rule_index(target_map, host_id, index);
                    }
                }
            }
        }
    }
    matches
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
    rule_matches: &RuleMatches,
    styles: &mut HashMap<NodeId, ComputedStyle>,
) {
    let parent_style = parent.and_then(|parent_id| styles.get(&parent_id));
    let mut specified_normal: BTreeMap<String, String> = BTreeMap::new();
    let mut specified_important: BTreeMap<String, String> = BTreeMap::new();

    // Stylesheet rules, sorted by specificity and source order; per-declaration
    // !important flags route each declaration into the proper cascade bucket.
    let mut matching: Vec<&CssRule> = rule_matches
        .normal
        .get(&node)
        .map(|indices| {
            indices
                .iter()
                .map(|index| &stylesheet.rules[*index])
                .collect()
        })
        .unwrap_or_default();
    matching.sort_by(|a, b| {
        a.specificity
            .cmp(&b.specificity)
            .then(a.source_order.cmp(&b.source_order))
    });
    for rule in matching {
        for (index, (property, value)) in rule.declarations.iter().enumerate() {
            let important = rule
                .declaration_important
                .get(index)
                .copied()
                .unwrap_or(rule.important);
            if important {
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

    if let Some(before) = compute_pseudo_style(
        document,
        node,
        &computed,
        stylesheet,
        rule_matches.before.get(&node),
    ) {
        computed.set_before(before);
    }
    if let Some(after) = compute_pseudo_style(
        document,
        node,
        &computed,
        stylesheet,
        rule_matches.after.get(&node),
    ) {
        computed.set_after(after);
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

fn compute_pseudo_style(
    document: &Document,
    node: NodeId,
    element: &ComputedStyle,
    stylesheet: &Stylesheet,
    indices: Option<&Vec<usize>>,
) -> Option<ComputedStyle> {
    let indices = indices?;
    let mut matching: Vec<&CssRule> = indices
        .iter()
        .map(|index| &stylesheet.rules[*index])
        .collect();
    matching.sort_by(|a, b| {
        a.specificity
            .cmp(&b.specificity)
            .then(a.source_order.cmp(&b.source_order))
    });
    let mut normal: BTreeMap<String, String> = BTreeMap::new();
    let mut important: BTreeMap<String, String> = BTreeMap::new();
    for rule in matching {
        for (index, (property, value)) in rule.declarations.iter().enumerate() {
            let is_important = rule
                .declaration_important
                .get(index)
                .copied()
                .unwrap_or(rule.important);
            if is_important {
                important.insert(property.clone(), value.clone());
            } else {
                normal.insert(property.clone(), value.clone());
            }
        }
    }
    if normal.is_empty() && important.is_empty() {
        return None;
    }
    let mut custom: BTreeMap<String, String> = BTreeMap::new();
    let mut pseudo = ComputedStyle::new();
    for (name, value) in element.properties() {
        if name.starts_with("--") {
            custom.insert(name.clone(), value.clone());
        }
        if name.starts_with("--") || INHERITED_PROPERTIES.contains(&name.as_str()) {
            pseudo.set(name.clone(), value.clone());
        }
    }
    pseudo.set("visibility", element.get("visibility").unwrap_or("visible"));
    pseudo.set("display", "inline");
    for (property, value) in &normal {
        if property.starts_with("--") {
            custom.insert(property.clone(), value.clone());
        } else {
            pseudo.set(property.clone(), resolve_css_vars(value, &custom, 0));
        }
    }
    for (property, value) in &important {
        if property.starts_with("--") {
            custom.insert(property.clone(), value.clone());
        } else {
            pseudo.set(property.clone(), resolve_css_vars(value, &custom, 0));
        }
    }
    let _ = document;
    let _ = node;
    Some(pseudo)
}

/// Resolve an element's generated `::before`/`::after` `content` value into
/// plain text (quoted strings plus `attr(...)` references). Purely decorative
/// private-use glyphs from icon fonts are dropped.
pub fn pseudo_content(document: &Document, node: NodeId, style: &ComputedStyle) -> Option<String> {
    let raw = style.get("content")?.trim();
    let lower = raw.to_ascii_lowercase();
    if raw.is_empty() || lower == "none" || lower == "normal" {
        return None;
    }
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch == '"' || ch == '\'' {
            let quote = ch;
            i += 1;
            while i < chars.len() {
                let inner = chars[i];
                i += 1;
                if inner == quote {
                    break;
                }
                if inner == '\\' {
                    if i >= chars.len() {
                        break;
                    }
                    let escaped = chars[i];
                    if escaped == '\n' {
                        i += 1;
                    } else if escaped.is_ascii_hexdigit() {
                        let mut value = escaped.to_digit(16).unwrap_or(0);
                        i += 1;
                        let mut digits = 1;
                        while i < chars.len() && digits < 6 && chars[i].is_ascii_hexdigit() {
                            value = value * 16 + chars[i].to_digit(16).unwrap_or(0);
                            i += 1;
                            digits += 1;
                        }
                        if i < chars.len() && chars[i].is_whitespace() {
                            i += 1;
                        }
                        out.push(char::from_u32(value).unwrap_or('\u{FFFD}'));
                    } else {
                        i += 1;
                        out.push(match escaped {
                            'n' => '\n',
                            'r' => '\r',
                            't' => '\t',
                            other => other,
                        });
                    }
                } else {
                    out.push(inner);
                }
            }
            continue;
        }
        let rest: String = chars[i..].iter().collect();
        let rest_lower = rest.to_ascii_lowercase();
        if rest_lower.starts_with("attr(") {
            i += 5;
            let mut name = String::new();
            while i < chars.len() {
                let inner = chars[i];
                i += 1;
                if inner == ')' {
                    break;
                }
                name.push(inner);
            }
            let attr_name = name.trim();
            if let Ok(Some(value)) = document.get_attribute(node, attr_name) {
                out.push_str(&value);
            }
            continue;
        }
        if rest_lower.starts_with("url(")
            || rest_lower.starts_with("counter(")
            || rest_lower.starts_with("counters(")
        {
            let mut depth = 0i32;
            while i < chars.len() {
                let inner = chars[i];
                i += 1;
                if inner == '(' {
                    depth += 1;
                } else if inner == ')' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            continue;
        }
        if rest_lower.starts_with("open-quote") {
            i += "open-quote".len();
            out.push('"');
            continue;
        }
        if rest_lower.starts_with("close-quote") {
            i += "close-quote".len();
            out.push('"');
            continue;
        }
        if rest_lower.starts_with("no-open-quote") {
            i += "no-open-quote".len();
            continue;
        }
        if rest_lower.starts_with("no-close-quote") {
            i += "no-close-quote".len();
            continue;
        }
        i += 1;
    }
    let filtered: String = out.chars().filter(|ch| !is_private_use_char(*ch)).collect();
    if filtered.is_empty() {
        None
    } else {
        Some(filtered)
    }
}

fn is_private_use_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD
    ) || ch == '\u{200B}'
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

    #[test]
    fn important_is_per_declaration_not_per_rule() {
        let document = parse_html("<div class=\"x\"></div>").expect("parse");
        let div = document
            .query_selector(document.root(), "div")
            .unwrap()
            .unwrap();
        let stylesheet = parse_stylesheet(
            "div { color: red !important; background-color: blue; } div { background-color: green; }",
        );
        let style = compute_style(&document, &stylesheet, div, (1024, 768));
        assert_eq!(style.get("color"), Some("red"));
        assert_eq!(style.get("background-color"), Some("green"));
    }

    #[test]
    fn supports_and_layer_blocks_apply_and_reject_false_guards() {
        let document = parse_html("<div class=\"x\"></div>").expect("parse");
        let div = document
            .query_selector(document.root(), "div")
            .unwrap()
            .unwrap();
        let stylesheet = parse_stylesheet(
            "@supports (display: grid) { .x { display: grid; } } \
             @supports not (display: grid) { .x { color: red; } } \
             @layer base { .x { background-color: purple; } }",
        );
        let style = compute_style(&document, &stylesheet, div, (1024, 768));
        assert_eq!(style.get("display"), Some("grid"));
        assert_eq!(style.get("color"), None);
        assert_eq!(style.get("background-color"), Some("purple"));
    }

    #[test]
    fn media_lists_nested_queries_and_modern_features() {
        let document = parse_html("<div class=\"x\"></div>").expect("parse");
        let div = document
            .query_selector(document.root(), "div")
            .unwrap()
            .unwrap();
        let stylesheet = parse_stylesheet(
            "@media (max-width: 500px), (orientation: landscape) { .x { color: red; } } \
             @media screen and (min-width: 600px) { @media (max-width: 800px) { .x { background-color: blue; } } } \
             @media print { .x { display: none; } } \
             @media (min-resolution: 1dppx) { .x { font-weight: bold; } }",
        );
        let wide = compute_style(&document, &stylesheet, div, (1000, 600));
        assert_eq!(wide.get("color"), Some("red")); // landscape alternative
        assert_eq!(wide.get("background-color"), None); // outside nested 600-800
        assert_eq!(wide.get("display"), Some("block"));
        assert_eq!(wide.get("font-weight"), Some("bold"));
        let mid = compute_style(&document, &stylesheet, div, (700, 900));
        assert_eq!(mid.get("background-color"), Some("blue"));
        assert_eq!(mid.get("color"), None);
    }

    #[test]
    fn pseudo_elements_resolve_content_and_attr() {
        let document = parse_html("<div data-label=\"A\"></div>").expect("parse");
        let div = document
            .query_selector(document.root(), "div")
            .unwrap()
            .unwrap();
        let stylesheet = parse_stylesheet(
            "div::before { content: \"Hi \" attr(data-label); color: red; } div::after { content: \"!\"; }",
        );
        let style = compute_style(&document, &stylesheet, div, (1024, 768));
        let before = style.before().expect("before style");
        assert_eq!(
            pseudo_content(&document, div, before).as_deref(),
            Some("Hi A")
        );
        assert_eq!(before.get("color"), Some("red"));
        let after = style.after().expect("after style");
        assert_eq!(pseudo_content(&document, div, after).as_deref(), Some("!"));
    }
}
