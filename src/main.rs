mod ai;
mod camera;
mod clock;
mod diplomacy;
mod hex;
mod map;
mod production;
mod selection;
mod ui;
mod units;

use macroquad::prelude::*;

use camera::Camera;
use clock::{Clock, Date};
use diplomacy::Diplomacy;
use hex::HexCoord;
use map::{CountryId, HEX_SIZE, Map, MapMode};
use production::Production;
use selection::Selection;
use ui::Ui;
use units::{DivisionId, Front, Units};

/// A playable map: shown on the map selection screen.
struct Scenario {
    name: &'static str,
    description: &'static str,
    data: &'static str,
    start: Date,
}

/// Every map to choose from. Add new ones here.
const SCENARIOS: [Scenario; 2] = [
    Scenario {
        name: "Europe 1936",
        description: "Interwar borders",
        data: include_str!("../assets/europe_1936.map"),
        start: Date::new(1936, 1, 1),
    },
    Scenario {
        name: "Europe 2026",
        description: "Modern borders",
        data: include_str!("../assets/europe_modern.map"),
        start: Date::new(2026, 1, 1),
    },
];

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
    ui::preload_font();
    let mut ui = Ui::default();
    let scenario = choose_scenario(&mut ui).await;
    let mut map = Map::parse(scenario.data).expect("bundled map is valid");
    let mut camera = Camera::fit(map.world_size());
    let mut selected: Option<HexCoord> = None;
    let mut mode = MapMode::Political;
    let mut clock = Clock::new(scenario.start);
    let mut phase = Phase::ChooseCountry { candidate: None };
    let mut units = Units::spawn_initial(&map);
    let mut production = Production::new(&map);
    let mut selection = Selection::default();
    let mut diplomacy = Diplomacy::default();
    let mut hours_until_ai: u32 = 0;
    // Where the right button went down, to tell a click (move order)
    // from a drag (pan).
    let mut right_press: Option<Vec2> = None;
    // Where the left button went down on the map, for box selection.
    let mut left_press: Option<Vec2> = None;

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
            left_press = Some(mouse);
            selected = hovered;
            match &mut phase {
                Phase::ChooseCountry { candidate } => {
                    *candidate = hovered.and_then(|c| map.owner_at(c));
                }
                Phase::Playing { player } => {
                    let here = hovered.map_or_else(Vec::new, |c| units.owned_at(*player, c));
                    selection.click_province(&here, shift_down());
                }
            }
        }
        // Dragging with the left button selects every division of yours
        // inside the box (shift adds to the selection).
        let drag_box = left_press
            .filter(|p| p.distance(mouse) >= DRAG_THRESHOLD)
            .map(|p| {
                Rect::new(
                    p.x.min(mouse.x),
                    p.y.min(mouse.y),
                    (p.x - mouse.x).abs(),
                    (p.y - mouse.y).abs(),
                )
            });
        // Released, or let go outside the window (no release event then).
        if is_mouse_button_released(MouseButton::Left)
            || (left_press.is_some() && !is_mouse_button_down(MouseButton::Left))
        {
            left_press = None;
            if let (Some(rect), Phase::Playing { player }) = (drag_box, &phase) {
                let inside: Vec<DivisionId> = units
                    .iter()
                    .filter(|d| {
                        d.owner == *player
                            && rect.contains(camera.world_to_screen(d.pos.to_world(HEX_SIZE)))
                    })
                    .map(|d| d.id)
                    .collect();
                selection.click_province(&inside, shift_down());
                // A box picks divisions, not the province it started on.
                selected = None;
            }
        }

        // S keeps the top (larger) half of the selection, D the rest.
        if is_key_pressed(KeyCode::S) {
            selection.halve(true);
        }
        if is_key_pressed(KeyCode::D) {
            selection.halve(false);
        }
        if is_key_pressed(KeyCode::H) {
            for &id in selection.selected() {
                units.halt(id);
                units.set_front(id, Front::Off);
            }
        }
        // F hands the selected divisions to the front: they spread along
        // the borders with enemies automatically (see `ai::run`). G does
        // the same, and they also attack.
        if is_key_pressed(KeyCode::F) {
            for &id in selection.selected() {
                units.set_front(id, Front::Hold);
            }
        }
        if is_key_pressed(KeyCode::G) {
            for &id in selection.selected() {
                units.set_front(id, Front::Attack);
            }
        }
        if is_key_pressed(KeyCode::Escape) {
            selection.clear();
            selected = None;
        }

        // Right click (not drag) orders the selected divisions to move.
        if is_mouse_button_pressed(MouseButton::Right) {
            right_press = Some(mouse);
        }
        if is_mouse_button_released(MouseButton::Right) {
            let was_click = right_press
                .take()
                .is_some_and(|p| p.distance(mouse) < DRAG_THRESHOLD);
            if let Some(target) = hovered.filter(|_| was_click) {
                // Shift adds a waypoint after the current route.
                let append = shift_down();
                for &id in selection.selected() {
                    // A manual order takes the division off the front.
                    units.set_front(id, Front::Off);
                    if append {
                        units.order_move_append(&map, &diplomacy, id, target);
                    } else {
                        units.order_move(&map, &diplomacy, id, target);
                    }
                }
            }
        }
        if is_key_pressed(KeyCode::Key1) {
            mode = MapMode::Political;
        }
        if is_key_pressed(KeyCode::Key2) {
            mode = MapMode::Terrain;
        }

        if let Phase::Playing { player } = phase {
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
                if hours_until_ai == 0 {
                    ai::run(&mut units, &map, &diplomacy, player);
                    hours_until_ai = ai::HOURS_BETWEEN_RUNS;
                }
                hours_until_ai -= 1;
                for (country, strength) in units.tick(&mut map, &diplomacy) {
                    production.add_captured(country, strength);
                }
                production.tick(&map, &mut units);
                units::defeat_landless_countries(&map, &mut diplomacy, &mut units);
            }
            selection.retain(|id| units.get(id).is_some());
        }

        let highlight = match phase {
            Phase::ChooseCountry { candidate } => candidate,
            Phase::Playing { .. } => None,
        };

        clear_background(Color::from_rgba(20, 30, 45, 255));
        map.draw(&camera, mode, selected, hovered, highlight);
        if let Phase::Playing { player } = phase {
            draw_front_line(&map, &diplomacy, &camera, player);
        }
        let player = match phase {
            Phase::Playing { player } => Some(player),
            Phase::ChooseCountry { .. } => None,
        };
        units.draw(&map, &diplomacy, &camera, selection.selected(), player);
        if let Some(r) = drag_box.filter(|_| player.is_some()) {
            draw_rectangle(r.x, r.y, r.w, r.h, Color::new(1.0, 1.0, 0.3, 0.12));
            draw_rectangle_lines(r.x, r.y, r.w, r.h, 1.5, YELLOW);
        }
        draw_info(&mut ui, &map, &diplomacy, &phase, selected);
        if let Phase::Playing { player } = phase {
            if let Some(id) = draw_selection_panel(&mut ui, &map, &diplomacy, &units, &selection) {
                selection.click_row(id, shift_down());
            }
            // Another country's province selected (and no divisions):
            // show that country, with the option to declare war.
            let other = selected
                .and_then(|c| map.owner_at(c))
                .filter(|&o| o != player && selection.listed().is_empty());
            if let Some(target) = other {
                if draw_country_panel(&mut ui, &map, &diplomacy, player, target) {
                    diplomacy.declare_war(player, target);
                }
            }
        }
        match phase {
            Phase::ChooseCountry { candidate } => {
                if let Some(player) = draw_country_picker(&mut ui, &map, candidate) {
                    phase = Phase::Playing { player };
                    selected = None;
                }
            }
            Phase::Playing { player } => {
                draw_clock(&mut ui, &clock);
                draw_production(&mut ui, &mut production, &units, player);
            }
        }

        next_frame().await;
    }
}

