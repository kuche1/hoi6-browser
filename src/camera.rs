//! A simple 2D camera with pan and zoom-to-cursor.

use macroquad::prelude::*;

const MAX_ZOOM: f32 = 4.0;
/// How far out you can zoom, relative to the zoom that fits the whole map.
const MIN_ZOOM_OF_FIT: f32 = 0.8;
/// How far (screen pixels) the view may go past the map edge.
const EDGE_MARGIN: f32 = 80.0;
const KEY_PAN_SPEED: f32 = 800.0; // screen pixels per second

pub struct Camera {
    /// World-space point shown at the top-left corner of the screen.
    pub offset: Vec2,
    /// Screen pixels per world unit.
    pub zoom: f32,
    /// World-space size of the map; the view center is kept inside it.
    world: Vec2,
    drag_anchor: Option<Vec2>,
}

impl Camera {
    /// A camera zoomed to show the whole world rectangle `(0,0)..size`.
    pub fn fit(size: Vec2) -> Self {
        let screen = screen_size();
        let zoom = fit_zoom(size).min(MAX_ZOOM);
        Self {
            offset: size / 2.0 - screen / 2.0 / zoom,
            zoom,
            world: size,
            drag_anchor: None,
        }
    }

    /// Keeps the zoom in range and the view on the map, so the map can't be
    /// lost off-screen. The view may go past the map edge by `EDGE_MARGIN`
    /// pixels; if the whole map fits on screen, it is centered.
    fn clamp(&mut self) {
        let min_zoom = fit_zoom(self.world) * MIN_ZOOM_OF_FIT;
        self.zoom = self.zoom.clamp(min_zoom.min(MAX_ZOOM), MAX_ZOOM);
        let view = screen_size() / self.zoom;
        let margin = EDGE_MARGIN / self.zoom;
        let axis = |offset: f32, view: f32, world: f32| {
            if view >= world + 2.0 * margin {
                (world - view) / 2.0
            } else {
                offset.clamp(-margin, world - view + margin)
            }
        };
        self.offset = vec2(
            axis(self.offset.x, view.x, self.world.x),
            axis(self.offset.y, view.y, self.world.y),
        );
    }

    /// Moves the view so the world point `p` is in the middle of the
    /// screen (as far as the map edge allows), keeping the zoom.
    pub fn center_on(&mut self, p: Vec2) {
        self.offset = p - screen_size() / 2.0 / self.zoom;
        self.clamp();
    }

    pub fn world_to_screen(&self, p: Vec2) -> Vec2 {
        (p - self.offset) * self.zoom
    }

    pub fn screen_to_world(&self, p: Vec2) -> Vec2 {
        p / self.zoom + self.offset
    }

    /// Pans with right/middle-mouse drag or the arrow keys, zooms with the wheel.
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
        if is_key_down(KeyCode::Left) {
            dir.x -= 1.0;
        }
        if is_key_down(KeyCode::Right) {
            dir.x += 1.0;
        }
        if is_key_down(KeyCode::Up) {
            dir.y -= 1.0;
        }
        if is_key_down(KeyCode::Down) {
            dir.y += 1.0;
        }
        self.offset += dir * KEY_PAN_SPEED * get_frame_time() / self.zoom;

        // Zoom toward the cursor.
        let (_, wheel) = mouse_wheel();
        if wheel != 0.0 {
            let before = self.screen_to_world(mouse);
            let factor = if wheel > 0.0 { 1.1 } else { 1.0 / 1.1 };
            self.zoom *= factor;
            self.clamp();
            self.offset = before - mouse / self.zoom;
        }

        self.clamp();
    }
}

fn screen_size() -> Vec2 {
    vec2(screen_width(), screen_height())
}

/// The zoom at which the whole world rectangle fits on screen.
fn fit_zoom(world: Vec2) -> f32 {
    let screen = screen_size();
    (screen.x / world.x).min(screen.y / world.y)
}
