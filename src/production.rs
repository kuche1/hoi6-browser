//! Industry, factories, training new divisions and reinforcing damaged ones.
//!
//! Each country's provinces, and the factories standing on them, produce
//! industry every hour. A share of it (the "factory share") builds more
//! factories: every `FACTORY_COST` spent puts one, worth
//! `FACTORY_INDUSTRY` per day, on a random province of the country: with
//! `NEAR_CITY_FACTORY_CHANCE` a city or land near one (`CITY_PULL`),
//! otherwise land farther out, favouring provinces with fewer factories. Factories belong to the land: whoever
//! holds the province gets their industry. The rest makes guns. A share of the guns
//! (set per country, the "reinforce share") refills lost strength of its
//! divisions; the rest, plus whatever reinforcement didn't need, trains
//! new divisions without pause. A division costs `DIVISION_COST` at full
//! strength; each country picks how equipped (from `MIN_DEPLOY_STRENGTH`)
//! new ones are, paying for that much. Finished divisions appear at the
//! capital.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::hex::HexCoord;
use crate::map::{CountryId, Map, Terrain};
use crate::units::{Front, MAX_STRENGTH, Units};

/// Industry needed to train one division.
pub const DIVISION_COST: f32 = 2000.0;
/// Industry per point of strength refilled: a full division's worth of
/// strength costs as much as a new division.
const STRENGTH_COST: f32 = DIVISION_COST / MAX_STRENGTH;
/// Industry per day from each urban province...
pub const URBAN_INDUSTRY: f32 = 10.0;
/// ...plus this times the square root of the country's weighted rural
/// land, so huge countries don't out-produce industrial ones.
pub const RURAL_INDUSTRY: f32 = 3.0;

/// How much a rural province counts toward rural industry.
fn rural_weight(terrain: Terrain) -> f32 {
    match terrain {
        Terrain::Plains => 1.0,
        Terrain::Forest | Terrain::Hills => 0.5,
        Terrain::Marsh | Terrain::Desert | Terrain::Mountains => 0.2,
        Terrain::Urban | Terrain::Sea | Terrain::Shallows => 0.0,
    }
}

/// Industry needed to build a factory...
pub const FACTORY_COST: f32 = 1000.0;
/// ...and the industry per day it adds.
pub const FACTORY_INDUSTRY: f32 = 2.0;
/// Factory estimates of other countries are off by up to this share of
/// the real count...
const ESTIMATE_SCALE_ERROR: f32 = 0.35;
/// ...plus or minus up to this many factories.
const ESTIMATE_OFFSET_ERROR: f32 = 2.0;

/// A number in -1..1 that depends only on `key` and `salt` (SplitMix64).
fn signed_noise(key: u64, salt: u64) -> f32 {
    let mut z = key.wrapping_mul(31).wrapping_add(salt).wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 23) as f32 - 1.0
}

/// Most of the army's full strength a country may keep in its stockpile.
pub const MAX_STOCKPILE_SHARE: f32 = 0.2;
/// Stockpile share a country starts with.
pub const DEFAULT_STOCKPILE_SHARE: f32 = 0.02;
/// Most strength a division takes in per hour when reinforced, from the
/// stockpile and new guns together.
pub const REINFORCE_PER_HOUR: f32 = 2.0;

/// Chance a new factory goes to a city or the land near one (when the
/// country has both that and land farther out).
pub const NEAR_CITY_FACTORY_CHANCE: f32 = 0.8;
/// How strongly a city draws new factories to the provinces 0, 1 and 2
/// steps from it. As a city fills up (fewer factories are more likely)
/// they spread to its neighbours, so industry grows outward from cities.
const CITY_PULL: [f32; 3] = [1.0, 0.5, 0.2];
/// Factory share countries start with.
pub const DEFAULT_FACTORY_SHARE: f32 = 0.25;

/// Reinforce share countries start with.
pub const DEFAULT_REINFORCE_SHARE: f32 = 0.6;
/// Lowest share of full strength new divisions may be deployed at.
pub const MIN_DEPLOY_STRENGTH: f32 = 0.3;
/// Share of full strength new divisions are deployed at unless changed.
pub const DEFAULT_DEPLOY_STRENGTH: f32 = 0.8;

