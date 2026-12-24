//! The world map: a rectangular grid of hex provinces owned by countries.
//!
//! Maps are loaded from the text format written by `tools/gen_map.py`:
//!
//! ```text
//! # comment
//! size <cols> <rows>
//! country <TAG> <r> <g> <b> <name...>
//! grid
//! <TAG or ---> ... (one line per row, `---` is sea)
//! terrain
//! <one terrain code per hex, see Terrain::from_code> (one line per row)
//! ```

use std::collections::HashMap;

use macroquad::prelude::*;
use serde::{Deserialize, Serialize};

use crate::camera::Camera;
use crate::hex::HexCoord;

/// World-space size of a hex (center to corner).
pub const HEX_SIZE: f32 = 24.0;

const SEA_COLOR: Color = Color::new(0.12, 0.21, 0.37, 1.0);
const SHALLOWS_COLOR: Color = Color::new(0.18, 0.31, 0.49, 1.0);
const BORDER_COLOR: Color = Color::new(0.08, 0.08, 0.08, 0.9);
const GRID_COLOR: Color = Color::new(0.0, 0.0, 0.0, 0.12);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terrain {
    Sea,
    /// Water divisions can walk across: short gaps between landmasses.
    /// Like sea, it belongs to no country.
    Shallows,
    Plains,
    Forest,
    Hills,
    Mountains,
    Marsh,
    Desert,
    Urban,
}

impl Terrain {
    /// Parses the one-character code used in map files.
    fn from_code(c: char) -> Option<Self> {
        Some(match c {
            '~' => Self::Sea,
            's' => Self::Shallows,
            'p' => Self::Plains,
            'f' => Self::Forest,
            'h' => Self::Hills,
            'm' => Self::Mountains,
            'w' => Self::Marsh,
            'd' => Self::Desert,
            'u' => Self::Urban,
            _ => return None,
        })
    }

    /// Sea or shallows: water, which no country owns.
    pub fn is_water(self) -> bool {
        matches!(self, Self::Sea | Self::Shallows)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Sea => "Sea",
            Self::Shallows => "Shallows",
            Self::Plains => "Plains",
            Self::Forest => "Forest",
            Self::Hills => "Hills",
            Self::Mountains => "Mountains",
            Self::Marsh => "Marsh",
            Self::Desert => "Desert",
            Self::Urban => "Urban",
        }
    }

    fn color(self) -> Color {
        match self {
            Self::Sea => SEA_COLOR,
            Self::Shallows => SHALLOWS_COLOR,
            Self::Plains => Color::from_rgba(165, 180, 100, 255),
            Self::Forest => Color::from_rgba(60, 110, 55, 255),
            Self::Hills => Color::from_rgba(160, 135, 90, 255),
            Self::Mountains => Color::from_rgba(120, 110, 105, 255),
            Self::Marsh => Color::from_rgba(90, 120, 110, 255),
            Self::Desert => Color::from_rgba(215, 190, 130, 255),
            Self::Urban => Color::from_rgba(170, 160, 165, 255),
        }
    }
}

/// How provinces are colored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapMode {
    Political,
    Terrain,
    /// Countries dimmed, provinces with factories from yellow to orange
    /// (for more), with the count written on them when zoomed in.
    Factories,
}

/// Factories at which the factory map mode's color is deepest.
const FACTORY_SCALE_MAX: f32 = 5.0;

/// Index into [`Map::countries`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CountryId(u16);

impl CountryId {
    /// Position in [`Map::countries`], for per-country arrays.
    pub fn index(self) -> usize {
        usize::from(self.0)
    }

    pub fn from_raw(n: u16) -> Self {
        Self(n)
    }
}

#[derive(Debug, Clone)]
pub struct Country {
    pub tag: String,
    pub name: String,
    pub color: Color,
}

#[derive(Debug, Clone)]
pub struct Province {
    pub coord: HexCoord,
    /// `None` means sea.
    pub owner: Option<CountryId>,
    pub terrain: Terrain,
}

