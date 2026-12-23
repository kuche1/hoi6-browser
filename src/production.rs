//! Industry, training new divisions and reinforcing damaged ones.
//!
//! Each country's provinces produce industry every hour, spent on:
//! 1. the training queue, if anything is queued: every `DIVISION_COST`
//!    points finishes a division, which appears at the capital;
//! 2. otherwise, refilling lost strength of the country's divisions;
//! 3. and if none are damaged either, a new division starts training.

use std::collections::HashMap;

use crate::hex::HexCoord;
use crate::map::{CountryId, Map, Terrain};
use crate::units::{MAX_STRENGTH, Units};

/// Industry needed to train one division.
pub const DIVISION_COST: f32 = 2000.0;
/// Industry per point of strength refilled: a full division's worth of
/// strength costs as much as a new division.
const STRENGTH_COST: f32 = DIVISION_COST / MAX_STRENGTH;
/// Industry per day from each urban province...
const URBAN_INDUSTRY: f32 = 10.0;
/// ...plus this times the square root of the country's weighted rural
/// land, so huge countries don't out-produce industrial ones.
const RURAL_INDUSTRY: f32 = 3.0;

/// How much a rural province counts toward rural industry.
fn rural_weight(terrain: Terrain) -> f32 {
    match terrain {
        Terrain::Plains => 1.0,
        Terrain::Forest | Terrain::Hills => 0.5,
        Terrain::Marsh | Terrain::Desert | Terrain::Mountains => 0.2,
        Terrain::Urban | Terrain::Sea => 0.0,
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Queue {
    /// Divisions waiting to be trained, including the one in progress.
    pub count: u32,
    /// Industry put into the division in progress.
    pub progress: f32,
}

pub struct Production {
    queues: HashMap<CountryId, Queue>,
    capitals: HashMap<CountryId, HexCoord>,
    /// Industry per day of each country, indexed like `Map::countries`.
    industry: Vec<f32>,
}

impl Production {
    pub fn new(map: &Map) -> Self {
        let capitals = map
            .countries()
            .filter_map(|(id, _)| Some((id, pick_capital(map, id)?)))
            .collect();
        Self {
            queues: HashMap::new(),
            capitals,
            industry: industry_per_day(map),
        }
    }

    pub fn industry(&self, country: CountryId) -> f32 {
        self.industry.get(country.index()).copied().unwrap_or(0.0)
    }

    pub fn queue(&self, country: CountryId) -> Queue {
        self.queues.get(&country).copied().unwrap_or_default()
    }

    pub fn enqueue(&mut self, country: CountryId) {
        self.queues.entry(country).or_default().count += 1;
    }

    /// Removes the last queued division (progress on the current one is
    /// kept unless it was the only one).
    pub fn dequeue(&mut self, country: CountryId) {
        if let Some(q) = self.queues.get_mut(&country) {
            q.count = q.count.saturating_sub(1);
            if q.count == 0 {
                q.progress = 0.0;
            }
        }
    }

    /// Hours until the division in progress is done, if any is queued.
    pub fn hours_to_next(&self, country: CountryId) -> Option<f32> {
        let q = self.queue(country);
        let per_hour = self.industry(country) / 24.0;
        (q.count > 0 && per_hour > 0.0).then(|| (DIVISION_COST - q.progress) / per_hour)
    }

    /// One hour of production for every country.
    pub fn tick(&mut self, map: &Map, units: &mut Units) {
        self.industry = industry_per_day(map);
        for (id, _) in map.countries() {
            let per_hour = self.industry[id.index()] / 24.0;
            if per_hour <= 0.0 {
                continue;
            }
            let q = self.queues.entry(id).or_default();
            if q.count == 0 {
                if units.has_damaged(id) {
                    units.reinforce(id, per_hour / STRENGTH_COST);
                    continue;
                }
                // Army at full strength: put the industry into a new division.
                q.count = 1;
            }
            let country = id;
            q.progress += per_hour;
            if q.progress < DIVISION_COST {
                continue;
            }
            let Some(at) = deploy_site(map, self.capitals.get(&country).copied(), country) else {
                // No land left: nothing can be trained.
                *q = Queue::default();
                continue;
            };
            units.add(country, at);
            q.progress -= DIVISION_COST;
            q.count -= 1;
            if q.count == 0 {
                q.progress = 0.0;
            }
        }
    }
}

/// Industry per day of every country, from one pass over the map.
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
    fn queued_division_appears_at_capital() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        p.enqueue(a);
        p.enqueue(a);
        let hours = p.hours_to_next(a).unwrap().ceil() as u32;
        for _ in 0..hours {
            p.tick(&map, &mut units);
        }
        let spawned: Vec<_> = units.iter().collect();
        assert_eq!(spawned.len(), 1);
        assert_eq!(spawned[0].owner, a);
        assert_eq!(spawned[0].pos, HexCoord::new(1, 0));
        assert_eq!(p.queue(a).count, 1);
    }

    #[test]
    fn idle_industry_starts_a_division() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        p.tick(&map, &mut units);
        assert_eq!(p.queue(a).count, 1);
        assert!(p.queue(a).progress > 0.0);
    }

    #[test]
    fn idle_industry_reinforces_before_training() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        units.damage_for_test(id, 10.0);
        p.tick(&map, &mut units);
        assert_eq!(p.queue(a).count, 0, "no training while reinforcing");
        let per_hour_points = p.industry(a) / 24.0 / STRENGTH_COST;
        let strength = units.get(id).unwrap().strength;
        assert!(
            (strength - (90.0 + per_hour_points)).abs() < 1e-3,
            "{strength}"
        );

        // Once full again, the next hour starts a new division.
        let hours = (10.0 / per_hour_points).ceil() as u32;
        for _ in 0..hours {
            p.tick(&map, &mut units);
        }
        assert_eq!(units.get(id).unwrap().strength, MAX_STRENGTH);
        p.tick(&map, &mut units);
        assert_eq!(p.queue(a).count, 1);
    }

    #[test]
    fn queued_training_comes_before_reinforcing() {
        let (map, a, _) = setup();
        let mut p = Production::new(&map);
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        units.damage_for_test(id, 10.0);
        p.enqueue(a);
        p.tick(&map, &mut units);
        assert_eq!(units.get(id).unwrap().strength, 90.0);
        assert!(p.queue(a).progress > 0.0);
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
