//! Reader-mode projection over the shared Rust DOM/CSS tree.
//!
//! Reader extraction chooses the densest article-like container while skipping
//! navigation, headers, footers, asides, forms and scripts, then emits clean
//! semantic text using the same DOM and computed-style engine as Text and
//! Visual modes. It is deliberately deterministic and lightweight rather than
//! a full Readability clone.

use serde::{Deserialize, Serialize};

use super::css::{compute_style, Stylesheet};
use super::document::Document;
use super::node::{NodeId, NodeKind};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaderArticle {
    pub title: String,
    #[serde(default)]
    pub byline: Option<String>,
    pub text: String,
}

pub fn extract_reader(document: &Document, stylesheet: &Stylesheet) -> ReaderArticle {
    let body = document
        .query_selector(document.root(), "body")
        .ok()
        .flatten()
        .unwrap_or_else(|| document.root());
    let mut best: Option<(i64, NodeId)> = None;
    let mut stack = vec![body];
    let mut visited = 0usize;
    while let Some(id) = stack.pop() {
        visited += 1;
        if visited > 50_000 {
            break;
        }
        let Ok(node) = document.node(id) else {
            continue;
        };
        let NodeKind::Element(element) = node.kind() else {
            continue;
        };
        let tag = element.tag_name.as_str();
        if matches!(
            tag,
            "script" | "style" | "noscript" | "template" | "svg" | "canvas"
        ) || is_reader_skip_tag(tag)
        {
            continue;
        }
        for child in node.children() {
            stack.push(*child);
        }
        if !matches!(
            tag,
            "article" | "main" | "section" | "div" | "body" | "td" | "li"
        ) {
            continue;
        }
        if has_negative_hint(document, id) {
            continue;
        }
        let stats = collect_stats(document, stylesheet, id, false);
        if stats.text_chars == 0 {
            continue;
        }
        let link_ratio = stats.link_chars as f64 / stats.text_chars.max(1) as f64;
        let mut score = stats.text_chars as f64;
        score += stats.paragraphs as f64 * 80.0;
        score += stats.commas as f64 * 12.0;
        match tag {
            "article" => score += 250.0,
            "main" => score += 180.0,
            "section" => score += 60.0,
            "body" => score -= 60.0,
            _ => {}
        }
        let hint = hint_text(document, id);
        for positive in [
            "article", "content", "entry", "post", "story", "prose", "main",
        ] {
            if hint.contains(positive) {
                score += 120.0;
                break;
            }
        }
        if has_negative_hint(document, id) {
            score -= 280.0;
        }
        if link_ratio > 0.33 {
            score *= (1.0 - link_ratio * 1.8).max(0.05);
        }
        if stats.heading_chars > 0 {
            score += 25.0;
        }
        let score = score.round() as i64;
        if best.is_none_or(|(best_score, _)| score > best_score) {
            best = Some((score, id));
        }
    }
    let chosen = best.map(|(_, id)| id).unwrap_or(body);
    let mut title = String::new();
    let mut lines = Vec::new();
    render_reader_node(
        document, stylesheet, chosen, true, 0, &mut title, &mut lines,
    );
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    if title.is_empty() {
        title = document_title(document);
    }
    let byline = find_byline(document, stylesheet, body);
    ReaderArticle {
        title: collapse_ws(&title),
        byline,
        text: lines.join("\n").trim().to_string(),
    }
}

fn hint_text(document: &Document, id: NodeId) -> String {
    let class = document
        .get_attribute(id, "class")
        .ok()
        .flatten()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let element_id = document
        .get_attribute(id, "id")
        .ok()
        .flatten()
        .unwrap_or_default()
        .to_ascii_lowercase();
    format!("{class} {element_id}")
}

fn has_negative_hint(document: &Document, id: NodeId) -> bool {
    let class = document
        .get_attribute(id, "class")
        .ok()
        .flatten()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let element_id = document
        .get_attribute(id, "id")
        .ok()
        .flatten()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let hint = format!("{class} {element_id}");
    let negative = [
        "comment",
        "sidebar",
        "related",
        "share",
        "promo",
        "banner",
        "footer",
        "menu",
        "breadcrumb",
        "advert",
    ]
    .iter()
    .any(|needle| hint.contains(needle));
    negative
        || class
            .split_whitespace()
            .any(|name| name == "ad" || name.starts_with("ad-"))
        || element_id == "ad"
        || element_id.starts_with("ad-")
}