/// Top-left panel: who you play, the selected province, and controls.
fn draw_info(
    ui: &mut Ui,
    map: &Map,
    diplomacy: &Diplomacy,
    phase: &Phase,
    selected: Option<HexCoord>,
) {
    let enemies: Vec<&str> = match *phase {
        Phase::Playing { player } => diplomacy
            .enemies(player)
            .map(|e| map.country(e).name.as_str())
            .collect(),
        Phase::ChooseCountry { .. } => Vec::new(),
    };
    let h = if enemies.is_empty() { 90.0 } else { 118.0 };
    ui.panel(Rect::new(0.0, 0.0, 440.0, h));
    if !enemies.is_empty() {
        let text = format!("At war with: {}", enemies.join(", "));
        draw_text(&text, 10.0, 106.0, 18.0, Color::new(1.0, 0.4, 0.35, 1.0));
    }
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

    draw_text(
        "Pan: right drag / arrows   Zoom: wheel   Map: 1/2",
        10.0,
        78.0,
        18.0,
        GRAY,
    );

    if let Some(p) = selected.and_then(|c| map.get(c)) {
        draw_province_panel(ui, map, p);
    }
}

/// Bottom-right panel about the selected province: terrain and owner.
fn draw_province_panel(ui: &mut Ui, map: &Map, p: &map::Province) {
    const W: f32 = 260.0;
    const H: f32 = 66.0;
    let (x, y) = (screen_width() - W, screen_height() - H);
    ui.panel(Rect::new(x, y, W, H));
    draw_text(p.terrain.name(), x + 10.0, y + 26.0, 22.0, WHITE);
    match p.owner {
        Some(id) => {
            let c = map.country(id);
            draw_rectangle(x + 10.0, y + 38.0, 16.0, 16.0, c.color);
            draw_rectangle_lines(x + 10.0, y + 38.0, 16.0, 16.0, 1.0, WHITE);
            draw_text(&c.name, x + 34.0, y + 52.0, 18.0, LIGHTGRAY);
        }
        None => {
            let note = if p.terrain == map::Terrain::Shallows {
                "No owner, divisions can cross"
            } else {
                "Open sea"
            };
            draw_text(note, x + 10.0, y + 52.0, 18.0, LIGHTGRAY);
        }
    }
}

