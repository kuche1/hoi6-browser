//! Text sizes the game draws with. The binary renders every glyph at each
//! of them up front (see `ui::preload_font`), so drawing at any of these
//! never grows the font atlas mid-frame.

pub const TEXT_SIZES: [u16; 8] = [14, 16, 18, 20, 22, 24, 26, 30];

/// The largest of [`TEXT_SIZES`] not above `size` (the smallest if all
/// are).
pub fn size_at_most(size: f32) -> u16 {
    TEXT_SIZES
        .iter()
        .copied()
        .filter(|&s| f32::from(s) <= size)
        .max()
        .unwrap_or(TEXT_SIZES[0])
}
