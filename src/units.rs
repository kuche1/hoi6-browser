//! Divisions: land units that sit in a province and move along paths.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use macroquad::prelude::*;

use crate::camera::Camera;
use crate::hex::HexCoord;
use crate::map::{CountryId, HEX_SIZE, Map, Terrain};

/// Provinces per starting division, and the limits on how many a country gets.
const PROVINCES_PER_DIVISION: usize = 12;
const MAX_START_DIVISIONS: usize = 24;

/// Hours it takes a division to enter a province of this terrain;
/// `None` means it can't go there.
pub fn move_hours(terrain: Terrain) -> Option<u32> {
    match terrain {
        Terrain::Sea => None,
        Terrain::Plains => Some(24),
        Terrain::Desert | Terrain::Urban => Some(30),
        Terrain::Forest | Terrain::Hills => Some(36),
        Terrain::Marsh => Some(48),
        Terrain::Mountains => Some(60),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DivisionId(u32);

#[cfg(test)]
impl DivisionId {
    pub fn from_raw(n: u32) -> Self {
        Self(n)
    }
}

#[derive(Debug, Clone)]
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
}

impl Division {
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

#[derive(Default)]
pub struct Units {
    divisions: Vec<Division>,
    next_id: u32,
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
            let count = (land.len() / PROVINCES_PER_DIVISION).clamp(1, MAX_START_DIVISIONS);
            for pos in spread_out(&land, count) {
                units.add(country, pos);
            }
        }
        units
    }

    fn add(&mut self, owner: CountryId, pos: HexCoord) -> DivisionId {
        let id = DivisionId(self.next_id);
        self.next_id += 1;
        let number = self.divisions.iter().filter(|d| d.owner == owner).count() as u32 + 1;
        self.divisions.push(Division {
            id,
            owner,
            number,
            pos,
            path: Vec::new(),
            progress: 0,
        });
        id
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
    pub fn order_move(&mut self, map: &Map, id: DivisionId, target: HexCoord) -> bool {
        let Some(d) = self.divisions.iter_mut().find(|d| d.id == id) else {
            return false;
        };
        let Some(path) = find_path(map, d.owner, d.pos, target) else {
            return false;
        };
        // Keep progress if the first step is unchanged, so re-ordering a
        // moving division doesn't make it start that step over.
        if d.path.first() != path.first() {
            d.progress = 0;
        }
        d.path = path;
        true
    }

    /// Advances all movement by one hour.
    pub fn tick(&mut self, map: &Map) {
        for d in &mut self.divisions {
            let Some(&next) = d.path.first() else {
                continue;
            };
            d.progress += 1;
            if d.progress >= province_cost(map, next) {
                d.pos = next;
                d.path.remove(0);
                d.progress = 0;
            }
        }
    }

    pub fn draw(&self, map: &Map, camera: &Camera, selected: &[DivisionId]) {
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
        }
        let mut stacks: HashMap<(HexCoord, CountryId), Stack> = HashMap::new();
        for d in &self.divisions {
            let stack = stacks.entry((d.pos, d.owner)).or_default();
            stack.count += 1;
            stack.selected |= selected.contains(&d.id);
        }

        let w = (HEX_SIZE * camera.zoom * 1.3).clamp(26.0, 48.0);
        let h = w * 0.62;
        let (sw, sh) = (screen_width(), screen_height());
        for (&(pos, owner), stack) in &stacks {
            let c = to_screen(pos);
            if c.x < -w || c.y < -w || c.x > sw + w || c.y > sh + w {
                continue;
            }
            let color = map.country(owner).color;
            draw_counter(c, w, h, color, stack.count, stack.selected);
        }

        // Every moving division: an arrow from its counter to the next
        // province that fills up as the division gets there. Drawn on top,
        // since counters cover most of the gap between neighbouring hexes.
        for d in &self.divisions {
            if let (Some(&next), Some(fraction)) = (d.path.first(), d.step_fraction(map)) {
                let (from, to) = (to_screen(d.pos), to_screen(next));
                let start = from + counter_exit(to - from, w, h);
                draw_progress_arrow(start, to, fraction);
            }
        }
    }
}

