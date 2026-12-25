mod net;
mod selection;
mod ui;

use macroquad::prelude::*;

use hoi6_browser::camera::Camera;
use hoi6_browser::clock::{self, Clock};
use hoi6_browser::diplomacy::{Diplomacy, WAR_DELAY_HOURS};
use hoi6_browser::game::{Command, Game};
use hoi6_browser::hex::HexCoord;
use hoi6_browser::map::{self, CountryId, HEX_SIZE, Map, MapMode};
use hoi6_browser::production::{self, Production};
use hoi6_browser::protocol::{self, ClientMsg, ServerMsg, You};
use hoi6_browser::scenario::SCENARIOS;
use hoi6_browser::units::{self, DivisionId, Front, Units};
use net::NetState;
use selection::Selection;
use ui::Ui;

fn window_conf() -> Conf {
    Conf {
        window_title: "Salient".to_owned(),
        window_width: 1280,
        window_height: 720,
        high_dpi: true,
        ..Default::default()
    }
}

/// What the player is doing right now.
enum Phase {
    /// Picking a country to play; in single player the clock doesn't run.
    ChooseCountry {
        candidate: Option<CountryId>,
    },
    Playing {
        player: CountryId,
    },
    /// Watching after `was` lost all its land: no country, only the map
    /// and the clock.
    Spectating {
        was: CountryId,
    },
}

/// Where the game runs.
enum Session {
    /// Here, in the browser.
    Local,
    /// On the server; `game` is our copy of it.
    Remote {
        you: You,
        /// Lost the connection: the game stops updating.
        disconnected: bool,
    },
}

#[macroquad::main(window_conf)]
async fn main() {
    ui::preload_font();
    let mut ui = Ui::default();
    loop {
        let (game, session) = match choose_start(&mut ui).await {
            Start::Local(scenario) => (Game::new(scenario), Session::Local),
            Start::Multiplayer => match join_multiplayer(&mut ui).await {
                Some((game, you)) => {
                    let session = Session::Remote {
                        you,
                        disconnected: false,
                    };
                    (game, session)
                }
                None => continue,
            },
        };
        play(&mut ui, game, session).await;
    }
}

