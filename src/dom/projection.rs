//! Visual projection of the shared Rust layout tree.
//!
//! Visual mode is a terminal-cell projection of the same `LayoutTree` used by
//! Text and Reader modes. It is intentionally a lightweight, dependency-free
//! renderer: block backgrounds, borders, text placement and control boxes are
//! painted into a cell grid that the TUI can blit directly. It is not a pixel
//! renderer or a Servo-based compositor.

use serde::{Deserialize, Serialize};
use unicode_width::UnicodeWidthChar;

use super::css::Stylesheet;
use super::document::Document;
use super::layout::{layout_document, LayoutNode};

/// Maximum rows materialised for a single visual projection. Large documents
/// remain scrollable up to this bound; the TUI status line reports the actual
/// content height.
pub const VISUAL_MAX_ROWS: usize = 3000;
pub const VISUAL_MAX_WIDTH: usize = 240;

fn default_cell_width() -> u8 {
    1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualCell {
    pub ch: char,
    pub fg: u16,
    pub bg: u16,
    /// bit 0 bold, bit 1 underline, bit 2 italic, bit 3 dim
    pub modifiers: u8,
    /// Terminal cell width: 1 for normal glyphs, 2 for wide CJK/emoji cells.
    #[serde(default = "default_cell_width")]
    pub width: u8,
}

impl Default for VisualCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: 0,
            bg: 0,
            modifiers: 0,
            width: 1,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualProjection {
    pub width: u32,
    pub rows: u32,
    /// Total layout content height before the safety cap.
    pub content_rows: u32,
    pub fg_palette: Vec<String>,
    pub bg_palette: Vec<String>,
    pub cells: Vec<VisualCell>,
}

impl VisualProjection {
    pub fn row(&self, row: usize) -> &[VisualCell] {
        let width = self.width as usize;
        let start = row.saturating_mul(width);
        let end = (start + width).min(self.cells.len());
        if start >= self.cells.len() {
            &[]
        } else {
            &self.cells[start..end]
        }
    }

    pub fn row_text(&self, row: usize) -> String {
        let cells = self.row(row);
        let mut out = String::new();
        let mut i = 0;
        while i < cells.len() {
            let cell = cells[i];
            if cell.width == 0 {
                i += 1;
                continue;
            }
            out.push(cell.ch);
            i += cell.width.max(1) as usize;
        }
        out
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        for row in 0..self.rows as usize {
            if row > 0 {
                out.push('\n');
            }
            out.push_str(self.row_text(row).trim_end());
        }
        out
    }
}

pub fn project_visual(
    document: &Document,
    stylesheet: &Stylesheet,
    viewport: (u32, u32),
) -> VisualProjection {
    let width = (viewport.0 as usize).clamp(1, VISUAL_MAX_WIDTH);
    let tree = layout_document(document, stylesheet, (width as u32, viewport.1));
    let content_rows = (tree.root.height.max(1) as usize).min(VISUAL_MAX_ROWS);
    let mut painter = Painter {
        document,
        width,
        rows: content_rows,
        cells: vec![VisualCell::default(); width * content_rows],
        fg_palette: vec![String::new()],
        bg_palette: vec![String::new()],
        fg_map: std::collections::HashMap::new(),
        bg_map: std::collections::HashMap::new(),
    };
    painter.paint_node(&tree.root, 0, 0, StyleContext::default());
    VisualProjection {
        width: width as u32,
        rows: content_rows as u32,
        content_rows: tree.root.height.max(1).max(1) as u32,
        fg_palette: painter.fg_palette,
        bg_palette: painter.bg_palette,
        cells: painter.cells,
    }
}

#[derive(Clone, Copy)]
struct Paint {
    fg: u16,
    bg: u16,
    modifiers: u8,
}

#[derive(Clone, Default)]
struct StyleContext {
    color: String,
    bold: bool,
    underline: bool,
    italic: bool,
    dim: bool,
}

struct Painter<'a> {
    document: &'a Document,
    width: usize,
    rows: usize,
    cells: Vec<VisualCell>,
    fg_palette: Vec<String>,
    bg_palette: Vec<String>,
    fg_map: std::collections::HashMap<String, u16>,
    bg_map: std::collections::HashMap<String, u16>,
}