fn is_reader_skip_tag(tag: &str) -> bool {
    matches!(
        tag,
        "nav"
            | "header"
            | "footer"
            | "aside"
            | "form"
            | "button"
            | "select"
            | "textarea"
            | "input"
            | "label"
            | "menu"
            | "dialog"
            | "iframe"
    )
}

#[derive(Default)]
struct Stats {
    text_chars: usize,
    link_chars: usize,
    heading_chars: usize,
    paragraphs: usize,
    commas: usize,
}

fn collect_stats(document: &Document, stylesheet: &Stylesheet, id: NodeId, in_link: bool) -> Stats {
    let mut stats = Stats::default();
    let Ok(node) = document.node(id) else {
        return stats;
    };
    match node.kind() {
        NodeKind::Text(text) => {
            let text: &str = text;
            let trimmed = collapse_ws(text);
            let chars = trimmed.chars().count();
            stats.text_chars = chars;
            if in_link {
                stats.link_chars = chars;
            }
            stats.commas = trimmed.matches(',').count();
            return stats;
        }
        NodeKind::Element(element) => {
            let tag = element.tag_name.as_str();
            if is_reader_skip_tag(tag)
                || matches!(
                    tag,
                    "script" | "style" | "noscript" | "template" | "svg" | "canvas"
                )
            {
                return stats;
            }
            let style = compute_style(document, stylesheet, id, (1200, 800));
            if style.get("display") == Some("none") || style.get("visibility") == Some("hidden") {
                return stats;
            }
            if has_negative_hint(document, id) {
                return stats;
            }
            if tag == "br" {
                return stats;
            }
            let link = in_link || tag == "a";
            let mut heading_chars = 0usize;
            let mut paragraph_count = 0usize;
            for child in node.children() {
                let child_stats = collect_stats(document, stylesheet, *child, link);
                stats.text_chars += child_stats.text_chars;
                stats.link_chars += child_stats.link_chars;
                stats.paragraphs += child_stats.paragraphs;
                stats.commas += child_stats.commas;
                heading_chars += child_stats.heading_chars;
                // Nested block boundaries count as a paragraph.
                if let Ok(child_node) = document.node(*child) {
                    if let NodeKind::Element(child_element) = child_node.kind() {
                        if matches!(
                            child_element.tag_name.as_str(),
                            "p" | "pre" | "blockquote" | "li" | "td"
                        ) {
                            paragraph_count += 1;
                        }
                    }
                }
            }
            if matches!(tag, "h1" | "h2" | "h3") {
                heading_chars = stats.text_chars;
            }
            stats.heading_chars += heading_chars;
            stats.paragraphs += paragraph_count;
        }
        _ => {}
    }
    stats
}

