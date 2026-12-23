//! The maps players can choose from.

use crate::clock::Date;

/// A playable map: shown on the map selection screen.
pub struct Scenario {
    pub name: &'static str,
    pub description: &'static str,
    pub data: &'static str,
    pub start: Date,
}

/// Every map to choose from. Add new ones here.
pub const SCENARIOS: [Scenario; 2] = [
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
