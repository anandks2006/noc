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

/// Minimal 3x5 uppercase/digit glyph table for device-agnostic PBM export.
fn glyph_3x5(ch: char) -> [u8; 5] {
    match ch.to_ascii_uppercase() {
        'A' => [0b010, 0b101, 0b111, 0b101, 0b101],
        'B' => [0b110, 0b101, 0b110, 0b101, 0b110],
        'C' => [0b011, 0b100, 0b100, 0b100, 0b011],
        'D' => [0b110, 0b101, 0b101, 0b101, 0b110],
        'E' => [0b111, 0b100, 0b110, 0b100, 0b111],
        'F' => [0b111, 0b100, 0b110, 0b100, 0b100],
        'G' => [0b011, 0b100, 0b101, 0b101, 0b011],
        'H' => [0b101, 0b101, 0b111, 0b101, 0b101],
        'I' => [0b111, 0b010, 0b010, 0b010, 0b111],
        'J' => [0b001, 0b001, 0b001, 0b101, 0b010],
        'K' => [0b101, 0b101, 0b110, 0b101, 0b101],
        'L' => [0b100, 0b100, 0b100, 0b100, 0b111],
        'M' => [0b101, 0b111, 0b111, 0b101, 0b101],
        'N' => [0b101, 0b111, 0b111, 0b101, 0b101],
        'O' => [0b010, 0b101, 0b101, 0b101, 0b010],
        'P' => [0b110, 0b101, 0b110, 0b100, 0b100],
        'Q' => [0b010, 0b101, 0b101, 0b111, 0b011],
        'R' => [0b110, 0b101, 0b110, 0b101, 0b101],
        'S' => [0b011, 0b100, 0b010, 0b001, 0b110],
        'T' => [0b111, 0b010, 0b010, 0b010, 0b010],
        'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
        'V' => [0b101, 0b101, 0b101, 0b101, 0b010],
        'W' => [0b101, 0b101, 0b111, 0b111, 0b101],
        'X' => [0b101, 0b101, 0b010, 0b101, 0b101],
        'Y' => [0b101, 0b101, 0b010, 0b010, 0b010],
        'Z' => [0b111, 0b001, 0b010, 0b100, 0b111],
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b110, 0b001, 0b010, 0b100, 0b111],
        '3' => [0b110, 0b001, 0b010, 0b001, 0b110],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b110, 0b001, 0b110],
        '6' => [0b011, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b110],
        '.' => [0b000, 0b000, 0b000, 0b000, 0b010],
        ',' => [0b000, 0b000, 0b000, 0b010, 0b100],
        '!' => [0b010, 0b010, 0b010, 0b000, 0b010],
        '?' => [0b110, 0b001, 0b010, 0b000, 0b010],
        ':' => [0b000, 0b010, 0b000, 0b010, 0b000],
        '-' => [0b000, 0b000, 0b111, 0b000, 0b000],
        '_' => [0b000, 0b000, 0b000, 0b000, 0b111],
        '/' => [0b001, 0b001, 0b010, 0b100, 0b100],
        '(' => [0b001, 0b010, 0b010, 0b010, 0b001],
        ')' => [0b100, 0b010, 0b010, 0b010, 0b100],
        '[' => [0b011, 0b010, 0b010, 0b010, 0b011],
        ']' => [0b110, 0b010, 0b010, 0b010, 0b110],
        '#' => [0b101, 0b111, 0b101, 0b111, 0b101],
        '*' => [0b000, 0b101, 0b010, 0b101, 0b000],
        '+' => [0b000, 0b010, 0b111, 0b010, 0b000],
        '=' => [0b000, 0b111, 0b000, 0b111, 0b000],
        '>' => [0b100, 0b010, 0b001, 0b010, 0b100],
        '<' => [0b001, 0b010, 0b100, 0b010, 0b001],
        '\'' => [0b010, 0b010, 0b000, 0b000, 0b000],
        '"' => [0b101, 0b101, 0b000, 0b000, 0b000],
        _ => [0b000, 0b000, 0b000, 0b000, 0b000],
    }
}

/// Render wrapped plain text to a monochrome 1-bit bitmap and encode as Netpbm
/// PBM (P4). Many e-ink toolchains/device scripts accept PBM as an interchange
/// format; hardware-specific USB/network transport remains an adapter detail.
pub fn render_text_pbm(text: &str, columns: usize, scale: usize) -> Vec<u8> {
    let columns = columns.max(1);
    let scale = scale.max(1);
    let wrapped = wrap_plain_text(text, columns);
    let lines: Vec<&str> = wrapped.split('\n').collect();
    let max_cols = lines
        .iter()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    let glyph_w = 3 * scale;
    let advance = 4 * scale;
    let line_h = 7 * scale;
    let width = ((max_cols.saturating_sub(1)) * advance + glyph_w).max(1);
    let height = (lines.len() * line_h).max(1);
    let row_bytes = width.div_ceil(8);
    let mut bitmap = vec![0u8; row_bytes * height];
    for (line_idx, line) in lines.iter().enumerate() {
        for (col_idx, ch) in line.chars().enumerate() {
            let glyph = glyph_3x5(ch);
            let origin_x = col_idx * advance;
            let origin_y = line_idx * line_h;
            for (gy, bits) in glyph.iter().enumerate() {
                for gx in 0..3usize {
                    if bits & (1 << (2 - gx)) == 0 {
                        continue;
                    }
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = origin_x + gx * scale + sx;
                            let py = origin_y + gy * scale + sy;
                            if px >= width || py >= height {
                                continue;
                            }
                            bitmap[py * row_bytes + px / 8] |= 0x80 >> (px % 8);
                        }
                    }
                }
            }
        }
    }
    let mut out = format!("P4\n{width} {height}\n").into_bytes();
    out.extend_from_slice(&bitmap);
    out
}

/// Render an article to e-ink PBM at a given text width and pixel scale.
pub fn render_eink_article_pbm(article: &ReaderArticle, columns: usize, scale: usize) -> Vec<u8> {
    render_text_pbm(&render_eink_article(article, columns), columns, scale)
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
    fn renders_pbm_header_and_ink_pixels() {
        let pbm = render_text_pbm("HI", 4, 1);
        let header_end = pbm.iter().position(|byte| *byte == b'\n').unwrap();
        let rest = &pbm[header_end + 1..];
        let second_end = rest.iter().position(|byte| *byte == b'\n').unwrap();
        let dims = std::str::from_utf8(&rest[..second_end]).unwrap();
        let mut parts = dims.split_whitespace();
        let width: usize = parts.next().unwrap().parse().unwrap();
        let height: usize = parts.next().unwrap().parse().unwrap();
        let data = &rest[second_end + 1..];
        assert_eq!(data.len(), (width.div_ceil(8)) * height);
        assert!(data.iter().any(|byte| *byte != 0), "expected ink pixels");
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