/// The player's borders with countries they are at war with, in red.
fn draw_front_line(map: &Map, diplomacy: &Diplomacy, camera: &Camera, player: CountryId) {
    let red = Color::new(0.9, 0.1, 0.1, 0.9);
    let thickness = (3.0 * camera.zoom).clamp(2.0, 5.0);
    for (a, b) in map.front_edges(player, |o| diplomacy.at_war(player, o)) {
        let (a, b) = (camera.world_to_screen(a), camera.world_to_screen(b));
        draw_line(a.x, a.y, b.x, b.y, thickness, red);
    }
}

/// How far (px) the mouse must move with a button down to count as a
/// drag rather than a click.
const DRAG_THRESHOLD: f32 = 6.0;

fn shift_down() -> bool {
    is_key_down(KeyCode::LeftShift) || is_key_down(KeyCode::RightShift)
}

/// Bottom-left panel listing the divisions from the clicked province(s),
/// one row each. Returns the division whose row was clicked.
fn draw_selection_panel(
    ui: &mut Ui,
    map: &Map,
    diplomacy: &Diplomacy,
    units: &Units,
    selection: &Selection,
) -> Option<DivisionId> {
    const MAX_ROWS: usize = 8;
    const ROW_H: f32 = 26.0;
    const W: f32 = 540.0;
    let listed: Vec<_> = selection
        .listed()
        .iter()
        .filter_map(|&id| units.get(id))
        .collect();
    if listed.is_empty() {
        return None;
    }

    let shown = listed.len().min(MAX_ROWS);
    let overflow = listed.len() > MAX_ROWS;
    let rows_h = shown as f32 * (ROW_H + 2.0) + if overflow { 22.0 } else { 0.0 };
    let h = 36.0 + rows_h + 30.0;
    let y = screen_height() - h;
    ui.panel(Rect::new(0.0, y, W, h));

    let n = selection.selected().len();
    let total = listed.len();
    let plural = if total == 1 { "" } else { "s" };
    let title = format!("{n} of {total} division{plural} selected");
    draw_text(&title, 10.0, y + 26.0, 22.0, WHITE);

    let mut clicked = None;
    let mut row_y = y + 36.0;
    for d in listed.iter().take(MAX_ROWS) {
        let orders = if d.retreating {
            "Retreating".to_owned()
        } else if units.is_attacking(diplomacy, d) {
            "Attacking".to_owned()
        } else if d.front == Front::Attack {
            "Offensive".to_owned()
        } else if d.front == Front::Hold {
            "Front".to_owned()
        } else if d.path.is_empty() {
            "Holding".to_owned()
        } else {
            let hours = d.hours_to_arrive(map);
            format!("Moving {}d {}h", hours / 24, hours % 24)
        };
        let org = format!("Org {:.0}", d.org);
        let strength = format!("Str {:.0}", d.strength);
        let rect = Rect::new(6.0, row_y, W - 12.0, ROW_H);
        let w = rect.w;
        let columns = [
            (w - 300.0, org.as_str()),
            (w - 220.0, strength.as_str()),
            (w - 140.0, orders.as_str()),
        ];
        if ui.row(rect, &d.name(), &columns, selection.is_selected(d.id)) {
            clicked = Some(d.id);
        }
        row_y += ROW_H + 2.0;
    }
    if overflow {
        let more = format!("+{} more", listed.len() - MAX_ROWS);
        draw_text(&more, 10.0, row_y + 14.0, 18.0, GRAY);
    }
    draw_text(
        "R-click: move  Shift: add stop  H: halt  F: front  G: attack  S/D: half",
        10.0,
        y + h - 10.0,
        16.0,
        GRAY,
    );
    clicked
}

