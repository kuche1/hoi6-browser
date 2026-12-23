mod camera;
mod clock;
mod hex;
mod map;
mod ui;
mod units;

use macroquad::prelude::*;

use camera::Camera;
use clock::{Clock, Date};
use hex::HexCoord;
use map::{CountryId, HEX_SIZE, Map, MapMode};
use ui::Ui;
use units::{DivisionId, Units};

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

/// What the player is doing right now.
enum Phase {
    /// Picking a country to play; the clock doesn't run.
    ChooseCountry {
        candidate: Option<CountryId>,
    },
    Playing {
        player: CountryId,
    },
}

#[macroquad::main(window_conf)]
async fn main() {
    let map = Map::parse(EUROPE_MODERN).expect("bundled map is valid");
    let mut camera = Camera::fit(map.world_size());
    ui::preload_font();
    let mut ui = Ui::default();
    let mut selected: Option<HexCoord> = None;
    let mut mode = MapMode::Political;
    let mut clock = Clock::new(START_DATE);
    let mut phase = Phase::ChooseCountry { candidate: None };
    let mut units = Units::spawn_initial(&map);
    let mut selected_units: Vec<DivisionId> = Vec::new();
    // Where the right button went down, to tell a click (move order)
    // from a drag (pan).
    let mut right_press: Option<Vec2> = None;

    loop {
        ui.begin_frame();
        camera.update();

        let mouse = Vec2::from(mouse_position());
        let hovered = Some(HexCoord::from_world(
            camera.screen_to_world(mouse),
            HEX_SIZE,
        ))
        .filter(|c| map.get(*c).is_some() && !ui.mouse_over());

        if is_mouse_button_pressed(MouseButton::Left) && !ui.mouse_over() {
            selected = hovered;
            match &mut phase {
                Phase::ChooseCountry { candidate } => {
                    *candidate = hovered.and_then(|c| map.owner_at(c));
                }
                Phase::Playing { player } => {
                    // Click selects your divisions in that province;
                    // shift-click adds them to the selection.
                    let here = hovered.map_or_else(Vec::new, |c| units.owned_at(*player, c));
                    if !is_key_down(KeyCode::LeftShift) && !is_key_down(KeyCode::RightShift) {
                        selected_units.clear();
                    }
                    for id in here {
                        if !selected_units.contains(&id) {
                            selected_units.push(id);
                        }
                    }
                }
            }
        }
        if is_key_pressed(KeyCode::Escape) {
            selected_units.clear();
            selected = None;
        }

        // Right click (not drag) orders the selected divisions to move.
        if is_mouse_button_pressed(MouseButton::Right) {
            right_press = Some(mouse);
        }
        if is_mouse_button_released(MouseButton::Right) {
            let was_click = right_press.take().is_some_and(|p| p.distance(mouse) < 6.0);
            if let Some(target) = hovered.filter(|_| was_click) {
                for &id in &selected_units {
                    units.order_move(&map, id, target);
                }
            }
        }
        if is_key_pressed(KeyCode::Key1) {
            mode = MapMode::Political;
        }
        if is_key_pressed(KeyCode::Key2) {
            mode = MapMode::Terrain;
        }

        if let Phase::Playing { .. } = phase {
            if is_key_pressed(KeyCode::Space) {
                clock.toggle_pause();
            }
            if is_key_pressed(KeyCode::Equal) || is_key_pressed(KeyCode::KpAdd) {
                clock.faster();
            }
            if is_key_pressed(KeyCode::Minus) || is_key_pressed(KeyCode::KpSubtract) {
                clock.slower();
            }
            for _ in 0..clock.update(get_frame_time()) {
                units.tick(&map);
            }
        }

        let highlight = match phase {
            Phase::ChooseCountry { candidate } => candidate,
            Phase::Playing { .. } => None,
        };

        clear_background(Color::from_rgba(20, 30, 45, 255));
        map.draw(&camera, mode, selected, hovered, highlight);
        units.draw(&map, &camera, &selected_units);
        draw_info(&mut ui, &map, &phase, selected);
        if let Phase::Playing { .. } = phase {
            draw_selected_units(&mut ui, &map, &units, &selected_units);
        }
        match phase {
            Phase::ChooseCountry { candidate } => {
                if let Some(player) = draw_country_picker(&mut ui, &map, candidate) {
                    phase = Phase::Playing { player };
                    selected = None;
                }
            }
            Phase::Playing { .. } => draw_clock(&mut ui, &clock),
        }

        next_frame().await;
    }
}

