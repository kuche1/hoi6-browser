//! Minimal immediate-mode UI: panels and buttons drawn on top of the map.
//!
//! Panels record their screen area, so the map can ignore clicks that land
//! on UI. Because the map handles input before the UI is drawn, it checks
//! against the areas recorded in the previous frame.

use macroquad::prelude::*;

pub const PANEL_COLOR: Color = Color::new(0.0, 0.0, 0.0, 0.63);
const BUTTON_COLOR: Color = Color::new(0.22, 0.32, 0.22, 1.0);
const BUTTON_HOVER_COLOR: Color = Color::new(0.3, 0.45, 0.3, 1.0);
const BUTTON_ON_COLOR: Color = Color::new(0.45, 0.6, 0.3, 1.0);
const DISABLED_COLOR: Color = Color::new(0.18, 0.19, 0.2, 1.0);

use hoi6_browser::text::TEXT_SIZES;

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
    /// The slider being dragged, by id; it keeps following the mouse
    /// until the button is released, even outside its track.
    dragging: Option<&'static str>,
    /// Tooltip to draw over everything at the end of the frame.
    tooltip: Option<(String, Rect)>,
}

impl Ui {
    /// Call once per frame, before any input handling.
    pub fn begin_frame(&mut self) {
        self.last_frame_areas = std::mem::take(&mut self.areas);
        self.tooltip = None;
    }

    /// Call once per frame, after everything else is drawn: draws the
    /// tooltip on top.
    pub fn end_frame(&mut self) {
        if let Some((text, anchor)) = self.tooltip.take() {
            draw_tooltip(&text, anchor);
        }
    }

    /// Shows `text` next to `anchor` this frame, on top of all UI.
    pub fn tooltip(&mut self, text: &str, anchor: Rect) {
        self.tooltip = Some((text.to_owned(), anchor));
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
        self.toggle_button(rect, label, false)
    }

    /// A grayed-out button that can't be clicked (nor highlights when
    /// hovered); the caller draws its label.
    pub fn disabled_button(&mut self, rect: Rect) {
        draw_rectangle(rect.x, rect.y, rect.w, rect.h, DISABLED_COLOR);
        draw_rectangle_lines(rect.x, rect.y, rect.w, rect.h, 1.0, DARKGRAY);
        self.areas.push(rect);
    }

    /// A button that shows whether it is `on` (e.g. the current choice
    /// among several); returns whether it was clicked this frame.
    pub fn toggle_button(&mut self, rect: Rect, label: &str, on: bool) -> bool {
        let hovered = rect.contains(Vec2::from(mouse_position()));
        let color = if on {
            BUTTON_ON_COLOR
        } else if hovered {
            BUTTON_HOVER_COLOR
        } else {
            BUTTON_COLOR
        };
        draw_rectangle(rect.x, rect.y, rect.w, rect.h, color);
        let (border, width) = if on { (YELLOW, 2.0) } else { (LIGHTGRAY, 1.0) };
        draw_rectangle_lines(rect.x, rect.y, rect.w, rect.h, width, border);
        let size = 22;
        let dims = measure_text(label, None, size, 1.0);
        draw_text(
            label,
            rect.x + (rect.w - dims.width) / 2.0,
            rect.y + (rect.h + dims.offset_y) / 2.0,
            f32::from(size),
            WHITE,
        );
        self.areas.push(rect);
        hovered && is_mouse_button_pressed(MouseButton::Left)
    }

    /// A horizontal slider for a value in 0..=1, snapped to 5% steps.
    /// Returns the (possibly changed) value.
    pub fn slider(&mut self, id: &'static str, rect: Rect, value: f32) -> f32 {
        let green = Color::new(0.3, 0.85, 0.3, 1.0);
        self.slider_colored(id, rect, value, green, Color::new(0.0, 0.0, 0.0, 0.7))
    }

    /// A slider splitting something two ways: the track left of the knob
    /// in `left`'s color, right of it in `right`'s.
    pub fn split_slider(
        &mut self,
        id: &'static str,
        rect: Rect,
        value: f32,
        left: Color,
        right: Color,
    ) -> f32 {
        self.slider_colored(id, rect, value, left, right)
    }

