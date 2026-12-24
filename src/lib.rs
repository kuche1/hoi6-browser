//! The game itself, shared by the browser client and the multiplayer
//! server: the map, divisions, AI, production, diplomacy and clock, plus
//! drawing helpers for the client.

pub mod ai;
pub mod camera;
pub mod clock;
pub mod diplomacy;
pub mod game;
pub mod hex;
pub mod map;
pub mod production;
pub mod protocol;
pub mod scenario;
pub mod text;
pub mod units;
