//! Device-agnostic e-ink text presentation helpers.
//!
//! Hardware transports (USB/ESP32/Kindle/Kobo/etc.) are intentionally outside
//! this module. It produces deterministic plain text at a caller-selected
//! column width so a device adapter or file export can ship it unchanged.

use crate::dom::ReaderArticle;

/// Word-wrap plain text to `width` columns, preserving paragraph breaks and
/// splitting overlong tokens at the column boundary.
pub fn wrap_plain_text(text: &str, width: usize) -> String {
    let width = width.max(1);
    let mut out = Vec::new();
    for raw_line in text.lines() {
        if raw_line.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        let mut line = String::new();
        for word in raw_line.split_whitespace() {
            let word_len = word.chars().count();
            if word_len > width {
                if !line.is_empty() {
                    out.push(std::mem::take(&mut line));
                }
                let mut chunk = String::new();
                for ch in word.chars() {
                    chunk.push(ch);
                    if chunk.chars().count() >= width {
                        out.push(std::mem::take(&mut chunk));
                    }
                }
                if !chunk.is_empty() {
                    line = chunk;
                }
                continue;
            }
            let extra = if line.is_empty() { 0 } else { 1 };
            if line.chars().count() + extra + word_len > width {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        if !line.is_empty() {
            out.push(line);
        }
    }
    out.join("\n")
}

/// Render a Reader article for an e-ink profile: title, optional byline, rule,
/// and wrapped body at `width` columns.
pub fn render_eink_article(article: &ReaderArticle, width: usize) -> String {
    let width = width.max(1);
    let mut sections = Vec::new();
    if !article.title.trim().is_empty() {
        sections.push(wrap_plain_text(article.title.trim(), width));
    }
    if let Some(byline) = article.byline.as_ref().filter(|by| !by.trim().is_empty()) {
        sections.push(wrap_plain_text(&format!("by {}", byline.trim()), width));
    }
    sections.push("─".repeat(width.min(72)));
    if !article.text.trim().is_empty() {
        sections.push(wrap_plain_text(article.text.trim(), width));
    }
    sections.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_words_and_splits_overlong_tokens() {
        let wrapped = wrap_plain_text("alpha beta gamma supercalifragilistic", 10);
        let lines: Vec<&str> = wrapped.lines().collect();
        assert!(lines.iter().all(|line| line.chars().count() <= 10));
        assert_eq!(
            lines,
            vec!["alpha beta", "gamma", "supercalif", "ragilistic"]
        );
    }

    #[test]
    fn renders_article_with_title_byline_and_rule() {
        let article = ReaderArticle {
            title: "A Title That Wraps".to_string(),
            byline: Some("Ada".to_string()),
            text: "Paragraph one.\n\nParagraph two.".to_string(),
        };
        let out = render_eink_article(&article, 10);
        assert!(out.contains("A Title"), "{out}");
        assert!(out.contains("by Ada"), "{out}");
        assert!(out.contains("──────────"), "{out}");
        assert!(out.contains("Paragraph"), "{out}");
    }
}