const PATH_COLOR: Color = Color::new(0.1, 0.9, 0.2, 0.9);
const PROGRESS_COLOR: Color = Color::new(0.2, 1.0, 0.3, 1.0);
const PROGRESS_BACK: Color = Color::new(0.0, 0.0, 0.0, 0.7);

/// Arrow from `from` to `to`: a dark track with a bright fill covering
/// `fraction` of it, and an arrowhead at `to`.
fn draw_progress_arrow(from: Vec2, to: Vec2, fraction: f32) {
    let dir = (to - from).normalize_or_zero();
    let side = dir.perp();
    let head = (from.distance(to) * 0.45).clamp(5.0, 10.0);
    let base = to - dir * head;
    let filled = from + (base - from) * fraction.min(1.0);
    draw_line(from.x, from.y, base.x, base.y, 7.0, PROGRESS_BACK);
    draw_line(from.x, from.y, filled.x, filled.y, 4.0, PROGRESS_COLOR);
    let head_color = if fraction >= 1.0 {
        PROGRESS_COLOR
    } else {
        PROGRESS_BACK
    };
    let (left, right) = (base + side * head * 0.7, base - side * head * 0.7);
    draw_triangle(to, left, right, head_color);
    draw_triangle_lines(to, left, right, 1.0, PROGRESS_BACK);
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
fn draw_counter(center: Vec2, w: f32, h: f32, color: Color, count: usize, selected: bool) {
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
        return;
    };
    let text = count.to_string();
    let dims = measure_text(&text, None, size, 1.0);
    let tx = x + w * 0.64 + (w * 0.32 - dims.width) / 2.0;
    let ty = y + (h + dims.offset_y) / 2.0 - 1.0;
    draw_text(&text, tx, ty, f32::from(size), WHITE);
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

/// Cheapest path from `start` to `goal` (A*), excluding `start`. Divisions
/// may only move through land owned by `owner` until there are wars.
pub fn find_path(
    map: &Map,
    owner: CountryId,
    start: HexCoord,
    goal: HexCoord,
) -> Option<Vec<HexCoord>> {
    let passable = |c: HexCoord| {
        map.get(c)
            .is_some_and(|p| p.owner == Some(owner) && move_hours(p.terrain).is_some())
    };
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
    fn path_avoids_mountain() {
        let (map, a, _) = setup();
        let path = find_path(&map, a, HexCoord::new(0, 1), HexCoord::new(2, 1)).unwrap();
        assert!(!path.contains(&HexCoord::new(1, 1)), "{path:?}");
        assert_eq!(path.last(), Some(&HexCoord::new(2, 1)));
    }

    #[test]
    fn no_path_over_sea_or_into_other_country() {
        let (map, a, _) = setup();
        assert!(find_path(&map, a, HexCoord::new(0, 0), HexCoord::new(3, 0)).is_none());
        assert!(find_path(&map, a, HexCoord::new(0, 0), HexCoord::new(4, 0)).is_none());
    }

    #[test]
    fn division_walks_its_path() {
        let (map, a, _) = setup();
        let mut units = Units::default();
        let id = units.add(a, HexCoord::new(0, 0));
        assert!(units.order_move(&map, id, HexCoord::new(2, 0)));
        assert_eq!(units.get(id).unwrap().hours_to_arrive(&map), 48);
        for _ in 0..47 {
            units.tick(&map);
        }
        let d = units.get(id).unwrap();
        assert_ne!(d.pos, HexCoord::new(2, 0));
        // 47 h in: first step (24 h) done, second step 23/24 of the way.
        assert!((d.step_fraction(&map).unwrap() - 23.0 / 24.0).abs() < 1e-6);
        units.tick(&map);
        let d = units.get(id).unwrap();
        assert_eq!(d.pos, HexCoord::new(2, 0));
        assert!(d.path.is_empty());
        assert_eq!(d.step_fraction(&map), None);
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