#[derive(Serialize, Deserialize)]
pub struct Production {
    /// Industry put into each country's next division.
    progress: HashMap<CountryId, f32>,
    /// Share of industry (0..=1) each country spends on reinforcement.
    reinforce_share: HashMap<CountryId, f32>,
    /// Front assignment of each country's newly trained divisions.
    new_front: HashMap<CountryId, Front>,
    /// Whose border that front runs along: the front the country set up
    /// last (absent: every enemy).
    #[serde(default)]
    new_front_against: HashMap<CountryId, CountryId>,
    /// Share of full strength (`MIN_DEPLOY_STRENGTH..=1`) each country's
    /// new divisions are deployed at.
    #[serde(default)]
    deploy_strength: HashMap<CountryId, f32>,
    capitals: HashMap<CountryId, HexCoord>,
    /// Industry per day of each country's land, indexed like
    /// `Map::countries`.
    industry: Vec<f32>,
    /// Share of industry (0..=1) each country spends on factories.
    #[serde(default)]
    factory_share: HashMap<CountryId, f32>,
    /// Factories standing in each province.
    #[serde(default)]
    factories: HashMap<HexCoord, u32>,
    /// Industry per day the factories on each country's land add, indexed
    /// like `Map::countries` (part of `industry`).
    #[serde(default)]
    factory_industry: Vec<f32>,
    /// Industry put into each country's next factory.
    #[serde(default)]
    factory_progress: HashMap<CountryId, f32>,
    /// State of the random numbers placing factories.
    #[serde(default)]
    rng: u64,
    /// Equipment each country holds in reserve, in strength points.
    #[serde(default)]
    stockpile: HashMap<CountryId, f32>,
    /// Share of the army's full strength (`0..=MAX_STOCKPILE_SHARE`) each
    /// country keeps its stockpile topped up to.
    #[serde(default)]
    stockpile_share: HashMap<CountryId, f32>,
}

impl Production {
    pub fn new(map: &Map) -> Self {
        let capitals = map
            .countries()
            .filter_map(|(id, _)| Some((id, pick_capital(map, id)?)))
            .collect();
        Self {
            progress: HashMap::new(),
            reinforce_share: HashMap::new(),
            new_front: HashMap::new(),
            new_front_against: HashMap::new(),
            deploy_strength: HashMap::new(),
            capitals,
            industry: industry_per_day(map),
            factory_share: HashMap::new(),
            factories: HashMap::new(),
            factory_industry: Vec::new(),
            rng: 0,
            factory_progress: HashMap::new(),
            stockpile: HashMap::new(),
            stockpile_share: HashMap::new(),
        }
    }

    /// Industry per day of `country`: its land and the factories on it.
    pub fn industry(&self, country: CountryId) -> f32 {
        self.industry.get(country.index()).copied().unwrap_or(0.0)
    }

    /// Industry per day the factories on `country`'s land add.
    pub fn factory_industry(&self, country: CountryId) -> f32 {
        self.factory_industry.get(country.index()).copied().unwrap_or(0.0)
    }

    /// Factories standing in the province at `coord`.
    pub fn factories_at(&self, coord: HexCoord) -> u32 {
        self.factories.get(&coord).copied().unwrap_or(0)
    }

    /// Factories standing on `country`'s land.
    pub fn factory_count(&self, map: &Map, country: CountryId) -> u32 {
        self.factories
            .iter()
            .filter(|&(&c, _)| map.owner_at(c) == Some(country))
            .map(|(_, &n)| n)
            .sum()
    }

    /// What `viewer` believes `target` has in factories: the real count
    /// off by up to about a third, plus or minus two. The error depends
    /// only on the two countries and `month` (any number that changes
    /// once a game month), so looking again the same month shows the same
    /// estimate and can't be averaged out.
    pub fn factory_estimate(&self, map: &Map, viewer: CountryId, target: CountryId, month: i32) -> u32 {
        let actual = self.factory_count(map, target) as f32;
        let key = (viewer.index() as u64) << 40 | (target.index() as u64) << 20 | month as u32 as u64;
        let scale = 1.0 + ESTIMATE_SCALE_ERROR * signed_noise(key, 1);
        let offset = ESTIMATE_OFFSET_ERROR * signed_noise(key, 2);
        (actual * scale + offset).round().max(0.0) as u32
    }

    /// What `viewer` believes `target`'s industry per day is. The land's
    /// share is exact (anyone can see the land on the map); the factories'
    /// is the [`Self::factory_estimate`], so the two estimates agree.
    pub fn industry_estimate(&self, map: &Map, viewer: CountryId, target: CountryId, month: i32) -> f32 {
        let land = self.industry(target) - self.factory_industry(target);
        let factories = self.factory_estimate(map, viewer, target, month);
        land + factories as f32 * FACTORY_INDUSTRY
    }

