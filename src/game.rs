//! A whole running game: everything that changes while playing, and the
//! commands players change it with. Single player runs one in the
//! browser; in multiplayer the server runs it and browsers keep a copy.

use serde::{Deserialize, Serialize};

use crate::ai;
use crate::clock::Clock;
use crate::diplomacy::Diplomacy;
use crate::hex::HexCoord;
use crate::map::{CountryId, Map};
use crate::production::Production;
use crate::scenario::SCENARIOS;
use crate::units::{self, DivisionId, Front, Units};

/// Something a player does. Each applies to the player's own country and
/// divisions only (see `Game::apply`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Command {
    /// Walk to `target`, or with `append` add it after the current route.
    /// Takes the divisions off the front.
    Move {
        ids: Vec<DivisionId>,
        target: HexCoord,
        append: bool,
    },
    /// Attack the neighbouring province `target` without moving in.
    Attack {
        ids: Vec<DivisionId>,
        target: HexCoord,
    },
    /// Stop and stay, off the front.
    Halt {
        ids: Vec<DivisionId>,
    },
    /// Hand divisions to the front along the border with `against`
    /// (`None`: every enemy).
    SetFront {
        ids: Vec<DivisionId>,
        front: Front,
        against: Option<CountryId>,
    },
    SetReinforceShare(f32),
    /// Share of industry spent on factories; the rest makes guns.
    SetFactoryShare(f32),
    /// Share of full strength new divisions are deployed at.
    SetDeployStrength(f32),
    SetNewFront(Front),
    /// Declare war: it starts after [`crate::diplomacy::WAR_DELAY_HOURS`].
    DeclareWar(CountryId),
    /// Call off a declared war that hasn't started yet.
    CancelWar(CountryId),
    TogglePause,
    Faster,
    Slower,
    /// Set the speed directly (1..=`clock::SPEEDS`).
    SetSpeed(u8),
    /// Share of the army's full strength to keep in the stockpile.
    SetStockpileShare(f32),
}

impl Command {
    /// Pause and speed: in multiplayer only the host may use these.
    pub fn is_clock(&self) -> bool {
        matches!(
            self,
            Self::TogglePause | Self::Faster | Self::Slower | Self::SetSpeed(_)
        )
    }
}

pub struct Game {
    /// Index into `SCENARIOS`.
    pub scenario: usize,
    pub map: Map,
    pub units: Units,
    pub production: Production,
    pub diplomacy: Diplomacy,
    pub clock: Clock,
    /// Countries people play; the AI only moves their front divisions.
    pub players: Vec<CountryId>,
    hours_until_ai: u32,
}

impl Game {
    /// A fresh game on `SCENARIOS[scenario]`, paused at its start date.
    pub fn new(scenario: usize) -> Self {
        let s = &SCENARIOS[scenario];
        let map = Map::parse(s.data).expect("bundled map is valid");
        let mut production = Production::new(&map);
        // A different factory placement every game.
        production.seed((macroquad::miniquad::date::now() * 1000.0) as u64);
        Self {
            scenario,
            units: Units::spawn_initial(&map),
            production,
            diplomacy: Diplomacy::default(),
            clock: Clock::new(s.start),
            players: Vec::new(),
            hours_until_ai: 0,
            map,
        }
    }

    /// Carries out `command` for the player of `country`. Divisions that
    /// aren't `country`'s are left alone.
    pub fn apply(&mut self, country: CountryId, command: Command) {
        match command {
            Command::Move {
                ids,
                target,
                append,
            } => {
                // Divisions keep their front; the front AI leaves them be
                // until they get there (see `Division::manual`).
                for id in self.own(country, ids) {
                    let ordered = if append {
                        self.units
                            .order_move_append(&self.map, &self.diplomacy, id, target)
                    } else {
                        self.units
                            .order_move(&self.map, &self.diplomacy, id, target)
                    };
                    if ordered {
                        self.units.set_manual(id);
                    }
                }
            }
            Command::Attack { ids, target } => {
                for id in self.own(country, ids) {
                    if self.units.order_attack(&self.diplomacy, id, target) {
                        self.units.set_manual(id);
                    }
                }
            }
            Command::Halt { ids } => {
                for id in self.own(country, ids) {
                    self.units.halt(id);
                }
            }
            Command::SetFront { ids, front, against } => {
                let against = against.filter(|&c| c != country);
                let ids = self.own(country, ids);
                if !ids.is_empty() {
                    self.production.follow_front(country, front, against);
                }
                for id in ids {
                    self.units.set_front_against(id, front, against);
                }
            }
            Command::SetReinforceShare(share) => {
                if share.is_finite() {
                    self.production
                        .set_reinforce_share(country, share.clamp(0.0, 1.0));
                }
            }
            Command::SetFactoryShare(share) => {
                if share.is_finite() {
                    self.production.set_factory_share(country, share);
                }
            }
            Command::SetStockpileShare(share) => {
                self.production.set_stockpile_share(country, share);
            }
            Command::SetDeployStrength(share) => {
                if share.is_finite() {
                    self.production.set_deploy_strength(country, share);
                }
            }
            Command::SetNewFront(front) => self.production.set_new_front(country, front),
            Command::DeclareWar(target) => {
                if target.index() < self.map.countries().count() {
                    self.diplomacy.declare_war_later(country, target);
                }
            }
            Command::CancelWar(target) => self.diplomacy.cancel_war(country, target),
            Command::TogglePause => self.clock.toggle_pause(),
            Command::Faster => self.clock.faster(),
            Command::Slower => self.clock.slower(),
            Command::SetSpeed(speed) => self.clock.set_speed(speed),
        }
    }

