//! Relations between countries: who is at war with whom, and wars
//! declared but not started yet.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::map::CountryId;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Diplomacy {
    /// Each war as an ordered pair, smaller id first.
    wars: HashSet<(CountryId, CountryId)>,
    /// Declared wars still counting down.
    #[serde(default)]
    pending: Vec<PendingWar>,
}

/// Game hours from declaring war to the war starting.
pub const WAR_DELAY_HOURS: u32 = 7 * 24;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct PendingWar {
    attacker: CountryId,
    target: CountryId,
    hours_left: u32,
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

    /// Declares war on `target`: it starts in [`WAR_DELAY_HOURS`] unless
    /// called off. Nothing happens if they are at war or it's declared.
    pub fn declare_war_later(&mut self, attacker: CountryId, target: CountryId) {
        if attacker != target
            && !self.at_war(attacker, target)
            && self.war_countdown(attacker, target).is_none()
        {
            self.pending.push(PendingWar {
                attacker,
                target,
                hours_left: WAR_DELAY_HOURS,
            });
        }
    }

    /// Calls off a war `attacker` declared on `target` that hasn't started.
    pub fn cancel_war(&mut self, attacker: CountryId, target: CountryId) {
        self.pending
            .retain(|p| !(p.attacker == attacker && p.target == target));
    }

    /// Hours until the war `attacker` declared on `target` starts.
    pub fn war_countdown(&self, attacker: CountryId, target: CountryId) -> Option<u32> {
        self.pending
            .iter()
            .find(|p| p.attacker == attacker && p.target == target)
            .map(|p| p.hours_left)
    }

    /// Wars `attacker` declared that haven't started: target and hours left.
    pub fn declared_by(&self, attacker: CountryId) -> impl Iterator<Item = (CountryId, u32)> + '_ {
        self.pending
            .iter()
            .filter(move |p| p.attacker == attacker)
            .map(|p| (p.target, p.hours_left))
    }

    /// Countries that declared war on `target` that hasn't started yet.
    pub fn declared_on(&self, target: CountryId) -> impl Iterator<Item = CountryId> + '_ {
        self.pending
            .iter()
            .filter(move |p| p.target == target)
            .map(|p| p.attacker)
    }

    /// One game hour: counts down declared wars and starts those due.
    pub fn tick_hour(&mut self) {
        let mut due = Vec::new();
        self.pending.retain_mut(|p| {
            p.hours_left = p.hours_left.saturating_sub(1);
            if p.hours_left == 0 {
                due.push((p.attacker, p.target));
            }
            p.hours_left > 0
        });
        for (attacker, target) in due {
            self.declare_war(attacker, target);
        }
    }

    /// Whether `a` and `b` fight a common enemy without being at war with
    /// each other. Their divisions may then pass through each other's land.
    pub fn co_belligerents(&self, a: CountryId, b: CountryId) -> bool {
        a != b && !self.at_war(a, b) && self.enemies(a).any(|e| self.at_war(b, e))
    }

    /// Ends every war `country` is in (e.g. because it was defeated).
    pub fn end_wars_of(&mut self, country: CountryId) {
        self.wars.retain(|&(a, b)| a != country && b != country);
        self.pending
            .retain(|p| p.attacker != country && p.target != country);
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
    fn common_enemy_makes_co_belligerents() {
        let [a, b, c, d] = [0, 1, 2, 3].map(CountryId::from_raw);
        let mut dip = Diplomacy::default();
        dip.declare_war(a, c);
        assert!(!dip.co_belligerents(a, b));
        dip.declare_war(b, c);
        assert!(dip.co_belligerents(a, b) && dip.co_belligerents(b, a));
        assert!(!dip.co_belligerents(a, d), "d fights nobody");
        assert!(!dip.co_belligerents(a, c), "enemies, not allies");
        dip.declare_war(a, b);
        assert!(!dip.co_belligerents(a, b), "at war with each other");
    }

    #[test]
    fn declared_war_starts_after_the_delay() {
        let [a, b] = [0, 1].map(CountryId::from_raw);
        let mut d = Diplomacy::default();
        d.declare_war_later(a, b);
        d.declare_war_later(a, b);
        assert_eq!(d.war_countdown(a, b), Some(WAR_DELAY_HOURS));
        assert_eq!(d.war_countdown(b, a), None);
        for _ in 1..WAR_DELAY_HOURS {
            d.tick_hour();
        }
        assert!(!d.at_war(a, b));
        assert_eq!(d.war_countdown(a, b), Some(1));
        d.tick_hour();
        assert!(d.at_war(a, b));
        assert_eq!(d.war_countdown(a, b), None);
    }

    #[test]
    fn declared_war_can_be_called_off() {
        let [a, b] = [0, 1].map(CountryId::from_raw);
        let mut d = Diplomacy::default();
        d.declare_war_later(a, b);
        d.cancel_war(a, b);
        for _ in 0..WAR_DELAY_HOURS {
            d.tick_hour();
        }
        assert!(!d.at_war(a, b));
    }

    #[test]
    fn no_war_with_self() {
        let a = CountryId::from_raw(0);
        let mut d = Diplomacy::default();
        d.declare_war(a, a);
        assert!(!d.at_war(a, a));
    }
}