    /// Recomputes every country's industry from the land it holds now.
    fn update_industry(&mut self, map: &Map) {
        let mut from_factories = vec![0.0; map.countries().count()];
        for (&coord, &n) in &self.factories {
            if let Some(owner) = map.owner_at(coord) {
                from_factories[owner.index()] += n as f32 * FACTORY_INDUSTRY;
            }
        }
        self.industry = industry_per_day(map)
            .into_iter()
            .zip(&from_factories)
            .map(|(land, built)| land + built)
            .collect();
        self.factory_industry = from_factories;
    }

    /// Seeds the random numbers that place factories.
    pub fn seed(&mut self, seed: u64) {
        self.rng = seed;
    }

    /// A random number in 0..1 (SplitMix64).
    fn random(&mut self) -> f32 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Where `country`'s next factory goes: with
    /// `NEAR_CITY_FACTORY_CHANCE` a province near one of its cities,
    /// likelier the closer (`CITY_PULL`), otherwise land farther out (or
    /// whichever of the two it has). Either way one with fewer factories
    /// is more likely.
    fn factory_site(&mut self, map: &Map, country: CountryId) -> Option<HexCoord> {
        let ours = |c: HexCoord| map.get(c).is_some_and(|p| p.owner == Some(country));
        // Each province near a city: the strongest pull on it.
        let mut pull: HashMap<HexCoord, f32> = HashMap::new();
        let mut draw = |c: HexCoord, strength: f32| {
            if ours(c) {
                let e = pull.entry(c).or_default();
                *e = e.max(strength);
            }
        };
        let cities = map
            .provinces()
            .iter()
            .filter(|p| p.owner == Some(country) && p.terrain == Terrain::Urban);
        for city in cities {
            let c = city.coord;
            draw(c, CITY_PULL[0]);
            for n in c.neighbors() {
                draw(n, CITY_PULL[1]);
                for nn in n.neighbors() {
                    if c.distance(nn) == 2 {
                        draw(nn, CITY_PULL[2]);
                    }
                }
            }
        }
        let far: Vec<(HexCoord, f32)> = map
            .provinces()
            .iter()
            .filter(|p| p.owner == Some(country) && !pull.contains_key(&p.coord))
            .map(|p| (p.coord, 1.0))
            .collect();
        let mut near: Vec<(HexCoord, f32)> = pull.into_iter().collect();
        // A fixed order, so the same seed places factories the same way.
        near.sort_by_key(|&(c, _)| (c.row, c.col));
        let to_near =
            !near.is_empty() && (far.is_empty() || self.random() < NEAR_CITY_FACTORY_CHANCE);
        let pool = if to_near { near } else { far };
        let weights: Vec<f32> = pool
            .iter()
            .map(|&(c, w)| w / (1.0 + self.factories_at(c) as f32))
            .collect();
        let mut pick = self.random() * weights.iter().sum::<f32>();
        for (&(c, _), w) in pool.iter().zip(&weights) {
            if pick < *w {
                return Some(c);
            }
            pick -= w;
        }
        pool.last().map(|&(c, _)| c)
    }

    pub fn factory_share(&self, country: CountryId) -> f32 {
        self.factory_share
            .get(&country)
            .copied()
            .unwrap_or(DEFAULT_FACTORY_SHARE)
    }

    pub fn set_factory_share(&mut self, country: CountryId, share: f32) {
        self.factory_share.insert(country, share.clamp(0.0, 1.0));
    }

    /// Industry put into the next factory so far (out of `FACTORY_COST`).
    pub fn factory_progress(&self, country: CountryId) -> f32 {
        self.factory_progress.get(&country).copied().unwrap_or(0.0)
    }

    /// Industry per day that goes to guns: reinforcing and training.
    pub fn guns(&self, country: CountryId) -> f32 {
        self.industry(country) * (1.0 - self.factory_share(country))
    }

    /// Hours until the next factory is built at the current rate.
    pub fn hours_to_next_factory(&self, country: CountryId) -> Option<f32> {
        let per_hour = self.industry(country) * self.factory_share(country) / 24.0;
        let left = (FACTORY_COST - self.factory_progress(country)).max(0.0);
        (per_hour > 0.0).then(|| left / per_hour)
    }

    /// Industry put into the next division so far (out of `division_cost`).
    pub fn progress(&self, country: CountryId) -> f32 {
        self.progress.get(&country).copied().unwrap_or(0.0)
    }

    pub fn reinforce_share(&self, country: CountryId) -> f32 {
        self.reinforce_share
            .get(&country)
            .copied()
            .unwrap_or(DEFAULT_REINFORCE_SHARE)
    }

    pub fn set_reinforce_share(&mut self, country: CountryId, share: f32) {
        self.reinforce_share.insert(country, share.clamp(0.0, 1.0));
    }