/// A hex edge where ownership changes, in world space.
struct BorderEdge {
    a: Vec2,
    b: Vec2,
}

pub struct Map {
    pub width: i32,
    pub height: i32,
    countries: Vec<Country>,
    provinces: Vec<Province>,
    borders: Vec<BorderEdge>,
    /// Provinces whose owner changed since `take_owner_changes`, if
    /// tracking is on (see `track_owner_changes`).
    owner_changes: Option<Vec<u32>>,
}

impl Map {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut size = None;
        let mut countries = Vec::new();
        let mut ids = HashMap::new();
        let mut lines = text.lines().enumerate();

        // Header.
        for (n, line) in lines.by_ref() {
            let err = |msg: &str| format!("line {}: {msg}", n + 1);
            let mut words = line.split_whitespace();
            match words.next() {
                None => {}
                Some(w) if w.starts_with('#') => {}
                Some("size") => {
                    let mut num = || -> Result<i32, String> {
                        words
                            .next()
                            .and_then(|w| w.parse().ok())
                            .ok_or_else(|| err("bad size"))
                    };
                    size = Some((num()?, num()?));
                }
                Some("country") => {
                    let tag = words.next().ok_or_else(|| err("missing tag"))?;
                    let mut channel = || -> Result<u8, String> {
                        words
                            .next()
                            .and_then(|w| w.parse().ok())
                            .ok_or_else(|| err("bad color"))
                    };
                    let color = Color::from_rgba(channel()?, channel()?, channel()?, 255);
                    let name = words.collect::<Vec<_>>().join(" ");
                    let id = CountryId(countries.len() as u16);
                    ids.insert(tag.to_owned(), id);
                    countries.push(Country {
                        tag: tag.to_owned(),
                        name,
                        color,
                    });
                }
                Some("grid") => break,
                Some(other) => return Err(err(&format!("unknown keyword {other:?}"))),
            }
        }

        // Grid.
        let (width, height) = size.ok_or("missing size line")?;
        let mut provinces = Vec::with_capacity((width * height) as usize);
        for row in 0..height {
            let (n, line) = lines
                .next()
                .ok_or_else(|| format!("grid has fewer than {height} rows"))?;
            let cells: Vec<&str> = line.split_whitespace().collect();
            if cells.len() != width as usize {
                return Err(format!("line {}: expected {width} cells", n + 1));
            }
            for (col, cell) in cells.into_iter().enumerate() {
                let owner = match cell {
                    "---" => None,
                    tag => Some(
                        *ids.get(tag)
                            .ok_or_else(|| format!("line {}: unknown country {tag}", n + 1))?,
                    ),
                };
                let coord = HexCoord::new(col as i32, row);
                provinces.push(Province {
                    coord,
                    owner,
                    terrain: Terrain::Sea,
                });
            }
        }

        // Terrain.
        match lines.next() {
            Some((_, "terrain")) => {}
            Some((n, _)) => return Err(format!("line {}: expected `terrain`", n + 1)),
            None => return Err("missing terrain section".to_owned()),
        }
        for row in 0..height {
            let (n, line) = lines
                .next()
                .ok_or_else(|| format!("terrain has fewer than {height} rows"))?;
            let err = |msg: &str| format!("line {}: {msg}", n + 1);
            if line.chars().count() != width as usize {
                return Err(err(&format!("expected {width} terrain codes")));
            }
            for (col, c) in line.chars().enumerate() {
                let terrain =
                    Terrain::from_code(c).ok_or_else(|| err(&format!("bad terrain {c:?}")))?;
                let p = &mut provinces[(row * width) as usize + col];
                if terrain.is_water() != p.owner.is_none() {
                    return Err(err(&format!(
                        "terrain {c:?} does not match owner at column {col}"
                    )));
                }
                p.terrain = terrain;
            }
        }