/// Top-right panel under the clock: industry, training progress, the
/// reinforce/train slider and which front new divisions join.
fn draw_production(ui: &mut Ui, production: &mut Production, units: &Units, player: CountryId) {
    const W: f32 = 380.0;
    const H: f32 = 144.0;
    let x = screen_width() - W;
    let y = 92.0;
    ui.panel(Rect::new(x, y, W, H));
    let industry = production.industry(player);
    draw_text(
        &format!("Industry  {industry:.0} / day"),
        x + 10.0,
        y + 24.0,
        20.0,
        WHITE,
    );

    let status = match production.hours_to_next(player, units) {
        Some(hours) => format!("Next division in {:.0} d", (hours / 24.0).ceil()),
        None => "No industry".to_owned(),
    };
    draw_text(&status, x + 10.0, y + 46.0, 18.0, LIGHTGRAY);
    let fraction = (production.progress(player) / production::DIVISION_COST).clamp(0.0, 1.0);
    let bar = Rect::new(x + 10.0, y + 54.0, W - 20.0, 6.0);
    draw_rectangle(bar.x, bar.y, bar.w, bar.h, Color::new(0.0, 0.0, 0.0, 0.7));
    let amber = Color::new(0.95, 0.7, 0.2, 1.0);
    draw_rectangle(bar.x, bar.y, bar.w * fraction, bar.h, amber);

    // With every division at full strength, the reinforce share isn't
    // needed and goes to training too; say so instead of the slider split.
    let share = production.reinforce_share(player);
    let all_full = !units.has_damaged(player);
    let (reinforce, reinforce_color, train) = if all_full {
        (
            format!("Reinforce {:.0}% (fully mustered)", share * 100.0),
            GRAY,
            "Train 100%".to_owned(),
        )
    } else {
        (
            format!("Reinforce {:.0}%", share * 100.0),
            Color::new(0.3, 0.85, 0.3, 1.0),
            format!("Train {:.0}%", (1.0 - share) * 100.0),
        )
    };
    draw_text(&reinforce, x + 10.0, y + 80.0, 18.0, reinforce_color);
    let dims = measure_text(&train, None, 18, 1.0);
    draw_text(&train, x + W - 10.0 - dims.width, y + 80.0, 18.0, amber);
    let new_share = ui.slider(
        "reinforce",
        Rect::new(x + 14.0, y + 90.0, W - 28.0, 6.0),
        share,
    );
    if new_share != share {
        production.set_reinforce_share(player, new_share);
    }

    // Which front newly trained divisions join; click to switch.
    let front = production.new_front(player);
    let label = match front {
        Front::Attack => "New divisions: attack front",
        _ => "New divisions: hold front",
    };
    if ui.button(Rect::new(x + 10.0, y + 108.0, W - 20.0, 28.0), label) {
        let other = if front == Front::Attack {
            Front::Hold
        } else {
            Front::Attack
        };
        production.set_new_front(player, other);
    }
}