/// Top-left panel: who you play, the selected province, and controls.
fn draw_info(ui: &mut Ui, map: &Map, phase: &Phase, selected: Option<HexCoord>) {
    ui.panel(Rect::new(0.0, 0.0, 440.0, 118.0));
    draw_text(&format!("FPS: {}", get_fps()), 10.0, 22.0, 20.0, GRAY);

    match *phase {
        Phase::ChooseCountry { .. } => {
            draw_text("Choose your country", 10.0, 50.0, 24.0, YELLOW);
        }
        Phase::Playing { player } => {
            let c = map.country(player);
            draw_rectangle(10.0, 33.0, 22.0, 22.0, c.color);
            draw_rectangle_lines(10.0, 33.0, 22.0, 22.0, 1.0, WHITE);
            draw_text(&c.name, 42.0, 50.0, 24.0, WHITE);
        }
    }

    let info = match selected.and_then(|c| map.get(c)) {
        Some(p) => {
            let owner = p.owner.map_or("Sea", |id| map.country(id).name.as_str());
            format!("{owner} - {}", p.terrain.name())
        }
        None => "Click a province".to_owned(),
    };
    draw_text(&info, 10.0, 78.0, 20.0, LIGHTGRAY);
    draw_text(
        "Pan: right drag / WASD   Zoom: wheel   Map: 1/2",
        10.0,
        106.0,
        18.0,
        GRAY,
    );
}

/// Bottom-left panel describing the selected divisions and their orders.
fn draw_selected_units(ui: &mut Ui, map: &Map, units: &Units, selected: &[DivisionId]) {
    let divisions: Vec<_> = selected.iter().filter_map(|&id| units.get(id)).collect();
    if divisions.is_empty() {
        return;
    }
    let y = screen_height() - 84.0;
    ui.panel(Rect::new(0.0, y, 440.0, 84.0));
    let n = divisions.len();
    let plural = if n == 1 { "" } else { "s" };
    draw_text(
        &format!("{n} division{plural} selected"),
        10.0,
        y + 26.0,
        24.0,
        WHITE,
    );

    let moving: Vec<_> = divisions.iter().filter(|d| !d.path.is_empty()).collect();
    let status = match moving.iter().map(|d| d.hours_to_arrive(map)).max() {
        None => "Holding position".to_owned(),
        Some(hours) => format!(
            "{} moving, arrive in {} days {} h",
            moving.len(),
            hours / 24,
            hours % 24
        ),
    };
    draw_text(&status, 10.0, y + 50.0, 20.0, LIGHTGRAY);
    draw_text(
        "Right click: move   Shift+click: add   Esc: deselect",
        10.0,
        y + 74.0,
        18.0,
        GRAY,
    );
}

/// Bottom panel for picking a country. Returns the country once confirmed.
fn draw_country_picker(ui: &mut Ui, map: &Map, candidate: Option<CountryId>) -> Option<CountryId> {
    const W: f32 = 460.0;
    const H: f32 = 130.0;
    let x = (screen_width() - W) / 2.0;
    let y = screen_height() - H - 20.0;
    ui.panel(Rect::new(x, y, W, H));

    let Some(id) = candidate else {
        draw_text(
            "Click a country on the map",
            x + 20.0,
            y + 72.0,
            26.0,
            WHITE,
        );
        return None;
    };

    let c = map.country(id);
    draw_rectangle(x + 20.0, y + 18.0, 28.0, 28.0, c.color);
    draw_rectangle_lines(x + 20.0, y + 18.0, 28.0, 28.0, 1.0, WHITE);
    draw_text(&c.name, x + 60.0, y + 42.0, 30.0, WHITE);
    draw_text(
        &format!("{}   {} provinces", c.tag, map.province_count(id)),
        x + 20.0,
        y + 72.0,
        20.0,
        LIGHTGRAY,
    );

    let clicked = ui.button(
        Rect::new(x + 20.0, y + 84.0, W - 40.0, 34.0),
        &format!("Play as {}  (Enter)", c.name),
    );
    (clicked || is_key_pressed(KeyCode::Enter)).then_some(id)
}

fn draw_clock(ui: &mut Ui, clock: &Clock) {
    const W: f32 = 380.0;
    let x = screen_width() - W;
    ui.panel(Rect::new(x, 0.0, W, 64.0));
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