        let mut map = Self {
            width,
            height,
            countries,
            provinces,
            borders: Vec::new(),
            owner_changes: None,
        };
        map.borders = map.compute_borders();
        Ok(map)
    }

    pub fn get(&self, coord: HexCoord) -> Option<&Province> {
        let in_bounds =
            (0..self.width).contains(&coord.col) && (0..self.height).contains(&coord.row);
        in_bounds.then(|| &self.provinces[(coord.row * self.width + coord.col) as usize])
    }

    pub fn country(&self, id: CountryId) -> &Country {
        &self.countries[id.0 as usize]
    }

    pub fn countries(&self) -> impl Iterator<Item = (CountryId, &Country)> {
        self.countries
            .iter()
            .enumerate()
            .map(|(i, c)| (CountryId(i as u16), c))
    }

    pub fn provinces(&self) -> &[Province] {
        &self.provinces
    }

    /// The country owning the province at `coord`, if any.
    pub fn owner_at(&self, coord: HexCoord) -> Option<CountryId> {
        self.get(coord).and_then(|p| p.owner)
    }

    /// Hands a land province to a new owner (e.g. when it is occupied).
    pub fn set_owner(&mut self, coord: HexCoord, owner: CountryId) {
        let in_bounds =
            (0..self.width).contains(&coord.col) && (0..self.height).contains(&coord.row);
        if !in_bounds {
            return;
        }
        let p = &mut self.provinces[(coord.row * self.width + coord.col) as usize];
        if p.owner.is_some() && p.owner != Some(owner) {
            p.owner = Some(owner);
            self.borders = self.compute_borders();
            if let Some(changes) = &mut self.owner_changes {
                changes.push((coord.row * self.width + coord.col) as u32);
            }
        }
    }

    /// Starts recording owner changes, for `take_owner_changes`.
    pub fn track_owner_changes(&mut self) {
        self.owner_changes.get_or_insert_with(Vec::new);
    }

    /// The (province index, new owner) of every owner change since the
    /// last call; empty unless tracking is on.
    pub fn take_owner_changes(&mut self) -> Vec<(u32, CountryId)> {
        let Some(changes) = &mut self.owner_changes else {
            return Vec::new();
        };
        let mut indices = std::mem::take(changes);
        indices.sort_unstable();
        indices.dedup();
        indices
            .into_iter()
            .filter_map(|i| Some((i, self.provinces[i as usize].owner?)))
            .collect()
    }

    /// Every land province's (index, owner).
    pub fn owners(&self) -> Vec<(u32, CountryId)> {
        (0..)
            .zip(&self.provinces)
            .filter_map(|(i, p)| Some((i, p.owner?)))
            .collect()
    }

    /// Applies owners from `owners` or `take_owner_changes` elsewhere.
    /// Indices of sea or out of range are ignored.
    pub fn set_owners(&mut self, owners: &[(u32, CountryId)]) {
        let mut changed = false;
        for &(i, owner) in owners {
            let known = owner.index() < self.countries.len();
            if let Some(p) = self.provinces.get_mut(i as usize).filter(|_| known) {
                if p.owner.is_some() && p.owner != Some(owner) {
                    p.owner = Some(owner);
                    changed = true;
                }
            }
        }
        if changed {
            self.borders = self.compute_borders();
        }
    }

    /// Number of provinces `id` owns.
    pub fn province_count(&self, id: CountryId) -> usize {
        self.provinces
            .iter()
            .filter(|p| p.owner == Some(id))
            .count()
    }

    /// World-space size of the whole map.
    pub fn world_size(&self) -> Vec2 {
        HexCoord::new(self.width, self.height).to_world(HEX_SIZE)
    }

    /// World-space hex edges between `country`'s land and land owned by a
    /// country for which `is_enemy` is true: the front line.
    pub fn front_edges(
        &self,
        country: CountryId,
        is_enemy: impl Fn(CountryId) -> bool,
    ) -> Vec<(Vec2, Vec2)> {
        let mut edges = Vec::new();
        for p in self.provinces.iter().filter(|p| p.owner == Some(country)) {
            let center = p.coord.to_world(HEX_SIZE);
            for (n, dir) in p.coord.neighbors().into_iter().zip(NEIGHBOR_DIRECTIONS) {
                if self.owner_at(n).is_some_and(&is_enemy) {
                    edges.push((
                        hex_corner(center, dir - 30.0),
                        hex_corner(center, dir + 30.0),
                    ));
                }
            }
        }
        edges
    }

    /// Every hex edge between two different owners (country/country or coast),
    /// computed once at load time.
    fn compute_borders(&self) -> Vec<BorderEdge> {
        let mut edges = Vec::new();
        for p in self.provinces.iter().filter(|p| p.owner.is_some()) {
            let center = p.coord.to_world(HEX_SIZE);
            for (n, dir) in p.coord.neighbors().into_iter().zip(NEIGHBOR_DIRECTIONS) {
                let other = self.get(n).and_then(|q| q.owner);
                if other != p.owner {
                    // Draw each country/country edge only once.
                    let seen_from_other =
                        other.is_some() && (n.row, n.col) < (p.coord.row, p.coord.col);
                    if !seen_from_other {
                        edges.push(BorderEdge {
                            a: hex_corner(center, dir - 30.0),
                            b: hex_corner(center, dir + 30.0),
                        });
                    }
                }
            }
        }
        edges
    }

    pub fn draw(
        &self,
        camera: &Camera,
        mode: MapMode,
        selected: Option<HexCoord>,
        hovered: Option<HexCoord>,
        highlight: Option<CountryId>,
        factories: impl Fn(HexCoord) -> u32,
    ) {
        let size = HEX_SIZE * camera.zoom;
        // Factory counts to write on hexes, once the hexes are drawn.
        let mut counts: Vec<(Vec2, u32)> = Vec::new();
        // Faint per-hex grid only when zoomed in enough to see it.
        let grid = if camera.zoom > 0.6 { 1.0 } else { 0.0 };
        let (sw, sh) = (screen_width(), screen_height());
        let on_screen = |pos: Vec2, margin: f32| {
            pos.x > -margin && pos.y > -margin && pos.x < sw + margin && pos.y < sh + margin
        };

        for p in &self.provinces {
            let pos = camera.world_to_screen(p.coord.to_world(HEX_SIZE));
            if !on_screen(pos, size) {
                continue;
            }
            let Some(owner) = p.owner else {
                // Water: overdraw slightly so no seams show between hexes.
                let mut fill = p.terrain.color();
                if hovered == Some(p.coord) && p.terrain == Terrain::Shallows {
                    fill = lighten(fill, 0.15);
                }
                draw_poly(pos.x, pos.y, 6, size + 0.5, 90.0, fill);
                continue;
            };
            let mut fill = match mode {
                MapMode::Political => self.country(owner).color,
                MapMode::Terrain => p.terrain.color(),
                MapMode::Factories => match factories(p.coord) {
                    0 => {
                        let dim = mix(self.country(owner).color, Color::new(0.2, 0.2, 0.2, 1.0), 0.75);
                        // Cities a touch lighter: where factories go.
                        if p.terrain == Terrain::Urban { lighten(dim, 0.2) } else { dim }
                    }
                    n => {
                        counts.push((pos, n));
                        let t = (n as f32 / FACTORY_SCALE_MAX).min(1.0);
                        mix(Color::new(1.0, 0.9, 0.35, 1.0), Color::new(1.0, 0.45, 0.1, 1.0), t)
                    }
                },
            };
            if highlight == Some(owner) {
                fill = lighten(fill, 0.3);
            }
            if hovered == Some(p.coord) {
                fill = lighten(fill, 0.25);
            }
            draw_hexagon(pos.x, pos.y, size + 0.5, grid, true, GRID_COLOR, fill);
        }

        let thickness = (1.5 * camera.zoom).clamp(1.0, 3.0);
        for e in &self.borders {
            let a = camera.world_to_screen(e.a);
            let b = camera.world_to_screen(e.b);
            if on_screen(a, size) || on_screen(b, size) {
                draw_line(a.x, a.y, b.x, b.y, thickness, BORDER_COLOR);
            }
        }

        // Numbers only when hexes are big enough to hold them.
        if size >= 9.0 {
            let font = crate::text::size_at_most(size * 1.5);
            for (pos, n) in counts {
                let text = n.to_string();
                let dims = measure_text(&text, None, font, 1.0);
                let (x, y) = (pos.x - dims.width / 2.0, pos.y + dims.offset_y / 2.0);
                draw_text(&text, x, y, f32::from(font), BLACK);
            }
        }

        if let Some(sel) = selected.filter(|c| self.get(*c).is_some()) {
            let pos = camera.world_to_screen(sel.to_world(HEX_SIZE));
            draw_poly_lines(pos.x, pos.y, 6, size, 90.0, 3.0, YELLOW);
        }
    }
}