    /// Equipment `country` holds in reserve, in strength points.
    pub fn stockpile(&self, country: CountryId) -> f32 {
        self.stockpile.get(&country).copied().unwrap_or(0.0)
    }

    /// Share of the army's full strength `country` stockpiles.
    pub fn stockpile_share(&self, country: CountryId) -> f32 {
        self.stockpile_share
            .get(&country)
            .copied()
            .unwrap_or(DEFAULT_STOCKPILE_SHARE)
    }

    pub fn set_stockpile_share(&mut self, country: CountryId, share: f32) {
        self.stockpile_share
            .insert(country, share.clamp(0.0, MAX_STOCKPILE_SHARE));
    }

    /// What `country` tops its stockpile up to, in strength points.
    pub fn stockpile_target(&self, country: CountryId, units: &Units) -> f32 {
        let (_, full) = units.army_strength(country);
        full * self.stockpile_share(country)
    }

    /// Guns per day `country` spends on reinforcing, filling the
    /// stockpile and training, at the current shares and state.
    pub fn gun_use(&self, country: CountryId, units: &Units) -> (f32, f32, f32) {
        let guns = self.guns(country);
        let budget = guns * self.reinforce_share(country);
        let reinforcing = if units.has_damaged(country) { budget } else { 0.0 };
        let room = self.stockpile_target(country, units) > self.stockpile(country);
        let stockpiling = if room { budget - reinforcing } else { 0.0 };
        (reinforcing, stockpiling, guns - reinforcing - stockpiling)
    }

    /// Hours until `country`'s stockpile reaches its target at the current
    /// shares: `Some(0.0)` if it is there, `None` if nothing goes to it
    /// (e.g. while divisions are being reinforced).
    pub fn hours_to_stockpile_full(&self, country: CountryId, units: &Units) -> Option<f32> {
        let missing = self.stockpile_target(country, units) - self.stockpile(country);
        if missing <= 0.0 {
            return Some(0.0);
        }
        let per_hour = self.gun_use(country, units).1 / 24.0 / STRENGTH_COST;
        (per_hour > 0.0).then(|| missing / per_hour)
    }

    /// Share of full strength `country`'s new divisions are deployed at.
    pub fn deploy_strength(&self, country: CountryId) -> f32 {
        self.deploy_strength
            .get(&country)
            .copied()
            .unwrap_or(DEFAULT_DEPLOY_STRENGTH)
    }

    pub fn set_deploy_strength(&mut self, country: CountryId, share: f32) {
        self.deploy_strength
            .insert(country, share.clamp(MIN_DEPLOY_STRENGTH, 1.0));
    }

    /// Industry `country`'s next division costs, at its deploy strength.
    pub fn division_cost(&self, country: CountryId) -> f32 {
        DIVISION_COST * self.deploy_strength(country)
    }

    /// Front newly trained divisions of `country` join (holding by default).
    pub fn new_front(&self, country: CountryId) -> Front {
        self.new_front.get(&country).copied().unwrap_or(Front::Hold)
    }

    pub fn set_new_front(&mut self, country: CountryId, front: Front) {
        self.new_front.insert(country, front);
    }

    /// Whose border newly trained divisions of `country` hold or attack
    /// (`None`: every enemy).
    pub fn new_front_against(&self, country: CountryId) -> Option<CountryId> {
        self.new_front_against.get(&country).copied()
    }

    /// New divisions of `country` join this front from now on: called
    /// when it puts divisions on a front, so they reinforce the latest one.
    pub fn follow_front(&mut self, country: CountryId, front: Front, against: Option<CountryId>) {
        if front == Front::Off {
            return;
        }
        self.new_front.insert(country, front);
        match against {
            Some(c) => self.new_front_against.insert(country, c),
            None => self.new_front_against.remove(&country),
        };
    }

    /// Puts captured equipment no division could use (in strength points)
    /// toward `country`'s next division.
    pub fn add_captured(&mut self, country: CountryId, strength: f32) {
        *self.progress.entry(country).or_default() += strength * STRENGTH_COST;
    }

    /// Hours until the next division is done at the current rate:
    /// training gets everything if no division needs reinforcing.
    pub fn hours_to_next(&self, country: CountryId, units: &Units) -> Option<f32> {
        let per_hour = self.gun_use(country, units).2 / 24.0;
        let left = (self.division_cost(country) - self.progress(country)).max(0.0);
        (per_hour > 0.0).then(|| left / per_hour)
    }