    fn slider_colored(
        &mut self,
        id: &'static str,
        rect: Rect,
        value: f32,
        left: Color,
        right: Color,
    ) -> f32 {
        let mouse = Vec2::from(mouse_position());
        // A taller hit area than the drawn track, so it's easy to grab.
        let hit = Rect::new(rect.x - 6.0, rect.y - 8.0, rect.w + 12.0, rect.h + 16.0);
        if hit.contains(mouse) && is_mouse_button_pressed(MouseButton::Left) {
            self.dragging = Some(id);
        }
        if !is_mouse_button_down(MouseButton::Left) && self.dragging == Some(id) {
            self.dragging = None;
        }
        let mut value = value;
        if self.dragging == Some(id) {
            let raw = ((mouse.x - rect.x) / rect.w).clamp(0.0, 1.0);
            value = (raw * 20.0).round() / 20.0;
        }

        draw_rectangle(rect.x, rect.y, rect.w, rect.h, right);
        draw_rectangle(rect.x, rect.y, rect.w * value, rect.h, left);
        let hx = rect.x + rect.w * value;
        let hovered = hit.contains(mouse) || self.dragging == Some(id);
        let knob = if hovered { WHITE } else { LIGHTGRAY };
        draw_rectangle(hx - 4.0, rect.y - 5.0, 8.0, rect.h + 10.0, knob);
        draw_rectangle_lines(hx - 4.0, rect.y - 5.0, 8.0, rect.h + 10.0, 1.0, BLACK);
        self.areas.push(hit);
        value
    }

    /// A clickable list row: `label` on the left, then `columns` of
    /// (x offset from the row's left edge, text), each left-aligned at a
    /// fixed position so changing text doesn't shift the others.
    /// Highlighted rows are drawn brighter. Returns whether it was clicked.
    pub fn row(
        &mut self,
        rect: Rect,
        label: &str,
        columns: &[(f32, &str)],
        highlighted: bool,
    ) -> bool {
        let hovered = rect.contains(Vec2::from(mouse_position()));
        let background = match (highlighted, hovered) {
            (true, _) => Color::new(0.35, 0.33, 0.12, 0.9),
            (false, true) => Color::new(0.25, 0.25, 0.25, 0.9),
            (false, false) => Color::new(0.12, 0.12, 0.12, 0.9),
        };
        draw_rectangle(rect.x, rect.y, rect.w, rect.h, background);
        let text_y = rect.y + rect.h / 2.0 + 6.0;
        let color = if highlighted { WHITE } else { GRAY };
        draw_text(label, rect.x + 8.0, text_y, 20.0, color);
        for &(x, text) in columns {
            draw_text(text, rect.x + x, text_y, 18.0, color);
        }
        self.areas.push(rect);
        hovered && is_mouse_button_pressed(MouseButton::Left)
    }
}

/// A small label next to `anchor`: above it in the bottom half of the
/// screen, below it in the top half, kept inside the screen sideways.
/// One line per `\n` in `text`.
fn draw_tooltip(text: &str, anchor: Rect) {
    const LINE_H: f32 = 22.0;
    let lines: Vec<&str> = text.lines().collect();
    let w = lines
        .iter()
        .map(|l| measure_text(l, None, 18, 1.0).width)
        .fold(0.0, f32::max)
        + 16.0;
    let h = lines.len() as f32 * LINE_H + 4.0;
    let x = anchor.x.min(screen_width() - w - 4.0).max(0.0);
    let y = if anchor.y > screen_height() / 2.0 {
        anchor.y - h - 4.0
    } else {
        anchor.bottom() + 4.0
    };
    draw_rectangle(x, y, w, h, Color::new(0.08, 0.08, 0.08, 0.95));
    draw_rectangle_lines(x, y, w, h, 1.0, LIGHTGRAY);
    for (i, line) in lines.iter().enumerate() {
        draw_text(line, x + 8.0, y + 18.0 + i as f32 * LINE_H, 18.0, WHITE);
    }
}