/// Screen-space direction (degrees, y down) of each neighbour returned by
/// `HexCoord::neighbors`: E, W, NW, NE, SW, SE.
const NEIGHBOR_DIRECTIONS: [f32; 6] = [0.0, 180.0, 240.0, 300.0, 120.0, 60.0];

/// Corner of a pointy-top hex at `deg` degrees from its center.
fn hex_corner(center: Vec2, deg: f32) -> Vec2 {
    center + Vec2::from_angle(deg.to_radians()) * HEX_SIZE
}

/// `a` blended toward `b` by `t` (0: all `a`, 1: all `b`).
fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::new(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

fn lighten(c: Color, amount: f32) -> Color {
    Color::new(
        c.r + (1.0 - c.r) * amount,
        c.g + (1.0 - c.g) * amount,
        c.b + (1.0 - c.b) * amount,
        c.a,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_small_map() {
        let text = "# test\nsize 3 2\ncountry AAA 1 2 3 Land of A\ngrid\nAAA --- AAA\n--- AAA ---\nterrain\np~f\n~m~\n";
        let map = Map::parse(text).unwrap();
        assert_eq!((map.width, map.height), (3, 2));
        let p = map.get(HexCoord::new(1, 1)).unwrap();
        assert_eq!(map.country(p.owner.unwrap()).name, "Land of A");
        assert_eq!(p.terrain, Terrain::Mountains);
        assert!(map.get(HexCoord::new(1, 0)).unwrap().owner.is_none());
    }

    #[test]
    fn rejects_unknown_country() {
        let text = "size 1 1\ngrid\nZZZ\nterrain\np\n";
        assert!(Map::parse(text).is_err());
    }

    #[test]
    fn rejects_land_terrain_on_sea() {
        let text = "size 1 1\ngrid\n---\nterrain\np\n";
        assert!(Map::parse(text).is_err());
    }

    const BUNDLED_MAPS: [&str; 2] = [
        include_str!("../assets/europe_modern.map"),
        include_str!("../assets/europe_1936.map"),
    ];

    #[test]
    fn bundled_maps_load() {
        for text in BUNDLED_MAPS {
            Map::parse(text).unwrap();
        }
    }

    #[test]
    fn all_land_is_connected() {
        // On every bundled map, every land province can be walked to (over
        // land and shallows) from every other one.
        for text in BUNDLED_MAPS {
            assert_land_connected(&Map::parse(text).unwrap());
        }
    }

    fn assert_land_connected(map: &Map) {
        let walkable = |c: HexCoord| map.get(c).is_some_and(|p| p.terrain != Terrain::Sea);
        let land: Vec<HexCoord> = map
            .provinces()
            .iter()
            .filter(|p| p.owner.is_some())
            .map(|p| p.coord)
            .collect();
        let mut seen = std::collections::HashSet::from([land[0]]);
        let mut stack = vec![land[0]];
        while let Some(c) = stack.pop() {
            for n in c.neighbors() {
                if walkable(n) && seen.insert(n) {
                    stack.push(n);
                }
            }
        }
        let cut_off: Vec<_> = land.iter().filter(|c| !seen.contains(c)).collect();
        assert!(cut_off.is_empty(), "unreachable: {cut_off:?}");
    }
}
