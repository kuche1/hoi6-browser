//! Minimal immediate-mode UI: panels and buttons drawn on top of the map.
//!
//! Panels record their screen area, so the map can ignore clicks that land
//! on UI. Because the map handles input before the UI is drawn, it checks
//! against the areas recorded in the previous frame.

use macroquad::prelude::*;

pub const PANEL_COLOR: Color = Color::new(0.0, 0.0, 0.0, 0.63);
const BUTTON_COLOR: Color = Color::new(0.22, 0.32, 0.22, 1.0);
const BUTTON_HOVER_COLOR: Color = Color::new(0.3, 0.45, 0.3, 1.0);

/// Text sizes the game draws with; see [`preload_font`].
const TEXT_SIZES: [u16; 7] = [16, 18, 20, 22, 24, 26, 30];

/// Renders every Latin-1 glyph at every text size up front. Otherwise the
/// font atlas grows mid-frame the first time new text appears, which makes
/// WebGL complain about drawing with a deleted texture.
pub fn preload_font() {
    let font = get_default_font();
    let chars = Font::ascii_character_list();
    let dpi = miniquad::window::dpi_scale();
    for size in TEXT_SIZES {
        font.populate_font_cache(&chars, (f32::from(size) * dpi).ceil() as u16);
    }
}

#[derive(Default)]
pub struct Ui {
    areas: Vec<Rect>,
    last_frame_areas: Vec<Rect>,
}

impl Ui {
    /// Call once per frame, before any input handling.
    pub fn begin_frame(&mut self) {
        self.last_frame_areas = std::mem::take(&mut self.areas);
    }

    /// Whether the mouse is over UI drawn last frame.
    pub fn mouse_over(&self) -> bool {
        let mouse = Vec2::from(mouse_position());
        self.last_frame_areas.iter().any(|r| r.contains(mouse))
    }

    /// Draws a panel background and marks its area as UI.
    pub fn panel(&mut self, rect: Rect) {
        draw_rectangle(rect.x, rect.y, rect.w, rect.h, PANEL_COLOR);
        self.areas.push(rect);
    }

    /// Draws a button and returns whether it was clicked this frame.
    pub fn button(&mut self, rect: Rect, label: &str) -> bool {
        let hovered = rect.contains(Vec2::from(mouse_position()));
        let color = if hovered {
            BUTTON_HOVER_COLOR
        } else {
            BUTTON_COLOR
        };
        draw_rectangle(rect.x, rect.y, rect.w, rect.h, color);
        draw_rectangle_lines(rect.x, rect.y, rect.w, rect.h, 1.0, LIGHTGRAY);
        let size = 22;
        let dims = measure_text(label, None, size, 1.0);
        draw_text(
            label,
            rect.x + (rect.w - dims.width) / 2.0,
            rect.y + (rect.h + dims.offset_y) / 2.0 - 2.0,
            f32::from(size),
            WHITE,
        );
        self.areas.push(rect);
        hovered && is_mouse_button_pressed(MouseButton::Left)
    }
}
