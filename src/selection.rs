//! Which divisions the player has selected.
//!
//! Clicking a province *lists* your divisions there and selects them all.
//! The list stays while you click rows in it to pick a subset, which is
//! how a stack is split.

use hoi6_browser::units::DivisionId;

#[derive(Debug, Default)]
pub struct Selection {
    /// Divisions shown in the selection panel.
    listed: Vec<DivisionId>,
    /// Divisions that receive orders; always a subset of `listed`.
    selected: Vec<DivisionId>,
}

impl Selection {
    pub fn listed(&self) -> &[DivisionId] {
        &self.listed
    }

    pub fn selected(&self) -> &[DivisionId] {
        &self.selected
    }

    pub fn is_selected(&self, id: DivisionId) -> bool {
        self.selected.contains(&id)
    }

    pub fn clear(&mut self) {
        self.listed.clear();
        self.selected.clear();
    }

    /// The player clicked a province holding `here` (their divisions).
    /// Without shift this replaces the selection; with shift it adds.
    pub fn click_province(&mut self, here: &[DivisionId], shift: bool) {
        if !shift {
            self.clear();
        }
        for &id in here {
            if !self.listed.contains(&id) {
                self.listed.push(id);
            }
            if !self.selected.contains(&id) {
                self.selected.push(id);
            }
        }
    }

    /// The player clicked a division's row in the panel. Without shift
    /// only that division stays selected; with shift it is toggled.
    pub fn click_row(&mut self, id: DivisionId, shift: bool) {
        if !self.listed.contains(&id) {
            return;
        }
        if !shift {
            self.selected = vec![id];
        } else if let Some(i) = self.selected.iter().position(|&s| s == id) {
            self.selected.remove(i);
        } else {
            self.selected.push(id);
        }
    }

    /// Splits the selection in two and keeps one part: the top part
    /// (`top`, the larger one when the count is odd) or the bottom part.
    /// The two choices are complements, so together they cover the whole
    /// selection. Dropped divisions stay listed, so they can be picked again.
    pub fn halve(&mut self, top: bool) {
        if self.selected.len() < 2 {
            return;
        }
        let split = self.selected.len().div_ceil(2);
        if top {
            self.selected.truncate(split);
        } else {
            self.selected.drain(..split);
        }
    }

    /// Drops divisions that no longer exist.
    pub fn retain(&mut self, exists: impl Fn(DivisionId) -> bool) {
        self.listed.retain(|&id| exists(id));
        self.selected.retain(|&id| exists(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(n: u32) -> Vec<DivisionId> {
        (0..n).map(DivisionId::from_raw).collect()
    }

    #[test]
    fn clicking_province_selects_whole_stack() {
        let d = ids(3);
        let mut s = Selection::default();
        s.click_province(&d, false);
        assert_eq!(s.selected(), &d[..]);
        assert_eq!(s.listed(), &d[..]);
    }

    #[test]
    fn clicking_row_splits_stack() {
        let d = ids(3);
        let mut s = Selection::default();
        s.click_province(&d, false);
        s.click_row(d[1], false);
        assert_eq!(s.selected(), &[d[1]]);
        assert_eq!(s.listed(), &d[..], "list stays so more can be picked");
        s.click_row(d[2], true);
        assert_eq!(s.selected(), &[d[1], d[2]]);
        s.click_row(d[1], true);
        assert_eq!(s.selected(), &[d[2]]);
    }

    #[test]
    fn halving_keeps_top_half() {
        let d = ids(5);
        let mut s = Selection::default();
        s.click_province(&d, false);
        s.halve(true);
        assert_eq!(s.selected(), &d[..3]);
        assert_eq!(s.listed(), &d[..]);
        s.halve(true);
        assert_eq!(s.selected(), &d[..2]);
        s.halve(true);
        assert_eq!(s.selected(), &d[..1]);
        s.halve(true);
        assert_eq!(s.selected(), &d[..1], "never empties the selection");
    }

    #[test]
    fn second_half_is_the_complement_of_the_first() {
        let d = ids(5);
        let mut first = Selection::default();
        first.click_province(&d, false);
        let mut second = Selection::default();
        second.click_province(&d, false);
        first.halve(true);
        second.halve(false);
        assert_eq!(first.selected(), &d[..3]);
        assert_eq!(second.selected(), &d[3..]);

        let mut one = Selection::default();
        one.click_province(&d[..1], false);
        one.halve(false);
        assert_eq!(one.selected(), &d[..1], "never empties the selection");
    }

    #[test]
    fn shift_click_province_adds() {
        let d = ids(4);
        let mut s = Selection::default();
        s.click_province(&d[..2], false);
        s.click_province(&d[2..], true);
        assert_eq!(s.selected(), &d[..]);
        s.click_province(&d[3..], false);
        assert_eq!(s.selected(), &d[3..]);
    }

    #[test]
    fn clicking_empty_province_clears() {
        let d = ids(2);
        let mut s = Selection::default();
        s.click_province(&d, false);
        s.click_province(&[], false);
        assert!(s.selected().is_empty() && s.listed().is_empty());
    }
}
