//! Multiplayer messages between the browser and the server, sent as
//! binary WebSocket messages in postcard encoding.
//!
//! The server runs the game. Each browser sends what its player does and
//! gets the game state back about ten times a second.
//!
//! Postcard has no field names, so both sides must be built from the same
//! code: a browser's first message is its [`version`], and the server
//! answers a mismatch with [`ServerMsg::Outdated`] and hangs up.

use serde::{Deserialize, Serialize};

use crate::clock::Clock;
use crate::diplomacy::Diplomacy;
use crate::game::{Command, Game};
use crate::map::CountryId;
use crate::production::Production;
use crate::units::Units;

#[derive(Debug, Serialize, Deserialize)]
pub enum ClientMsg {
    /// Start the game on `SCENARIOS[index]`. Host only, before a game exists.
    ChooseMap(usize),
    /// Play this country, if nobody else does.
    ChooseCountry(CountryId),
    Command(Command),
}

#[derive(Serialize, Deserialize)]
pub enum ServerMsg {
    /// The browser runs another version than the server and must reload.
    /// Keep this first and without fields, so every version can read it.
    Outdated,
    /// No game yet: the host is choosing the map.
    Lobby {
        host: bool,
    },
    State(Box<Snapshot>),
}

/// This player's place in the game.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct You {
    /// The host controls pause and speed.
    pub host: bool,
    pub country: Option<CountryId>,
}

/// The game as the server has it.
#[derive(Serialize, Deserialize)]
pub struct Snapshot {
    pub you: You,
    pub scenario: usize,
    /// Province owners: all of them (`full`), or the changes since the
    /// previous snapshot.
    pub full: bool,
    pub owners: Vec<(u32, CountryId)>,
    pub units: Units,
    pub production: Production,
    pub diplomacy: Diplomacy,
    pub clock: Clock,
    pub players: Vec<CountryId>,
}

/// A snapshot of `game` for one player. `owners` are the owner changes to
/// send, or `None` to send every owner.
pub fn encode_snapshot(game: &Game, you: You, owners: Option<&[(u32, CountryId)]>) -> Vec<u8> {
    // Borrowing mirror of `ServerMsg::State`, to avoid cloning the game.
    #[derive(Serialize)]
    enum Msg<'a> {
        #[allow(dead_code)]
        Outdated,
        #[allow(dead_code)]
        Lobby {
            host: bool,
        },
        State(SnapshotRef<'a>),
    }
    #[derive(Serialize)]
    struct SnapshotRef<'a> {
        you: You,
        scenario: usize,
        full: bool,
        owners: &'a [(u32, CountryId)],
        units: &'a Units,
        production: &'a Production,
        diplomacy: &'a Diplomacy,
        clock: &'a Clock,
        players: &'a [CountryId],
    }
    let all;
    let (full, owners) = match owners {
        Some(changes) => (false, changes),
        None => {
            all = game.map.owners();
            (true, all.as_slice())
        }
    };
    let msg = Msg::State(SnapshotRef {
        you,
        scenario: game.scenario,
        full,
        owners,
        units: &game.units,
        production: &game.production,
        diplomacy: &game.diplomacy,
        clock: &game.clock,
        players: &game.players,
    });
    postcard::to_allocvec(&msg).expect("game state serializes")
}

impl Snapshot {
    /// A copy of the game this snapshot is from.
    pub fn into_game(self) -> Game {
        let mut game = Game::new(self.scenario);
        self.apply_to(&mut game);
        game
    }

    /// Brings `game` (the browser's copy) up to this snapshot, starting
    /// over if it is for another map.
    pub fn apply_to(self, game: &mut Game) {
        if game.scenario != self.scenario {
            *game = Game::new(self.scenario);
        }
        game.map.set_owners(&self.owners);
        game.units = self.units;
        game.production = self.production;
        game.diplomacy = self.diplomacy;
        game.clock = self.clock;
        game.players = self.players;
    }
}

/// This build's protocol version: a hash of the code of every type sent
/// between browser and server, and of the maps (provinces are sent by
/// index), worked out at compile time. Any change to them, even a comment,
/// gives a new version, so a browser and server only talk if built from
/// the same code.
pub const fn version() -> u64 {
    VERSION
}

const VERSION: u64 = fnv1a(&[
    include_bytes!("protocol.rs"),
    include_bytes!("game.rs"),
    include_bytes!("units.rs"),
    include_bytes!("production.rs"),
    include_bytes!("diplomacy.rs"),
    include_bytes!("clock.rs"),
    include_bytes!("map.rs"),
    include_bytes!("hex.rs"),
    include_bytes!("scenario.rs"),
    include_bytes!("../assets/europe_1936.map"),
    include_bytes!("../assets/europe_modern.map"),
]);

/// FNV-1a hash of `parts` one after another.
const fn fnv1a(parts: &[&[u8]]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut p = 0;
    while p < parts.len() {
        let bytes = parts[p];
        let mut i = 0;
        while i < bytes.len() {
            hash = (hash ^ bytes[i] as u64).wrapping_mul(0x0100_0000_01b3);
            i += 1;
        }
        p += 1;
    }
    hash
}

pub fn encode<T: Serialize>(msg: &T) -> Vec<u8> {
    postcard::to_allocvec(msg).expect("message serializes")
}

pub fn decode<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Option<T> {
    postcard::from_bytes(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Command;

    #[test]
    fn snapshot_round_trip_copies_the_game() {
        let mut server = Game::new(0);
        let (a, b) = {
            let mut ids = server.map.countries().map(|(id, _)| id);
            (ids.next().unwrap(), ids.next().unwrap())
        };
        server.players = vec![a];
        server.apply(a, Command::DeclareWar(b));
        server.apply(a, Command::TogglePause);
        let land = server.map.owners()[0].0;
        server.map.set_owners(&[(land, b)]);
        let you = You {
            host: true,
            country: Some(a),
        };
        let bytes = encode_snapshot(&server, you, None);
        println!("full snapshot: {} bytes", bytes.len());

        let Some(ServerMsg::State(snapshot)) = decode::<ServerMsg>(&bytes) else {
            panic!("not a state message");
        };
        assert_eq!(snapshot.you, you);
        let client = snapshot.into_game();
        assert_eq!(client.map.owners(), server.map.owners());
        assert!(client.diplomacy.war_countdown(a, b).is_some());
        assert!(!client.clock.paused);
        assert_eq!(client.players, vec![a]);
        assert_eq!(client.units.iter().count(), server.units.iter().count());
    }

    #[test]
    fn owner_changes_are_tracked() {
        let mut game = Game::new(0);
        game.map.track_owner_changes();
        let (i, _) = game.map.owners()[0];
        let other = game.map.countries().nth(1).unwrap().0;
        let coord = game.map.provinces()[i as usize].coord;
        game.map.set_owner(coord, other);
        assert_eq!(game.map.take_owner_changes(), vec![(i, other)]);
        assert!(game.map.take_owner_changes().is_empty());
    }

    #[test]
    fn client_messages_round_trip() {
        let msg = ClientMsg::Command(Command::Faster);
        let back: ClientMsg = decode(&encode(&msg)).unwrap();
        assert!(matches!(back, ClientMsg::Command(Command::Faster)));
    }
}
