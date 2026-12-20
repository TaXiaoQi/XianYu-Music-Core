use super::*;

fn solid_color_rgba(r: u8, g: u8, b: u8) -> Vec<u8> {
    let mut buf = Vec::with_capacity((CANVAS_SIZE as usize) * (CANVAS_SIZE as usize) * 4);
    for _ in 0..(CANVAS_SIZE as usize) * (CANVAS_SIZE as usize) {
        buf.push(r);
        buf.push(g);
        buf.push(b);
        buf.push(255);
    }
    buf
}

#[test]
fn returns_four_colors_for_solid_image() {
    let rgba = solid_color_rgba(200, 40, 40);
    let palette = process_pixel_data(&rgba, 4, 56.0, 58.0);
    assert_eq!(palette.len(), 4);
    for color in &palette {
        assert!(color.starts_with("hsl("));
    }
}

#[test]
fn fallback_when_image_too_dark() {
    // 近乎纯黑的像素全部被 l<0.02 过滤，应回退到静态调色板。
    let rgba = solid_color_rgba(1, 1, 1);
    let palette = process_pixel_data(&rgba, 4, 56.0, 58.0);
    assert_eq!(palette.len(), 4);
    assert_eq!(palette[0], FALLBACK_PALETTE[0]);
}

#[test]
fn fallback_palette_respects_count() {
    assert_eq!(fallback_palette(2).len(), 2);
    assert_eq!(fallback_palette(10).len(), 4);
}
