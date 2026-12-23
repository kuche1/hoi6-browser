//! A simple AI for countries the player doesn't control, which also
//! manages the player's divisions assigned to the front.
//!
//! Each run, every AI country at war:
//! 1. finds its front: own provinces next to enemy land (land across
//!    shallows counts as next to it). Fronts with enemy
//!    divisions next to them are *threatened* and want two divisions;
//! 2. keeps divisions already on the front where they are and sends the
//!    rest to the nearest uncovered front province, threatened ones first;
//! 3. lets rested front divisions push into neighbouring enemy provinces:
//!    one into each empty one, and together into a defended one when
//!    their combined organization clearly outmatches the defenders'.
//!
//! For the player only divisions assigned to the front take part: those
//! holding it get steps 1 and 2, those on an attacking front step 3 too.

use std::collections::HashMap;

use crate::diplomacy::Diplomacy;
use crate::hex::HexCoord;
use crate::map::{CountryId, Map, Terrain};
use crate::units::{DivisionId, Front, MAX_ORG, Units};

/// How often the AI thinks, in game hours.
pub const HOURS_BETWEEN_RUNS: u32 = 6;

/// A front division attacks only with at least this much organization...
const ATTACK_MIN_ORG: f32 = 0.9 * MAX_ORG;
/// ...and together with the other rested divisions next to the target,
/// only with at least this many times the defenders' organization.
const JOINT_ODDS: f32 = 1.5;

