mod camera;
mod clock;
mod hex;
mod map;

use macroquad::prelude::*;

use camera::Camera;
use clock::{Clock, Date};
use hex::HexCoord;
use map::{HEX_SIZE, Map, MapMode};

const EUROPE_MODERN: &str = include_str!("../assets/europe_modern.map");
const START_DATE: Date = Date::new(2026, 1, 1);

fn window_conf() -> Conf {
    Conf {
        window_title: "hoi6".to_owned(),
        window_width: 1280,
        window_height: 720,
        high_dpi: true,
        ..Default::default()
    }
}

#[macroquad::main(window_conf)]
async fn main() {
    let map = Map::parse(EUROPE_MODERN).expect("bundled map is valid");
    let mut camera = Camera::fit(map.world_size());
    let mut selected: Option<HexCoord> = None;
    let mut mode = MapMode::Political;
    let mut clock = Clock::new(START_DATE);

    loop {
        camera.update();

        let mouse = Vec2::from(mouse_position());
        let hovered = Some(HexCoord::from_world(
            camera.screen_to_world(mouse),
            HEX_SIZE,
        ))
        .filter(|c| map.get(*c).is_some());

        if is_mouse_button_pressed(MouseButton::Left) {
            selected = hovered;
        }
        if is_key_pressed(KeyCode::Key1) {
            mode = MapMode::Political;
        }
        if is_key_pressed(KeyCode::Key2) {
            mode = MapMode::Terrain;
        }
        if is_key_pressed(KeyCode::Space) {
            clock.toggle_pause();
        }
        if is_key_pressed(KeyCode::Equal) || is_key_pressed(KeyCode::KpAdd) {
            clock.faster();
        }
        if is_key_pressed(KeyCode::Minus) || is_key_pressed(KeyCode::KpSubtract) {
            clock.slower();
        }

        // Hours that passed this frame; the simulation will run once per hour.
        let _hours = clock.update(get_frame_time());

        clear_background(Color::from_rgba(20, 30, 45, 255));
        map.draw(&camera, mode, selected, hovered);
        draw_ui(&map, selected);
        draw_clock(&clock);

        next_frame().await;
    }
}

fn draw_ui(map: &Map, selected: Option<HexCoord>) {
    draw_rectangle(0.0, 0.0, 440.0, 90.0, Color::from_rgba(0, 0, 0, 160));
    draw_text(&format!("FPS: {}", get_fps()), 10.0, 22.0, 20.0, GRAY);

    let info = match selected.and_then(|c| map.get(c)) {
        Some(p) => {
            let owner = p.owner.map_or_else(
                || "Sea".to_owned(),
                |id| {
                    let c = map.country(id);
                    format!("{} ({})", c.name, c.tag)
                },
            );
            format!("{owner} - {}", p.terrain.name())
        }
        None => "Click a province".to_owned(),
    };
    draw_text(&info, 10.0, 50.0, 24.0, WHITE);
    draw_text(
        "Drag: right mouse / WASD   Zoom: wheel   Map: 1/2",
        10.0,
        78.0,
        18.0,
        GRAY,
    );
}

fn draw_clock(clock: &Clock) {
    const W: f32 = 380.0;
    let x = screen_width() - W;
    draw_rectangle(x, 0.0, W, 64.0, Color::from_rgba(0, 0, 0, 160));
    draw_text(&clock.date.to_string(), x + 10.0, 26.0, 24.0, WHITE);

    // Fixed positions, so pausing doesn't shift the speed text.
    let speed = format!("Speed {}  {}", clock.speed, ">".repeat(clock.speed.into()));
    let color = if clock.paused { ORANGE } else { GREEN };
    draw_text(&speed, x + 10.0, 52.0, 20.0, color);
    if clock.paused {
        draw_text("PAUSED", x + 160.0, 52.0, 20.0, ORANGE);
    }
    draw_text("Space / + / -", x + W - 110.0, 52.0, 16.0, GRAY);
}
