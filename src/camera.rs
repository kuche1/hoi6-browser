//! A simple 2D camera with pan and zoom-to-cursor.

use macroquad::prelude::*;

const MIN_ZOOM: f32 = 0.2;
const MAX_ZOOM: f32 = 4.0;
const KEY_PAN_SPEED: f32 = 800.0; // screen pixels per second

pub struct Camera {
    /// World-space point shown at the top-left corner of the screen.
    pub offset: Vec2,
    /// Screen pixels per world unit.
    pub zoom: f32,
    drag_anchor: Option<Vec2>,
}

impl Camera {
    /// A camera zoomed to show the whole world rectangle `(0,0)..size`.
    pub fn fit(size: Vec2) -> Self {
        let screen = vec2(screen_width(), screen_height());
        let zoom = (screen.x / size.x)
            .min(screen.y / size.y)
            .clamp(MIN_ZOOM, MAX_ZOOM);
        Self {
            offset: size / 2.0 - screen / 2.0 / zoom,
            zoom,
            drag_anchor: None,
        }
    }

    pub fn world_to_screen(&self, p: Vec2) -> Vec2 {
        (p - self.offset) * self.zoom
    }

    pub fn screen_to_world(&self, p: Vec2) -> Vec2 {
        p / self.zoom + self.offset
    }

    /// Pans with right/middle-mouse drag or WASD/arrows, zooms with the wheel.
    pub fn update(&mut self) {
        let mouse = Vec2::from(mouse_position());

        // Drag: keep the world point under the cursor fixed.
        if is_mouse_button_pressed(MouseButton::Right)
            || is_mouse_button_pressed(MouseButton::Middle)
        {
            self.drag_anchor = Some(self.screen_to_world(mouse));
        }
        if !is_mouse_button_down(MouseButton::Right) && !is_mouse_button_down(MouseButton::Middle) {
            self.drag_anchor = None;
        }
        if let Some(anchor) = self.drag_anchor {
            self.offset = anchor - mouse / self.zoom;
        }

        // Keyboard pan.
        let mut dir = Vec2::ZERO;
        if is_key_down(KeyCode::A) || is_key_down(KeyCode::Left) {
            dir.x -= 1.0;
        }
        if is_key_down(KeyCode::D) || is_key_down(KeyCode::Right) {
            dir.x += 1.0;
        }
        if is_key_down(KeyCode::W) || is_key_down(KeyCode::Up) {
            dir.y -= 1.0;
        }
        if is_key_down(KeyCode::S) || is_key_down(KeyCode::Down) {
            dir.y += 1.0;
        }
        self.offset += dir * KEY_PAN_SPEED * get_frame_time() / self.zoom;

        // Zoom toward the cursor.
        let (_, wheel) = mouse_wheel();
        if wheel != 0.0 {
            let before = self.screen_to_world(mouse);
            let factor = if wheel > 0.0 { 1.1 } else { 1.0 / 1.1 };
            self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
            self.offset = before - mouse / self.zoom;
        }
    }
}
