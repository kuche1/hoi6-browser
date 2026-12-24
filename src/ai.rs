//! A simple AI for countries the player doesn't control, which also
//! manages the player's divisions assigned to the front.
//!
//! Each run, every AI country at war or with war declared on it:
//! 1. finds its front: own provinces next to enemy land, or land of a
//!    country that declared war on it (land across
//!    shallows counts as next to it). Fronts with enemy
//!    divisions next to them are *threatened* and want two divisions;
//! 2. keeps divisions already on the front where they are and sends the
//!    rest to the nearest uncovered front province, threatened ones first.
//!    Without enough divisions for every province they spread out along
//!    the front instead of filling it from one end. Divisions left over
//!    help on allies' fronts: provinces of co-belligerents (see
//!    [`Diplomacy::co_belligerents`]) next to its enemies, one each; any
//!    still left join the front too, spread evenly over it;
//! 3. lets rested front divisions push into neighbouring enemy provinces:
//!    one into each empty one, and together into a defended one when
//!    their combined organization clearly outmatches the defenders'.
//!
//! For the player only divisions assigned to the front take part: those
//! holding it get steps 1 and 2, those on an attacking front step 3 too.
//! A player's front can run along the border with one chosen country
//! (see [`Division::front_against`]), even one they are at peace with:
//! then it is held, and attacked across only once at war.
//!
//! [`Division::front_against`]: crate::units::Division::front_against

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