impl Painter<'_> {
    fn fg_index(&mut self, color: &str) -> u16 {
        if color.is_empty() || color.eq_ignore_ascii_case("inherit") {
            return 0;
        }
        let key = color.trim().to_ascii_lowercase();
        if let Some(index) = self.fg_map.get(&key) {
            return *index;
        }
        let index = self.fg_palette.len() as u16;
        self.fg_palette.push(key.clone());
        self.fg_map.insert(key, index);
        index
    }

    fn bg_index(&mut self, color: &str) -> u16 {
        if color.is_empty()
            || color.eq_ignore_ascii_case("transparent")
            || color.eq_ignore_ascii_case("initial")
            || color.eq_ignore_ascii_case("inherit")
            || color.eq_ignore_ascii_case("none")
        {
            return 0;
        }
        let key = color.trim().to_ascii_lowercase();
        if let Some(index) = self.bg_map.get(&key) {
            return *index;
        }
        let index = self.bg_palette.len() as u16;
        self.bg_palette.push(key.clone());
        self.bg_map.insert(key, index);
        index
    }

    fn set_cell(&mut self, x: i32, y: i32, cell: VisualCell) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.rows {
            return;
        }
        let index = y as usize * self.width + x as usize;
        self.cells[index] = cell;
    }

    fn fill_rect(&mut self, x: i32, y: i32, width: i32, height: i32, bg: u16) {
        if bg == 0 {
            return;
        }
        for yy in y.max(0)..=(y + height - 1).min(self.rows as i32 - 1) {
            for xx in x.max(0)..=(x + width - 1).min(self.width as i32 - 1) {
                if yy < 0 || xx < 0 {
                    continue;
                }
                let index = yy as usize * self.width + xx as usize;
                if index < self.cells.len() {
                    self.cells[index].bg = bg;
                }
            }
        }
    }

    fn draw_border(&mut self, x: i32, y: i32, width: i32, height: i32, fg: u16, bg: u16) {
        if width < 2 || height < 2 {
            return;
        }
        let right = x + width - 1;
        let bottom = y + height - 1;
        let style = VisualCell {
            ch: '-',
            fg,
            bg,
            modifiers: 0,
            width: 1,
        };
        for xx in x + 1..right {
            self.set_cell(xx, y, style);
            self.set_cell(xx, bottom, style);
        }
        for yy in y + 1..bottom {
            let mut cell = style;
            cell.ch = '|';
            self.set_cell(x, yy, cell);
            self.set_cell(right, yy, cell);
        }
        let mut corner = style;
        corner.ch = '+';
        for (cx, cy) in [(x, y), (right, y), (x, bottom), (right, bottom)] {
            self.set_cell(cx, cy, corner);
        }
    }

    fn draw_text(&mut self, x: i32, y: i32, text: &str, max_width: i32, paint: Paint, align: &str) {
        if max_width <= 0 || y < 0 || y as usize >= self.rows {
            return;
        }
        let lines: Vec<&str> = text.split('\n').collect();
        for (line_index, line) in lines.iter().enumerate() {
            let yy = y + line_index as i32;
            if yy < 0 || yy as usize >= self.rows {
                continue;
            }
            let trimmed = line.trim_end();
            let len = trimmed.chars().count() as i32;
            let offset = if align == "center" {
                ((max_width - len).max(0)) / 2
            } else if align == "right" || align == "end" {
                (max_width - len).max(0)
            } else {
                0
            };
            let mut xpos = x + offset;
            let limit = x + max_width;
            for ch in trimmed.chars() {
                let glyph_width = UnicodeWidthChar::width(ch).unwrap_or(1).max(1) as i32;
                if glyph_width == 2 && xpos + 2 > limit {
                    break;
                }
                if xpos >= 0 && xpos + glyph_width <= self.width as i32 {
                    self.set_cell(
                        xpos,
                        yy,
                        VisualCell {
                            ch,
                            fg: paint.fg,
                            bg: paint.bg,
                            modifiers: paint.modifiers,
                            width: glyph_width as u8,
                        },
                    );
                    if glyph_width == 2 {
                        self.set_cell(
                            xpos + 1,
                            yy,
                            VisualCell {
                                ch: ' ',
                                fg: paint.fg,
                                bg: paint.bg,
                                modifiers: paint.modifiers,
                                width: 0,
                            },
                        );
                    }
                }
                xpos += glyph_width;
            }
        }
    }

    fn paint_node(&mut self, node: &LayoutNode, base_x: i32, base_y: i32, inherited: StyleContext) {
        if !node.visible || node.display == "none" {
            return;
        }
        let abs_x = base_x + node.x;
        let abs_y = base_y + node.y;
        let tag = node.tag.as_deref();
        let mut style = inherited;
        if !node.color.is_empty() && !node.color.eq_ignore_ascii_case("inherit") {
            style.color = node.color.clone();
        }
        let weight = node.font_weight.trim().to_ascii_lowercase();
        if weight == "bold" || weight == "bolder" || weight.parse::<u32>().is_ok_and(|w| w >= 600) {
            style.bold = true;
        }
        if node
            .text_decoration
            .to_ascii_lowercase()
            .contains("underline")
        {
            style.underline = true;
        }
        if node.text_decoration.to_ascii_lowercase().contains("italic")
            || node
                .text_decoration
                .to_ascii_lowercase()
                .contains("oblique")
        {
            style.italic = true;
        }
        if matches!(tag, Some("h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "th")) {
            style.bold = true;
        }
        if tag == Some("a") {
            style.underline = true;
            if style.color.is_empty() {
                style.color = "#6cb6ff".to_string();
            }
        }
        if matches!(tag, Some("button" | "input" | "select" | "textarea")) && style.color.is_empty()
        {
            style.color = "#f0f0f0".to_string();
        }
        let bg = self.bg_index(&node.background_color);
        if bg != 0 {
            self.fill_rect(abs_x, abs_y, node.width, node.height, bg);
        }
        let fg = self.fg_index(&style.color);
        let border_present = node.border.top > 0
            || node.border.right > 0
            || node.border.bottom > 0
            || node.border.left > 0;
        if border_present {
            self.draw_border(abs_x, abs_y, node.width, node.height, fg, bg);
        }
        let modifiers = (if style.bold { 1 } else { 0 })
            | (if style.underline { 2 } else { 0 })
            | (if style.italic { 4 } else { 0 })
            | (if style.dim { 8 } else { 0 });
        let text_x = abs_x + node.padding.left + node.border.left;
        let text_y = abs_y + node.padding.top + node.border.top;
        let text_width = (node.width
            - node.padding.horizontal()
            - node.border.horizontal()
            - node.margin.horizontal())
        .max(1);
        if let Some(text) = &node.text {
            self.draw_text(
                text_x,
                text_y,
                text,
                text_width,
                Paint { fg, bg, modifiers },
                node.text_align.as_str(),
            );
        } else if let Some(tag) = tag {
            if let Some(text) = self.control_text(node, tag) {
                let control_bg = if bg != 0 {
                    bg
                } else {
                    self.bg_index("#2c2c34")
                };
                self.fill_rect(abs_x, abs_y, text_width, 1, control_bg);
                self.draw_border(abs_x, abs_y, text_width, 1, fg, control_bg);
                self.draw_text(
                    text_x,
                    text_y,
                    &text,
                    text_width,
                    Paint {
                        fg,
                        bg: control_bg,
                        modifiers,
                    },
                    "",
                );
            }
        }
        for child in &node.children {
            self.paint_node(child, abs_x, abs_y, style.clone());
        }
    }

    fn control_text(&self, node: &LayoutNode, tag: &str) -> Option<String> {
        let id = node.node?;
        let attr = |name: &str| {
            self.document
                .get_attribute(id, name)
                .ok()
                .flatten()
                .unwrap_or_default()
        };
        match tag {
            "input" => {
                let input_type = attr("type").to_ascii_lowercase();
                if input_type == "hidden" {
                    return None;
                }
                if input_type == "checkbox" || input_type == "radio" {
                    let checked = self.document.live_checked(id).unwrap_or_else(|| {
                        self.document.has_attribute(id, "checked").unwrap_or(false)
                    });
                    let marker = if checked { "[x] " } else { "[ ] " };
                    let label = attr("aria-label");
                    return Some(format!("{marker}{label}"));
                }
                let value = self
                    .document
                    .live_value(id)
                    .map(str::to_string)
                    .unwrap_or_else(|| attr("value"));
                let placeholder = attr("placeholder");
                let text = if !value.is_empty() {
                    value
                } else if !placeholder.is_empty() {
                    placeholder
                } else {
                    " ".to_string()
                };
                Some(format!("[{}]", text))
            }
            "textarea" => {
                let text = self
                    .document
                    .text_content(id)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let placeholder = attr("placeholder");
                let shown = if let Some(live) = self
                    .document
                    .live_value(id)
                    .filter(|value| !value.is_empty())
                {
                    live.to_string()
                } else if !text.is_empty() {
                    text
                } else if !placeholder.is_empty() {
                    placeholder
                } else {
                    String::new()
                };
                Some(format!("[{}]", shown))
            }
            "select" => {
                let shown = self
                    .document
                    .live_value(id)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| attr("name"));
                Some(format!("[{}]", shown))
            }
            "button" => Some(format!("[{}]", attr("aria-label"))),
            _ => None,
        }
    }
}