/// Runs one game until the player goes back to the main menu.
async fn play(ui: &mut Ui, mut game: Game, mut session: Session) {
    let mut camera = Camera::fit(game.map.world_size());
    let mut selected: Option<HexCoord> = None;
    let mut mode = MapMode::Political;
    let mut phase = Phase::ChooseCountry { candidate: None };
    let mut selection = Selection::default();
    // Where the right button went down, to tell a click (move order)
    // from a drag (pan).
    let mut right_press: Option<Vec2> = None;
    // Where the left button went down on the map, for box selection.
    let mut left_press: Option<Vec2> = None;
    // Set by F/G (or the panel's buttons): the next click on a country
    // puts the selected divisions on the front along its border.
    let mut picking_front: Option<Front> = None;
    let mut strength_history = StrengthHistory::default();
    // Which of the right-hand boxes is open, if any.
    let mut open_box: Option<InfoBox> = None;
    // Single player: the debug menu, toggled with ` (backtick).
    let mut debug_open = false;

    loop {
        ui.begin_frame();
        camera.update();

        // Multiplayer: take in the server's updates.
        if let Session::Remote { you, disconnected } = &mut session {
            while let Some(bytes) = net::recv() {
                if let Some(ServerMsg::State(snapshot)) = protocol::decode(&bytes) {
                    *you = snapshot.you;
                    snapshot.apply_to(&mut game);
                }
            }
            let lost = net::state() == NetState::Closed;
            if lost && !*disconnected {
                // Is it the server, or just this connection?
                net::check_server();
            }
            *disconnected = lost;
            if let (Phase::ChooseCountry { .. }, Some(player)) = (&phase, you.country) {
                phase = Phase::Playing { player };
                selected = None;
            }
        }
        // Pause and speed: always in single player, the host's in multiplayer.
        let controls_clock = match session {
            Session::Local => true,
            Session::Remote { you, .. } => you.host,
        };
        let mut commands: Vec<Command> = Vec::new();
        // All land lost: game over. Straight to spectating, before any of
        // the country's UI is drawn; single player pauses.
        if let Phase::Playing { player } = phase {
            if game.map.province_count(player) == 0 {
                phase = Phase::Spectating { was: player };
                selection.clear();
                selected = None;
                picking_front = None;
                if let Session::Local = session {
                    // The AI takes over what is left of it.
                    game.players.clear();
                    if !game.clock.paused {
                        commands.push(Command::TogglePause);
                    }
                }
            }
        }
        let map = &game.map;
        let units = &game.units;

        let mouse = Vec2::from(mouse_position());
        let hovered = Some(HexCoord::from_world(
            camera.screen_to_world(mouse),
            HEX_SIZE,
        ))
        .filter(|c| map.get(*c).is_some() && !ui.mouse_over());

        if selection.selected().is_empty() {
            picking_front = None;
        }
        let picked_front = picking_front.filter(|_| {
            is_mouse_button_pressed(MouseButton::Left) && !ui.mouse_over()
        });
        if let (Some(front), Phase::Playing { player }) = (picked_front, &phase) {
            // A foreign country's land: the front along its border. Anywhere
            // else just cancels.
            let against = hovered.and_then(|c| map.owner_at(c)).filter(|o| o != player);
            if let Some(against) = against {
                commands.push(Command::SetFront {
                    ids: selection.selected().to_vec(),
                    front,
                    against: Some(against),
                });
            }
            picking_front = None;
        } else if is_mouse_button_pressed(MouseButton::Left) && !ui.mouse_over() {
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
                Phase::Spectating { .. } => {}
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
        let ids = selection.selected().to_vec();
        if is_key_pressed(KeyCode::H) {
            commands.push(Command::Halt { ids: ids.clone() });
        }
        // F hands the selected divisions to the front: click a country and
        // they spread along the border with it automatically (see
        // `ai::run`); F twice, along the borders with every enemy. G does
        // the same, and they also attack once at war.
        // Z works like F, as in other grand strategy games.
        if is_key_pressed(KeyCode::G) || is_key_pressed(KeyCode::Z) {
            pick_front(&mut picking_front, &mut commands, &ids, Front::Hold);
        }
        if is_key_pressed(KeyCode::U) {
            commands.push(unassign(&ids));
        }
        if is_key_pressed(KeyCode::F) {
            pick_front(&mut picking_front, &mut commands, &ids, Front::Attack);
        }
        // Escape cancels picking a front, then clears the selection, and
        // with nothing left to cancel opens the menu.
        let mut open_menu = false;
        if is_key_pressed(KeyCode::Escape) {
            if picking_front.is_some() {
                picking_front = None;
            } else if !selection.selected().is_empty() || selected.is_some() {
                selection.clear();
                selected = None;
            } else {
                open_menu = true;
            }
        }

        // Right click (not drag) orders the selected divisions to move.
        if is_mouse_button_pressed(MouseButton::Right) {
            right_press = Some(mouse);
        }
        if is_mouse_button_released(MouseButton::Right) {
            let was_click = right_press
                .take()
                .is_some_and(|p| p.distance(mouse) < DRAG_THRESHOLD);
            if let Some(target) = hovered.filter(|_| was_click && !ids.is_empty()) {
                if ctrl_down() {
                    // Ctrl: attack the province next to them, staying put.
                    commands.push(Command::Attack {
                        ids: ids.clone(),
                        target,
                    });
                } else {
                    // Shift adds a waypoint after the current route.
                    commands.push(Command::Move {
                        ids: ids.clone(),
                        target,
                        append: shift_down(),
                    });
                }
            }
        }
        // Debug: ` (backtick) opens the debug menu. Single player only.
        // On the web miniquad reports backtick as Apostrophe.
        let backtick = is_key_pressed(KeyCode::GraveAccent) || is_key_pressed(KeyCode::Apostrophe);
        let in_game = !matches!(phase, Phase::ChooseCountry { .. });
        if backtick && in_game && matches!(session, Session::Local) {
            debug_open = !debug_open;
        }
        if is_key_pressed(KeyCode::F1) {
            mode = MapMode::Political;
        }
        if is_key_pressed(KeyCode::F2) {
            mode = MapMode::Terrain;
        }
        if is_key_pressed(KeyCode::F3) {
            mode = MapMode::Factories;
        }
        if in_game && controls_clock {
            if is_key_pressed(KeyCode::Space) {
                commands.push(Command::TogglePause);
            }
            if is_key_pressed(KeyCode::Equal) || is_key_pressed(KeyCode::KpAdd) {
                commands.push(Command::Faster);
            }
            if is_key_pressed(KeyCode::Minus) || is_key_pressed(KeyCode::KpSubtract) {
                commands.push(Command::Slower);
            }
        }

        let highlight = match phase {
            Phase::ChooseCountry { candidate } => candidate,
            Phase::Playing { .. } | Phase::Spectating { .. } => None,
        };
        let player = match phase {
            Phase::Playing { player } => Some(player),
            Phase::ChooseCountry { .. } | Phase::Spectating { .. } => None,
        };

        clear_background(Color::from_rgba(20, 30, 45, 255));
        let production = &game.production;
        map.draw(&camera, mode, selected, hovered, highlight, |c| production.factories_at(c));
        if let Some(player) = player {
            draw_front_line(map, &game.diplomacy, units, &camera, player);
        }
        units.draw(map, &game.diplomacy, &camera, selection.selected(), player);
        if let Some(r) = drag_box.filter(|_| player.is_some()) {
            draw_rectangle(r.x, r.y, r.w, r.h, Color::new(1.0, 1.0, 0.3, 0.12));
            draw_rectangle_lines(r.x, r.y, r.w, r.h, 1.5, YELLOW);
        }
        if let Some(front) = picking_front {
            let (key, verb) = match front {
                Front::Attack => ("F", "to attack"),
                _ => ("G/Z", "to hold the border with"),
            };
            let hint = format!("Click a country {verb}  ({key}: all enemies)");
            ui.tooltip(&hint, Rect::new(mouse.x + 16.0, mouse.y + 8.0, 0.0, 16.0));
        }
        if draw_info(ui, &game, &session, &phase, selected) {
            // The player's country was clicked: look at its capital.
            if let Some(at) = player.and_then(|p| game.production.deploy_site(&game.map, p)) {
                camera.center_on(at.to_world(HEX_SIZE));
            }
        }
        if let Some(player) = player {
            let ids = selection.selected().to_vec();
            // Bottom left: a button (or A) that selects every division of
            // yours, with the selection panel above it.
            let button = Rect::new(6.0, screen_height() - 36.0, 264.0, 30.0);
            let clicked = draw_selection_panel(
                ui,
                map,
                &game.diplomacy,
                units,
                &selection,
                button.y - 6.0,
            );
            if ui.button(button, "Select All Divisions (A)") || is_key_pressed(KeyCode::A) {
                let all: Vec<DivisionId> =
                    units.iter().filter(|d| d.owner == player).map(|d| d.id).collect();
                selection.click_province(&all, false);
                selected = None;
            }
            match clicked {
                Some(SelectionClick::Row(id)) => selection.click_row(id, shift_down()),
                Some(SelectionClick::Halt) => commands.push(Command::Halt { ids }),
                Some(SelectionClick::Unassign) => commands.push(unassign(&ids)),
                Some(SelectionClick::Front(front)) => {
                    pick_front(&mut picking_front, &mut commands, &ids, front);
                }
                Some(SelectionClick::Halve(top)) => selection.halve(top),
                None => {}
            }
            // Another country's province selected (and no divisions):
            // show that country, with the option to declare war.
            let other = selected
                .and_then(|c| map.owner_at(c))
                .filter(|&o| o != player && selection.listed().is_empty());
            if let Some(target) = other {
                commands.extend(draw_country_panel(ui, &game, player, target));
            }
        }
        // Set to go back to the country picker.
        let mut switch_country = false;
        // Set to leave this game for the main menu.
        let mut main_menu = false;
        if debug_open && in_game {
            match draw_debug_menu(ui, &game.clock) {
                Some(DebugAction::SwitchCountry) => switch_country = true,
                Some(DebugAction::SetSpeed(speed)) => {
                    commands.push(Command::SetSpeed(speed));
                }
                None => {}
            }
        }
        match phase {
            Phase::ChooseCountry { candidate } => {
                let taken = |c: CountryId| game.players.contains(&c);
                if let Some(country) = draw_country_picker(ui, map, candidate, taken) {
                    match session {
                        Session::Local => {
                            game.players = vec![country];
                            phase = Phase::Playing { player: country };
                            selected = None;
                        }
                        // Playing once the server confirms it.
                        Session::Remote { .. } => {
                            net::send(&protocol::encode(&ClientMsg::ChooseCountry(country)));
                        }
                    }
                }
                if let Session::Remote { .. } = session {
                    // Commands only take effect once playing.
                    draw_clock(ui, &game.clock, false);
                }
            }
            Phase::Playing { player } => {
                commands.extend(draw_clock(ui, &game.clock, controls_clock));
                let (have, full) = units.army_strength(player);
                let percent = if full > 0.0 { have / full } else { 1.0 };
                let stockpile = game.production.stockpile(player) / full.max(1.0);
                strength_history.record(player, &game.clock.date, percent, stockpile);
                commands.extend(draw_production(
                    ui,
                    &game.production,
                    units,
                    &game.map,
                    player,
                    &strength_history,
                    &mut open_box,
                ));
            }
            Phase::Spectating { was } => {
                commands.extend(draw_clock(ui, &game.clock, controls_clock));
                let local = matches!(session, Session::Local);
                match draw_spectating(ui, map, was, local) {
                    Some(GameOverChoice::AnotherCountry) => switch_country = true,
                    Some(GameOverChoice::MainMenu) => main_menu = true,
                    None => {}
                }
            }
        }
        if switch_country {
            // Back to the picker to play as another country, with none
            // picked yet; the clock stops meanwhile.
            phase = Phase::ChooseCountry { candidate: None };
            game.players.clear();
            selection.clear();
            selected = None;
            debug_open = false;
        }
        if let Session::Remote {
            disconnected: true, ..
        } = session
        {
            if net::server_up() == Some(false) {
                draw_server_down_banner("Exit to the main menu (Escape) to play single player");
            } else {
                draw_disconnected(ui);
            }
        }

        // Carry out what the player did, and let time pass. Spectators
        // only work the clock.
        let acting = match phase {
            Phase::Playing { player } => Some(player),
            Phase::Spectating { was } => {
                commands.retain(Command::is_clock);
                Some(was)
            }
            Phase::ChooseCountry { .. } => None,
        };
        if let Some(player) = acting {
            for command in commands {
                match session {
                    Session::Local => game.apply(player, command),
                    Session::Remote { .. } => {
                        net::send(&protocol::encode(&ClientMsg::Command(command.clone())));
                        // Show it right away; the server's next update
                        // has the final say. Speed changes wait for it.
                        if !command.is_clock() {
                            game.apply(player, command);
                        }
                    }
                }
            }
            if let Session::Local = session {
                game.advance(get_frame_time());
            }
            selection.retain(|id| game.units.get(id).is_some());
        }

        ui.end_frame();
        // The finished frame, frozen behind the menu.
        let menu_background = open_menu.then(|| Texture2D::from_image(&get_screen_data()));
        next_frame().await;
        if let Some(background) = menu_background {
            // Single player stands still meanwhile; multiplayer goes on
            // on the server.
            let debug = !matches!(phase, Phase::ChooseCountry { .. })
                && matches!(session, Session::Local);
            match escape_menu(ui, &background, debug).await {
                MenuChoice::Resume => {}
                MenuChoice::Debug => debug_open = true,
                MenuChoice::Exit => main_menu = true,
            }
        }
        // After the frame, so the click doesn't also land on the menu.
        if main_menu {
            if let Session::Remote { .. } = session {
                net::disconnect();
            }
            return;
        }
    }
}

/// Top-left panel: who you play, controls, and in multiplayer who else
/// plays. Returns whether the player's country (its name) was clicked.
fn draw_info(
    ui: &mut Ui,
    game: &Game,
    session: &Session,
    phase: &Phase,
    selected: Option<HexCoord>,
) -> bool {
    let map = &game.map;
    let mut clicked = false;
    let player = match *phase {
        Phase::Playing { player } => Some(player),
        Phase::ChooseCountry { .. } | Phase::Spectating { .. } => None,
    };
    let enemies: Vec<&str> = player.map_or_else(Vec::new, |p| {
        game.diplomacy
            .enemies(p)
            .map(|e| map.country(e).name.as_str())
            .collect()
    });
    let others: Vec<&str> = match session {
        Session::Local => Vec::new(),
        Session::Remote { .. } => game
            .players
            .iter()
            .filter(|&&c| Some(c) != player)
            .map(|&c| map.country(c).name.as_str())
            .collect(),
    };
    let mut lines: Vec<(String, Color)> = Vec::new();
    if let Session::Remote { you, .. } = session {
        let role = if you.host {
            "Multiplayer (host)"
        } else {
            "Multiplayer"
        };
        let text = if others.is_empty() {
            format!("{role}, no other players yet")
        } else {
            format!("{role} with: {}", others.join(", "))
        };
        lines.push((text, Color::new(0.5, 0.8, 1.0, 1.0)));
    }
    if !enemies.is_empty() {
        let text = format!("At war with: {}", enemies.join(", "));
        lines.push((text, Color::new(1.0, 0.4, 0.35, 1.0)));
    }
    // Wars the player declared that are still counting down.
    for (target, hours) in player.into_iter().flat_map(|p| game.diplomacy.declared_by(p)) {
        let text = format!("Declaring war on {}: {}", map.country(target).name, countdown(hours));
        lines.push((text, Color::new(1.0, 0.65, 0.2, 1.0)));
    }
    let h = 90.0 + lines.len() as f32 * 28.0;
    ui.panel(Rect::new(0.0, 0.0, 440.0, h));
    for (i, (text, color)) in lines.iter().enumerate() {
        draw_text(text, 10.0, 106.0 + i as f32 * 28.0, 18.0, *color);
    }
    draw_text(&format!("FPS: {}", get_fps()), 10.0, 22.0, 20.0, GRAY);
    let in_game = !matches!(phase, Phase::ChooseCountry { .. });

    match player {
        None if in_game => {
            draw_text("Spectating", 10.0, 50.0, 24.0, LIGHTGRAY);
        }
        None => {
            draw_text("Choose your country", 10.0, 50.0, 24.0, YELLOW);
        }
        Some(player) => {
            let c = map.country(player);
            draw_rectangle(10.0, 33.0, 22.0, 22.0, c.color);
            draw_rectangle_lines(10.0, 33.0, 22.0, 22.0, 1.0, WHITE);
            let width = measure_text(&c.name, None, 24, 1.0).width;
            let name = Rect::new(6.0, 30.0, 36.0 + width + 8.0, 28.0);
            let hovered = name.contains(Vec2::from(mouse_position()));
            let color = if hovered { YELLOW } else { WHITE };
            draw_text(&c.name, 42.0, 50.0, 24.0, color);
            if hovered {
                ui.tooltip(&format!("Center the camera on {}", c.name), name);
                clicked = is_mouse_button_pressed(MouseButton::Left);
            }
        }
    }

    draw_text(
        "Pan: right drag / arrows   Zoom: wheel   Map: F1/F2/F3",
        10.0,
        78.0,
        18.0,
        GRAY,
    );

    if let Some(p) = selected.and_then(|c| map.get(c)) {
        draw_province_panel(ui, map, p, game.production.factories_at(p.coord));
    }
    clicked
}

/// Bottom-right panel about the selected province: terrain and owner.
fn draw_province_panel(ui: &mut Ui, map: &Map, p: &map::Province, factories: u32) {
    const W: f32 = 300.0;
    // What the terrain does to divisions: how long entering takes, and
    // how much damage defenders here take (only if not the usual).
    let mut effects: Vec<(String, Color)> = Vec::new();
    match units::move_hours(p.terrain) {
        Some(hours) => effects.push((format!("Movement: {hours} h to enter"), LIGHTGRAY)),
        None => effects.push(("Impassable".to_owned(), LIGHTGRAY)),
    }
    if factories > 0 {
        let plural = if factories == 1 { "y" } else { "ies" };
        let each = production::FACTORY_INDUSTRY;
        let text = format!("{factories} factor{plural}: +{each:.0} industry/day each");
        effects.push((text, Color::new(0.45, 0.7, 1.0, 1.0)));
    }
    let defense = units::terrain_defense(p.terrain);
    if defense != 1.0 && units::move_hours(p.terrain).is_some() {
        let text = format!("Defenders take {:.0}% damage", defense * 100.0);
        effects.push((text, Color::new(0.3, 0.85, 0.3, 1.0)));
    }
    let h = 66.0 + effects.len() as f32 * 22.0;
    let (x, y) = (screen_width() - W, screen_height() - h);
    ui.panel(Rect::new(x, y, W, h));
    for (i, (text, color)) in effects.iter().enumerate() {
        draw_text(text, x + 10.0, y + 76.0 + i as f32 * 22.0, 18.0, *color);
    }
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

/// The player's borders with countries they are at war with, in red, and
/// with countries at peace that their divisions hold a front against, in
/// orange.
fn draw_front_line(
    map: &Map,
    diplomacy: &Diplomacy,
    units: &Units,
    camera: &Camera,
    player: CountryId,
) {
    let red = Color::new(0.9, 0.1, 0.1, 0.9);
    let orange = Color::new(1.0, 0.6, 0.1, 0.9);
    let thickness = (3.0 * camera.zoom).clamp(2.0, 5.0);
    let faced: Vec<CountryId> = units
        .iter()
        .filter(|d| d.owner == player && d.front != Front::Off)
        .filter_map(|d| d.front_against)
        .collect();
    let lines = [
        (red, map.front_edges(player, |o| diplomacy.at_war(player, o))),
        (
            orange,
            map.front_edges(player, |o| !diplomacy.at_war(player, o) && faced.contains(&o)),
        ),
    ];
    for (color, edges) in lines {
        for (a, b) in edges {
            let (a, b) = (camera.world_to_screen(a), camera.world_to_screen(b));
            draw_line(a.x, a.y, b.x, b.y, thickness, color);
        }
    }
}

/// Takes divisions off their front.
fn unassign(ids: &[DivisionId]) -> Command {
    Command::SetFront {
        ids: ids.to_vec(),
        front: Front::Off,
        against: None,
    }
}

/// Whether every one of `ids` is on `front` (so its button shows as on).
fn all_on_front(units: &Units, ids: &[DivisionId], front: Front) -> bool {
    !ids.is_empty() && ids.iter().all(|&id| units.get(id).is_some_and(|d| d.front == front))
}

/// F/G or a front button: starts picking the country to put the selected
/// divisions on the front against; pressed again while picking, the
/// front against every enemy.
fn pick_front(
    picking: &mut Option<Front>,
    commands: &mut Vec<Command>,
    ids: &[DivisionId],
    front: Front,
) {
    if ids.is_empty() {
        return;
    }
    if *picking == Some(front) {
        commands.push(Command::SetFront {
            ids: ids.to_vec(),
            front,
            against: None,
        });
        *picking = None;
    } else {
        *picking = Some(front);
    }
}

/// How far (px) the mouse must move with a button down to count as a
/// drag rather than a click.
const DRAG_THRESHOLD: f32 = 6.0;

fn shift_down() -> bool {
    is_key_down(KeyCode::LeftShift) || is_key_down(KeyCode::RightShift)
}

fn ctrl_down() -> bool {
    is_key_down(KeyCode::LeftControl) || is_key_down(KeyCode::RightControl)
}

/// What was clicked in the selection panel.
enum SelectionClick {
    /// A division's row.
    Row(DivisionId),
    /// Order buttons for the selected divisions; same as their hotkeys.
    Halt,
    Front(Front),
    Unassign,
    /// Keep the top half (`true`) or the bottom half.
    Halve(bool),
}

/// Bottom-left panel listing the divisions from the clicked province(s),
/// one row each, with order buttons along the bottom, its bottom edge at
/// `bottom`.
fn draw_selection_panel(
    ui: &mut Ui,
    map: &Map,
    diplomacy: &Diplomacy,
    units: &Units,
    selection: &Selection,
    bottom: f32,
) -> Option<SelectionClick> {
    const MAX_ROWS: usize = 8;
    const ROW_H: f32 = 26.0;
    const W: f32 = 760.0;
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
    let h = 36.0 + rows_h + 44.0;
    let y = bottom - h;
    ui.panel(Rect::new(0.0, y, W, h));

    let n = selection.selected().len();
    let total = listed.len();
    let plural = if total == 1 { "" } else { "s" };
    let title = format!("{n} of {total} division{plural} selected");
    draw_text(&title, 10.0, y + 26.0, 22.0, WHITE);
    let hint = "R-click: move, +Shift stop, +Ctrl attack";
    let hint_w = measure_text(hint, None, 14, 1.0).width;
    draw_text(hint, W - 8.0 - hint_w, y + 24.0, 14.0, GRAY);

    let mut clicked = None;
    let mut row_y = y + 36.0;
    for d in listed.iter().take(MAX_ROWS) {
        let orders = if d.retreating {
            "Retreating".to_owned()
        } else if d.manual && d.front == Front::Attack {
            // On a front, but carrying out the player's order first.
            "Atk (Manual)".to_owned()
        } else if d.manual && d.front == Front::Hold {
            "Def (Manual)".to_owned()
        } else if units.is_attacking(diplomacy, d) {
            "Attacking".to_owned()
        } else if d.front == Front::Attack {
            "Front Atk".to_owned()
        } else if d.front == Front::Hold {
            "Front Def".to_owned()
        } else if d.path.is_empty() {
            "Holding".to_owned()
        } else {
            let hours = d.hours_to_arrive(map);
            format!("Moving {}d {}h", hours / 24, hours % 24)
        };
        let org = format!("Org {:.0}/{:.0}", d.org, units::MAX_ORG);
        let strength = format!("Str {:.0}/{:.0}", d.strength, units::MAX_STRENGTH);
        // Org damage per hour it deals attacking and defending, before
        // terrain; both scale with strength.
        let scale = d.strength / units::MAX_STRENGTH;
        let attack = format!("Atk {:.1}/{:.1}", units::ATTACK * scale, units::ATTACK);
        let defense = format!("Def {:.1}/{:.1}", units::DEFENSE * scale, units::DEFENSE);
        let rect = Rect::new(6.0, row_y, W - 12.0, ROW_H);
        let w = rect.w;
        let columns = [
            (w - 610.0, org.as_str()),
            (w - 505.0, strength.as_str()),
            (w - 385.0, attack.as_str()),
            (w - 265.0, defense.as_str()),
            (w - 140.0, orders.as_str()),
        ];
        if ui.row(rect, &d.name(), &columns, selection.is_selected(d.id)) {
            clicked = Some(SelectionClick::Row(d.id));
        }
        // What strength does, over the Str column, marked with a "(?)".
        let str_w = measure_text(&strength, None, 18, 1.0).width;
        let text_y = rect.y + rect.h / 2.0 + 6.0;
        let blue = Color::new(0.45, 0.7, 1.0, 1.0);
        draw_text("(?)", rect.x + w - 505.0 + str_w + 4.0, text_y, 14.0, blue);
        let str_cell = Rect::new(rect.x + w - 510.0, rect.y, 120.0, rect.h);
        if str_cell.contains(Vec2::from(mouse_position())) {
            let tip = "Strength: the division's men and equipment.\n\
                       Atk and Def scale with it (half strength,\n\
                       half the damage). It drops as the division\n\
                       takes damage in battle; at 0 the division\n\
                       is destroyed. Reinforcing it back costs guns.\n\
                       If it is destroyed, the enemy captures half\n\
                       of what strength it had left.";
            ui.tooltip(tip, str_cell);
        }
        row_y += ROW_H + 2.0;
    }
    if overflow {
        let more = format!("+{} more", listed.len() - MAX_ROWS);
        draw_text(&more, 10.0, row_y + 14.0, 18.0, GRAY);
    }
    let buttons = [
        ("Halt", "Stop moving (H)", SelectionClick::Halt),
        ("Front Atk", "Attack across the border with a country (F)", SelectionClick::Front(Front::Attack)),
        ("Front Def", "Hold the border with a country (G or Z)", SelectionClick::Front(Front::Hold)),
        ("Unassign", "Take off the front (U)", SelectionClick::Unassign),
        ("Top Half", "Keep the top half (S)", SelectionClick::Halve(true)),
        ("Bot Half", "Keep the bottom half (D)", SelectionClick::Halve(false)),
    ];
    let gap = 6.0;
    let bw = (W - 12.0 - gap * (buttons.len() - 1) as f32) / buttons.len() as f32;
    let by = y + h - 38.0;
    let mouse = Vec2::from(mouse_position());
    let selected = selection.selected();
    for (i, (label, tip, click)) in buttons.into_iter().enumerate() {
        let rect = Rect::new(6.0 + i as f32 * (bw + gap), by, bw, 32.0);
        // Front buttons light up when every selected division is on that front.
        let on = match click {
            SelectionClick::Front(front) => all_on_front(units, selected, front),
            _ => false,
        };
        if ui.toggle_button(rect, label, on) {
            clicked = Some(click);
        }
        if rect.contains(mouse) {
            ui.tooltip(tip, rect);
        }
    }
    clicked
}

/// Days of army strength the logistics graph shows.
const HISTORY_DAYS: usize = 180;
/// Height of each logistics graph.
const GRAPH_H: f32 = 170.0;
/// Color of the stockpile in the Guns and Logistics boxes.
const STOCK_COLOR: Color = Color::new(0.8, 0.6, 0.95, 1.0);

/// The player's army strength (0..=1) once a game day, for the
/// logistics graph. Kept by the client, so it starts when the game is
/// opened (or the player changes country).
#[derive(Default)]
struct StrengthHistory {
    player: Option<CountryId>,
    last_day: Option<(i32, u8, u8)>,
    /// Army strength, 0..=1 of full.
    days: std::collections::VecDeque<f32>,
    /// Stockpile, as a share of the army's full strength.
    stockpile: std::collections::VecDeque<f32>,
}

impl StrengthHistory {
    fn record(
        &mut self,
        player: CountryId,
        date: &hoi6_browser::clock::Date,
        percent: f32,
        stockpile: f32,
    ) {
        if self.player != Some(player) {
            *self = Self {
                player: Some(player),
                ..Self::default()
            };
        }
        let day = (date.year, date.month, date.day);
        if self.last_day == Some(day) {
            // Same day: keep the latest values.
            if let Some(last) = self.days.back_mut() {
                *last = percent;
            }
            if let Some(last) = self.stockpile.back_mut() {
                *last = stockpile;
            }
            return;
        }
        self.last_day = Some(day);
        self.days.push_back(percent);
        self.stockpile.push_back(stockpile);
        if self.days.len() > HISTORY_DAYS {
            self.days.pop_front();
            self.stockpile.pop_front();
        }
    }
}

/// `days` (shares, newest last) as a line, 0% at the bottom and `top` at
/// the top, with a guide line and label every `step`. The percent labels
/// sit in a gutter on the left, so the line never covers them.
fn draw_history_graph(
    rect: Rect,
    days: &std::collections::VecDeque<f32>,
    top: f32,
    step: f32,
    color: Color,
) {
    const GUTTER: f32 = 42.0;
    let plot = Rect::new(rect.x + GUTTER, rect.y, rect.w - GUTTER, rect.h);
    // As dark as the panel's bars.
    draw_rectangle(plot.x, plot.y, plot.w, plot.h, Color::new(0.0, 0.0, 0.0, 0.7));
    let guide = Color::new(1.0, 1.0, 1.0, 0.12);
    let steps = (top / step).round() as u32;
    for k in 0..=steps {
        let level = k as f32 * step;
        let label = &format!("{:.0}%", level * 100.0);
        let gy = plot.y + plot.h * (1.0 - level / top);
        draw_line(plot.x, gy, plot.x + plot.w, gy, 1.0, guide);
        let dims = measure_text(label, None, 16, 1.0);
        let ty = (gy + dims.offset_y / 2.0).clamp(rect.y + dims.offset_y, rect.y + rect.h);
        shadowed_text(label, plot.x - 5.0 - dims.width, ty, 16.0, LIGHTGRAY);
    }
    let step = plot.w / (HISTORY_DAYS - 1) as f32;
    let start = plot.x + plot.w - (days.len().max(1) - 1) as f32 * step;
    let point = |i: usize, p: f32| {
        vec2(start + i as f32 * step, plot.y + plot.h * (1.0 - (p / top).clamp(0.0, 1.0)))
    };
    for (i, pair) in days.iter().collect::<Vec<_>>().windows(2).enumerate() {
        let (a, b) = (point(i, *pair[0]), point(i + 1, *pair[1]));
        draw_line(a.x, a.y, b.x, b.y, 2.0, color);
    }
    let shown = days.len();
    let label = format!("Last {shown} day{}", if shown == 1 { "" } else { "s" });
    let w = measure_text(&label, None, 16, 1.0).width;
    shadowed_text(&label, plot.x + plot.w - w, plot.y + plot.h + 18.0, 16.0, LIGHTGRAY);
}

/// Text with a dark drop shadow, readable over a see-through panel
/// whatever map colour is behind it.
fn shadowed_text(text: &str, x: f32, y: f32, size: f32, color: Color) {
    draw_text(text, x + 1.0, y + 1.0, size, BLACK);
    draw_text(text, x, y, size, color);
}

/// Top right: a button per box, and the one box that is `open`: industry
/// and where it goes (the factories/guns slider), guns and where they go
/// (the reinforce/train slider), logistics (the army's strength), or
/// training (progress, the strength new divisions deploy at and which
/// front they join).
/// Returns the commands for what the player changed.
fn draw_production(
    ui: &mut Ui,
    production: &Production,
    units: &Units,
    map: &Map,
    player: CountryId,
    history: &StrengthHistory,
    open: &mut Option<InfoBox>,
) -> Vec<Command> {
    let mut commands = Vec::new();
    const W: f32 = 420.0;
    let x = screen_width() - W;
    let green = Color::new(0.3, 0.85, 0.3, 1.0);
    let amber = Color::new(0.95, 0.7, 0.2, 1.0);
    // `text` at the left and `value` at the right edge of the panel.
    let row = |text: &str, value: &str, y: f32, color: Color| {
        draw_text(text, x + 10.0, y, 18.0, color);
        let w = measure_text(value, None, 18, 1.0).width;
        draw_text(value, x + W - 10.0 - w, y, 18.0, color);
    };

    // A button per box; one box open at a time, its button again closes it.
    const TABS_H: f32 = 42.0;
    ui.panel(Rect::new(x, 0.0, W, TABS_H));
    let gap = 4.0;
    let tab_w = (W - 12.0 - gap * (InfoBox::ALL.len() - 1) as f32) / InfoBox::ALL.len() as f32;
    for (i, which) in InfoBox::ALL.into_iter().enumerate() {
        let rect = Rect::new(x + 6.0 + i as f32 * (tab_w + gap), 6.0, tab_w, 30.0);
        if ui.toggle_button(rect, which.label(), *open == Some(which)) {
            *open = if *open == Some(which) { None } else { Some(which) };
        }
    }
    let y = TABS_H + 4.0;
    let industry = production.industry(player);
    let guns = production.guns(player);

    // Industry, and how it splits between factories and guns.
    if *open == Some(InfoBox::Industry) {
        const H0: f32 = 270.0;
        ui.panel(Rect::new(x, y, W, H0));
        let blue = Color::new(0.45, 0.7, 1.0, 1.0);
        let red = Color::new(1.0, 0.5, 0.4, 1.0);
        // Where the industry comes from: the land, and the factories on it.
        let from_factories = production.factory_industry(player);
        let count = (from_factories / production::FACTORY_INDUSTRY).round() as u32;
        let plural = if count == 1 { "y" } else { "ies" };
        let group = |title: &str, top: f32, bottom: f32| draw_group(x, W, title, top, bottom);
        group("Industrial Power", y + 32.0, y + 100.0);
        row("Total", &format!("{industry:.1} / day"), y + 48.0, WHITE);
        // Rows with a tooltip: a "(?)" after the label, and lit up while
        // hovered.
        let mouse = Vec2::from(mouse_position());
        let land_row = Rect::new(x + 4.0, y + 55.0, W - 8.0, 22.0);
        let factory_row = Rect::new(x + 4.0, y + 77.0, W - 8.0, 22.0);
        for r in [land_row, factory_row] {
            if r.contains(mouse) {
                draw_rectangle(r.x, r.y, r.w, r.h, Color::new(1.0, 1.0, 1.0, 0.1));
            }
        }
        let help_mark = |label: &str, ty: f32| {
            let lw = measure_text(label, None, 18, 1.0).width;
            draw_text("(?)", x + 10.0 + lw + 6.0, ty, 16.0, Color::new(0.45, 0.7, 1.0, 1.0));
        };
        row("Land", &format!("{:.1} / day", industry - from_factories), y + 70.0, LIGHTGRAY);
        help_mark("Land", y + 70.0);
        if land_row.contains(mouse) {
            let (urban, rural) = production::land_sources(map, player);
            let tip = format!(
                "Urban tiles: {u:.0} / day each\n\
                 Other tiles count by terrain: plains 1,\n\
                 forest and hills 0.5, marsh, desert and\n\
                 mountains 0.2. Rural industry is {r:.0} x the\n\
                 square root of the total, so each extra\n\
                 tile adds less than the one before.\n\
                 \n\
                 Yours: {urban} urban = {:.1} / day,\n\
                 rural {rural:.1} -> {:.1} / day",
                urban as f32 * production::URBAN_INDUSTRY,
                rural.sqrt() * production::RURAL_INDUSTRY,
                u = production::URBAN_INDUSTRY,
                r = production::RURAL_INDUSTRY,
            );
            ui.tooltip(&tip, land_row);
        }
        let factory_label = format!("{count} Factor{plural}");
        row(
            &factory_label,
            &format!("{from_factories:.1} / day"),
            y + 92.0,
            LIGHTGRAY,
        );
        help_mark(&factory_label, y + 92.0);
        if factory_row.contains(mouse) {
            let tip = format!(
                "Each factory adds +{:.0} industry / day.\n\
                 Build them with the Factories share below;\n\
                 they stand on the land, so whoever holds\n\
                 the province gets them.",
                production::FACTORY_INDUSTRY
            );
            ui.tooltip(&tip, factory_row);
        }
        // Where it goes: new factories or guns.
        let factory_share = production.factory_share(player);
        group("Output", y + 144.0, y + 262.0);
        let y = y + 112.0;
        // The split as a two-coloured bar; under each end its share, then
        // what that share produces.
        let new_share = ui.split_slider(
            "factories",
            Rect::new(x + 14.0, y + 44.0, W - 28.0, 6.0),
            factory_share,
            blue,
            red,
        );
        if new_share != factory_share {
            commands.push(Command::SetFactoryShare(new_share));
        }
        row(&format!("Factories {:.0}%", factory_share * 100.0), "", y + 72.0, blue);
        row("", &format!("Guns {:.0}%", (1.0 - factory_share) * 100.0), y + 72.0, red);
        row(&format!("{:.1} / day", industry - guns), "", y + 94.0, blue);
        row("", &format!("{guns:.1} / day"), y + 94.0, red);
        let y = y - 4.0;
        let next = match production.hours_to_next_factory(player) {
            Some(hours) => format!("Next factory in {}", countdown(hours.ceil() as u32)),
            None => "No factories being built".to_owned(),
        };
        row(&next, "", y + 134.0, LIGHTGRAY);
        let fraction = (production.factory_progress(player) / production::FACTORY_COST).clamp(0.0, 1.0);
        let bar = Rect::new(x + 10.0, y + 142.0, W - 20.0, 6.0);
        draw_rectangle(bar.x, bar.y, bar.w, bar.h, Color::new(0.0, 0.0, 0.0, 0.7));
        draw_rectangle(bar.x, bar.y, bar.w * fraction, bar.h, blue);
    }

    // Guns, and how they split between reinforcing and training.
    if *open == Some(InfoBox::Guns) {
        const H1: f32 = 224.0;
        ui.panel(Rect::new(x, y, W, H1));
        draw_group(x, W, "Quota", y + 32.0, y + 138.0);
        draw_group(x, W, "Stockpile", y + 170.0, y + 216.0);
        draw_text(&format!("Total {guns:.1} / day"), x + 10.0, y + 56.0, 18.0, WHITE);
        // The reinforce share goes to damaged divisions, then to the
        // stockpile; with neither needing it, it goes to training too.
        let share = production.reinforce_share(player);
        let (to_divisions, to_stockpile, _) = production.gun_use(player, units);
        let army_full = !units.has_damaged(player);
        let all_full = to_divisions + to_stockpile == 0.0;
        let reinforcing = to_divisions + to_stockpile;
        let percent = format!("{:.0}%", share * 100.0);
        let train_percent = format!("{:.0}%", (1.0 - share) * 100.0);
        let training = format!("{:.1} / day", guns - reinforcing);
        let reinforce_color = if all_full { GRAY } else { green };
        let new_share = ui.split_slider(
            "reinforce",
            Rect::new(x + 14.0, y + 76.0, W - 28.0, 6.0),
            share,
            green,
            amber,
        );
        if new_share != share {
            commands.push(Command::SetReinforceShare(new_share));
        }
        // Under the bar: each end's share, then what it produces. At full
        // strength the split isn't used: the planned numbers are struck
        // through, with what really happens after them.
        let width = |t: &str| measure_text(t, None, 18, 1.0).width;
        // Draws `parts` in a line starting at `px`, striking through the
        // ones marked.
        let draw_parts = |px: f32, ty: f32, parts: &[(&str, bool)], color: Color| {
            let mut cx = px;
            for &(text, strike) in parts {
                draw_text(text, cx, ty, 18.0, color);
                if strike {
                    draw_line(cx - 1.0, ty - 5.0, cx + width(text) + 1.0, ty - 5.0, 1.5, color);
                }
                cx += width(text);
            }
        };
        // `left` from the left edge, `right` ending at the right edge.
        let line = |ty: f32, left: &[(&str, bool)], right: &[(&str, bool)]| {
            draw_parts(x + 10.0, ty, left, reinforce_color);
            let right_w: f32 = right.iter().map(|(t, _)| width(t)).sum();
            draw_parts(x + W - 10.0 - right_w, ty, right, amber);
        };
        let planned_reinforce = format!("{:.1}", guns * share);
        let planned_train = format!("{:.1}", guns * (1.0 - share));
        let actual_reinforce = format!("{reinforcing:.1} / day");
        if all_full {
            line(
                y + 104.0,
                &[("Reinforce ", false), (percent.trim_end_matches('%'), true), (" 0%", false)],
                &[("Train ", false), (train_percent.trim_end_matches('%'), true), (" 100%", false)],
            );
            line(
                y + 126.0,
                &[(&planned_reinforce, true), (" ", false), (&actual_reinforce, false)],
                &[(&planned_train, true), (" ", false), (&training, false)],
            );
            // Why: on the total's line.
            let note = "Army and Stockpile Full";
            let w = width(note);
            draw_text(note, x + W - 10.0 - w, y + 56.0, 18.0, GRAY);
        } else {
            if army_full {
                let note = "Army Full: Stockpiling";
                let w = width(note);
                draw_text(note, x + W - 10.0 - w, y + 56.0, 18.0, GRAY);
            }
            line(
                y + 104.0,
                &[("Reinforce ", false), (&percent, false)],
                &[("Train ", false), (&train_percent, false)],
            );
            line(y + 126.0, &[(&actual_reinforce, false)], &[(&training, false)]);
        }

        // The stockpile: equipment kept back to refill divisions at once.
        // Its slider runs 0..MAX_STOCKPILE_SHARE in 1% steps.
        let stock_share = production.stockpile_share(player);
        let max = production::MAX_STOCKPILE_SHARE;
        let text = format!("Stockpile {:.0}% of Army Strength", stock_share * 100.0);
        let stock_row = Rect::new(x + 4.0, y + 179.0, W - 8.0, 22.0);
        let hovered = stock_row.contains(Vec2::from(mouse_position()));
        if hovered {
            draw_rectangle(stock_row.x, stock_row.y, stock_row.w, stock_row.h, Color::new(1.0, 1.0, 1.0, 0.1));
        }
        row(&text, "", y + 194.0, STOCK_COLOR);
        let text_w = measure_text(&text, None, 18, 1.0).width;
        draw_text("(?)", x + 10.0 + text_w + 6.0, y + 194.0, 16.0, Color::new(0.45, 0.7, 1.0, 1.0));
        if hovered {
            let tip = format!(
                "Equipment kept in reserve, as a share of your\n\
                 army's full strength.\n\
                 \n\
                 Damaged divisions are refilled from it first,\n\
                 then from new guns. Either way, a division takes\n\
                 in at most {:.0} strength per hour in total.\n\
                 It fills up from whatever of the Reinforce share\n\
                 the divisions can't take in.\n\
                 Lowering it keeps what is already stockpiled;\n\
                 the extra is not put into training.",
                production::REINFORCE_PER_HOUR,
            );
            ui.tooltip(&tip, stock_row);
        }
        let track = stock_share / max;
        let new_track = ui.split_slider(
            "stockpile",
            Rect::new(x + 14.0, y + 204.0, W - 28.0, 6.0),
            track,
            STOCK_COLOR,
            Color::new(0.0, 0.0, 0.0, 0.7),
        );
        if new_track != track {
            let new_share = (new_track * max * 100.0).round() / 100.0;
            if new_share != stock_share {
                commands.push(Command::SetStockpileShare(new_share));
            }
        }
    }

    // Logistics: how far the army is from full strength, and how long
    // until it is.
    if *open == Some(InfoBox::Logistics) {
        // Two groups laid out the same way: a status line with a figure on
        // the right, a bar, and the last days as a graph.
        const SECTION_H: f32 = 50.0 + GRAPH_H + 26.0;
        const H_ARMY: f32 = 32.0 + SECTION_H + 32.0 + SECTION_H + 8.0;
        ui.panel(Rect::new(x, y, W, H_ARMY));
        let section = |title: &str,
                       top: f32,
                       text: &str,
                       figure: &str,
                       fill: f32,
                       days: &std::collections::VecDeque<f32>,
                       graph_top: f32,
                       step: f32,
                       color: Color| {
            draw_group(x, W, title, top, top + SECTION_H);
            row(text, figure, top + 24.0, LIGHTGRAY);
            let bar = Rect::new(x + 10.0, top + 32.0, W - 20.0, 6.0);
            draw_rectangle(bar.x, bar.y, bar.w, bar.h, Color::new(0.0, 0.0, 0.0, 0.7));
            draw_rectangle(bar.x, bar.y, bar.w * fill.clamp(0.0, 1.0), bar.h, color);
            let graph = Rect::new(x + 10.0, top + 50.0, W - 20.0, GRAPH_H);
            draw_history_graph(graph, days, graph_top, step, color);
        };

        // Army strength: how far from full, and how long until it is.
        let (have, full) = units.army_strength(player);
        let text = match production.hours_to_full(player, units) {
            Some(0.0) => "Fully reinforced".to_owned(),
            Some(hours) => format!("Fully reinforced in {}", countdown(hours.ceil() as u32)),
            None => "Not being reinforced".to_owned(),
        };
        let percent = if full > 0.0 { have / full } else { 1.0 };
        let figure = format!("{have:.1} / {full:.1}");
        let top = y + 32.0;
        section("Army Strength", top, &text, &figure, percent, &history.days, 1.0, 0.1, green);

        // The stockpile: how much against its target, as a share of the
        // army's full strength.
        let stock = production.stockpile(player);
        let target = production.stockpile_target(player, units);
        let share = if full > 0.0 { stock / full } else { 0.0 };
        let text = match production.hours_to_stockpile_full(player, units) {
            Some(0.0) => "Full".to_owned(),
            Some(hours) => format!("Full in {}", countdown(hours.ceil() as u32)),
            None => "Not filling".to_owned(),
        };
        let figure = format!("{stock:.1} / {target:.1}");
        let fill = if target > 0.0 { stock / target } else { 0.0 };
        // Up to the largest target, or higher if it holds more than that.
        let peak = history.stockpile.iter().copied().fold(share, f32::max);
        let graph_top = (peak.max(production::MAX_STOCKPILE_SHARE) / 0.02).ceil() * 0.02;
        let top = top + SECTION_H + 32.0;
        section("Stockpile", top, &text, &figure, fill, &history.stockpile, graph_top, 0.02, STOCK_COLOR);
    }

    // Train units: the next division.
    if *open == Some(InfoBox::TrainUnits) {
        const H2: f32 = 120.0;
        ui.panel(Rect::new(x, y, W, H2));
        let status = match production.hours_to_next(player, units) {
            Some(hours) => format!("Next division in {:.0} d", (hours / 24.0).ceil()),
            None => "No industry".to_owned(),
        };
        draw_text(&status, x + 10.0, y + 24.0, 18.0, LIGHTGRAY);
        let fraction = (production.progress(player) / production.division_cost(player)).clamp(0.0, 1.0);
        let bar = Rect::new(x + 10.0, y + 32.0, W - 20.0, 6.0);
        draw_rectangle(bar.x, bar.y, bar.w, bar.h, Color::new(0.0, 0.0, 0.0, 0.7));
        draw_rectangle(bar.x, bar.y, bar.w * fraction, bar.h, amber);

        // How equipped new divisions are when deployed: the slider's track
        // runs from the minimum to full, in steps of 5%.
        let deploy = production.deploy_strength(player);
        let min = production::MIN_DEPLOY_STRENGTH;
        let text = format!("Deploy new divisions at {:.0}% strength", deploy * 100.0);
        draw_text(&text, x + 10.0, y + 58.0, 18.0, LIGHTGRAY);
        let track = (deploy - min) / (1.0 - min);
        let new_track = ui.slider("deploy", Rect::new(x + 14.0, y + 68.0, W - 28.0, 6.0), track);
        if new_track != track {
            let new_deploy = ((min + new_track * (1.0 - min)) * 20.0).round() / 20.0;
            if new_deploy != deploy {
                commands.push(Command::SetDeployStrength(new_deploy));
            }
        }

        // Which front newly trained divisions join: the one set up last;
        // click to switch between attacking and holding it.
        let front = production.new_front(player);
        let kind = if front == Front::Attack { "Atk" } else { "Def" };
        let against = match production.new_front_against(player) {
            Some(c) => map.country(c).name.as_str(),
            None => "All Enemies",
        };
        let label = format!("New Divisions: Front {kind} vs {against}");
        let button = Rect::new(x + 10.0, y + 84.0, W - 20.0, 28.0);
        if button.contains(Vec2::from(mouse_position())) {
            ui.tooltip("Joins the front you set up last; click: Atk/Def", button);
        }
        if ui.button(button, &label) {
            let other = if front == Front::Attack {
                Front::Hold
            } else {
                Front::Attack
            };
            commands.push(Command::SetNewFront(other));
        }
    }
    commands
}

/// A group in a right-hand box: a centred heading, and a darker box from
/// `top` to `bottom` for its rows.
fn draw_group(x: f32, w: f32, title: &str, top: f32, bottom: f32) {
    let tw = measure_text(title, None, 20, 1.0).width;
    draw_text(title, x + (w - tw) / 2.0, top - 8.0, 20.0, YELLOW);
    let rect = Rect::new(x + 4.0, top, w - 8.0, bottom - top);
    draw_rectangle(rect.x, rect.y, rect.w, rect.h, Color::new(0.0, 0.0, 0.0, 0.35));
    draw_rectangle_lines(rect.x, rect.y, rect.w, rect.h, 1.0, Color::new(1.0, 1.0, 1.0, 0.15));
}

/// The boxes under the right-hand buttons.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InfoBox {
    Industry,
    Guns,
    Logistics,
    TrainUnits,
}

impl InfoBox {
    const ALL: [InfoBox; 4] = [Self::Industry, Self::Guns, Self::Logistics, Self::TrainUnits];

    fn label(self) -> &'static str {
        match self {
            Self::Industry => "Industry",
            Self::Guns => "Guns",
            Self::Logistics => "Logistics",
            Self::TrainUnits => "Training",
        }
    }
}