fn render_reader_node(
    document: &Document,
    stylesheet: &Stylesheet,
    id: NodeId,
    is_root: bool,
    list_depth: usize,
    title: &mut String,
    lines: &mut Vec<String>,
) {
    let Ok(node) = document.node(id) else {
        return;
    };
    let NodeKind::Element(element) = node.kind() else {
        return;
    };
    let tag = element.tag_name.as_str();
    if is_reader_skip_tag(tag)
        || matches!(
            tag,
            "script" | "style" | "noscript" | "template" | "svg" | "canvas" | "head"
        )
    {
        return;
    }
    let style = compute_style(document, stylesheet, id, (1200, 800));
    if style.get("display") == Some("none") || style.get("visibility") == Some("hidden") {
        return;
    }
    if !is_root && has_negative_hint(document, id) {
        return;
    }
    match tag {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = tag[1..].parse::<usize>().unwrap_or(1);
            let text = render_inline(document, stylesheet, id);
            if !text.is_empty() {
                if title.is_empty() {
                    *title = text.clone();
                }
                if is_root || level == 1 {
                    // Keep an article title out of the body lines only when it
                    // was chosen as the standalone title.
                    if !(is_root && level == 1 && lines.is_empty()) {
                        push_block(lines, &format!("{} {}", "#".repeat(level), text));
                    }
                } else {
                    push_block(lines, &format!("{} {}", "#".repeat(level), text));
                }
            }
        }
        "p" => {
            let text = render_inline(document, stylesheet, id);
            if !text.is_empty() {
                push_block(lines, &text);
            }
        }
        "pre" => {
            let text = document.text_content(id).unwrap_or_default();
            let trimmed = text.trim_matches('\n');
            if !trimmed.trim().is_empty() {
                push_block(lines, trimmed);
            }
        }
        "blockquote" => {
            let text = render_inline(document, stylesheet, id);
            if !text.is_empty() {
                push_block(lines, &format!("> {}", text));
            } else {
                let start_len = lines.len();
                for child in node.children() {
                    render_reader_node(
                        document, stylesheet, *child, false, list_depth, title, lines,
                    );
                }
                let new_lines: Vec<String> = lines[start_len..]
                    .iter()
                    .map(|line| {
                        if line.is_empty() {
                            String::new()
                        } else {
                            format!("> {line}")
                        }
                    })
                    .collect();
                lines.truncate(start_len);
                lines.extend(new_lines);
            }
        }
        "ul" | "ol" => {
            let ordered = tag == "ol";
            let mut index = 0usize;
            for child in node.children() {
                let Ok(child_node) = document.node(*child) else {
                    continue;
                };
                let NodeKind::Element(child_element) = child_node.kind() else {
                    continue;
                };
                if child_element.tag_name == "li" {
                    index += 1;
                    render_list_item(
                        document,
                        stylesheet,
                        *child,
                        ordered,
                        index,
                        list_depth + 1,
                        title,
                        lines,
                    );
                } else {
                    render_reader_node(
                        document, stylesheet, *child, false, list_depth, title, lines,
                    );
                }
            }
        }
        "table" => {
            for child in node.children() {
                if let Ok(child_node) = document.node(*child) {
                    if let NodeKind::Element(child_element) = child_node.kind() {
                        if child_element.tag_name == "tr" {
                            let mut cells = Vec::new();
                            for cell in child_node.children() {
                                if let Ok(cell_node) = document.node(*cell) {
                                    if let NodeKind::Element(cell_element) = cell_node.kind() {
                                        if matches!(cell_element.tag_name.as_str(), "td" | "th") {
                                            let text = render_inline(document, stylesheet, *cell);
                                            if !text.is_empty() {
                                                cells.push(text);
                                            }
                                        }
                                    }
                                }
                            }
                            if !cells.is_empty() {
                                push_block(lines, &cells.join(" | "));
                            }
                        }
                    }
                }
            }
        }
        "img" => {
            let alt = document
                .get_attribute(id, "alt")
                .ok()
                .flatten()
                .unwrap_or_default();
            let alt = alt.trim();
            if !alt.is_empty() {
                push_block(lines, &format!("[image: {alt}]"));
            }
        }
        "hr" => push_block(lines, "---"),
        "br" => {}
        _ => {
            if is_root {
                // For a root container, inline text may sit outside explicit
                // paragraphs; emit it as its own block before block children.
                let mut buffer = String::new();
                for child in node.children() {
                    let child_tag = document
                        .node(*child)
                        .ok()
                        .and_then(|child_node| match child_node.kind() {
                            NodeKind::Element(element) => Some(element.tag_name.as_str()),
                            NodeKind::Text(_) => Some("#text"),
                            _ => None,
                        })
                        .unwrap_or("");
                    if is_inline_tag(child_tag) {
                        if child_tag == "#text" {
                            if let Ok(text_node) = document.node(*child) {
                                if let NodeKind::Text(text) = text_node.kind() {
                                    append_inline_text(&mut buffer, text);
                                }
                            }
                        } else {
                            let text = render_inline(document, stylesheet, *child);
                            append_inline_piece(&mut buffer, &text);
                        }
                    } else {
                        flush_reader_inline(&mut buffer, lines);
                        render_reader_node(
                            document, stylesheet, *child, false, list_depth, title, lines,
                        );
                    }
                }
                flush_reader_inline(&mut buffer, lines);
            } else {
                for child in node.children() {
                    render_reader_node(
                        document, stylesheet, *child, false, list_depth, title, lines,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_list_item(
    document: &Document,
    stylesheet: &Stylesheet,
    id: NodeId,
    ordered: bool,
    index: usize,
    depth: usize,
    title: &mut String,
    lines: &mut Vec<String>,
) {
    let Ok(node) = document.node(id) else {
        return;
    };
    let style = compute_style(document, stylesheet, id, (1200, 800));
    if style.get("display") == Some("none") || style.get("visibility") == Some("hidden") {
        return;
    }
    let indent = "  ".repeat(depth.saturating_sub(1));
    let marker = if ordered {
        format!("{index}. ")
    } else {
        "- ".to_string()
    };
    let text = render_inline(document, stylesheet, id);
    if !text.is_empty() {
        push_block(lines, &format!("{indent}{marker}{text}"));
    }
    for child in node.children() {
        let Ok(child_node) = document.node(*child) else {
            continue;
        };
        if let NodeKind::Element(child_element) = child_node.kind() {
            if matches!(child_element.tag_name.as_str(), "ul" | "ol") {
                render_reader_node(document, stylesheet, *child, false, depth, title, lines);
            }
        }
    }
}

fn render_inline(document: &Document, stylesheet: &Stylesheet, id: NodeId) -> String {
    let mut out = String::new();
    collect_reader_inline(document, stylesheet, id, &mut out);
    collapse_ws(&out)
}

fn collect_reader_inline(
    document: &Document,
    stylesheet: &Stylesheet,
    id: NodeId,
    out: &mut String,
) {
    let Ok(node) = document.node(id) else {
        return;
    };
    match node.kind() {
        NodeKind::Text(text) => append_inline_text(out, text),
        NodeKind::Element(element) => {
            let tag = element.tag_name.as_str();
            if is_reader_skip_tag(tag)
                || matches!(
                    tag,
                    "script" | "style" | "noscript" | "template" | "svg" | "canvas"
                )
            {
                return;
            }
            let style = compute_style(document, stylesheet, id, (1200, 800));
            if style.get("display") == Some("none") || style.get("visibility") == Some("hidden") {
                return;
            }
            if tag == "img" {
                let alt = document
                    .get_attribute(id, "alt")
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                let alt = alt.trim();
                if !alt.is_empty() {
                    append_inline_piece(out, &format!("[image: {alt}]"));
                }
                return;
            }
            if tag == "br" {
                out.push('\n');
                return;
            }
            for child in node.children() {
                collect_reader_inline(document, stylesheet, *child, out);
            }
        }
        _ => {}
    }
}

fn is_inline_tag(tag: &str) -> bool {
    matches!(
        tag,
        "#text"
            | "a"
            | "span"
            | "strong"
            | "b"
            | "em"
            | "i"
            | "code"
            | "small"
            | "mark"
            | "abbr"
            | "time"
            | "sup"
            | "sub"
            | "br"
            | "img"
            | "u"
            | "s"
    )
}

fn append_inline_text(out: &mut String, text: &str) {
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') && !out.ends_with('\n') {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
}

fn append_inline_piece(out: &mut String, piece: &str) {
    if piece.is_empty() {
        return;
    }
    if !out.is_empty() && !out.ends_with(' ') && !out.ends_with('\n') {
        out.push(' ');
    }
    out.push_str(piece);
}

fn flush_reader_inline(buffer: &mut String, lines: &mut Vec<String>) {
    let text = collapse_ws(buffer);
    buffer.clear();
    if !text.is_empty() {
        push_block(lines, &text);
    }
}

fn collapse_ws(text: &str) -> String {
    let mut out = String::new();
    append_inline_text(&mut out, text);
    out.trim().to_string()
}

fn push_block(lines: &mut Vec<String>, text: &str) {
    let trimmed = text.trim_matches('\n');
    if trimmed.trim().is_empty() {
        return;
    }
    if !lines.is_empty() && lines.last().is_some_and(|line| !line.is_empty()) {
        lines.push(String::new());
    }
    for line in trimmed.split('\n') {
        lines.push(line.trim_end().to_string());
    }
}

fn document_title(document: &Document) -> String {
    let mut stack = vec![document.root()];
    while let Some(id) = stack.pop() {
        let Ok(node) = document.node(id) else {
            continue;
        };
        if let NodeKind::Element(element) = node.kind() {
            if element.tag_name == "title" {
                let title = document.text_content(id).unwrap_or_default();
                if !title.trim().is_empty() {
                    return title.trim().to_string();
                }
            }
        }
        for child in node.children() {
            stack.push(*child);
        }
    }
    String::new()
}

fn find_byline(document: &Document, stylesheet: &Stylesheet, root: NodeId) -> Option<String> {
    let mut stack = vec![root];
    let mut count = 0usize;
    while let Some(id) = stack.pop() {
        count += 1;
        if count > 20_000 {
            break;
        }
        let Ok(node) = document.node(id) else {
            continue;
        };
        if let NodeKind::Element(element) = node.kind() {
            let tag = element.tag_name.as_str();
            if is_reader_skip_tag(tag) {
                continue;
            }
            if matches!(tag, "p" | "div" | "span" | "address") {
                let class = document
                    .get_attribute(id, "class")
                    .ok()
                    .flatten()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let rel = document
                    .get_attribute(id, "rel")
                    .ok()
                    .flatten()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if class.contains("byline")
                    || class.contains("author")
                    || rel == "author"
                    || document.has_attribute(id, "itemprop").unwrap_or(false)
                        && document
                            .get_attribute(id, "itemprop")
                            .ok()
                            .flatten()
                            .is_some_and(|value| value == "author")
                {
                    let style = compute_style(document, stylesheet, id, (1200, 800));
                    if style.get("display") != Some("none")
                        && style.get("visibility") != Some("hidden")
                    {
                        let text = collapse_ws(&document.text_content(id).unwrap_or_default());
                        if !text.is_empty() && text.len() <= 200 {
                            return Some(text);
                        }
                    }
                }
            }
        }
        for child in node.children() {
            stack.push(*child);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::css::parse_stylesheet;
    use crate::dom::parse::parse_html;

    #[test]
    fn reader_extracts_article_and_skips_chrome() {
        let html = r#"<html><head><title>Fallback</title><style>.ad{display:none}</style></head><body>
        <nav>Home Products Pricing</nav>
        <header>Site header link</header>
        <main>
          <article>
            <h1>How NOC Works</h1>
            <p class="byline">By Ada</p>
            <p>First paragraph with enough words to be selected as the article body, including a comma, and detail.</p>
            <p>Second paragraph explains the shared DOM, CSS and layout engine in plain language.</p>
            <ul><li>One point</li><li>Two point</li></ul>
            <div class="ad">Buy now advertisement</div>
            <script>var hidden = "script text";</script>
          </article>
        </main>
        <aside>Related links</aside>
        <footer>Copyright footer</footer>
        </body></html>"#;
        let document = parse_html(html).expect("parse");
        let stylesheet = parse_stylesheet(".ad { display: none; }");
        let article = extract_reader(&document, &stylesheet);
        assert_eq!(article.title, "How NOC Works");
        assert!(article.text.contains("First paragraph"), "{}", article.text);
        assert!(
            article.text.contains("Second paragraph"),
            "{}",
            article.text
        );
        assert!(article.text.contains("- One point"), "{}", article.text);
        assert!(!article.text.contains("Home Products"), "{}", article.text);
        assert!(!article.text.contains("Site header"), "{}", article.text);
        assert!(!article.text.contains("Related links"), "{}", article.text);
        assert!(!article.text.contains("Copyright"), "{}", article.text);
        assert!(!article.text.contains("Buy now"), "{}", article.text);
        assert!(!article.text.contains("script text"), "{}", article.text);
    }

    #[test]
    fn reader_prefers_article_hints_over_longer_sidebar_comments() {
        let html = r#"<html><body>
        <section class="sidebar comments">
          <p>Comment one with lots of words, commas, and details that should not become the article.</p>
          <p>Comment two with even more words, commas, and details that should not become the article.</p>
          <p>Comment three with even more words, commas, and details that should not become the article.</p>
        </section>
        <article id="story" class="post-content">
          <h1>Story Title</h1>
          <p>Real article paragraph with enough content, commas, and detail to be selected.</p>
        </article>
        </body></html>"#;
        let document = parse_html(html).expect("parse");
        let stylesheet = Stylesheet::new();
        let article = extract_reader(&document, &stylesheet);
        assert_eq!(article.title, "Story Title");
        assert!(
            article.text.contains("Real article paragraph"),
            "{}",
            article.text
        );
        assert!(!article.text.contains("Comment one"), "{}", article.text);
    }

    #[test]
    fn reader_falls_back_to_title_and_body_for_plain_pages() {
        let html = "<html><head><title>Plain Page</title></head><body><h2>Section</h2><p>Body text here.</p></body></html>";
        let document = parse_html(html).expect("parse");
        let stylesheet = Stylesheet::new();
        let article = extract_reader(&document, &stylesheet);
        assert_eq!(article.title, "Section");
        assert!(article.text.contains("## Section"), "{}", article.text);
        assert!(article.text.contains("Body text here."), "{}", article.text);
    }
}