/// Runs every AI country at war fully, and for the countries in `players`
/// only the divisions they assigned to the front, one front at a time.
pub fn run(units: &mut Units, map: &Map, diplomacy: &Diplomacy, players: &[CountryId]) {
    let countries: Vec<CountryId> = map.countries().map(|(id, _)| id).collect();
    for country in countries {
        if players.contains(&country) {
            let mut fronts: Vec<Option<CountryId>> = units
                .iter()
                .filter(|d| d.owner == country && d.front != Front::Off)
                .map(|d| d.front_against)
                .collect();
            fronts.sort();
            fronts.dedup();
            for against in fronts {
                run_country(units, map, diplomacy, country, Mode::PlayerFront(against));
            }
        } else if diplomacy.enemies(country).next().is_some()
            || diplomacy.declared_on(country).next().is_some()
        {
            run_country(units, map, diplomacy, country, Mode::Ai);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// All the country's divisions, against every enemy.
    Ai,
    /// Only divisions assigned to the front against this country (`None`:
    /// every enemy); those on an attacking front also attack.
    PlayerFront(Option<CountryId>),
}

fn run_country(
    units: &mut Units,
    map: &Map,
    diplomacy: &Diplomacy,
    country: CountryId,
    mode: Mode,
) {
    let against = match mode {
        Mode::Ai => None,
        Mode::PlayerFront(against) => against,
    };
    // Whose border the front runs along: against every enemy that also
    // means countries whose declared war on this one is still to start.
    let faces = |o: CountryId| match against {
        None => diplomacy.at_war(country, o) || diplomacy.war_countdown(o, country).is_some(),
        Some(c) => o == c,
    };
    let is_enemy = |c: HexCoord| {
        map.owner_at(c)
            .is_some_and(|o| diplomacy.at_war(country, o))
    };
    let is_faced = |c: HexCoord| map.owner_at(c).is_some_and(faces);
    // Land across the front that may be attacked.
    let is_target = |c: HexCoord| is_faced(c) && is_enemy(c);
    // Total organization of enemy divisions per province, and of those of
    // the faced country (which threaten the front even at peace). Nobody
    // moves while this country decides, so a snapshot is enough.
    let mut enemy_org: HashMap<HexCoord, f32> = HashMap::new();
    let mut threat: HashMap<HexCoord, f32> = HashMap::new();
    for d in units.iter() {
        if diplomacy.at_war(country, d.owner) {
            *enemy_org.entry(d.pos).or_default() += d.org;
        }
        if faces(d.owner) {
            *threat.entry(d.pos).or_default() += d.org;
        }
    }

    // 1. Front provinces and how many divisions each wants.
    let mut wanted: HashMap<HexCoord, usize> = HashMap::new();
    for p in map.provinces().iter().filter(|p| p.owner == Some(country)) {
        let enemy_land = land_across(map, p.coord)
            .into_iter()
            .filter(|&n| is_faced(n));
        let mut borders_enemy = false;
        let mut threatened = false;
        for n in enemy_land {
            borders_enemy = true;
            threatened |= threat.contains_key(&n);
        }
        if borders_enemy {
            wanted.insert(p.coord, if threatened { 2 } else { 1 });
        }
    }
    // Allies' provinces next to this country's enemies, one division each,
    // filled only once the country's own front is.
    let allies: Vec<CountryId> = map
        .countries()
        .map(|(id, _)| id)
        .filter(|&id| diplomacy.co_belligerents(country, id))
        .collect();
    let allied_front: Vec<HexCoord> = map
        .provinces()
        .iter()
        .filter(|p| p.owner.is_some_and(|o| allies.contains(&o)))
        .filter(|p| land_across(map, p.coord).into_iter().any(is_target))
        .map(|p| p.coord)
        .collect();
    if wanted.is_empty() && allied_front.is_empty() {
        return;
    }

    // Divisions free to take orders: not mid-battle, and not already
    // pushing into enemy land (re-ordering those would restart their move).
    let free: Vec<(DivisionId, HexCoord, f32)> = units
        .iter()
        .filter(|d| {
            d.owner == country
                && (mode == Mode::Ai || (d.front != Front::Off && d.front_against == against))
                && !d.manual
                && !d.retreating
                && !units.is_attacking(diplomacy, d)
                && !d.path.last().is_some_and(|&dest| is_enemy(dest))
        })
        .map(|d| (d.id, d.path.last().copied().unwrap_or(d.pos), d.org))
        .collect();

    // More divisions than the front and the allies' fronts want: the rest
    // go to the front too, spread evenly, threatened provinces first.
    let needed: usize = wanted.values().sum::<usize>() + allied_front.len();
    if !wanted.is_empty() && free.len() > needed {
        let extra = free.len() - needed;
        let mut order: Vec<HexCoord> = Vec::new();
        for want in (1..=wanted.values().copied().max().unwrap_or(1)).rev() {
            let level: Vec<HexCoord> = wanted
                .iter()
                .filter(|&(_, &w)| w == want)
                .map(|(&c, _)| c)
                .collect();
            let spread = spread_out(level, &order);
            order.extend(spread);
        }
        let (each, rest) = (extra / order.len(), extra % order.len());
        for (i, c) in order.iter().enumerate() {
            *wanted.get_mut(c).unwrap() += each + usize::from(i < rest);
        }
    }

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
    // Those helping an ally keep their place too, as long as enough others
    // are left to fill the gaps in the country's own front.
    let own_open: usize = wanted
        .iter()
        .map(|(c, &want)| want.saturating_sub(filled.get(c).copied().unwrap_or(0)))
        .sum();
    let mut allied_filled: Vec<HexCoord> = Vec::new();
    let total = unassigned.len();
    unassigned.retain(|&(_, dest)| {
        let keep = allied_front.contains(&dest)
            && !allied_filled.contains(&dest)
            && total - allied_filled.len() > own_open;
        if keep {
            allied_filled.push(dest);
        }
        !keep
    });

    // Open slots, threatened first; one round per "layer" so every front
    // province gets a first division before any gets a second. Within a
    // layer the slots are spread out, so if the divisions run out partway
    // the ones filled are spread along the front, not bunched at one end.
    let max_want = wanted.values().copied().max().unwrap_or(0);
    let mut slots: Vec<HexCoord> = Vec::new();
    for layer in 1..=max_want {
        let filled_to = |c: &HexCoord| filled.get(c).copied().unwrap_or(0);
        // Provinces already holding a division in this layer.
        let mut covered: Vec<HexCoord> = wanted
            .keys()
            .copied()
            .filter(|c| filled_to(c) >= layer)
            .collect();
        // Threatened (want 2) first, then the rest.
        for want in (layer..=max_want).rev() {
            let open: Vec<HexCoord> = wanted
                .iter()
                .filter(|&(c, &w)| w == want && filled_to(c) < layer)
                .map(|(&c, _)| c)
                .collect();
            let order = spread_out(open, &covered);
            covered.extend(&order);
            slots.extend(order);
        }
    }

    // Then the allies' fronts, spread out and away from the country's own.
    let allied_open: Vec<HexCoord> = allied_front
        .iter()
        .copied()
        .filter(|c| !allied_filled.contains(c))
        .collect();
    let mut covered: Vec<HexCoord> = wanted.keys().copied().collect();
    covered.extend(&allied_filled);
    slots.extend(spread_out(allied_open, &covered));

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
                && (mode == Mode::Ai || (d.front == Front::Attack && d.front_against == against))
                && !d.manual
                && d.path.is_empty()
                && d.org >= ATTACK_MIN_ORG
                && (wanted.contains_key(&d.pos) || allied_front.contains(&d.pos))
        })
        .map(|d| (d.id, d.pos, d.org))
        .collect();
    // Enemy provinces each rested division could attack.
    let mut attackers_of: HashMap<HexCoord, Vec<usize>> = HashMap::new();
    for (i, &(_, pos, _)) in rested.iter().enumerate() {
        for n in land_across(map, pos).into_iter().filter(|&n| is_target(n)) {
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

/// Orders `candidates` so that each one is as far as possible from those
/// before it and from `covered`: any prefix of the result is spread out
/// evenly. Ties go to the lowest row, then column, for determinism.
fn spread_out(mut candidates: Vec<HexCoord>, covered: &[HexCoord]) -> Vec<HexCoord> {
    candidates.sort_by_key(|c| (c.row, c.col));
    // Each candidate's distance to the nearest covered province.
    let mut nearest: Vec<i32> = candidates
        .iter()
        .map(|c| covered.iter().map(|k| c.distance(*k)).min().unwrap_or(i32::MAX))
        .collect();
    let mut order = Vec::with_capacity(candidates.len());
    while !candidates.is_empty() {
        let mut best = 0;
        for i in 1..candidates.len() {
            if nearest[i] > nearest[best] {
                best = i;
            }
        }
        let pick = candidates.remove(best);
        nearest.remove(best);
        for (c, d) in candidates.iter().zip(&mut nearest) {
            *d = (*d).min(c.distance(pick));
        }
        order.push(pick);
    }
    order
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
    fn few_divisions_spread_along_the_front() {
        // Ten rows of AAA AAA BBB: A's front is the middle column. Five
        // divisions should cover it evenly, not just its top half.
        let rows = "AAA AAA BBB\n".repeat(10);
        let text = format!(
            "size 3 10\ncountry AAA 1 1 1 A\ncountry BBB 2 2 2 B\ngrid\n{rows}terrain\n{}",
            "ppp\n".repeat(10)
        );
        let map = Map::parse(&text).unwrap();
        let a = map.owner_at(HexCoord::new(0, 0)).unwrap();
        let b = map.owner_at(HexCoord::new(2, 0)).unwrap();
        let mut diplomacy = Diplomacy::default();
        diplomacy.declare_war(a, b);
        let mut units = Units::default();
        let ids: Vec<_> = (0..5).map(|_| units.add(a, HexCoord::new(0, 5))).collect();
        for &id in &ids {
            units.set_front(id, Front::Hold);
        }
        run(&mut units, &map, &diplomacy, &[a]);
        let mut rows: Vec<i32> = ids
            .iter()
            .map(|&id| {
                let dest = *units.get(id).unwrap().path.last().unwrap();
                assert_eq!(dest.col, 1);
                dest.row
            })
            .collect();
        rows.sort();
        rows.dedup();
        assert_eq!(rows.len(), 5, "one per province: {rows:?}");
        assert!(rows[0] <= 1 && rows[4] >= 8, "both ends covered: {rows:?}");
        assert!(rows.windows(2).all(|w| w[1] - w[0] <= 3), "no big gaps: {rows:?}");
    }

    #[test]
    fn helps_on_an_allys_front() {
        // AAA BBB CCC: A and B both fight C, but only B borders it, so A's
        // division goes to B's border province and attacks from there.
        let text = "size 3 1\ncountry AAA 1 1 1 A\ncountry BBB 2 2 2 B\n\
                    country CCC 3 3 3 C\ngrid\nAAA BBB CCC\nterrain\nppp\n";
        let map = Map::parse(text).unwrap();
        let [a, b, c] = [0, 1, 2].map(|col| map.owner_at(HexCoord::new(col, 0)).unwrap());
        let mut diplomacy = Diplomacy::default();
        diplomacy.declare_war(a, c);
        diplomacy.declare_war(b, c);
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        run(&mut units, &map, &diplomacy, &[]);
        assert_eq!(units.get(id).unwrap().path, vec![HexCoord::new(1, 0)]);

        // Once there and rested, it attacks C.
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(1, 0));
        run(&mut units, &map, &diplomacy, &[]);
        assert_eq!(units.get(id).unwrap().path, vec![HexCoord::new(2, 0)]);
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
    fn front_ai_leaves_manual_orders_alone() {
        // A front division the player sends back home keeps its front but
        // isn't pulled back to the border until it gets there.
        let (map, a, _, diplomacy) = setup();
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(1, 0));
        units.set_front(id, Front::Hold);
        assert!(units.order_move(&map, &diplomacy, id, HexCoord::new(0, 0)));
        units.set_manual(id);
        run(&mut units, &map, &diplomacy, &[a]);
        let d = units.get(id).unwrap();
        assert_eq!(d.path, vec![HexCoord::new(0, 0)]);
        assert_eq!(d.front, Front::Hold);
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
    fn player_front_against_a_country_at_peace() {
        // AAA AAA BBB CCC: A is at peace with everyone. A front against B
        // mans the border with B but never attacks; one against C (no
        // shared border) has nowhere to go.
        let text = "size 4 1\ncountry AAA 1 1 1 A\ncountry BBB 2 2 2 B\n\
                    country CCC 3 3 3 C\ngrid\nAAA AAA BBB CCC\nterrain\npppp\n";
        let map = Map::parse(text).unwrap();
        let [a, b, c] = [0, 2, 3].map(|col| map.owner_at(HexCoord::new(col, 0)).unwrap());
        let diplomacy = Diplomacy::default();
        let mut units = Units::default();
        let to_b = units.add(a, HexCoord::new(0, 0));
        let to_c = units.add(a, HexCoord::new(0, 0));
        let on_border = units.add(a, HexCoord::new(1, 0));
        units.set_front_against(to_b, Front::Hold, Some(b));
        units.set_front_against(to_c, Front::Hold, Some(c));
        units.set_front_against(on_border, Front::Attack, Some(b));
        // The border province already has `on_border`; `to_b` joins it
        // anyway (every front division goes to the front).
        run(&mut units, &map, &diplomacy, &[a]);
        assert_eq!(units.get(to_b).unwrap().path, vec![HexCoord::new(1, 0)]);
        assert!(units.get(to_c).unwrap().path.is_empty());
        assert!(units.get(on_border).unwrap().path.is_empty(), "no attack at peace");
    }

    #[test]
    fn surplus_front_divisions_spread_over_the_front() {
        // Ten rows of AAA AAA BBB at war, and thirty divisions: three on
        // each front province, none left behind.
        let rows = "AAA AAA BBB\n".repeat(10);
        let text = format!(
            "size 3 10\ncountry AAA 1 1 1 A\ncountry BBB 2 2 2 B\ngrid\n{rows}terrain\n{}",
            "ppp\n".repeat(10)
        );
        let map = Map::parse(&text).unwrap();
        let a = map.owner_at(HexCoord::new(0, 0)).unwrap();
        let b = map.owner_at(HexCoord::new(2, 0)).unwrap();
        let mut diplomacy = Diplomacy::default();
        diplomacy.declare_war(a, b);
        let mut units = Units::default();
        let ids: Vec<_> = (0..30).map(|_| units.add(a, HexCoord::new(0, 5))).collect();
        run(&mut units, &map, &diplomacy, &[]);
        let mut per_row = [0; 10];
        for id in ids {
            let dest = *units.get(id).unwrap().path.last().expect("every division moves");
            assert_eq!(dest.col, 1);
            per_row[dest.row as usize] += 1;
        }
        assert_eq!(per_row, [3; 10]);
    }

    #[test]
    fn ai_mans_the_border_when_war_is_declared_on_it() {
        // AAA AAA BBB BBB: B declares war on A, which isn't started yet.
        let text = "size 4 1\ncountry AAA 1 1 1 A\ncountry BBB 2 2 2 B\ngrid\n\
                    AAA AAA BBB BBB\nterrain\npppp\n";
        let map = Map::parse(text).unwrap();
        let [a, b] = [0, 2].map(|col| map.owner_at(HexCoord::new(col, 0)).unwrap());
        let mut diplomacy = Diplomacy::default();
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        run(&mut units, &map, &diplomacy, &[]);
        assert!(units.get(id).unwrap().path.is_empty(), "at peace");
        diplomacy.declare_war_later(b, a);
        run(&mut units, &map, &diplomacy, &[]);
        assert_eq!(units.get(id).unwrap().path, vec![HexCoord::new(1, 0)]);
        // On the border it waits instead of attacking first.
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(1, 0));
        run(&mut units, &map, &diplomacy, &[]);
        assert!(units.get(id).unwrap().path.is_empty(), "no attack before the war");
    }

    #[test]
    fn player_front_against_one_enemy_ignores_the_others() {
        // BBB AAA CCC: A is at war with both; the division faces C only.
        let text = "size 3 1\ncountry AAA 1 1 1 A\ncountry BBB 2 2 2 B\n\
                    country CCC 3 3 3 C\ngrid\nBBB AAA CCC\nterrain\nppp\n";
        let map = Map::parse(text).unwrap();
        let [b, a, c] = [0, 1, 2].map(|col| map.owner_at(HexCoord::new(col, 0)).unwrap());
        let mut diplomacy = Diplomacy::default();
        diplomacy.declare_war(a, b);
        diplomacy.declare_war(a, c);
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(1, 0));
        units.set_front_against(id, Front::Attack, Some(c));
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