/// Bottom-center panel about another country. Returns true when the
/// player clicks "Declare war".
fn draw_country_panel(
    ui: &mut Ui,
    game: &Game,
    player: CountryId,
    other: CountryId,
) -> Option<Command> {
    let (map, diplomacy) = (&game.map, &game.diplomacy);
    // A war this country declared on the player, still counting down,
    // gets a line of its own.
    let incoming = diplomacy.war_countdown(other, player);
    const W: f32 = 380.0;
    // Extra height: the estimates and army lines, and the countdown's.
    let line = 48.0 + if incoming.is_some() { 24.0 } else { 0.0 };
    let h = 140.0 + line;
    let x = (screen_width() - W) / 2.0;
    let y = screen_height() - h - 20.0;
    ui.panel(Rect::new(x, y, W, h));
    let c = map.country(other);
    draw_rectangle(x + 16.0, y + 16.0, 26.0, 26.0, c.color);
    draw_rectangle_lines(x + 16.0, y + 16.0, 26.0, 26.0, 1.0, WHITE);
    draw_text(&c.name, x + 54.0, y + 38.0, 26.0, WHITE);
    let mut provinces = format!("{} provinces", map.province_count(other));
    if game.players.contains(&other) {
        provinces.push_str("   played by a person");
    }
    draw_text(&provinces, x + 16.0, y + 64.0, 18.0, LIGHTGRAY);
    // Factories: an estimate (see `Production::factory_estimate`).
    let date = &game.clock.date;
    let month = date.year * 12 + i32::from(date.month);
    let estimate = game.production.factory_estimate(map, player, other, month);
    let industry = game.production.industry_estimate(map, player, other, month);
    let plural = if estimate == 1 { "y" } else { "ies" };
    let text = format!("Estimated: ~{estimate} factor{plural}, ~{industry:.0} industry/day");
    draw_text(&text, x + 16.0, y + 88.0, 18.0, Color::new(0.45, 0.7, 1.0, 1.0));
    // The army: exact, since every division is on the map for all to see.
    let army = |country: CountryId| {
        let count = game.units.iter().filter(|d| d.owner == country).count();
        let (have, full) = game.units.army_strength(country);
        (count, if full > 0.0 { have / full } else { 0.0 })
    };
    let (theirs, strength) = army(other);
    let (ours, _) = army(player);
    let plural = if theirs == 1 { "" } else { "s" };
    let text = if theirs == 0 {
        format!("Army: none (you: {ours})")
    } else {
        format!(
            "Army: {theirs} division{plural} at {:.0}% strength (you: {ours})",
            strength * 100.0
        )
    };
    draw_text(&text, x + 16.0, y + 112.0, 18.0, Color::new(0.95, 0.75, 0.35, 1.0));

    // Who else this country fights; a war with the player is shown below.
    let red = Color::new(1.0, 0.4, 0.35, 1.0);
    let at_war_with_player = diplomacy.at_war(player, other);
    let enemies: Vec<&str> = diplomacy
        .enemies(other)
        .filter(|&e| e != player)
        .map(|e| map.country(e).name.as_str())
        .collect();
    let (wars, color) = match (enemies.is_empty(), at_war_with_player) {
        (true, false) => ("At peace".to_owned(), LIGHTGRAY),
        (true, true) => ("No other wars".to_owned(), LIGHTGRAY),
        (false, false) => (fit_list("At war with: ", &enemies, W - 32.0, 18), red),
        (false, true) => (fit_list("Also at war with: ", &enemies, W - 32.0, 18), red),
    };
    draw_text(&wars, x + 16.0, y + 136.0, 18.0, color);
    if let Some(hours) = incoming {
        let text = format!("Declared war on you: starts in {}", countdown(hours));
        draw_text(&text, x + 16.0, y + 160.0, 18.0, red);
    }

    let y = y + line;
    let button = Rect::new(x + 16.0, y + 100.0, W - 32.0, 30.0);
    if at_war_with_player {
        draw_text("At war with you", x + 16.0, y + 122.0, 24.0, red);
        None
    } else if let Some(hours) = diplomacy.war_countdown(player, other) {
        let label = title_case(&format!("War in {}: call off", countdown(hours)));
        ui.button(button, &label).then_some(Command::CancelWar(other))
    } else {
        let label = title_case(&format!("Declare war (starts in {})", countdown(WAR_DELAY_HOURS)));
        ui.button(button, &label).then_some(Command::DeclareWar(other))
    }
}