    /// Hours until every division of `country` is at full strength at the
    /// current reinforce share; `None` if nothing goes to reinforcing.
    pub fn hours_to_full(&self, country: CountryId, units: &Units) -> Option<f32> {
        let (have, full) = units.army_strength(country);
        let missing = (full - have).max(0.0);
        if missing == 0.0 {
            return Some(0.0);
        }
        // At least as long as the cap allows; the stockpile covers what it
        // can, guns the rest.
        let capped = missing / (units.damaged_count(country) as f32 * REINFORCE_PER_HOUR);
        let from_stock = missing.min(self.stockpile(country));
        if from_stock >= missing {
            return Some(capped);
        }
        let per_hour = self.guns(country) / 24.0 * self.reinforce_share(country) / STRENGTH_COST;
        (per_hour > 0.0).then(|| capped.max((missing - from_stock) / per_hour))
    }

    /// One hour of production for every country.
    pub fn tick(&mut self, map: &Map, units: &mut Units) {
        self.update_industry(map);
        let countries: Vec<CountryId> = map.countries().map(|(id, _)| id).collect();
        for id in countries {
            // Factories first: what they get is not there for guns.
            let to_factories = self.industry(id) * self.factory_share(id) / 24.0;
            let built = self.factory_progress.entry(id).or_default();
            *built += to_factories;
            let mut new = 0;
            while *built >= FACTORY_COST {
                *built -= FACTORY_COST;
                new += 1;
            }
            for _ in 0..new {
                match self.factory_site(map, id) {
                    Some(at) => *self.factories.entry(at).or_default() += 1,
                    // No land left: nowhere to build.
                    None => {
                        self.factory_progress.insert(id, 0.0);
                    }
                }
            }
            if new > 0 {
                self.update_industry(map);
            }

            let per_hour = self.guns(id) / 24.0;
            if per_hour <= 0.0 {
                continue;
            }
            // Damaged divisions are refilled from the stockpile first, then
            // from the reinforce share, each taking in at most
            // REINFORCE_PER_HOUR. What they can't take tops up the
            // stockpile; the rest goes to training. Above its target the
            // stockpile is just kept, not spent on training.
            let budget = per_hour * self.reinforce_share(id);
            let stock = self.stockpile.get(&id).copied().unwrap_or(0.0);
            let mut used = 0.0;
            if units.has_damaged(id) {
                let sources = [stock, budget / STRENGTH_COST];
                let taken = units.reinforce_capped(id, REINFORCE_PER_HOUR, &sources);
                self.stockpile.insert(id, stock - taken[0]);
                used = taken[1] * STRENGTH_COST;
            }
            let target = self.stockpile_target(id, units);
            let stock = self.stockpile.get(&id).copied().unwrap_or(0.0);
            let room = (target - stock).max(0.0);
            let added = ((budget - used) / STRENGTH_COST).min(room);
            if added > 0.0 {
                self.stockpile.insert(id, stock + added);
                used += added * STRENGTH_COST;
            }

            let strength = self.deploy_strength(id);
            let cost = self.division_cost(id);
            let progress = self.progress.entry(id).or_default();
            *progress += per_hour - used;
            if *progress < cost {
                continue;
            }
            match deploy_site(map, self.capitals.get(&id).copied(), id) {
                Some(at) => {
                    let new = units.add_with_strength(id, at, strength * MAX_STRENGTH);
                    let front = self.new_front.get(&id).copied().unwrap_or(Front::Hold);
                    let against = self.new_front_against.get(&id).copied();
                    units.set_front_against(new, front, against);
                    *progress -= cost;
                }
                // No land left: nothing can be trained.
                None => *progress = 0.0,
            }
        }
    }
}

/// Industry per day of every country's land (without factories), from
/// one pass over the map.
/// `country`'s urban provinces and weighted rural land (see
/// [`rural_weight`]), which its land industry comes from.
pub fn land_sources(map: &Map, country: CountryId) -> (u32, f32) {
    map.provinces()
        .iter()
        .filter(|p| p.owner == Some(country))
        .fold((0, 0.0), |(urban, rural), p| {
            if p.terrain == Terrain::Urban {
                (urban + 1, rural)
            } else {
                (urban, rural + rural_weight(p.terrain))
            }
        })
}

fn industry_per_day(map: &Map) -> Vec<f32> {
    let n = map.countries().count();
    let mut urban = vec![0.0_f32; n];
    let mut rural = vec![0.0_f32; n];
    for p in map.provinces() {
        let Some(owner) = p.owner else { continue };
        if p.terrain == Terrain::Urban {
            urban[owner.index()] += 1.0;
        } else {
            rural[owner.index()] += rural_weight(p.terrain);
        }
    }
    urban
        .into_iter()
        .zip(rural)
        .map(|(u, r)| u * URBAN_INDUSTRY + r.sqrt() * RURAL_INDUSTRY)
        .collect()
}