/// Runs every country at war: the AI ones fully, and for the countries
/// in `players` only the divisions they assigned to the front.
pub fn run(units: &mut Units, map: &Map, diplomacy: &Diplomacy, players: &[CountryId]) {
    let at_war: Vec<CountryId> = map
        .countries()
        .map(|(id, _)| id)
        .filter(|&id| diplomacy.enemies(id).next().is_some())
        .collect();
    for country in at_war {
        let mode = if players.contains(&country) {
            Mode::PlayerFront
        } else {
            Mode::Ai
        };
        run_country(units, map, diplomacy, country, mode);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// All the country's divisions; defends and attacks.
    Ai,
    /// Only divisions assigned to the front; defends only.
    PlayerFront,
}

fn run_country(
    units: &mut Units,
    map: &Map,
    diplomacy: &Diplomacy,
    country: CountryId,
    mode: Mode,
) {
    let is_enemy = |c: HexCoord| {
        map.owner_at(c)
            .is_some_and(|o| diplomacy.at_war(country, o))
    };
    // Total organization of enemy divisions per province. Enemies don't
    // move while this country decides, so a snapshot is enough.
    let mut enemy_org: HashMap<HexCoord, f32> = HashMap::new();
    for d in units.iter().filter(|d| diplomacy.at_war(country, d.owner)) {
        *enemy_org.entry(d.pos).or_default() += d.org;
    }

    // 1. Front provinces and how many divisions each wants.
    let mut wanted: HashMap<HexCoord, usize> = HashMap::new();
    for p in map.provinces().iter().filter(|p| p.owner == Some(country)) {
        let enemy_land = land_across(map, p.coord)
            .into_iter()
            .filter(|&n| is_enemy(n));
        let mut borders_enemy = false;
        let mut threatened = false;
        for n in enemy_land {
            borders_enemy = true;
            threatened |= enemy_org.contains_key(&n);
        }
        if borders_enemy {
            wanted.insert(p.coord, if threatened { 2 } else { 1 });
        }
    }
    if wanted.is_empty() {
        return;
    }

    // Divisions free to take orders: not mid-battle, and not already
    // pushing into enemy land (re-ordering those would restart their move).
    let free: Vec<(DivisionId, HexCoord, f32)> = units
        .iter()
        .filter(|d| {
            d.owner == country
                && (mode == Mode::Ai || d.front != Front::Off)
                && !d.retreating
                && !units.is_attacking(diplomacy, d)
                && !d.path.last().is_some_and(|&dest| is_enemy(dest))
        })
        .map(|d| (d.id, d.path.last().copied().unwrap_or(d.pos), d.org))
        .collect();

    // 2. Divisions already standing on (or heading to) a front slot keep it.
    let mut filled: HashMap<HexCoord, usize> = HashMap::new();
    let mut unassigned = Vec::new();
    for &(id, dest, _) in &free {
        let slot_open = wanted
            .get(&dest)
            .is_some_and(|&want| filled.get(&dest).copied().unwrap_or(0) < want);
        if slot_open {
            *filled.entry(dest).or_default() += 1;
        } else {
            unassigned.push((id, dest));
        }
    }

    // Open slots, threatened first; one round per "layer" so every front
    // province gets a first division before any gets a second.
    let max_want = wanted.values().copied().max().unwrap_or(0);
    let mut slots: Vec<HexCoord> = Vec::new();
    for layer in 1..=max_want {
        let mut layer_slots: Vec<(usize, HexCoord)> = wanted
            .iter()
            .filter(|&(c, &want)| want >= layer && filled.get(c).copied().unwrap_or(0) < layer)
            .map(|(&c, &want)| (want, c))
            .collect();
        // Threatened (want 2) first, then by position for determinism.
        layer_slots.sort_by_key(|&(want, c)| (std::cmp::Reverse(want), c.row, c.col));
        slots.extend(layer_slots.into_iter().map(|(_, c)| c));
    }

    for slot in slots {
        let Some(best) = (0..unassigned.len()).min_by_key(|&i| unassigned[i].1.distance(slot))
        else {
            break;
        };
        let (id, _) = unassigned.swap_remove(best);
        units.order_move(map, diplomacy, id, slot);
    }

    // 3. Rested divisions on the front push into enemy land (for the
    //    player only those on an attacking front): one division into each
    //    empty province, and joint attacks wherever the rested divisions
    //    next to a defended province together clearly outmatch it.
    let rested: Vec<(DivisionId, HexCoord, f32)> = units
        .iter()
        .filter(|d| {
            d.owner == country
                && (mode == Mode::Ai || d.front == Front::Attack)
                && d.path.is_empty()
                && d.org >= ATTACK_MIN_ORG
                && wanted.contains_key(&d.pos)
        })
        .map(|d| (d.id, d.pos, d.org))
        .collect();
    // Enemy provinces each rested division could attack.
    let mut attackers_of: HashMap<HexCoord, Vec<usize>> = HashMap::new();
    for (i, &(_, pos, _)) in rested.iter().enumerate() {
        for n in land_across(map, pos).into_iter().filter(|&n| is_enemy(n)) {
            attackers_of.entry(n).or_default().push(i);
        }
    }
    let defence = |c: &HexCoord| enemy_org.get(c).copied().unwrap_or(0.0);
    // Empty provinces first, then the weakest defence; ties by position.
    let mut targets: Vec<HexCoord> = attackers_of.keys().copied().collect();
    targets.sort_by(|a, b| {
        defence(a)
            .total_cmp(&defence(b))
            .then((a.row, a.col).cmp(&(b.row, b.col)))
    });
    let mut busy = vec![false; rested.len()];
    for target in targets {
        let free: Vec<usize> = attackers_of[&target]
            .iter()
            .copied()
            .filter(|&i| !busy[i])
            .collect();
        let Some(&first) = free.first() else {
            continue;
        };
        let defence = defence(&target);
        let group = if defence == 0.0 {
            // Nobody there: one division walks in.
            vec![first]
        } else if free.iter().map(|&i| rested[i].2).sum::<f32>() >= defence * JOINT_ODDS {
            free
        } else {
            continue;
        };
        for i in group {
            busy[i] = true;
            units.order_move(map, diplomacy, rested[i].0, target);
        }
    }
}

/// Land provinces bordering `from`: its land neighbours, plus land on the
/// other side of any chain of shallows starting next to it (divisions can
/// walk across, so for the front that land borders `from` too).
fn land_across(map: &Map, from: HexCoord) -> Vec<HexCoord> {
    let is_shallows = |c: HexCoord| map.get(c).is_some_and(|p| p.terrain == Terrain::Shallows);
    let mut land = Vec::new();
    let mut seen = std::collections::HashSet::from([from]);
    let mut stack = vec![from];
    while let Some(c) = stack.pop() {
        for n in c.neighbors() {
            if !seen.insert(n) {
                continue;
            }
            if is_shallows(n) {
                stack.push(n);
            } else if map.owner_at(n).is_some() {
                land.push(n);
            }
        }
    }
    land
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row: AAA AAA BBB BBB BBB BBB, all plains. A (the player) is at
    /// war with B.
    fn setup() -> (Map, CountryId, CountryId, Diplomacy) {
        let text = "size 6 1\ncountry AAA 1 1 1 A\ncountry BBB 2 2 2 B\ngrid\n\
                    AAA AAA BBB BBB BBB BBB\nterrain\npppppp\n";
        let map = Map::parse(text).unwrap();
        let a = map.owner_at(HexCoord::new(0, 0)).unwrap();
        let b = map.owner_at(HexCoord::new(2, 0)).unwrap();
        let mut diplomacy = Diplomacy::default();
        diplomacy.declare_war(a, b);
        (map, a, b, diplomacy)
    }

    #[test]
    fn idle_division_moves_to_front() {
        let (map, a, b, diplomacy) = setup();
        let mut units = Units::default();
        let id = units.add(b, HexCoord::new(5, 0));
        run(&mut units, &map, &diplomacy, &[a]);
        assert_eq!(
            units.get(id).unwrap().path.last(),
            Some(&HexCoord::new(2, 0))
        );
    }

    #[test]
    fn rested_front_division_takes_empty_enemy_province() {
        let (map, a, b, diplomacy) = setup();
        let mut units = Units::default();
        let id = units.add(b, HexCoord::new(2, 0));
        run(&mut units, &map, &diplomacy, &[a]);
        assert_eq!(units.get(id).unwrap().path, vec![HexCoord::new(1, 0)]);
    }

    #[test]
    fn push_into_empty_province_is_not_cancelled_by_later_runs() {
        let (mut map, a, b, diplomacy) = setup();
        let mut units = Units::default();
        let id = units.add(b, HexCoord::new(2, 0));
        for hour in 0..30 {
            if hour % HOURS_BETWEEN_RUNS == 0 {
                run(&mut units, &map, &diplomacy, &[a]);
            }
            units.tick(&mut map, &diplomacy);
        }
        assert_eq!(units.get(id).unwrap().pos, HexCoord::new(1, 0));
        assert_eq!(map.owner_at(HexCoord::new(1, 0)), Some(b));
    }

    #[test]
    fn does_not_attack_equal_defender() {
        let (map, a, b, diplomacy) = setup();
        let mut units = Units::default();
        units.add(a, HexCoord::new(1, 0));
        let id = units.add(b, HexCoord::new(2, 0));
        run(&mut units, &map, &diplomacy, &[a]);
        assert!(units.get(id).unwrap().path.is_empty());
    }

    #[test]
    fn divisions_attack_together() {
        // B's two divisions together outmatch A's one, so both attack.
        let (map, a, b, diplomacy) = setup();
        let mut units = Units::default();
        units.add(a, HexCoord::new(1, 0));
        let x = units.add(b, HexCoord::new(2, 0));
        let y = units.add(b, HexCoord::new(2, 0));
        run(&mut units, &map, &diplomacy, &[a]);
        assert_eq!(units.get(x).unwrap().path, vec![HexCoord::new(1, 0)]);
        assert_eq!(units.get(y).unwrap().path, vec![HexCoord::new(1, 0)]);
    }

    #[test]
    fn player_front_divisions_hold_the_border() {
        let (map, a, _, diplomacy) = setup();
        let mut units = Units::default();
        let front = units.add(a, HexCoord::new(0, 0));
        let free = units.add(a, HexCoord::new(0, 0));
        units.set_front(front, Front::Hold);
        units.set_front(free, Front::Off);
        // An empty enemy province next door: AI divisions would take it,
        // player front divisions only man the border.
        run(&mut units, &map, &diplomacy, &[a]);
        assert_eq!(units.get(front).unwrap().path, vec![HexCoord::new(1, 0)]);
        assert!(units.get(free).unwrap().path.is_empty());

        let mut units2 = Units::default();
        let on_border = units2.add(a, HexCoord::new(1, 0));
        units2.set_front(on_border, Front::Hold);
        run(&mut units2, &map, &diplomacy, &[a]);
        assert!(units2.get(on_border).unwrap().path.is_empty(), "no attack");
    }

    #[test]
    fn player_attack_front_divisions_push() {
        let (map, a, _, diplomacy) = setup();
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(1, 0));
        units.set_front(id, Front::Attack);
        run(&mut units, &map, &diplomacy, &[a]);
        assert_eq!(units.get(id).unwrap().path, vec![HexCoord::new(2, 0)]);
    }

    #[test]
    fn fronts_and_attacks_reach_across_shallows() {
        // AAA ~shallows~ BBB: A is at war with B across the water.
        let text = "size 4 1\ncountry AAA 1 1 1 A\ncountry BBB 2 2 2 B\ngrid\n\
                    AAA --- --- BBB\nterrain\npssp\n";
        let map = Map::parse(text).unwrap();
        let a = map.owner_at(HexCoord::new(0, 0)).unwrap();
        let b = map.owner_at(HexCoord::new(3, 0)).unwrap();
        let mut diplomacy = Diplomacy::default();
        diplomacy.declare_war(a, b);
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        units.set_front(id, Front::Attack);
        run(&mut units, &map, &diplomacy, &[a]);
        assert_eq!(
            units.get(id).unwrap().path.last(),
            Some(&HexCoord::new(3, 0))
        );
    }

    #[test]
    fn player_and_peaceful_countries_are_left_alone() {
        let (map, a, b, _) = setup();
        let mut units = Units::default();
        let player_div = units.add(a, HexCoord::new(0, 0));
        let peaceful = units.add(b, HexCoord::new(5, 0));
        run(&mut units, &map, &Diplomacy::default(), &[a]);
        assert!(units.get(player_div).unwrap().path.is_empty());
        assert!(units.get(peaceful).unwrap().path.is_empty());
    }
}