/// `text` in title case for a button: every word capitalized except
/// short connecting words and units ("in", "h", ...).
fn title_case(text: &str) -> String {
    const SMALL: [&str; 13] = [
        "a", "an", "and", "as", "at", "for", "in", "of", "on", "the", "to", "with", "h",
    ];
    text.split(' ')
        .enumerate()
        .map(|(i, word)| {
            let bare = word.trim_start_matches(|c: char| !c.is_alphanumeric());
            if i > 0 && SMALL.contains(&bare) {
                return word.to_owned();
            }
            let mut out = String::with_capacity(word.len());
            let mut done = false;
            for c in word.chars() {
                if !done && c.is_alphabetic() {
                    out.extend(c.to_uppercase());
                    done = true;
                } else {
                    out.push(c);
                }
            }
            out
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Game hours left as "3 days" or, under a day, "5 h".
fn countdown(hours: u32) -> String {
    match hours.div_ceil(24) {
        _ if hours < 24 => format!("{hours} h"),
        1 => "1 day".to_owned(),
        days => format!("{days} days"),
    }
}

/// `prefix` and then `names` joined with commas, cut short with "+N more"
/// if it would be wider than `max_width` at text size `size`.
fn fit_list(prefix: &str, names: &[&str], max_width: f32, size: u16) -> String {
    let width = |s: &str| measure_text(s, None, size, 1.0).width;
    let full = format!("{prefix}{}", names.join(", "));
    if width(&full) <= max_width {
        return full;
    }
    for shown in (1..names.len()).rev() {
        let s = format!(
            "{prefix}{}  +{} more",
            names[..shown].join(", "),
            names.len() - shown
        );
        if width(&s) <= max_width {
            return s;
        }
    }
    format!("{prefix}{} countries", names.len())
}

/// What the start screen chose.
enum Start {
    /// Single player on `SCENARIOS[index]`.
    Local(usize),
    Multiplayer,
}

/// The start screen, shown before anything else: single player (then its
/// map) or multiplayer. Runs its own frames until the player picks.
async fn choose_start(ui: &mut Ui) -> Start {
    // Back from a game or the multiplayer screens: the server may have
    // gone down meanwhile.
    net::check_server();
    // Picking a single player map, after choosing single player.
    let mut choosing_map = false;
    loop {
        // Acted on after the frame, so the click doesn't also land on
        // what comes next.
        let mut start = None;
        ui.begin_frame();
        clear_background(Color::from_rgba(20, 30, 45, 255));
        // Loaded from the saved copy with the server down (see
        // web/sw.js): single player only.
        let down = net::server_up() == Some(false);
        if down {
            draw_server_down_banner("You can still play single player");
        }
        if choosing_map {
            let mut rows: Vec<(String, String)> = SCENARIOS
                .iter()
                .map(|s| {
                    let detail =
                        format!("{}  -  starts {}", s.description, s.start.day_month_year());
                    (s.name.to_owned(), detail)
                })
                .collect();
            rows.push(("Back".to_owned(), String::new()));
            match draw_menu(ui, "Choose a map", &rows, None) {
                Some(i) if i < SCENARIOS.len() => start = Some(Start::Local(i)),
                Some(_) => choosing_map = false,
                None => {}
            }
        } else {
            let multiplayer = if down {
                "Unavailable while the server is down"
            } else {
                "Join the game on this server"
            };
            let rows = [
                ("Single Player".to_owned(), "Play against the AI".to_owned()),
                ("Multiplayer".to_owned(), multiplayer.to_owned()),
            ];
            match draw_menu_with_disabled(ui, "Salient", &rows, None, down.then_some(1)) {
                Some(0) => choosing_map = true,
                Some(_) => start = Some(Start::Multiplayer),
                None => {}
            }
        }
        next_frame().await;
        if let Some(start) = start {
            return start;
        }
    }
}

/// Connects to the server and waits until there is a game, letting the
/// host choose its map. Returns our copy of the game, or `None` if the
/// player went back.
async fn join_multiplayer(ui: &mut Ui) -> Option<(Game, You)> {
    net::connect();
    let mut host = None;
    let mut hello_sent = false;
    let mut outdated = false;
    // Whether the server was checked after the connection closed.
    let mut checked = false;
    loop {
        // Set by Back; acted on after the frame, so the click doesn't
        // also land on the menu shown next.
        let mut leave = false;
        // First thing once connected: which version this page runs.
        if !hello_sent && net::state() == NetState::Open {
            net::send(&protocol::encode(&protocol::version()));
            hello_sent = true;
        }
        while let Some(bytes) = net::recv() {
            match protocol::decode(&bytes) {
                Some(ServerMsg::Outdated) => outdated = true,
                Some(ServerMsg::Lobby { host: h }) => host = Some(h),
                Some(ServerMsg::State(snapshot)) => {
                    let you = snapshot.you;
                    return Some((snapshot.into_game(), you));
                }
                None => {}
            }
        }
        ui.begin_frame();
        clear_background(Color::from_rgba(20, 30, 45, 255));
        // Which build this is: the browser and the server must match.
        let hash = format!("Multiplayer Version: {:016x}", protocol::version());
        let width = measure_text(&hash, None, 18, 1.0).width;
        let x = ((screen_width() - width) / 2.0).round();
        draw_text(&hash, x, screen_height() - 20.0, 18.0, GRAY);
        let back = [("Back".to_owned(), String::new())];
        let state = net::state();
        if outdated {
            let note = "The server runs another version: reload the page";
            if draw_menu(ui, "This page is out of date", &back, Some(note)).is_some() {
                net::disconnect();
                leave = true;
            }
        } else if state == NetState::Closed {
            if !checked {
                // Is it the server, or just this connection?
                net::check_server();
                checked = true;
            }
            if net::server_up() == Some(false) {
                draw_server_down_banner("Go back to play single player");
            }
            if draw_menu(ui, "Can't reach the multiplayer server", &back, None).is_some() {
                leave = true;
            }
        } else if host == Some(true) {
            let mut rows: Vec<(String, String)> = SCENARIOS
                .iter()
                .map(|s| (s.name.to_owned(), s.description.to_owned()))
                .collect();
            rows.push(back[0].clone());
            let note = "You are the host: you choose the map and set the speed";
            match draw_menu(ui, "Choose a map for everyone", &rows, Some(note)) {
                Some(i) if i < SCENARIOS.len() => {
                    net::send(&protocol::encode(&ClientMsg::ChooseMap(i)));
                }
                Some(_) => {
                    // Leaving lets the server pass hosting to someone else.
                    net::disconnect();
                    leave = true;
                }
                None => {}
            }
        } else {
            let title = if host.is_some() {
                "Waiting for the host to choose a map"
            } else {
                "Connecting..."
            };
            if draw_menu(ui, title, &back, None).is_some() {
                net::disconnect();
                leave = true;
            }
        }
        next_frame().await;
        if leave {
            return None;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuChoice {
    Resume,
    Debug,
    Exit,
}

/// The menu Escape opens, over `background` (the game as it was). Escape
/// again resumes. `debug`: whether to offer the debug menu.
async fn escape_menu(ui: &mut Ui, background: &Texture2D, debug: bool) -> MenuChoice {
    let mut choices = vec![("Resume", MenuChoice::Resume)];
    if debug {
        choices.push(("Debug", MenuChoice::Debug));
    }
    choices.push(("Exit to Main Menu", MenuChoice::Exit));
    let rows: Vec<(String, String)> = choices
        .iter()
        .map(|(label, _)| ((*label).to_owned(), String::new()))
        .collect();
    loop {
        ui.begin_frame();
        clear_background(BLACK);
        draw_texture_ex(
            background,
            0.0,
            0.0,
            WHITE,
            DrawTextureParams {
                dest_size: Some(vec2(screen_width(), screen_height())),
                // Screen grabs come out upside down.
                flip_y: true,
                ..Default::default()
            },
        );
        draw_rectangle(0.0, 0.0, screen_width(), screen_height(), Color::new(0.0, 0.0, 0.0, 0.5));
        let choice = match draw_menu(ui, "Menu", &rows, None) {
            Some(i) => Some(choices[i].1),
            None => is_key_pressed(KeyCode::Escape).then_some(MenuChoice::Resume),
        };
        if let Some(i) = choices.iter().position(|&(_, c)| c == MenuChoice::Debug) {
            let row = menu_row(rows.len(), false, i);
            if row.contains(Vec2::from(mouse_position())) {
                ui.tooltip("Keybind: `", row);
            }
        }
        ui.end_frame();
        next_frame().await;
        // Returned after the frame, so the click or key isn't seen twice.
        if let Some(choice) = choice {
            return choice;
        }
    }
}

/// A red strip across the top of the screen saying the server is down,
/// with `hint` (what the player can still do) below.
fn draw_server_down_banner(hint: &str) {
    const H: f32 = 76.0;
    let w = screen_width();
    draw_rectangle(0.0, 0.0, w, H, Color::new(0.6, 0.12, 0.1, 1.0));
    draw_rectangle(0.0, H - 3.0, w, 3.0, Color::new(1.0, 0.45, 0.3, 1.0));
    let centered = |text: &str, size: u16, y: f32, color: Color| {
        let width = measure_text(text, None, size, 1.0).width;
        draw_text(text, ((w - width) / 2.0).round(), y, f32::from(size), color);
    };
    centered("The server is down", 30, 34.0, WHITE);
    centered(hint, 20, 60.0, Color::new(1.0, 0.85, 0.8, 1.0));
}

/// A centered panel with a title, an optional note, and a button per row
/// (name, detail). Returns the clicked row.
fn draw_menu(
    ui: &mut Ui,
    title: &str,
    rows: &[(String, String)],
    note: Option<&str>,
) -> Option<usize> {
    draw_menu_with_disabled(ui, title, rows, note, None)
}

/// [`draw_menu`] with row `disabled` (if any) grayed out and not clickable.
fn draw_menu_with_disabled(
    ui: &mut Ui,
    title: &str,
    rows: &[(String, String)],
    note: Option<&str>,
    disabled: Option<usize>,
) -> Option<usize> {
    let panel = menu_panel(rows.len(), note.is_some());
    let (x, y) = (panel.x, panel.y);
    ui.panel(panel);
    let title = title_case(title);
    let title_x = (x + (panel.w - measure_text(&title, None, 30, 1.0).width) / 2.0).round();
    draw_text(&title, title_x, y + 44.0, 30.0, YELLOW);
    if let Some(note) = note {
        let note_x = (x + (panel.w - measure_text(note, None, 18, 1.0).width) / 2.0).round();
        draw_text(note, note_x, y + 76.0, 18.0, LIGHTGRAY);
    }
    let mut chosen = None;
    for (i, (name, detail)) in rows.iter().enumerate() {
        let row = menu_row(rows.len(), note.is_some(), i);
        let off = disabled == Some(i);
        if off {
            ui.disabled_button(row);
        } else if ui.button(row, "") {
            chosen = Some(i);
        }
        let (name_color, detail_color) = if off { (GRAY, GRAY) } else { (WHITE, LIGHTGRAY) };
        let name_y = if detail.is_empty() { 40.0 } else { 28.0 };
        draw_text(&title_case(name), row.x + 16.0, row.y + name_y, 24.0, name_color);
        draw_text(&title_case(detail), row.x + 16.0, row.y + 50.0, 18.0, detail_color);
    }
    chosen
}

const MENU_W: f32 = 520.0;
const MENU_ROW_H: f32 = 64.0;

/// Where [`draw_menu`] puts its panel, for `rows` rows and maybe a note.
fn menu_panel(rows: usize, note: bool) -> Rect {
    let note_h = if note { 28.0 } else { 0.0 };
    let h = 70.0 + note_h + rows as f32 * (MENU_ROW_H + 10.0) + 10.0;
    let x = (screen_width() - MENU_W) / 2.0;
    let y = (screen_height() - h) / 2.0;
    Rect::new(x, y, MENU_W, h)
}

/// Where [`draw_menu`] puts row `i` of `rows`.
fn menu_row(rows: usize, note: bool, i: usize) -> Rect {
    let panel = menu_panel(rows, note);
    let note_h = if note { 28.0 } else { 0.0 };
    Rect::new(
        panel.x + 20.0,
        panel.y + 70.0 + note_h + i as f32 * (MENU_ROW_H + 10.0),
        MENU_W - 40.0,
        MENU_ROW_H,
    )
}

/// Bottom panel for picking a country. Returns the country once confirmed;
/// countries other people play (`taken`) can't be picked.
fn draw_country_picker(
    ui: &mut Ui,
    map: &Map,
    candidate: Option<CountryId>,
    taken: impl Fn(CountryId) -> bool,
) -> Option<CountryId> {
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

    if taken(id) {
        let note = "Another player plays this country";
        draw_text(note, x + 20.0, y + 108.0, 22.0, ORANGE);
        return None;
    }
    let clicked = ui.button(
        Rect::new(x + 20.0, y + 84.0, W - 40.0, 34.0),
        &format!("Play as {}  (Enter)", c.name),
    );
    (clicked || is_key_pressed(KeyCode::Enter)).then_some(id)
}

/// `controls`: whether this player may pause and change the speed; if so
/// it shows buttons for that and returns the commands clicked.
fn draw_clock(ui: &mut Ui, clock: &Clock, controls: bool) -> Vec<Command> {
    const W: f32 = 380.0;
    let x = ((screen_width() - W) / 2.0).round();
    ui.panel(Rect::new(x, 0.0, W, 108.0));
    draw_text(&clock.date.to_string(), x + 10.0, 26.0, 24.0, WHITE);

    if clock.paused {
        draw_text("PAUSED", x + W - 74.0, 26.0, 20.0, ORANGE);
    }
    let mut commands = Vec::new();
    // Pause, then a button per speed; hovering one shows how fast it runs.
    let y = 42.0;
    let mouse = Vec2::from(mouse_position());
    let pause = Rect::new(x + 10.0, y, 52.0, 32.0);
    let (label, tip) = if clock.paused {
        (">", "Unpause (Space)")
    } else {
        ("||", "Pause (Space)")
    };
    if controls {
        if ui.button(pause, label) {
            commands.push(Command::TogglePause);
        }
        if pause.contains(mouse) {
            ui.tooltip(tip, pause);
        }
    }
    let (bw, gap) = (38.0, 6.0);
    for speed in 1..=clock::MAIN_SPEEDS {
        let rect = Rect::new(
            pause.right() + gap + f32::from(speed - 1) * (bw + gap),
            y,
            bw,
            32.0,
        );
        let on = speed == clock.speed;
        let label = speed.to_string();
        if controls && ui.toggle_button(rect, &label, on) {
            commands.push(Command::SetSpeed(speed));
        }
        if !controls && on {
            draw_text(&format!("Speed {speed}"), x + 10.0, y + 22.0, 20.0, GREEN);
        }
        if controls && rect.contains(mouse) {
            let day = clock::format_day_length(clock::seconds_per_day_at(speed));
            ui.tooltip(&format!("1 day = {day} (+/-)"), rect);
        }
    }
    if !controls {
        draw_text("Host sets speed", x + W - 124.0, y + 22.0, 16.0, GRAY);
    }
    // The current day length, also for debug speeds that have no button.
    let day = clock::format_day_length(clock.seconds_per_day());
    draw_text(&format!("1 day = {day}"), x + 10.0, 98.0, 18.0, LIGHTGRAY);
    if clock.speed > clock::MAIN_SPEEDS {
        let text = format!("Debug speed {}", clock.speed);
        draw_text(&text, x + W - 130.0, 98.0, 18.0, DEBUG_COLOR);
    }
    commands
}

enum GameOverChoice {
    AnotherCountry,
    MainMenu,
}

/// Spectating after losing all land: a panel at the bottom to play on as
/// another country (single player, `local`, only) or go back to the main
/// menu.
fn draw_spectating(ui: &mut Ui, map: &Map, was: CountryId, local: bool) -> Option<GameOverChoice> {
    const W: f32 = 420.0;
    let mut choices = vec![("Main Menu", GameOverChoice::MainMenu)];
    if local {
        choices.insert(0, ("Play As Another Country", GameOverChoice::AnotherCountry));
    }
    let h = 78.0 + choices.len() as f32 * 44.0;
    let x = ((screen_width() - W) / 2.0).round();
    let y = (screen_height() - h - 20.0).round();
    ui.panel(Rect::new(x, y, W, h));
    draw_text("Game Over", x + 20.0, y + 34.0, 30.0, ORANGE);
    let text = format!("{} has lost all its land", map.country(was).name);
    draw_text(&text, x + 20.0, y + 62.0, 20.0, LIGHTGRAY);
    button_column(ui, Rect::new(x + 20.0, y + 76.0, W - 40.0, 34.0), choices)
}

/// Buttons stacked downward from `first`, 10 pixels apart; returns the
/// clicked one's value.
fn button_column<T>(ui: &mut Ui, first: Rect, choices: Vec<(&str, T)>) -> Option<T> {
    let mut clicked = None;
    for (i, (label, value)) in choices.into_iter().enumerate() {
        let rect = Rect::new(first.x, first.y + i as f32 * (first.h + 10.0), first.w, first.h);
        if ui.button(rect, label) {
            clicked = Some(value);
        }
    }
    clicked
}

/// Purple, for debug-only things.
const DEBUG_COLOR: Color = Color::new(0.75, 0.55, 1.0, 1.0);

enum DebugAction {
    SwitchCountry,
    SetSpeed(u8),
}

/// The single-player debug menu, below the clock.
fn draw_debug_menu(ui: &mut Ui, clock: &Clock) -> Option<DebugAction> {
    const W: f32 = 380.0;
    let x = ((screen_width() - W) / 2.0).round();
    let top = 114.0;
    ui.panel(Rect::new(x, top, W, 140.0));
    draw_text("Debug", x + 10.0, top + 24.0, 22.0, DEBUG_COLOR);
    draw_text("Close: `", x + W - 78.0, top + 24.0, 16.0, GRAY);
    let mut action = None;
    let switch = Rect::new(x + 10.0, top + 36.0, W - 20.0, 32.0);
    if ui.button(switch, "Take Control Of Another Country") {
        action = Some(DebugAction::SwitchCountry);
    }
    draw_text("Speed", x + 10.0, top + 94.0, 18.0, LIGHTGRAY);
    let mouse = Vec2::from(mouse_position());
    let (bw, gap) = (32.0, 4.0);
    for speed in 1..=clock::SPEEDS {
        let rect = Rect::new(
            x + 10.0 + f32::from(speed - 1) * (bw + gap),
            top + 100.0,
            bw,
            30.0,
        );
        if ui.toggle_button(rect, &speed.to_string(), speed == clock.speed) {
            action = Some(DebugAction::SetSpeed(speed));
        }
        if rect.contains(mouse) {
            let day = clock::format_day_length(clock::seconds_per_day_at(speed));
            ui.tooltip(&format!("1 day = {day}"), rect);
        }
    }
    action
}

/// Banner across the top when the multiplayer connection is lost.
fn draw_disconnected(ui: &mut Ui) {
    const W: f32 = 520.0;
    let x = (screen_width() - W) / 2.0;
    let y = screen_height() / 2.0 - 40.0;
    ui.panel(Rect::new(x, y, W, 80.0));
    draw_text(
        "Disconnected from the server",
        x + 20.0,
        y + 36.0,
        28.0,
        ORANGE,
    );
    draw_text(
        "Reload the page to join again",
        x + 20.0,
        y + 62.0,
        18.0,
        LIGHTGRAY,
    );
}