/// The capital: the urban province nearest the middle of the country,
/// or any province nearest the middle if it has no cities.
fn pick_capital(map: &Map, country: CountryId) -> Option<HexCoord> {
    let land: Vec<_> = map
        .provinces()
        .iter()
        .filter(|p| p.owner == Some(country))
        .collect();
    if land.is_empty() {
        return None;
    }
    let mean = land
        .iter()
        .map(|p| p.coord.to_world(1.0))
        .fold(macroquad::math::Vec2::ZERO, |a, b| a + b)
        / land.len() as f32;
    let urban: Vec<_> = land
        .iter()
        .filter(|p| p.terrain == Terrain::Urban)
        .collect();
    let candidates: Vec<_> = if urban.is_empty() {
        land.iter().collect()
    } else {
        urban
    };
    candidates
        .into_iter()
        .min_by(|a, b| {
            let da = a.coord.to_world(1.0).distance_squared(mean);
            let db = b.coord.to_world(1.0).distance_squared(mean);
            da.total_cmp(&db)
        })
        .map(|p| p.coord)
}

/// Where new divisions appear: the capital if still held, otherwise the
/// owned province closest to it.
fn deploy_site(map: &Map, capital: Option<HexCoord>, country: CountryId) -> Option<HexCoord> {
    let capital = capital?;
    if map.owner_at(capital) == Some(country) {
        return Some(capital);
    }
    map.provinces()
        .iter()
        .filter(|p| p.owner == Some(country))
        .min_by_key(|p| p.coord.distance(capital))
        .map(|p| p.coord)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AAA: one city and three plains; BBB: one plains.
    const TEST_MAP: &str = "size 5 1
country AAA 1 1 1 A
country BBB 2 2 2 B
grid
AAA AAA AAA AAA BBB
terrain
puppp
";

    fn setup() -> (Map, CountryId, CountryId) {
        let map = Map::parse(TEST_MAP).unwrap();
        let a = map.owner_at(HexCoord::new(0, 0)).unwrap();
        let b = map.owner_at(HexCoord::new(4, 0)).unwrap();
        (map, a, b)
    }

    #[test]
    fn industry_counts_cities_and_rural_land() {
        let (map, a, b) = setup();
        let p = Production::new(&map);
        assert!((p.industry(a) - (10.0 + 3.0 * 3.0_f32.sqrt())).abs() < 1e-4);
        assert!((p.industry(b) - 3.0).abs() < 1e-4);
    }

    #[test]
    fn capital_is_the_city() {
        let (map, a, _) = setup();
        assert_eq!(pick_capital(&map, a), Some(HexCoord::new(1, 0)));
    }

    #[test]
    fn training_never_stops_and_deploys_at_capital() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        let hours = p.hours_to_next(a, &units).unwrap().ceil() as u32;
        for _ in 0..hours {
            p.tick(&map, &mut units);
        }
        let spawned: Vec<_> = units.iter().collect();
        assert_eq!(spawned.len(), 1);
        assert_eq!(spawned[0].owner, a);
        assert_eq!(spawned[0].pos, HexCoord::new(1, 0));
        assert_eq!(
            spawned[0].front,
            Front::Hold,
            "new divisions join the front"
        );
        p.tick(&map, &mut units);
        assert!(p.progress(a) > 0.0, "next division already started");
    }

    #[test]
    fn share_splits_industry_between_reinforcing_and_training() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        units.damage_for_test(id, 50.0);
        p.set_reinforce_share(a, 0.25);
        p.tick(&map, &mut units);
        let per_hour = p.guns(a) / 24.0;
        let strength = units.get(id).unwrap().strength;
        assert!((strength - (50.0 + 0.25 * per_hour / STRENGTH_COST)).abs() < 1e-3);
        assert!((p.progress(a) - 0.75 * per_hour).abs() < 1e-3);
    }

    #[test]
    fn unneeded_reinforcement_goes_to_training() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        units.add(a, HexCoord::new(0, 0));
        p.set_reinforce_share(a, 1.0);
        // No stockpile to fill either.
        p.set_stockpile_share(a, 0.0);
        p.tick(&map, &mut units);
        assert!((p.progress(a) - p.guns(a) / 24.0).abs() < 1e-3);
    }

    #[test]
    fn factories_add_industry() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        let base = p.industry(a);
        p.set_factory_share(a, 1.0);
        assert_eq!(p.guns(a), 0.0);
        let hours = (FACTORY_COST / (base / 24.0)).ceil() as usize;
        for _ in 0..hours {
            p.tick(&map, &mut units);
        }
        assert_eq!(p.factory_industry(a), FACTORY_INDUSTRY);
        assert!((p.industry(a) - (base + FACTORY_INDUSTRY)).abs() < 1e-4);
        assert_eq!(p.progress(a), 0.0, "nothing went to guns");
    }

    /// A: a city at column 0, then six other provinces in a row.
    const ROW_MAP: &str = "size 8 1
