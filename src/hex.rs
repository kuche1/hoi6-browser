//! Hex grid math for pointy-top hexes in "odd-r" offset layout
//! (odd rows are shifted right by half a hex).
//!
//! See <https://www.redblobgames.com/grids/hexagons/> for the formulas.

use macroquad::math::Vec2;
use serde::{Deserialize, Serialize};

const SQRT_3: f32 = 1.732_050_8;

/// Position of a hex in the rectangular map: column and row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HexCoord {
    pub col: i32,
    pub row: i32,
}

impl HexCoord {
    pub const fn new(col: i32, row: i32) -> Self {
        Self { col, row }
    }

    /// Center of this hex in world space, for hexes of the given `size`
    /// (center-to-corner distance).
    pub fn to_world(self, size: f32) -> Vec2 {
        let shift = if self.row & 1 == 1 { 0.5 } else { 0.0 };
        Vec2::new(
            size * SQRT_3 * (self.col as f32 + shift),
            size * 1.5 * self.row as f32,
        )
    }

    /// The hex containing the world-space point `p`.
    pub fn from_world(p: Vec2, size: f32) -> Self {
        // Fractional axial coordinates.
        let q = (SQRT_3 / 3.0 * p.x - p.y / 3.0) / size;
        let r = (2.0 / 3.0 * p.y) / size;
        let (q, r) = cube_round(q, r);
        // Axial -> odd-r offset.
        let col = q + (r - (r & 1)) / 2;
        Self::new(col, r)
    }

    /// Number of hex steps between `self` and `other`.
    pub fn distance(self, other: HexCoord) -> i32 {
        let (aq, ar) = self.to_axial();
        let (bq, br) = other.to_axial();
        let (dq, dr) = (aq - bq, ar - br);
        (dq.abs() + dr.abs() + (dq + dr).abs()) / 2
    }

    fn to_axial(self) -> (i32, i32) {
        (self.col - (self.row - (self.row & 1)) / 2, self.row)
    }

    /// The six neighbouring hexes (may lie outside the map).
    pub fn neighbors(self) -> [HexCoord; 6] {
        let odd = self.row & 1 == 1;
        let (c, r) = (self.col, self.row);
        let (left, right) = if odd { (c, c + 1) } else { (c - 1, c) };
        [
            Self::new(c + 1, r),
            Self::new(c - 1, r),
            Self::new(left, r - 1),
            Self::new(right, r - 1),
            Self::new(left, r + 1),
            Self::new(right, r + 1),
        ]
    }
}

/// Rounds fractional axial coordinates to the nearest hex.
fn cube_round(q: f32, r: f32) -> (i32, i32) {
    let s = -q - r;
    let (mut rq, mut rr, rs) = (q.round(), r.round(), s.round());
    let (dq, dr, ds) = ((rq - q).abs(), (rr - r).abs(), (rs - s).abs());
    if dq > dr && dq > ds {
        rq = -rr - rs;
    } else if dr > ds {
        rr = -rq - rs;
    }
    (rq as i32, rr as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_round_trip() {
        for row in -5..20 {
            for col in -5..20 {
                let h = HexCoord::new(col, row);
                assert_eq!(HexCoord::from_world(h.to_world(10.0), 10.0), h);
            }
        }
    }

    #[test]
    fn distance_matches_neighbors() {
        let h = HexCoord::new(4, 3);
        assert_eq!(h.distance(h), 0);
        for n in h.neighbors() {
            assert_eq!(h.distance(n), 1);
            for nn in n.neighbors() {
                assert!(h.distance(nn) <= 2);
            }
        }
        assert_eq!(HexCoord::new(0, 0).distance(HexCoord::new(5, 0)), 5);
        assert_eq!(HexCoord::new(0, 0).distance(HexCoord::new(0, 4)), 4);
    }

    #[test]
    fn neighbors_are_adjacent() {
        let h = HexCoord::new(4, 3);
        for n in h.neighbors() {
            let d = h.to_world(10.0).distance(n.to_world(10.0));
            assert!((d - 10.0 * SQRT_3).abs() < 1e-3, "{n:?} at distance {d}");
        }
    }
}