/// Convenience for tests and callers that want both the semantic text and the
/// visual projection from one layout pass.
pub fn visual_and_text(
    document: &Document,
    stylesheet: &Stylesheet,
    viewport: (u32, u32),
) -> (VisualProjection, Vec<String>) {
    let projection = project_visual(document, stylesheet, viewport);
    let tree = layout_document(document, stylesheet, viewport);
    (projection, tree.to_text_lines())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::css::parse_stylesheet;
    use crate::dom::parse::parse_html;

    #[test]
    fn visual_projection_paints_boxes_text_and_backgrounds() {
        let html = "<html><body><div style=\"background-color: #112233; color: #ffffff; padding: 1px\"><h1>Title</h1><p>Hello visual</p><input value=\"typed\"><button>Go</button></div></body></html>";
        let document = parse_html(html).expect("parse");
        let stylesheet =
            parse_stylesheet("div { background-color: #112233; } h1 { font-weight: bold; }");
        let projection = project_visual(&document, &stylesheet, (60, 20));
        assert!(projection.width > 0 && projection.rows > 0);
        let text = projection.text();
        assert!(text.contains("Title"), "{text}");
        assert!(text.contains("Hello visual"), "{text}");
        assert!(text.contains("typed"), "{text}");
        assert!(text.contains("Go"), "{text}");
        assert!(projection.cells.iter().any(|cell| cell.bg != 0));
        assert!(projection.cells.iter().any(|cell| cell.modifiers & 1 != 0));
    }

    #[test]
    fn visual_projection_tracks_wide_cells_and_blank_space() {
        let document = parse_html("<div>Hi 你好</div>").expect("parse");
        let stylesheet = Stylesheet::new();
        let projection = project_visual(&document, &stylesheet, (20, 4));
        assert!(projection.cells.iter().all(|cell| cell.ch != '\0'));
        let wide = projection
            .cells
            .iter()
            .position(|cell| cell.ch == '你')
            .expect("wide glyph");
        assert_eq!(projection.cells[wide].width, 2);
        assert_eq!(projection.cells[wide + 1].width, 0);
        let row = projection.row_text(0);
        assert!(row.contains("Hi 你好"), "{row:?}");
    }

    #[test]
    fn visual_projection_respects_display_none_and_viewport_cap() {
        let document =
            parse_html("<div><span style=\"display:none\">hidden</span><span>shown</span></div>")
                .expect("parse");
        let stylesheet = Stylesheet::new();
        let projection = project_visual(&document, &stylesheet, (20, 5));
        assert!(!projection.text().contains("hidden"));
        assert!(projection.text().contains("shown"));
        assert!(projection.width as usize <= VISUAL_MAX_WIDTH);
    }
}