    /// The divisions among `ids` that belong to `country`.
    fn own(&self, country: CountryId, ids: Vec<DivisionId>) -> Vec<DivisionId> {
        ids.into_iter()
            .filter(|&id| self.units.get(id).is_some_and(|d| d.owner == country))
            .collect()
    }

    /// Lets `dt` real seconds pass. Returns how many game hours passed.
    pub fn advance(&mut self, dt: f32) -> u32 {
        let hours = self.clock.update(dt);
        for _ in 0..hours {
            self.tick_hour();
        }
        hours
    }

    fn tick_hour(&mut self) {
        if self.hours_until_ai == 0 {
            ai::run(&mut self.units, &self.map, &self.diplomacy, &self.players);
            self.hours_until_ai = ai::HOURS_BETWEEN_RUNS;
        }
        self.hours_until_ai -= 1;
        self.diplomacy.tick_hour();
        for (country, strength) in self.units.tick(&mut self.map, &self.diplomacy) {
            self.production.add_captured(country, strength);
        }
        self.production.tick(&self.map, &mut self.units);
        let defeated =
            units::defeat_landless_countries(&self.map, &mut self.diplomacy, &mut self.units);
        for country in defeated {
            self.production.drop_front_against(country);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(game: &Game, name: &str) -> CountryId {
        game.map
            .countries()
            .find(|(_, c)| c.name == name)
            .unwrap()
            .0
    }

    #[test]
    fn players_only_command_their_own_divisions() {
        let mut game = Game::new(0);
        let germany = find(&game, "Germany");
        let poland = find(&game, "Poland");
        let polish = game.units.iter().find(|d| d.owner == poland).unwrap().id;
        game.apply(
            germany,
            Command::SetFront {
                ids: vec![polish],
                front: Front::Attack,
                against: None,
            },
        );
        assert_eq!(game.units.get(polish).unwrap().front, Front::Hold);
        game.apply(
            poland,
            Command::SetFront {
                ids: vec![polish],
                front: Front::Attack,
                against: None,
            },
        );
        assert_eq!(game.units.get(polish).unwrap().front, Front::Attack);
    }

    #[test]
    fn fronts_against_a_defeated_country_become_fronts_against_all_enemies() {
        let mut game = Game::new(0);
        let germany = find(&game, "Germany");
        let albania = find(&game, "Albania");
        let ours = game.units.iter().find(|d| d.owner == germany).unwrap().id;
        game.apply(
            germany,
            Command::SetFront {
                ids: vec![ours],
                front: Front::Attack,
                against: Some(albania),
            },
        );
        assert_eq!(game.production.new_front_against(germany), Some(albania));
        game.diplomacy.declare_war(germany, albania);
        // Albania's land all taken.
        let land: Vec<HexCoord> = game
            .map
            .provinces()
            .iter()
            .filter(|p| p.owner == Some(albania))
            .map(|p| p.coord)
            .collect();
        for coord in land {
            game.map.set_owner(coord, germany);
        }
        game.tick_hour();
        assert_eq!(game.production.new_front_against(germany), None);
        let d = game.units.get(ours).unwrap();
        assert_eq!((d.front, d.front_against), (Front::Attack, None));
    }

    #[test]
    fn advance_runs_the_clock() {
        let mut game = Game::new(0);
        let start = game.clock.date;
        assert_eq!(game.advance(10.0), 0, "starts paused");
        game.apply(find(&game, "Germany"), Command::TogglePause);
        assert!(game.advance(10.0) > 0);
        assert!(game.clock.date > start);
    }
}
