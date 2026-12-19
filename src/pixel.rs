//! Headless pixel rasterization for the shared Visual projection.
//!
//! This is a dependency-free software compositor: it turns `VisualProjection`
//! cells into a color PPM image using a small built-in bitmap font. It is not a
//! Servo/window compositor, but provides a real pixel framebuffer path for
//! exports, headless visual tests, and future GUI adapters.

use crate::dom::VisualProjection;

const GLYPH_W: usize = 3;

fn glyph(ch: char) -> [u8; 5] {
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
        _ => [0b000; 5],
    }
}

fn parse_color(value: &str) -> [u8; 3] {
    let text = value.trim().to_ascii_lowercase();
    match text.as_str() {
        "black" => return [0, 0, 0],
        "white" => return [255, 255, 255],
        "red" => return [255, 0, 0],
        "green" => return [0, 128, 0],
        "blue" => return [0, 0, 255],
        "yellow" => return [255, 255, 0],
        "cyan" | "aqua" => return [0, 255, 255],
        "magenta" | "fuchsia" => return [255, 0, 255],
        "gray" | "grey" => return [128, 128, 128],
        "transparent" | "none" | "" => return [0, 0, 0],
        _ => {}
    }
    if let Some(hex) = text.strip_prefix('#') {
        let digits: Vec<u8> = hex.bytes().collect();
        let byte = |pair: &[u8]| -> Option<u8> {
            u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()
        };
        if digits.len() == 3 {
            let f = |index: usize| {
                let value = digits[index] as char;
                let parsed = value.to_digit(16).unwrap_or(0) as u8;
                parsed * 17
            };
            return [f(0), f(1), f(2)];
        }
        if digits.len() >= 6 {
            if let (Some(r), Some(g), Some(b)) = (
                byte(&digits[0..2]),
                byte(&digits[2..4]),
                byte(&digits[4..6]),
            ) {
                return [r, g, b];
            }
        }
    }
    if let Some(inner) = text
        .strip_prefix("rgb(")
        .or_else(|| text.strip_prefix("rgba("))
        .and_then(|value| value.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split(|ch: char| ch == ',' || ch == '/' || ch.is_whitespace())
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() >= 3 {
            let channel = |part: &str| -> u8 {
                if let Some(percent) = part.strip_suffix('%') {
                    (percent.parse::<f64>().unwrap_or(0.0).clamp(0.0, 100.0) * 2.55) as u8
                } else {
                    part.parse::<f64>().unwrap_or(0.0).clamp(0.0, 255.0) as u8
                }
            };
            return [channel(parts[0]), channel(parts[1]), channel(parts[2])];
        }
    }
    [200, 200, 200]
}

/// Rasterize a `VisualProjection` to a binary PPM (P6) image.
pub fn render_visual_ppm(projection: &VisualProjection, scale: usize) -> Vec<u8> {
    let scale = scale.max(1);
    let cell_w = 6 * scale;
    let cell_h = 10 * scale;
    let width = (projection.width as usize).max(1) * cell_w;
    let height = (projection.rows as usize).max(1) * cell_h;
    let mut pixels = vec![0u8; width * height * 3];
    let default_fg = [220u8, 220, 220];
    let default_bg = [18u8, 18, 20];
    for y in 0..projection.rows as usize {
        let cells = projection.row(y);
        for (x, cell) in cells.iter().enumerate() {
            let fg = projection
                .fg_palette
                .get(cell.fg as usize)
                .map(|value| parse_color(value))
                .unwrap_or(default_fg);
            let bg = if cell.bg == 0 {
                default_bg
            } else {
                projection
                    .bg_palette
                    .get(cell.bg as usize)
                    .map(|value| parse_color(value))
                    .unwrap_or(default_bg)
            };
            let origin_x = x * cell_w;
            let origin_y = y * cell_h;
            for py in 0..cell_h {
                for px in 0..cell_w {
                    let index = ((origin_y + py) * width + origin_x + px) * 3;
                    pixels[index..index + 3].copy_from_slice(&bg);
                }
            }
            if cell.ch == ' ' || cell.width == 0 {
                continue;
            }
            let bits = glyph(cell.ch);
            let glyph_scale = scale;
            let offset_x = scale;
            let offset_y = 2 * scale;
            for (gy, row_bits) in bits.iter().enumerate() {
                for gx in 0..GLYPH_W {
                    if row_bits & (1 << (GLYPH_W - 1 - gx)) == 0 {
                        continue;
                    }
                    for sy in 0..glyph_scale {
                        for sx in 0..glyph_scale {
                            let px = origin_x + offset_x + gx * glyph_scale + sx;
                            let py = origin_y + offset_y + gy * glyph_scale + sy;
                            if px < origin_x + cell_w && py < origin_y + cell_h {
                                let index = (py * width + px) * 3;
                                pixels[index..index + 3].copy_from_slice(&fg);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut out = format!("P6\n{width} {height}\n255\n").into_bytes();
    out.extend_from_slice(&pixels);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::VisualCell;

    #[test]
    fn renders_visual_projection_to_ppm_with_colors() {
        let projection = VisualProjection {
            width: 4,
            rows: 1,
            content_rows: 1,
            fg_palette: vec![String::new(), "#ffffff".to_string()],
            bg_palette: vec![String::new(), "#0000ff".to_string()],
            cells: vec![
                VisualCell {
                    ch: 'A',
                    fg: 1,
                    bg: 1,
                    modifiers: 0,
                    width: 1,
                },
                VisualCell::default(),
                VisualCell::default(),
                VisualCell::default(),
            ],
        };
        let ppm = render_visual_ppm(&projection, 1);
        assert!(ppm.starts_with(b"P6\n24 10\n255\n"));
        let pixels = &ppm[b"P6\n24 10\n255\n".len()..];
        assert_eq!(pixels.len(), 24 * 10 * 3);
        let (chunks, _) = pixels.as_chunks::<3>();
        assert!(chunks.iter().any(|pixel| *pixel == [0, 0, 255]));
        assert!(chunks.iter().any(|pixel| *pixel == [255, 255, 255]));
    }
}
