//! Relations between countries. For now just who is at war with whom.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::map::CountryId;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Diplomacy {
    /// Each war as an ordered pair, smaller id first.
    wars: HashSet<(CountryId, CountryId)>,
}

impl Diplomacy {
    fn key(a: CountryId, b: CountryId) -> (CountryId, CountryId) {
        if a <= b { (a, b) } else { (b, a) }
    }

    pub fn at_war(&self, a: CountryId, b: CountryId) -> bool {
        a != b && self.wars.contains(&Self::key(a, b))
    }

    pub fn declare_war(&mut self, attacker: CountryId, target: CountryId) {
        if attacker != target {
            self.wars.insert(Self::key(attacker, target));
        }
    }

    /// Ends every war `country` is in (e.g. because it was defeated).
    pub fn end_wars_of(&mut self, country: CountryId) {
        self.wars.retain(|&(a, b)| a != country && b != country);
    }

    /// Countries at war with `country`.
    pub fn enemies(&self, country: CountryId) -> impl Iterator<Item = CountryId> + '_ {
        self.wars.iter().filter_map(move |&(a, b)| {
            if a == country {
                Some(b)
            } else if b == country {
                Some(a)
            } else {
                None
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn war_is_symmetric() {
        let (a, b, c) = (
            CountryId::from_raw(0),
            CountryId::from_raw(1),
            CountryId::from_raw(2),
        );
        let mut d = Diplomacy::default();
        assert!(!d.at_war(a, b));
        d.declare_war(b, a);
        assert!(d.at_war(a, b) && d.at_war(b, a));
        assert!(!d.at_war(a, c));
        assert_eq!(d.enemies(a).collect::<Vec<_>>(), vec![b]);
    }

    #[test]
    fn ending_wars_of_one_country_keeps_others() {
        let (a, b, c) = (
            CountryId::from_raw(0),
            CountryId::from_raw(1),
            CountryId::from_raw(2),
        );
        let mut d = Diplomacy::default();
        d.declare_war(a, b);
        d.declare_war(a, c);
        d.declare_war(b, c);
        d.end_wars_of(a);
        assert!(!d.at_war(a, b) && !d.at_war(a, c));
        assert!(d.at_war(b, c));
    }

    #[test]
    fn no_war_with_self() {
        let a = CountryId::from_raw(0);
        let mut d = Diplomacy::default();
        d.declare_war(a, a);
        assert!(!d.at_war(a, a));
    }
}