country AAA 1 1 1 A
country BBB 2 2 2 B
grid
AAA AAA AAA AAA AAA AAA AAA BBB
terrain
uppppppp
";

    /// Where 2000 factories would go from `p` as it is: counts by column.
    fn sites(p: &mut Production, map: &Map, a: CountryId) -> [u32; 8] {
        let mut counts = [0; 8];
        for _ in 0..2000 {
            let site = p.factory_site(map, a).unwrap();
            assert_eq!(map.owner_at(site), Some(a));
            counts[site.col as usize] += 1;
        }
        counts
    }

    #[test]
    fn factories_go_to_cities_and_the_land_near_them() {
        let map = Map::parse(ROW_MAP).unwrap();
        let a = map.owner_at(HexCoord::new(0, 0)).unwrap();
        let mut p = Production::new(&map);
        p.seed(7);
        let n = sites(&mut p, &map, a);
        // Near the city 80%: the city 1/1.7 of that, then 0.5 and 0.2.
        assert!((850..=1050).contains(&n[0]), "{n:?}");
        assert!((380..=560).contains(&n[1]), "{n:?}");
        assert!((120..=260).contains(&n[2]), "{n:?}");
        // The other 20% spread over the land farther out.
        assert!(n[3..7].iter().all(|&c| (50..=160).contains(&c)), "{n:?}");
    }

    #[test]
    fn a_full_city_spreads_factories_to_its_neighbours() {
        let map = Map::parse(ROW_MAP).unwrap();
        let a = map.owner_at(HexCoord::new(0, 0)).unwrap();
        let mut p = Production::new(&map);
        p.seed(7);
        p.factories.insert(HexCoord::new(0, 0), 20);
        let n = sites(&mut p, &map, a);
        assert!(n[1] > 5 * n[0], "{n:?}");
        assert!(n[2] > n[0], "{n:?}");
    }

    #[test]
    fn factory_estimates_are_stable_within_a_month() {
        let (map, a, b) = setup();
        let mut p = Production::new(&map);
        p.factories.insert(HexCoord::new(4, 0), 20);
        let first = p.factory_estimate(&map, a, b, 5);
        assert_eq!(p.factory_estimate(&map, a, b, 5), first, "same month, same answer");
        // Over many months they scatter around the truth, within bounds.
        let estimates: Vec<u32> = (0..200).map(|m| p.factory_estimate(&map, a, b, m)).collect();
        assert!(estimates.iter().all(|&e| (11..=29).contains(&e)), "{estimates:?}");
        assert!(estimates.iter().any(|&e| e != 20));
        assert!(estimates.iter().any(|&e| e < 18) && estimates.iter().any(|&e| e > 22));
    }

    #[test]
    fn factories_go_with_the_land() {
        let (mut map, a, b) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        let city = HexCoord::new(1, 0);
        p.factories.insert(city, 3);
        p.tick(&map, &mut units);
        assert_eq!(p.factory_industry(a), 3.0 * FACTORY_INDUSTRY);
        let index = map
            .provinces()
            .iter()
            .position(|q| q.coord == city)
            .unwrap() as u32;
        map.set_owners(&[(index, b)]);
        p.tick(&map, &mut units);
        assert_eq!(p.factory_industry(a), 0.0);
        assert_eq!(p.factory_industry(b), 3.0 * FACTORY_INDUSTRY);
    }

    #[test]
    fn time_to_full_strength() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        assert_eq!(p.hours_to_full(a, &units), Some(0.0));
        units.damage_for_test(id, 50.0);
        p.set_reinforce_share(a, 0.5);
        let per_hour = p.guns(a) / 24.0 * 0.5;
        let hours = p.hours_to_full(a, &units).unwrap();
        assert!((hours - 50.0 * STRENGTH_COST / per_hour).abs() < 1e-2);
        p.set_reinforce_share(a, 0.0);
        assert_eq!(p.hours_to_full(a, &units), None);
    }

    #[test]
    fn stockpile_fills_then_refills_divisions() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        p.set_stockpile_share(a, 0.5);
        assert_eq!(p.stockpile_share(a), MAX_STOCKPILE_SHARE, "capped");
        p.set_stockpile_share(a, 0.1);
        // All guns to reinforcing, so no new divisions move the target.
        p.set_reinforce_share(a, 1.0);
        // At full strength the reinforce share tops up the stockpile...
        for _ in 0..24 * 400 {
            p.tick(&map, &mut units);
        }
        let target = p.stockpile_target(a, &units);
        assert!((p.stockpile(a) - target).abs() < 1e-3, "{} vs {target}", p.stockpile(a));
        // ...which then refills a damaged division at once.
        units.damage_for_test(id, 1.0);
        p.tick(&map, &mut units);
        assert_eq!(units.get(id).unwrap().strength, MAX_STRENGTH);
        assert!(p.stockpile(a) < target);
    }

    #[test]
    fn reinforcement_is_capped_per_division() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        units.damage_for_test(id, 50.0);
        // Plenty in the stockpile and lots of guns: still only the cap.
        p.stockpile.insert(a, 1000.0);
        p.tick(&map, &mut units);
        let d = units.get(id).unwrap();
        assert!((d.strength - (50.0 + REINFORCE_PER_HOUR)).abs() < 1e-3, "{}", d.strength);
        assert!((p.stockpile(a) - (1000.0 - REINFORCE_PER_HOUR)).abs() < 1e-3);
    }

    #[test]
    fn time_to_full_stockpile() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        p.set_stockpile_share(a, 0.1);
        let per_hour = p.guns(a) * p.reinforce_share(a) / 24.0 / STRENGTH_COST;
        let hours = p.hours_to_stockpile_full(a, &units).unwrap();
        assert!((hours - 10.0 / per_hour).abs() < 1e-2);
        // Reinforcing comes first: nothing goes to the stockpile.
        units.damage_for_test(id, 10.0);
        assert_eq!(p.hours_to_stockpile_full(a, &units), None);
        p.stockpile.insert(a, 10.0);
        assert_eq!(p.hours_to_stockpile_full(a, &units), Some(0.0));
    }

    #[test]
    fn a_lowered_stockpile_target_keeps_the_stockpile() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        units.add(a, HexCoord::new(0, 0));
        p.stockpile.insert(a, 50.0);
        p.set_stockpile_share(a, 0.05);
        let progress = p.progress(a);
        p.tick(&map, &mut units);
        assert_eq!(p.stockpile(a), 50.0, "not spent elsewhere");
        // Nothing to stockpile or reinforce: all guns train.
        let gained = p.progress(a) - progress;
        assert!((gained - p.guns(a) / 24.0).abs() < 1e-3);
    }

    #[test]
    fn under_equipped_divisions_cost_less() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        p.set_deploy_strength(a, 0.5);
        p.add_captured(a, 0.5 * MAX_STRENGTH);
        p.tick(&map, &mut units);
        assert_eq!(units.iter().next().unwrap().strength, 0.5 * MAX_STRENGTH);
        p.set_deploy_strength(a, 0.0);
        assert_eq!(p.deploy_strength(a), MIN_DEPLOY_STRENGTH);
    }

    #[test]
    fn new_divisions_join_the_chosen_front() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        p.set_new_front(a, Front::Attack);
        p.add_captured(a, MAX_STRENGTH);
        p.tick(&map, &mut units);
        assert_eq!(units.iter().next().unwrap().front, Front::Attack);
    }

    #[test]
    fn new_divisions_join_the_latest_front() {
        let (map, a, b) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        p.follow_front(a, Front::Hold, Some(b));
        // Unassigning doesn't change where new divisions go.
        p.follow_front(a, Front::Off, None);
        p.add_captured(a, MAX_STRENGTH);
        p.tick(&map, &mut units);
        let d = units.iter().next().unwrap();
        assert_eq!((d.front, d.front_against), (Front::Hold, Some(b)));
    }

    #[test]
    fn captured_equipment_goes_to_training() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        p.add_captured(a, 10.0);
        assert_eq!(p.progress(a), 10.0 * STRENGTH_COST);
    }

    #[test]
    fn share_is_clamped() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        p.set_reinforce_share(a, 3.0);
        assert_eq!(p.reinforce_share(a), 1.0);
        p.set_reinforce_share(a, -1.0);
        assert_eq!(p.reinforce_share(a), 0.0);
    }

    #[test]
    fn lost_capital_deploys_nearby() {
        let (mut map, a, b) = setup();
        map.set_owner(HexCoord::new(1, 0), b);
        let site = deploy_site(&map, Some(HexCoord::new(1, 0)), a).unwrap();
        assert_eq!(site.distance(HexCoord::new(1, 0)), 1);
        assert_eq!(map.owner_at(site), Some(a));
    }
}
