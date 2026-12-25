//! Divisions: land units that sit in a province and move along paths.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use macroquad::prelude::*;
use serde::{Deserialize, Serialize};

use crate::camera::Camera;
use crate::diplomacy::Diplomacy;
use crate::hex::HexCoord;
use crate::map::{CountryId, HEX_SIZE, Map, Terrain};

/// Strength starting divisions have: under-manned, to be reinforced.
const START_STRENGTH: f32 = 0.8 * MAX_STRENGTH;
/// Provinces per full division's worth of starting strength, and the most
/// a country gets: under-manned divisions come in larger numbers.
const PROVINCES_PER_FULL_DIVISION: f32 = 12.0;
const MAX_FULL_START_DIVISIONS: f32 = 24.0;

pub const MAX_ORG: f32 = 60.0;
pub const MAX_STRENGTH: f32 = 100.0;
/// Organization damage per hour a full-strength division deals when
/// attacking, and when defending.
pub const ATTACK: f32 = 4.0;
pub const DEFENSE: f32 = 3.0;
/// Strength lost per point of organization damage taken.
const STRENGTH_LOSS: f32 = 0.25;
/// Organization recovered per hour out of combat.
const ORG_REGEN: f32 = 0.5;
/// Share of a destroyed division's remaining strength its destroyers
/// capture as equipment.
const CAPTURE_SHARE: f32 = 0.5;

/// Multiplier on damage dealt to defenders in this terrain.
pub fn terrain_defense(terrain: Terrain) -> f32 {
    match terrain {
        Terrain::Sea | Terrain::Shallows | Terrain::Plains | Terrain::Desert => 1.0,
        Terrain::Forest => 0.8,
        Terrain::Hills => 0.75,
        Terrain::Marsh => 0.7,
        Terrain::Urban => 0.6,
        Terrain::Mountains => 0.5,
    }
}