/// Bottom-center panel about another country. Returns true when the
/// player clicks "Declare war".
fn draw_country_panel(
    ui: &mut Ui,
    map: &Map,
    diplomacy: &Diplomacy,
    player: CountryId,
    other: CountryId,
) -> bool {
    const W: f32 = 380.0;
    const H: f32 = 116.0;
    let x = (screen_width() - W) / 2.0;
    let y = screen_height() - H - 20.0;
    ui.panel(Rect::new(x, y, W, H));
    let c = map.country(other);
    draw_rectangle(x + 16.0, y + 16.0, 26.0, 26.0, c.color);
    draw_rectangle_lines(x + 16.0, y + 16.0, 26.0, 26.0, 1.0, WHITE);
    draw_text(&c.name, x + 54.0, y + 38.0, 26.0, WHITE);
    let provinces = format!("{} provinces", map.province_count(other));
    draw_text(&provinces, x + 16.0, y + 64.0, 18.0, LIGHTGRAY);

    if diplomacy.at_war(player, other) {
        let red = Color::new(1.0, 0.4, 0.35, 1.0);
        draw_text("At war", x + 16.0, y + 96.0, 24.0, red);
        false
    } else {
        ui.button(Rect::new(x + 16.0, y + 74.0, W - 32.0, 30.0), "Declare war")
    }
}

/// Bottom panel for picking a country. Returns the country once confirmed.
/// The map selection screen, shown before anything else. Runs its own
/// frames until the player picks a map.
async fn choose_scenario(ui: &mut Ui) -> &'static Scenario {
    const W: f32 = 460.0;
    const ROW_H: f32 = 64.0;
    loop {
        ui.begin_frame();
        clear_background(Color::from_rgba(20, 30, 45, 255));
        let h = 70.0 + SCENARIOS.len() as f32 * (ROW_H + 10.0) + 10.0;
        let x = (screen_width() - W) / 2.0;
        let y = (screen_height() - h) / 2.0;
        ui.panel(Rect::new(x, y, W, h));
        draw_text("Choose a map", x + 20.0, y + 44.0, 30.0, YELLOW);
        let mut chosen = None;
        for (i, s) in SCENARIOS.iter().enumerate() {
            let row = Rect::new(
                x + 20.0,
                y + 70.0 + i as f32 * (ROW_H + 10.0),
                W - 40.0,
                ROW_H,
            );
            if ui.button(row, "") {
                chosen = Some(s);
            }
            draw_text(s.name, row.x + 16.0, row.y + 28.0, 24.0, WHITE);
            let detail = format!("{}  -  starts {}", s.description, s.start.day_month_year());
            draw_text(&detail, row.x + 16.0, row.y + 50.0, 18.0, LIGHTGRAY);
        }
        if let Some(s) = chosen {
            return s;
        }
        next_frame().await;
    }
}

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
    ui.panel(Rect::new(x, 0.0, W, 86.0));
    draw_text(&clock.date.to_string(), x + 10.0, 26.0, 24.0, WHITE);

    // Fixed positions, so pausing doesn't shift the speed text.
    let speed = format!("Speed {}  {}", clock.speed, ">".repeat(clock.speed.into()));
    let color = if clock.paused { ORANGE } else { GREEN };
    draw_text(&speed, x + 10.0, 52.0, 20.0, color);
    if clock.paused {
        draw_text("PAUSED", x + 160.0, 52.0, 20.0, ORANGE);
    }
    // How fast time runs, in real seconds per game day.
    let rate = format!("1 day = {} s", trim_number(clock.seconds_per_day()));
    draw_text(&rate, x + 10.0, 76.0, 18.0, LIGHTGRAY);
    draw_text("Space / + / -", x + W - 110.0, 76.0, 16.0, GRAY);
}

/// Formats a number with up to two decimals and no trailing zeros:
/// 6 -> "6", 1.5 -> "1.5", 0.25 -> "0.25".
fn trim_number(n: f32) -> String {
    let s = format!("{n:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}