/// Hours it takes a division to enter a province of this terrain;
/// `None` means it can't go there.
pub fn move_hours(terrain: Terrain) -> Option<u32> {
    match terrain {
        Terrain::Sea => None,
        Terrain::Shallows => Some(48),
        Terrain::Plains => Some(24),
        Terrain::Desert | Terrain::Urban => Some(30),
        Terrain::Forest | Terrain::Hills => Some(36),
        Terrain::Marsh => Some(48),
        Terrain::Mountains => Some(60),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DivisionId(u32);

impl DivisionId {
    pub fn from_raw(n: u32) -> Self {
        Self(n)
    }
}

/// What the player has handed a division over to (see `ai::run`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub enum Front {
    /// Only the player's own orders.
    #[default]
    Off,
    /// Spread along the borders with enemies and hold them.
    Hold,
    /// Like `Hold`, but rested divisions also attack weak or empty enemy
    /// provinces next to them.
    Attack,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Division {
    pub id: DivisionId,
    pub owner: CountryId,
    /// Per-country number, used in the name ("3rd Division").
    pub number: u32,
    pub pos: HexCoord,
    /// Provinces still to walk through, next one first.
    pub path: Vec<HexCoord>,
    /// Hours spent so far moving toward `path[0]`.
    progress: u32,
    /// Fighting spirit, 0..=MAX_ORG. A division at 0 can't attack and
    /// retreats when attacked.
    pub org: f32,
    /// Manpower and equipment, 0..=MAX_STRENGTH. At 0 the division is gone.
    pub strength: f32,
    /// Front assignment; every division starts holding the front. Manual
    /// orders pause it (see `manual`); the front buttons toggle it off.
    pub front: Front,
    /// The country whose border the front runs along; `None` for every
    /// country at war with the owner. A front against a country at peace
    /// is only held, never attacked across.
    #[serde(default)]
    pub front_against: Option<CountryId>,
    /// Attacking `path[0]` without moving in: once nobody is left to
    /// fight there, the division stays where it is.
    #[serde(default)]
    pub attack_only: bool,
    /// Carrying out a player's order: the front AI leaves it alone (front
    /// assignment kept) until the order is done and its path is empty.
    #[serde(default)]
    pub manual: bool,
    /// Broken and falling back to `path[0]` at normal speed. A retreating
    /// division can't be attacked and takes no orders; it is lost only if
    /// the enemy captures the province it falls back to first.
    pub retreating: bool,
}

impl Division {
    fn take_damage(&mut self, org_damage: f32) {
        self.org = (self.org - org_damage).max(0.0);
        self.strength = (self.strength - org_damage * STRENGTH_LOSS).max(0.0);
    }

    pub fn name(&self) -> String {
        format!("{} Division", ordinal(self.number))
    }

    /// How far (0..1) this division is toward the next province on its
    /// path, or `None` if it isn't moving.
    pub fn step_fraction(&self, map: &Map) -> Option<f32> {
        let &next = self.path.first()?;
        Some(self.progress as f32 / province_cost(map, next) as f32)
    }

    /// Hours left until this division reaches the end of its path.
    pub fn hours_to_arrive(&self, map: &Map) -> u32 {
        let total: u32 = self.path.iter().map(|&c| province_cost(map, c)).sum();
        total.saturating_sub(self.progress)
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct Units {
    divisions: Vec<Division>,
    next_id: u32,
    /// Next division number per country, so names aren't reused.
    next_number: HashMap<CountryId, u32>,
}

impl Units {
    /// Gives every country starting divisions spread across its land.
    pub fn spawn_initial(map: &Map) -> Self {
        let mut units = Self::default();
        for (country, _) in map.countries() {
            let land: Vec<HexCoord> = map
                .provinces()
                .iter()
                .filter(|p| p.owner == Some(country))
                .map(|p| p.coord)
                .collect();
            let per_full = MAX_STRENGTH / START_STRENGTH;
            let full = (land.len() as f32 / PROVINCES_PER_FULL_DIVISION).min(MAX_FULL_START_DIVISIONS);
            let count = ((full * per_full) as usize).max(1);
            for pos in spread_out(&land, count) {
                units.add_with_strength(country, pos, START_STRENGTH);
            }
        }
        units
    }

    pub fn add(&mut self, owner: CountryId, pos: HexCoord) -> DivisionId {
        self.add_with_strength(owner, pos, MAX_STRENGTH)
    }

    /// A new division with `strength` (of `MAX_STRENGTH`) to start with.
    pub fn add_with_strength(&mut self, owner: CountryId, pos: HexCoord, strength: f32) -> DivisionId {
        let id = DivisionId(self.next_id);
        self.next_id += 1;
        let next = self.next_number.entry(owner).or_insert(1);
        let number = *next;
        *next += 1;
        self.divisions.push(Division {
            id,
            owner,
            number,
            pos,
            path: Vec::new(),
            progress: 0,
            org: MAX_ORG,
            strength: strength.clamp(0.0, MAX_STRENGTH),
            front: Front::Hold,
            front_against: None,
            attack_only: false,
            manual: false,
            retreating: false,
        });
        id
    }

    pub fn iter(&self) -> impl Iterator<Item = &Division> {
        self.divisions.iter()
    }

    pub fn get(&self, id: DivisionId) -> Option<&Division> {
        self.divisions.iter().find(|d| d.id == id)
    }

    /// Divisions of `owner` standing in `coord`.
    pub fn owned_at(&self, owner: CountryId, coord: HexCoord) -> Vec<DivisionId> {
        self.divisions
            .iter()
            .filter(|d| d.owner == owner && d.pos == coord)
            .map(|d| d.id)
            .collect()
    }

    /// Orders a division to walk to `target`. Returns false if there is no
    /// path; the division then keeps its current orders.
    pub fn order_move(
        &mut self,
        map: &Map,
        diplomacy: &Diplomacy,
        id: DivisionId,
        target: HexCoord,
    ) -> bool {
        let Some(d) = self
            .divisions
            .iter_mut()
            .find(|d| d.id == id && !d.retreating)
        else {
            return false;
        };
        let Some(path) = find_path(map, diplomacy, d.owner, d.pos, target) else {
            return false;
        };
        // Keep progress if the first step is unchanged, so re-ordering a
        // moving division doesn't make it start that step over.
        if d.path.first() != path.first() {
            d.progress = 0;
        }
        d.path = path;
        d.attack_only = false;
        true
    }

    /// Orders a division to attack the neighbouring province `target`
    /// without moving in afterwards. Only possible if enemies are there.
    pub fn order_attack(&mut self, diplomacy: &Diplomacy, id: DivisionId, target: HexCoord) -> bool {
        let Some(i) = self.divisions.iter().position(|d| d.id == id && !d.retreating) else {
            return false;
        };
        let (owner, pos) = (self.divisions[i].owner, self.divisions[i].pos);
        let enemies_there = self.divisions.iter().any(|e| {
            e.pos == target && e.strength > 0.0 && !e.retreating && diplomacy.at_war(owner, e.owner)
        });
        if !pos.neighbors().contains(&target) || !enemies_there {
            return false;
        }
        let d = &mut self.divisions[i];
        if d.path.first() != Some(&target) {
            d.progress = 0;
        }
        d.path = vec![target];
        d.attack_only = true;
        true
    }

    /// Marks a division as carrying out a player's order (see
    /// [`Division::manual`]).
    pub fn set_manual(&mut self, id: DivisionId) {
        if let Some(d) = self.divisions.iter_mut().find(|d| d.id == id) {
            d.manual = !d.path.is_empty();
        }
    }

    /// Puts a division on the front against every enemy.
    pub fn set_front(&mut self, id: DivisionId, front: Front) {
        self.set_front_against(id, front, None);
    }

    /// Puts a division on the front along the border with `against`
    /// (`None`: every country at war with its owner).
    pub fn set_front_against(&mut self, id: DivisionId, front: Front, against: Option<CountryId>) {
        if let Some(d) = self.divisions.iter_mut().find(|d| d.id == id) {
            d.front = front;
            d.front_against = against;
        }
    }

    /// Divisions on the front along `country`'s border (gone: defeated)
    /// switch to the front against every enemy, keeping attack or hold.
    pub fn drop_front_against(&mut self, country: CountryId) {
        for d in &mut self.divisions {
            if d.front_against == Some(country) {
                d.front_against = None;
            }
        }
    }

    /// Stops a division where it is, cancelling its orders.
    pub fn halt(&mut self, id: DivisionId) {
        if let Some(d) = self
            .divisions
            .iter_mut()
            .find(|d| d.id == id && !d.retreating)
        {
            d.path.clear();
            d.progress = 0;
            d.attack_only = false;
        }
    }

    #[cfg(test)]
    pub fn damage_for_test(&mut self, id: DivisionId, strength: f32) {
        if let Some(d) = self.divisions.iter_mut().find(|d| d.id == id) {
            d.strength -= strength;
        }
    }

    /// Whether any division of `country` is below full strength.
    pub fn has_damaged(&self, country: CountryId) -> bool {
        self.divisions
            .iter()
            .any(|d| d.owner == country && d.strength < MAX_STRENGTH)
    }

    /// Strength `country`'s living divisions have, and would have at full
    /// strength.
    pub fn army_strength(&self, country: CountryId) -> (f32, f32) {
        self.divisions
            .iter()
            .filter(|d| d.owner == country && d.strength > 0.0)
            .fold((0.0, 0.0), |(have, full), d| (have + d.strength, full + MAX_STRENGTH))
    }

    /// Reinforces `country`'s damaged divisions from `sources` (strength
    /// points, used in order), each division taking in at most `cap` this
    /// call. Returns what was used from each source.
    pub fn reinforce_capped(&mut self, country: CountryId, cap: f32, sources: &[f32]) -> Vec<f32> {
        let room: Vec<(usize, f32)> = self
            .divisions
            .iter()
            .enumerate()
            .filter(|(_, d)| d.owner == country && d.strength > 0.0 && d.strength < MAX_STRENGTH)
            .map(|(i, d)| (i, cap.min(MAX_STRENGTH - d.strength)))
            .collect();
        let total_room: f32 = room.iter().map(|&(_, r)| r).sum();
        let mut left = total_room;
        let used: Vec<f32> = sources
            .iter()
            .map(|&s| {
                let take = s.max(0.0).min(left);
                left -= take;
                take
            })
            .collect();
        let given = total_room - left;
        if given > 0.0 {
            // Each division gets its share of the room it had.
            for &(i, r) in &room {
                let d = &mut self.divisions[i];
                d.strength = (d.strength + given * r / total_room).min(MAX_STRENGTH);
            }
        }
        used
    }

    /// How many of `country`'s divisions are below full strength.
    pub fn damaged_count(&self, country: CountryId) -> usize {
        self.divisions
            .iter()
            .filter(|d| d.owner == country && d.strength > 0.0 && d.strength < MAX_STRENGTH)
            .count()
    }

    /// Spreads `points` of strength evenly over the damaged (but alive)
    /// divisions among `idx`, never above full strength. Returns what is
    /// left over.
    fn fill_evenly(&mut self, idx: &[usize], points: f32) -> f32 {
        let mut left = points;
        // A few passes, so what a nearly-full division can't take goes
        // to the others.
        for _ in 0..4 {
            let damaged: Vec<usize> = idx
                .iter()
                .copied()
                .filter(|&i| {
                    let d = &self.divisions[i];
                    d.strength > 0.0 && d.strength < MAX_STRENGTH
                })
                .collect();
            if damaged.is_empty() || left <= 0.0 {
                break;
            }
            let share = left / damaged.len() as f32;
            for i in damaged {
                let d = &mut self.divisions[i];
                let add = share.min(MAX_STRENGTH - d.strength);
                d.strength += add;
                left -= add;
            }
        }
        left
    }

    /// Destroys division `victim`. `by`, the divisions that destroyed it,
    /// capture part of its equipment: they refill first, then the rest of
    /// their country's damaged divisions, nearest first. What nobody can
    /// use is pushed to `captured` as (country, strength points), for
    /// training.
    fn destroy(&mut self, victim: usize, by: &[usize], captured: &mut Vec<(CountryId, f32)>) {
        let v = &mut self.divisions[victim];
        let loot = v.strength * CAPTURE_SHARE;
        let (at, loser) = (v.pos, v.owner);
        v.strength = 0.0;
        let Some(&first) = by.iter().find(|&&i| self.divisions[i].strength > 0.0) else {
            return;
        };
        let country = self.divisions[first].owner;
        if country == loser {
            return;
        }
        let takers: Vec<usize> = by
            .iter()
            .copied()
            .filter(|&i| self.divisions[i].owner == country)
            .collect();
        let mut left = self.fill_evenly(&takers, loot);

        let mut others: Vec<usize> = (0..self.divisions.len())
            .filter(|&i| {
                let d = &self.divisions[i];
                d.owner == country
                    && d.strength > 0.0
                    && d.strength < MAX_STRENGTH
                    && !takers.contains(&i)
            })
            .collect();
        others.sort_by_key(|&i| (self.divisions[i].pos.distance(at), i));
        for i in others {
            if left <= 0.0 {
                break;
            }
            let d = &mut self.divisions[i];
            let add = left.min(MAX_STRENGTH - d.strength);
            d.strength += add;
            left -= add;
        }
        if left > 0.0 {
            captured.push((country, left));
        }
    }

    /// Removes every division of `country` (e.g. when it is defeated).
    pub fn remove_country(&mut self, country: CountryId) {
        self.divisions.retain(|d| d.owner != country);
    }

    /// Adds a waypoint: after its current path, the division continues to
    /// `target`. Returns false if there is no path from the current end.
    pub fn order_move_append(
        &mut self,
        map: &Map,
        diplomacy: &Diplomacy,
        id: DivisionId,
        target: HexCoord,
    ) -> bool {
        let Some(d) = self
            .divisions
            .iter_mut()
            .find(|d| d.id == id && !d.retreating)
        else {
            return false;
        };
        let from = d.path.last().copied().unwrap_or(d.pos);
        let Some(more) = find_path(map, diplomacy, d.owner, from, target) else {
            return false;
        };
        d.path.extend(more);
        d.attack_only = false;
        true
    }

    /// Indices of the divisions in each province, for fast lookups.
    fn occupancy(&self) -> HashMap<HexCoord, Vec<usize>> {
        let mut occ: HashMap<HexCoord, Vec<usize>> = HashMap::new();
        for (i, d) in self.divisions.iter().enumerate() {
            occ.entry(d.pos).or_default().push(i);
        }
        occ
    }

    /// Indices of divisions in `coord` that are at war with `country`.
    fn enemies_in<'a>(
        &'a self,
        occ: &'a HashMap<HexCoord, Vec<usize>>,
        diplomacy: &'a Diplomacy,
        country: CountryId,
        coord: HexCoord,
    ) -> impl Iterator<Item = usize> + 'a {
        occ.get(&coord)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |&i| {
                let d = &self.divisions[i];
                !d.retreating && d.strength > 0.0 && diplomacy.at_war(country, d.owner)
            })
    }

    /// Like [`Self::is_attacking`], using a precomputed occupancy.
    fn attacking_in(
        &self,
        occ: &HashMap<HexCoord, Vec<usize>>,
        diplomacy: &Diplomacy,
        d: &Division,
    ) -> bool {
        !d.retreating
            && d.path.first().is_some_and(|&next| {
                self.enemies_in(occ, diplomacy, d.owner, next)
                    .next()
                    .is_some()
            })
    }

    /// Whether a division of a country at war with `country` is in `coord`.
    fn enemy_at(&self, diplomacy: &Diplomacy, country: CountryId, coord: HexCoord) -> bool {
        self.divisions
            .iter()
            .any(|d| d.pos == coord && diplomacy.at_war(country, d.owner))
    }

    /// Whether division `d` is attacking: its next step holds enemies
    /// that defend it (retreating ones don't).
    pub fn is_attacking(&self, diplomacy: &Diplomacy, d: &Division) -> bool {
        !d.retreating
            && d.path.first().is_some_and(|&next| {
                self.divisions
                    .iter()
                    .any(|e| e.pos == next && !e.retreating && diplomacy.at_war(d.owner, e.owner))
            })
    }

    /// Advances the war by one hour: battles, retreats, movement,
    /// occupation and recovery. Returns equipment captured from destroyed
    /// enemies that no division could use, as (country, strength points).
    pub fn tick(&mut self, map: &mut Map, diplomacy: &Diplomacy) -> Vec<(CountryId, f32)> {
        let n = self.divisions.len();
        let mut captured = Vec::new();
        let mut in_combat = vec![false; n];
        // Positions at the start of the hour; battles and movement are
        // decided from these.
        let occ = self.occupancy();
        let attacking: Vec<bool> = self
            .divisions
            .iter()
            .map(|d| self.attacking_in(&occ, diplomacy, d))
            .collect();

        // Battles: one per province that someone is attacking into.
        let mut battles: HashMap<HexCoord, Vec<usize>> = HashMap::new();
        for (i, d) in self.divisions.iter().enumerate() {
            if d.org > 0.0 && attacking[i] {
                battles.entry(d.path[0]).or_default().push(i);
            }
        }
        for (&target, attackers) in &battles {
            let side = self.divisions[attackers[0]].owner;
            let defenders: Vec<usize> = self.enemies_in(&occ, diplomacy, side, target).collect();
            let power = |idx: &[usize], per: f32| -> f32 {
                idx.iter()
                    .map(|&i| per * self.divisions[i].strength / MAX_STRENGTH)
                    .sum()
            };
            let terrain = map.get(target).map_or(Terrain::Plains, |p| p.terrain);
            let to_defenders = power(attackers, ATTACK) * terrain_defense(terrain);
            let to_attackers = power(&defenders, DEFENSE);
            for &i in &defenders {
                self.divisions[i].take_damage(to_defenders / defenders.len() as f32);
                in_combat[i] = true;
            }
            for &i in attackers {
                self.divisions[i].take_damage(to_attackers / attackers.len() as f32);
                in_combat[i] = true;
            }
        }

        // Broken attackers give up the attack; broken defenders retreat,
        // or are destroyed if there is nowhere to go.
        for i in 0..n {
            if !in_combat[i] || self.divisions[i].org > 0.0 || self.divisions[i].strength <= 0.0 {
                continue;
            }
            if attacking[i] {
                let d = &mut self.divisions[i];
                d.path.clear();
                d.progress = 0;
                d.attack_only = false;
            } else {
                match self.retreat_target(map, diplomacy, i) {
                    Some(to) => {
                        let d = &mut self.divisions[i];
                        d.path = vec![to];
                        d.progress = 0;
                        d.retreating = true;
                    }
                    None => {
                        let by = battles
                            .get(&self.divisions[i].pos)
                            .cloned()
                            .unwrap_or_default();
                        self.destroy(i, &by, &mut captured);
                    }
                }
            }
        }

        // Movement for everyone not fighting; retreats first, so a retreat
        // finishing in the same hour as an enemy capturing its target
        // gets there in time.
        let order: Vec<usize> = (0..n)
            .filter(|&i| self.divisions[i].retreating)
            .chain((0..n).filter(|&i| !self.divisions[i].retreating))
            .collect();
        for i in order {
            if in_combat[i] || attacking[i] || self.divisions[i].strength <= 0.0 {
                continue;
            }
            let Some(&next) = self.divisions[i].path.first() else {
                continue;
            };
            let (owner, retreating) = (self.divisions[i].owner, self.divisions[i].retreating);
            // Attacking without moving in, and nobody is left to fight:
            // the attack is over and the division stays.
            if self.divisions[i].attack_only && !retreating {
                let d = &mut self.divisions[i];
                d.path.clear();
                d.progress = 0;
                d.attack_only = false;
                continue;
            }
            if retreating {
                // Cut off: the enemy captured the province it falls back to.
                // The enemies there take its equipment.
                if !map.owner_at(next).is_some_and(|o| friendly(diplomacy, owner, o)) {
                    let captors: Vec<usize> = (0..n)
                        .filter(|&j| {
                            let e = &self.divisions[j];
                            e.pos == next && e.strength > 0.0 && diplomacy.at_war(owner, e.owner)
                        })
                        .collect();
                    self.destroy(i, &captors, &mut captured);
                    continue;
                }
            }

            // An enemy got there first this hour: wait at the border,
            // keeping the progress, and attack it next hour instead of
            // walking in beside it.
            // The way ahead closed (the war that let it pass through
            // another country's land ended): stop here.
            if !retreating && !may_enter(map, diplomacy, owner, next) {
                self.divisions[i].path.clear();
                self.divisions[i].progress = 0;
                continue;
            }
            let arriving = self.divisions[i].progress + 1 >= province_cost(map, next);
            let taken = self.divisions.iter().any(|e| {
                e.pos == next
                    && e.strength > 0.0
                    && !e.retreating
                    && diplomacy.at_war(owner, e.owner)
            });
            if arriving && !retreating && taken {
                continue;
            }
            let d = &mut self.divisions[i];
            d.progress += 1;
            if d.progress < province_cost(map, next) {
                continue;
            }
            d.pos = next;
            d.path.remove(0);
            d.progress = 0;
            if retreating {
                d.retreating = !d.path.is_empty();
                continue;
            }
            // Walking into enemy land occupies it.
            if let Some(land) = map.owner_at(next) {
                if diplomacy.at_war(owner, land) {
                    map.set_owner(next, owner);
                }
            }
        }

        for (d, fought) in self.divisions.iter_mut().zip(&in_combat) {
            if !fought {
                d.org = (d.org + ORG_REGEN).min(MAX_ORG);
            }
            // Order done (arrived, or stopped): back to the front AI.
            if d.path.is_empty() {
                d.manual = false;
            }
        }
        self.divisions.retain(|d| d.strength > 0.0);
        captured
    }

    /// Whether a (non-retreating) enemy of `country` is about to step
    /// into `coord`.
    fn under_attack(&self, diplomacy: &Diplomacy, country: CountryId, coord: HexCoord) -> bool {
        self.divisions.iter().any(|a| {
            !a.retreating
                && a.strength > 0.0
                && a.path.first() == Some(&coord)
                && diplomacy.at_war(a.owner, country)
        })
    }

    /// Where division `i` can fall back to: a neighbouring province of its
    /// own country (or a co-belligerent's) with no enemies in it or heading into it, as far from
    /// the attack as possible.
    fn retreat_target(&self, map: &Map, diplomacy: &Diplomacy, i: usize) -> Option<HexCoord> {
        let d = &self.divisions[i];
        let attackers: Vec<HexCoord> = self
            .divisions
            .iter()
            .filter(|a| a.path.first() == Some(&d.pos) && diplomacy.at_war(a.owner, d.owner))
            .map(|a| a.pos)
            .collect();
        d.pos
            .neighbors()
            .into_iter()
            .filter(|&c| {
                map.get(c).is_some_and(|p| {
                    p.owner.is_some_and(|o| friendly(diplomacy, d.owner, o))
                        && move_hours(p.terrain).is_some()
                })
                    && !self.enemy_at(diplomacy, d.owner, c)
                    && !self.under_attack(diplomacy, d.owner, c)
            })
            .max_by_key(|&c| attackers.iter().map(|&a| a.distance(c)).sum::<i32>())
    }

    /// Draws every division. Front marks are shown only on `player`'s:
    /// for other countries the AI moves everything anyway.
    pub fn draw(
        &self,
        map: &Map,
        diplomacy: &Diplomacy,
        camera: &Camera,
        selected: &[DivisionId],
        player: Option<CountryId>,
    ) {
        let to_screen = |c: HexCoord| camera.world_to_screen(c.to_world(HEX_SIZE));

        // Remaining paths of selected divisions, beyond their current step.
        for d in self.divisions.iter().filter(|d| selected.contains(&d.id)) {
            for pair in d.path.windows(2) {
                let (a, b) = (to_screen(pair[0]), to_screen(pair[1]));
                draw_line(a.x, a.y, b.x, b.y, 2.0, PATH_COLOR);
            }
            if let Some(&end) = d.path.last() {
                let e = to_screen(end);
                draw_circle(e.x, e.y, 5.0, PATH_COLOR);
            }
        }

        // One counter per stack of divisions in the same province and country.
        #[derive(Default)]
        struct Stack {
            count: usize,
            selected: bool,
            front: Front,
            org: f32,
            strength: f32,
        }
        let mut stacks: HashMap<(HexCoord, CountryId), Stack> = HashMap::new();
        for d in &self.divisions {
            let stack = stacks.entry((d.pos, d.owner)).or_default();
            stack.count += 1;
            stack.selected |= selected.contains(&d.id);
            if Some(d.owner) == player {
                stack.front = stack.front.max(d.front);
            }
            stack.org += d.org;
            stack.strength += d.strength;
        }

        // Counters keep a readable size, but zoomed far out (where they
        // would cover whole groups of hexes) they become small dark boxes
        // that scale with the map.
        let natural = HEX_SIZE * camera.zoom * 1.3;
        let compact = natural < COMPACT_WIDTH;
        let w = if compact {
            natural
        } else {
            natural.clamp(26.0, 48.0)
        };
        let h = w * 0.62;
        let (sw, sh) = (screen_width(), screen_height());
        // A fixed order (a HashMap's changes every frame, which made
        // counters sharing a province flicker), and stacks of different
        // countries in one province (e.g. an enemy walking into a tile a
        // division is still retreating out of) placed one above the other.
        let mut ordered: Vec<(&(HexCoord, CountryId), &Stack)> = stacks.iter().collect();
        ordered.sort_by_key(|((pos, owner), _)| (pos.row, pos.col, *owner));
        let mut sharing: HashMap<HexCoord, (usize, usize)> = HashMap::new();
        for ((pos, _), _) in &ordered {
            sharing.entry(*pos).or_default().1 += 1;
        }
        let mut labels = Vec::new();
        for (&(pos, owner), stack) in ordered {
            let slot = sharing.get_mut(&pos).expect("counted above");
            let (k, n) = (slot.0 as f32, slot.1 as f32);
            slot.0 += 1;
            let step = h + if compact { 2.0 } else { 9.0 };
            let c = to_screen(pos) + vec2(0.0, (k - (n - 1.0) / 2.0) * step);
            if c.x < -w || c.y < -w || c.x > sw + w || c.y > sh + w {
                continue;
            }
            let color = map.country(owner).color;
            if compact {
                // Dark like a full counter, so it stands out on the
                // country's own color, with a strip of that color.
                let (x, y) = (c.x - w / 2.0, c.y - h / 2.0);
                draw_rectangle(x, y, w, h, Color::new(0.12, 0.12, 0.12, 0.95));
                draw_rectangle(x, y, w * 0.3, h, color);
                let (outline, thickness) = if stack.selected {
                    (YELLOW, 2.0)
                } else {
                    (BLACK, 1.0)
                };
                draw_rectangle_lines(x, y, w, h, thickness, outline);
                continue;
            }
            labels.extend(draw_counter(c, w, h, color, stack.count, stack.selected));
            // Corner mark: orange holds the front, red attacks.
            let mark = match stack.front {
                Front::Off => None,
                Front::Hold => Some(FRONT_COLOR),
                Front::Attack => Some(OFFENSIVE_COLOR),
            };
            if let Some(mark) = mark {
                let (x, y) = (c.x + w / 2.0, c.y - h / 2.0);
                let s = h * 0.6;
                draw_triangle(vec2(x, y), vec2(x - s, y), vec2(x, y + s), mark);
            }
            let n = stack.count as f32;
            let org = stack.org / n / MAX_ORG;
            let strength = stack.strength / n / MAX_STRENGTH;
            draw_status_bars(c, w, h, org, strength);
        }

        // All counter numbers in one go (see `draw_counter`).
        for (text, x, y, size) in &labels {
            draw_text(text, *x, *y, f32::from(*size), WHITE);
        }

        let occ = self.occupancy();
        // Every moving division: an arrow from its counter to the next
        // province that fills up as the division gets there. Drawn on top,
        // since counters cover most of the gap between neighbouring hexes.
        // Selected divisions' arrows are outlined in yellow and drawn last,
        // so in a stack going different ways it's clear whose is whose.
        let (picked, others): (Vec<&Division>, Vec<&Division>) =
            self.divisions.iter().partition(|d| selected.contains(&d.id));
        for (d, highlight) in others.into_iter().map(|d| (d, false)).chain(picked.into_iter().map(|d| (d, true))) {
            let Some(&next) = d.path.first() else {
                continue;
            };
            // Zoomed far out, only the player's own arrows.
            if compact && Some(d.owner) != player {
                continue;
            }
            let (from, center) = (to_screen(d.pos), to_screen(next));
            let mut start = from + counter_exit(center - from, w, h);
            // Stop at the edge of a counter standing in the target, so
            // the head isn't hidden on it.
            let mut to = if occ.contains_key(&next) {
                center + counter_exit(from - center, w, h)
            } else {
                center
            };
            // Two provinces attacking or moving into each other: shift
            // both arrows sideways (each to its own right) so they sit
            // side by side instead of on top of each other.
            let opposed = self
                .divisions
                .iter()
                .any(|e| e.pos == next && e.path.first() == Some(&d.pos));
            if opposed {
                let shift = (to - from).normalize_or_zero().perp() * -(h * 0.3).clamp(3.0, 7.0);
                start += shift;
                to += shift;
            }
            let defenders: Vec<f32> = self
                .enemies_in(&occ, diplomacy, d.owner, next)
                .map(|i| self.divisions[i].org)
                .collect();
            if d.retreating {
                let fraction = d.step_fraction(map).unwrap_or(0.0);
                draw_arrow(start, to, fraction, RETREAT_COLOR, highlight);
            } else if !defenders.is_empty() {
                // Fill shows how worn down the defenders are.
                let avg = defenders.iter().sum::<f32>() / defenders.len() as f32;
                draw_arrow(start, to, 1.0 - avg / MAX_ORG, ATTACK_COLOR, highlight);
            } else if let Some(fraction) = d.step_fraction(map) {
                draw_arrow(start, to, fraction, PROGRESS_COLOR, highlight);
            }
        }
    }
}

/// A country at war that has lost all its land is defeated: its wars end
/// and its remaining divisions are disbanded.
pub fn defeat_landless_countries(
    map: &Map,
    diplomacy: &mut Diplomacy,
    units: &mut Units,
) -> Vec<CountryId> {
    let at_war: Vec<CountryId> = map
        .countries()
        .map(|(id, _)| id)
        .filter(|&id| diplomacy.enemies(id).next().is_some())
        .collect();
    let mut defeated = Vec::new();
    for country in at_war {
        if map.province_count(country) == 0 {
            diplomacy.end_wars_of(country);
            units.remove_country(country);
            units.drop_front_against(country);
            defeated.push(country);
        }
    }
    defeated
}

const PATH_COLOR: Color = Color::new(0.1, 0.9, 0.2, 0.9);
const PROGRESS_COLOR: Color = Color::new(0.2, 1.0, 0.3, 1.0);
const PROGRESS_BACK: Color = Color::new(0.0, 0.0, 0.0, 0.7);
const ATTACK_COLOR: Color = Color::new(1.0, 0.25, 0.2, 1.0);
const RETREAT_COLOR: Color = WHITE;
/// When counters would naturally be narrower than this (px), they are
/// drawn as small boxes instead.
const COMPACT_WIDTH: f32 = 12.0;
const FRONT_COLOR: Color = Color::new(1.0, 0.6, 0.1, 1.0);
const OFFENSIVE_COLOR: Color = Color::new(0.9, 0.1, 0.1, 1.0);
const ORG_COLOR: Color = Color::new(0.3, 0.85, 0.3, 1.0);
const STRENGTH_COLOR: Color = Color::new(0.95, 0.7, 0.2, 1.0);

/// Two bars under a counter: organization (green) above strength (amber),
/// each a fraction 0..1 of the maximum.
fn draw_status_bars(center: Vec2, w: f32, h: f32, org: f32, strength: f32) {
    let (x, y) = (center.x - w / 2.0, center.y + h / 2.0);
    draw_rectangle(x, y, w, 7.0, PROGRESS_BACK);
    let inner = w - 2.0;
    draw_rectangle(
        x + 1.0,
        y + 1.0,
        inner * org.clamp(0.0, 1.0),
        2.0,
        ORG_COLOR,
    );
    draw_rectangle(
        x + 1.0,
        y + 4.0,
        inner * strength.clamp(0.0, 1.0),
        2.0,
        STRENGTH_COLOR,
    );
}

/// Arrow from `from` to `to`: a dark track with a `color` fill covering
/// `fraction` of it, and an arrowhead at `to`.
fn draw_arrow(from: Vec2, to: Vec2, fraction: f32, color: Color, highlight: bool) {
    let dir = (to - from).normalize_or_zero();
    let side = dir.perp();
    let head = (from.distance(to) * 0.45).clamp(5.0, 10.0);
    let base = to - dir * head;
    let filled = from + (base - from) * fraction.min(1.0);
    let (left, right) = (base + side * head * 0.7, base - side * head * 0.7);
    if highlight {
        // A yellow rim around the whole arrow, like a selected counter's.
        draw_line(from.x, from.y, base.x, base.y, 11.0, YELLOW);
        let grow = 2.5;
        draw_triangle(
            to + dir * grow,
            left + (side - dir) * grow,
            right - (side + dir) * grow,
            YELLOW,
        );
    }
    draw_line(from.x, from.y, base.x, base.y, 7.0, PROGRESS_BACK);
    draw_line(from.x, from.y, filled.x, filled.y, 4.0, color);
    let head_color = if fraction >= 1.0 {
        color
    } else {
        PROGRESS_BACK
    };
    draw_triangle(to, left, right, head_color);
    // Outline in the arrow's color, so an unfilled head still shows
    // against dark counters.
    draw_triangle_lines(to, left, right, 1.5, color);
}

/// Offset from a counter's center to where a line in direction `dir`
/// leaves the counter's `w` x `h` box.
fn counter_exit(dir: Vec2, w: f32, h: f32) -> Vec2 {
    let tx = if dir.x == 0.0 {
        f32::INFINITY
    } else {
        w / 2.0 / dir.x.abs()
    };
    let ty = if dir.y == 0.0 {
        f32::INFINITY
    } else {
        h / 2.0 / dir.y.abs()
    };
    let t = tx.min(ty);
    if t.is_finite() { dir * t } else { Vec2::ZERO }
}

/// A NATO-style infantry counter: a dark box with a country-colored
/// strip, an infantry symbol (box with an X), and the stack size.
/// The count isn't drawn here but returned as a label (text, x, y, size),
/// so the caller can draw all labels together: switching between shapes
/// and text starts a new GPU draw call each time, and the first frame
/// needing many of them (the first zoom in) stalls while macroquad
/// creates their buffers.
fn draw_counter(
    center: Vec2,
    w: f32,
    h: f32,
    color: Color,
    count: usize,
    selected: bool,
) -> Option<(String, f32, f32, u16)> {
    let (x, y) = (center.x - w / 2.0, center.y - h / 2.0);
    draw_rectangle(x, y, w, h, Color::new(0.12, 0.12, 0.12, 0.95));
    let strip = w * 0.14;
    draw_rectangle(x, y, strip, h, color);
    let (outline, thickness) = if selected {
        (YELLOW, 2.5)
    } else {
        (BLACK, 1.5)
    };
    draw_rectangle_lines(x, y, w, h, thickness, outline);

    let symbol = Color::new(0.9, 0.9, 0.9, 1.0);
    let (sx, sy) = (x + strip + w * 0.06, y + h * 0.22);
    let (sw, sh) = (w * 0.38, h * 0.56);
    draw_rectangle_lines(sx, sy, sw, sh, 1.0, symbol);
    draw_line(sx, sy, sx + sw, sy + sh, 1.0, symbol);
    draw_line(sx, sy + sh, sx + sw, sy, 1.0, symbol);

    // Only sizes the font was preloaded at (see ui::preload_font).
    let Some(size) = [24_u16, 20, 16]
        .into_iter()
        .find(|&s| f32::from(s) <= h * 1.05)
    else {
        return None;
    };
    let text = count.to_string();
    let dims = measure_text(&text, None, size, 1.0);
    let tx = x + w * 0.64 + (w * 0.32 - dims.width) / 2.0;
    let ty = y + (h + dims.offset_y) / 2.0 - 1.0;
    Some((text, tx, ty, size))
}

/// 1 -> "1st", 2 -> "2nd", 11 -> "11th", 23 -> "23rd".
fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

fn province_cost(map: &Map, coord: HexCoord) -> u32 {
    map.get(coord)
        .and_then(|p| move_hours(p.terrain))
        .unwrap_or(u32::MAX)
}

/// Picks `count` provinces spread evenly over `land`: farthest-point
/// sampling for a first guess (which favours edges), then a few rounds of
/// Lloyd relaxation to pull each pick to the middle of the area it covers.
fn spread_out(land: &[HexCoord], count: usize) -> Vec<HexCoord> {
    if land.is_empty() {
        return Vec::new();
    }
    let n = land.len() as f32;
    let mean = land.iter().fold(Vec2::ZERO, |acc, c| acc + c.to_world(1.0)) / n;
    let first = *land
        .iter()
        .min_by(|a, b| {
            let da = a.to_world(1.0).distance_squared(mean);
            let db = b.to_world(1.0).distance_squared(mean);
            da.total_cmp(&db)
        })
        .expect("land is not empty");

    let mut picked = vec![first];
    let mut nearest: Vec<i32> = land.iter().map(|c| c.distance(first)).collect();
    while picked.len() < count.min(land.len()) {
        let (i, _) = nearest
            .iter()
            .enumerate()
            .max_by_key(|&(_, d)| *d)
            .expect("land is not empty");
        let next = land[i];
        picked.push(next);
        for (d, c) in nearest.iter_mut().zip(land) {
            *d = (*d).min(c.distance(next));
        }
    }

    for _ in 0..4 {
        let mut sums = vec![(Vec2::ZERO, 0.0_f32); picked.len()];
        for c in land {
            let i = nearest_index(&picked, *c);
            sums[i].0 += c.to_world(1.0);
            sums[i].1 += 1.0;
        }
        for (i, (sum, n)) in sums.into_iter().enumerate() {
            if n > 0.0 {
                let centroid = sum / n;
                let moved = *land
                    .iter()
                    .min_by(|a, b| {
                        let da = a.to_world(1.0).distance_squared(centroid);
                        let db = b.to_world(1.0).distance_squared(centroid);
                        da.total_cmp(&db)
                    })
                    .expect("land is not empty");
                // Never stack two picks in one province.
                if !picked.contains(&moved) {
                    picked[i] = moved;
                }
            }
        }
    }
    picked
}

fn nearest_index(points: &[HexCoord], c: HexCoord) -> usize {
    (0..points.len())
        .min_by_key(|&i| points[i].distance(c))
        .expect("points is not empty")
}

/// Whether `land` is `owner`'s own or a co-belligerent's: land its
/// divisions may pass through without taking it.
fn friendly(diplomacy: &Diplomacy, owner: CountryId, land: CountryId) -> bool {
    land == owner || diplomacy.co_belligerents(owner, land)
}

/// Whether `owner`'s divisions may enter `coord`: friendly land (see
/// [`friendly`]), enemy land, or ownerless shallows, and not impassable.
fn may_enter(map: &Map, diplomacy: &Diplomacy, owner: CountryId, coord: HexCoord) -> bool {
    map.get(coord).is_some_and(|p| {
        let allowed = match p.owner {
            Some(o) => friendly(diplomacy, owner, o) || diplomacy.at_war(owner, o),
            None => p.terrain == Terrain::Shallows,
        };
        allowed && move_hours(p.terrain).is_some()
    })
}

/// Cheapest path from `start` to `goal` (A*), excluding `start`, through
/// land `owner`'s divisions may enter (see [`may_enter`]).
pub fn find_path(
    map: &Map,
    diplomacy: &Diplomacy,
    owner: CountryId,
    start: HexCoord,
    goal: HexCoord,
) -> Option<Vec<HexCoord>> {
    let passable = |c: HexCoord| may_enter(map, diplomacy, owner, c);
    if !passable(goal) {
        return None;
    }
    if start == goal {
        return Some(Vec::new());
    }

    // Cheapest possible cost per step, so the heuristic never overestimates.
    let min_step = move_hours(Terrain::Plains).expect("plains are passable");
    let heuristic = |c: HexCoord| c.distance(goal) as u32 * min_step;

    let mut open = BinaryHeap::new();
    let mut cost: HashMap<HexCoord, u32> = HashMap::from([(start, 0)]);
    let mut came_from: HashMap<HexCoord, HexCoord> = HashMap::new();
    open.push(Reverse((heuristic(start), start.row, start.col)));

    while let Some(Reverse((_, row, col))) = open.pop() {
        let current = HexCoord::new(col, row);
        if current == goal {
            let mut path = vec![goal];
            let mut c = goal;
            while let Some(&prev) = came_from.get(&c) {
                if prev == start {
                    break;
                }
                path.push(prev);
                c = prev;
            }
            path.reverse();
            return Some(path);
        }
        let here = cost[&current];
        for next in current.neighbors() {
            if !passable(next) {
                continue;
            }
            let new_cost = here + province_cost(map, next);
            if cost.get(&next).is_none_or(|&old| new_cost < old) {
                cost.insert(next, new_cost);
                came_from.insert(next, current);
                open.push(Reverse((new_cost + heuristic(next), next.row, next.col)));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 5x3 map: country AAA on the left, a sea column, then BBB;
    /// the middle row of AAA has a mountain.
    const TEST_MAP: &str = "size 5 3
country AAA 1 1 1 A
country BBB 2 2 2 B
grid
AAA AAA AAA --- BBB
AAA AAA AAA --- BBB
AAA AAA AAA --- BBB
terrain
ppp~p
pmp~p
ppp~p
";

    fn setup() -> (Map, CountryId, CountryId) {
        let map = Map::parse(TEST_MAP).unwrap();
        let a = map.owner_at(HexCoord::new(0, 0)).unwrap();
        let b = map.owner_at(HexCoord::new(4, 0)).unwrap();
        (map, a, b)
    }

    #[test]
    fn enemies_arriving_together_do_not_share_a_province() {
        let map_text = "size 4 1
country AAA 1 1 1 A
country BBB 2 2 2 B
grid
AAA AAA BBB BBB
terrain
pppp
";
        let mut map = Map::parse(map_text).unwrap();
        let a = map.owner_at(HexCoord::new(0, 0)).unwrap();
        let b = map.owner_at(HexCoord::new(3, 0)).unwrap();
        let mut diplomacy = Diplomacy::default();
        diplomacy.declare_war(a, b);
        let mut units = Units::default();
        let middle = HexCoord::new(1, 0);
        let x = units.add(a, HexCoord::new(0, 0));
        let y = units.add(b, HexCoord::new(2, 0));
        units.order_move(&map, &diplomacy, x, middle);
        units.order_move(&map, &diplomacy, y, middle);
        let mut fought = false;
        for _ in 0..24 * 10 {
            units.tick(&mut map, &diplomacy);
            fought |= units.iter().any(|d| d.org < MAX_ORG / 2.0);
            // A retreating division may still be leaving as the winner
            // walks in; that is fine.
            let here: Vec<CountryId> = units
                .iter()
                .filter(|d| d.pos == middle && !d.retreating)
                .map(|d| d.owner)
                .collect();
            assert!(
                !(here.contains(&a) && here.contains(&b)),
                "enemies share {middle:?}"
            );
        }
        assert!(fought, "the second to arrive attacks the first");
    }

    #[test]
    fn path_avoids_mountain() {
        let (map, a, _) = setup();
        let path = find_path(
            &map,
            &Diplomacy::default(),
            a,
            HexCoord::new(0, 1),
            HexCoord::new(2, 1),
        )
        .unwrap();
        assert!(!path.contains(&HexCoord::new(1, 1)), "{path:?}");
        assert_eq!(path.last(), Some(&HexCoord::new(2, 1)));
    }

    #[test]
    fn shallows_can_be_crossed() {
        let text = "size 4 1\ncountry AAA 1 1 1 A\ngrid\nAAA --- --- AAA\nterrain\nps~p\n";
        let map = Map::parse(text).unwrap();
        let a = map.owner_at(HexCoord::new(0, 0)).unwrap();
        let none = Diplomacy::default();
        assert!(find_path(&map, &none, a, HexCoord::new(0, 0), HexCoord::new(3, 0)).is_none());

        let text = "size 4 1\ncountry AAA 1 1 1 A\ngrid\nAAA --- --- AAA\nterrain\npssp\n";
        let map = Map::parse(text).unwrap();
        let path = find_path(&map, &none, a, HexCoord::new(0, 0), HexCoord::new(3, 0)).unwrap();
        assert_eq!(path.len(), 3);
    }

    #[test]
    fn no_path_over_sea_or_into_other_country() {
        let (map, a, _) = setup();
        assert!(
            find_path(
                &map,
                &Diplomacy::default(),
                a,
                HexCoord::new(0, 0),
                HexCoord::new(3, 0)
            )
            .is_none()
        );
        assert!(
            find_path(
                &map,
                &Diplomacy::default(),
                a,
                HexCoord::new(0, 0),
                HexCoord::new(4, 0)
            )
            .is_none()
        );
    }

    #[test]
    fn co_belligerents_pass_through_each_others_land() {
        // AAA BBB CCC CCC: A can reach C only through B.
        let text = "size 4 1\ncountry AAA 1 1 1 A\ncountry BBB 2 2 2 B\n\
                    country CCC 3 3 3 C\ngrid\nAAA BBB CCC CCC\nterrain\npppp\n";
        let mut map = Map::parse(text).unwrap();
        let [a, b, c] = [0, 1, 2].map(|col| map.owner_at(HexCoord::new(col, 0)).unwrap());
        let mut diplomacy = Diplomacy::default();
        diplomacy.declare_war(a, c);
        let (start, goal) = (HexCoord::new(0, 0), HexCoord::new(3, 0));
        assert!(find_path(&map, &diplomacy, a, start, goal).is_none(), "B is neutral");

        diplomacy.declare_war(b, c);
        let mut units = Units::default();
        let id = units.add(a, start);
        units.order_move(&map, &diplomacy, id, HexCoord::new(1, 0));
        for _ in 0..48 {
            units.tick(&mut map, &diplomacy);
        }
        assert_eq!(units.get(id).unwrap().pos, HexCoord::new(1, 0));
        assert_eq!(map.owner_at(HexCoord::new(1, 0)), Some(b), "passing doesn't take it");
        assert!(find_path(&map, &diplomacy, a, start, goal).is_some());

        // B's war ends while another division is on its way through B:
        // it stops at the border instead of walking into neutral land.
        let other = units.add(a, start);
        units.order_move(&map, &diplomacy, other, goal);
        let mut only_a = Diplomacy::default();
        only_a.declare_war(a, c);
        units.tick(&mut map, &only_a);
        let d = units.get(other).unwrap();
        assert_eq!((d.pos, d.path.len()), (start, 0));
    }

    #[test]
    fn division_walks_its_path() {
        let (mut map, a, _) = setup();
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        assert!(units.order_move(&map, &Diplomacy::default(), id, HexCoord::new(2, 0)));
        assert_eq!(units.get(id).unwrap().hours_to_arrive(&map), 48);
        for _ in 0..47 {
            units.tick(&mut map, &Diplomacy::default());
        }
        let d = units.get(id).unwrap();
        assert_ne!(d.pos, HexCoord::new(2, 0));
        // 47 h in: first step (24 h) done, second step 23/24 of the way.
        assert!((d.step_fraction(&map).unwrap() - 23.0 / 24.0).abs() < 1e-6);
        units.tick(&mut map, &Diplomacy::default());
        let d = units.get(id).unwrap();
        assert_eq!(d.pos, HexCoord::new(2, 0));
        assert!(d.path.is_empty());
        assert_eq!(d.step_fraction(&map), None);
    }

    /// One row of land: AAA AAA BBB BBB, with terrain `terrain`.
    fn front(terrain: &str, grid: &str) -> (Map, CountryId, CountryId, Diplomacy) {
        let text = format!(
            "size 4 1\ncountry AAA 1 1 1 A\ncountry BBB 2 2 2 B\ngrid\n{grid}\nterrain\n{terrain}\n"
        );
        let map = Map::parse(&text).unwrap();
        let a = map.owner_at(HexCoord::new(0, 0)).unwrap();
        let b = map.owner_at(HexCoord::new(2, 0)).unwrap();
        let mut diplomacy = Diplomacy::default();
        diplomacy.declare_war(a, b);
        (map, a, b, diplomacy)
    }

    fn run(units: &mut Units, map: &mut Map, diplomacy: &Diplomacy, hours: u32) {
        for _ in 0..hours {
            units.tick(map, diplomacy);
        }
    }

    #[test]
    fn cannot_enter_enemy_land_without_war() {
        let (map, a, _, _) = front("pppp", "AAA AAA BBB BBB");
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(1, 0));
        assert!(!units.order_move(&map, &Diplomacy::default(), id, HexCoord::new(2, 0)));
    }

    #[test]
    fn attacker_wins_on_plains_and_occupies() {
        let (mut map, a, b, diplomacy) = front("pppp", "AAA AAA BBB BBB");
        let mut units = Units::default();
        let att = units.add(a, HexCoord::new(1, 0));
        let def = units.add(b, HexCoord::new(2, 0));
        assert!(units.order_move(&map, &diplomacy, att, HexCoord::new(2, 0)));

        // About 4 org/h against 60 org (a bit less as the attacker loses
        // strength): the defender breaks after 15-16 hours.
        run(&mut units, &mut map, &diplomacy, 14);
        assert_eq!(
            units.get(def).unwrap().pos,
            HexCoord::new(2, 0),
            "still holding"
        );
        run(&mut units, &mut map, &diplomacy, 3);
        let d = units.get(def).unwrap();
        assert!(d.retreating, "broke and falls back");
        assert_eq!(d.path, vec![HexCoord::new(3, 0)]);
        assert!(units.get(att).unwrap().org < MAX_ORG);

        // The retreat and the attacker's follow-up both take 24 h on
        // plains; the retreating division can't be attacked on the way.
        run(&mut units, &mut map, &diplomacy, 24);
        let d = units.get(def).expect("got away");
        assert_eq!(d.pos, HexCoord::new(3, 0));
        assert!(!d.retreating);
        assert_eq!(units.get(att).unwrap().pos, HexCoord::new(2, 0));
        assert_eq!(map.owner_at(HexCoord::new(2, 0)), Some(a));
    }

    #[test]
    fn attack_without_moving_in() {
        let (mut map, a, b, diplomacy) = front("pppp", "AAA AAA BBB BBB");
        let mut units = Units::default();
        let att = units.add(a, HexCoord::new(1, 0));
        // Only next door, and only where there are enemies.
        assert!(!units.order_attack(&diplomacy, att, HexCoord::new(2, 0)));
        let def = units.add(b, HexCoord::new(2, 0));
        assert!(!units.order_attack(&diplomacy, att, HexCoord::new(3, 0)));
        assert!(units.order_attack(&diplomacy, att, HexCoord::new(2, 0)));

        // The defender breaks as in an ordinary attack, but the attacker
        // stays home and the province stays B's.
        run(&mut units, &mut map, &diplomacy, 17);
        assert!(units.get(def).unwrap().retreating);
        run(&mut units, &mut map, &diplomacy, 30);
        let d = units.get(att).unwrap();
        assert_eq!(d.pos, HexCoord::new(1, 0));
        assert!(d.path.is_empty() && !d.attack_only);
        assert_eq!(map.owner_at(HexCoord::new(2, 0)), Some(b));
    }

    #[test]
    fn retreat_is_lost_if_its_target_is_captured() {
        // B falls back from (2,0) to (3,0), which A captures from (4,0)
        // before the retreat gets there.
        let text = "size 5 1\ncountry AAA 1 1 1 A\ncountry BBB 2 2 2 B\ngrid\n\
                    AAA AAA BBB BBB AAA\nterrain\nppppp\n";
        let mut map = Map::parse(text).unwrap();
        let a = map.owner_at(HexCoord::new(0, 0)).unwrap();
        let b = map.owner_at(HexCoord::new(2, 0)).unwrap();
        let mut diplomacy = Diplomacy::default();
        diplomacy.declare_war(a, b);
        let mut units = Units::default();
        let att = units.add(a, HexCoord::new(1, 0));
        let other = units.add(a, HexCoord::new(4, 0));
        let def = units.add(b, HexCoord::new(2, 0));
        units.order_move(&map, &diplomacy, att, HexCoord::new(2, 0));
        run(&mut units, &mut map, &diplomacy, 17);
        assert!(units.get(def).unwrap().retreating);

        // Sent in only now (so the retreat still went that way), but
        // already most of the way there.
        units.order_move(&map, &diplomacy, other, HexCoord::new(3, 0));
        units
            .divisions
            .iter_mut()
            .find(|d| d.id == other)
            .unwrap()
            .progress = 20;
        let mut captured = Vec::new();
        for _ in 0..6 {
            captured.extend(units.tick(&mut map, &diplomacy));
        }
        assert_eq!(map.owner_at(HexCoord::new(3, 0)), Some(a));
        assert!(units.get(def).is_none(), "cut off");
        assert_eq!(units.get(other).unwrap().strength, MAX_STRENGTH);
        assert!(captured.iter().all(|&(c, _)| c == a));
        assert!(!captured.is_empty(), "spare captured gear goes to training");
    }

    #[test]
    fn retreating_division_is_not_attacked() {
        let (mut map, a, b, diplomacy) = front("pppp", "AAA AAA BBB BBB");
        let mut units = Units::default();
        let att = units.add(a, HexCoord::new(1, 0));
        let def = units.add(b, HexCoord::new(2, 0));
        units.divisions[1].retreating = true;
        units.divisions[1].path = vec![HexCoord::new(3, 0)];
        units.divisions[1].org = 0.0;
        units.order_move(&map, &diplomacy, att, HexCoord::new(2, 0));
        let strength = units.get(def).unwrap().strength;
        run(&mut units, &mut map, &diplomacy, 10);
        let d = units.get(def).unwrap();
        assert_eq!(d.strength, strength, "no damage while retreating");
        assert!(!units.is_attacking(&diplomacy, units.get(att).unwrap()));
    }

    #[test]
    fn no_retreat_into_a_province_under_attack() {
        // B's only way back, (3,0), is being attacked from (4,0).
        let text = "size 5 1\ncountry AAA 1 1 1 A\ncountry BBB 2 2 2 B\ngrid\n\
                    AAA AAA BBB BBB AAA\nterrain\nppppp\n";
        let mut map = Map::parse(text).unwrap();
        let a = map.owner_at(HexCoord::new(0, 0)).unwrap();
        let b = map.owner_at(HexCoord::new(2, 0)).unwrap();
        let mut diplomacy = Diplomacy::default();
        diplomacy.declare_war(a, b);
        let mut units = Units::default();
        let att = units.add(a, HexCoord::new(1, 0));
        let other = units.add(a, HexCoord::new(4, 0));
        let def = units.add(b, HexCoord::new(2, 0));
        units.add(b, HexCoord::new(3, 0));
        units.order_move(&map, &diplomacy, att, HexCoord::new(2, 0));
        units.order_move(&map, &diplomacy, other, HexCoord::new(3, 0));
        run(&mut units, &mut map, &diplomacy, 17);
        assert!(units.get(def).is_none(), "nowhere safe: destroyed");
    }

    #[test]
    fn retreating_divisions_take_no_orders() {
        let (map, a, _, diplomacy) = front("pppp", "AAA AAA BBB BBB");
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(1, 0));
        units.divisions[0].retreating = true;
        units.divisions[0].path = vec![HexCoord::new(0, 0)];
        assert!(!units.order_move(&map, &diplomacy, id, HexCoord::new(1, 0)));
        units.halt(id);
        assert_eq!(units.get(id).unwrap().path, vec![HexCoord::new(0, 0)]);
    }

    #[test]
    fn encircled_defender_is_destroyed() {
        let (mut map, a, b, diplomacy) = front("ppp~", "AAA AAA BBB ---");
        let mut units = Units::default();
        let att = units.add(a, HexCoord::new(1, 0));
        let def = units.add(b, HexCoord::new(2, 0));
        units.order_move(&map, &diplomacy, att, HexCoord::new(2, 0));
        run(&mut units, &mut map, &diplomacy, 17);
        assert!(units.get(def).is_none());
    }

    #[test]
    fn mountains_hold_against_one_attacker() {
        let (mut map, a, b, diplomacy) = front("ppmp", "AAA AAA BBB BBB");
        let mut units = Units::default();
        let att = units.add(a, HexCoord::new(1, 0));
        let def = units.add(b, HexCoord::new(2, 0));
        units.order_move(&map, &diplomacy, att, HexCoord::new(2, 0));
        // Defender takes 2 org/h, attacker 3 org/h: the attack breaks
        // after about 20 hours, the defender still has org to spare.
        run(&mut units, &mut map, &diplomacy, 30);
        let att = units.get(att).unwrap();
        assert!(att.path.is_empty(), "attack called off");
        assert_eq!(att.pos, HexCoord::new(1, 0));
        assert_eq!(units.get(def).unwrap().pos, HexCoord::new(2, 0));
        assert_eq!(map.owner_at(HexCoord::new(2, 0)), Some(b));
    }

    #[test]
    fn waypoints_extend_the_path() {
        let (mut map, a, _) = setup();
        let none = Diplomacy::default();
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        assert!(units.order_move(&map, &none, id, HexCoord::new(2, 0)));
        assert!(units.order_move_append(&map, &none, id, HexCoord::new(2, 2)));
        let path = &units.get(id).unwrap().path;
        assert_eq!(path[..2], [HexCoord::new(1, 0), HexCoord::new(2, 0)]);
        assert_eq!(path.last(), Some(&HexCoord::new(2, 2)));
        // Appending to an idle division is a normal move.
        let idle = units.add(a, HexCoord::new(0, 2));
        assert!(units.order_move_append(&map, &none, idle, HexCoord::new(1, 2)));
        assert_eq!(units.get(idle).unwrap().path, vec![HexCoord::new(1, 2)]);
        // Unreachable waypoints are refused and keep the old path.
        assert!(!units.order_move_append(&map, &none, id, HexCoord::new(4, 0)));
        assert_eq!(
            units.get(id).unwrap().path.last(),
            Some(&HexCoord::new(2, 2))
        );
        units.tick(&mut map, &none);
    }

    #[test]
    fn conquering_all_land_ends_the_war() {
        // AAA AAA BBB ---: B has a single province.
        let (mut map, a, b, mut diplomacy) = front("ppp~", "AAA AAA BBB ---");
        let mut units = Units::default();
        let att = units.add(a, HexCoord::new(1, 0));
        units.order_move(&map, &diplomacy, att, HexCoord::new(2, 0));
        for _ in 0..24 {
            units.tick(&mut map, &diplomacy);
            defeat_landless_countries(&map, &mut diplomacy, &mut units);
        }
        assert_eq!(map.owner_at(HexCoord::new(2, 0)), Some(a));
        assert!(!diplomacy.at_war(a, b));
        assert!(units.iter().all(|d| d.owner == a));
    }

    #[test]
    fn halt_cancels_orders() {
        let (map, a, _) = setup();
        let none = Diplomacy::default();
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        units.order_move(&map, &none, id, HexCoord::new(2, 0));
        units.halt(id);
        assert!(units.get(id).unwrap().path.is_empty());
        assert_eq!(units.get(id).unwrap().step_fraction(&map), None);
    }

    #[test]
    fn ordinals() {
        let got: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21, 22, 101, 111]
            .map(ordinal)
            .into();
        assert_eq!(
            got,
            [
                "1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd", "101st",
                "111th"
            ]
        );
    }

    #[test]
    fn divisions_are_numbered_per_country() {
        let (_, a, b) = setup();
        let mut units = Units::default();
        let a1 = units.add(a, HexCoord::new(0, 0));
        let b1 = units.add(b, HexCoord::new(4, 0));
        let a2 = units.add(a, HexCoord::new(0, 0));
        assert_eq!(units.get(a1).unwrap().name(), "1st Division");
        assert_eq!(units.get(b1).unwrap().name(), "1st Division");
        assert_eq!(units.get(a2).unwrap().name(), "2nd Division");
    }

    #[test]
    fn every_country_gets_a_division() {
        let (map, a, b) = setup();
        let units = Units::spawn_initial(&map);
        assert_eq!(units.divisions.iter().filter(|d| d.owner == a).count(), 1);
        assert_eq!(units.divisions.iter().filter(|d| d.owner == b).count(), 1);
        assert!(units.divisions.iter().all(|d| d.strength == START_STRENGTH));
    }

    #[test]
    fn spread_out_picks_distinct_provinces() {
        let land: Vec<HexCoord> = (0..10).map(|c| HexCoord::new(c, 0)).collect();
        let picked = spread_out(&land, 3);
        assert_eq!(picked.len(), 3);
        // Even spread along the line: no two picks next to each other.
        let mut cols: Vec<i32> = picked.iter().map(|c| c.col).collect();
        cols.sort_unstable();
        cols.dedup();
        assert_eq!(cols.len(), 3);
        assert!(cols.windows(2).all(|w| w[1] - w[0] >= 2), "{cols:?}");
    }
}
