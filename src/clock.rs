//! Game time: an in-game date that advances in hourly ticks at a chosen speed.

use std::fmt;

use serde::{Deserialize, Serialize};

/// In-game hours that pass per real second, for speeds 1 to 10.
const HOURS_PER_SECOND: [f32; 10] = [
    4.0, 8.0, 16.0, 32.0, 96.0, 240.0, 480.0, 960.0, 1920.0, 2880.0,
];

/// How many speeds there are.
pub const SPEEDS: u8 = HOURS_PER_SECOND.len() as u8;

/// Speeds 1..=MAIN_SPEEDS are in the main interface and on +/-; the
/// faster ones only in the debug menu.
pub const MAIN_SPEEDS: u8 = 7;

/// The speed a new game starts at.
pub const DEFAULT_SPEED: u8 = 3;

/// Real seconds one game day takes at `speed` (1..=SPEEDS).
pub fn seconds_per_day_at(speed: u8) -> f32 {
    24.0 / HOURS_PER_SECOND[usize::from(speed.clamp(1, SPEEDS) - 1)]
}

/// A day length for display: "6 s", "0.25 s", "12.5 ms".
pub fn format_day_length(seconds: f32) -> String {
    if seconds >= 0.1 {
        format!("{} s", trim_number(seconds))
    } else {
        format!("{} ms", trim_number(seconds * 1000.0))
    }
}

/// Up to two decimals, no trailing zeros: 6 -> "6", 1.5 -> "1.5".
fn trim_number(n: f32) -> String {
    let s = format!("{n:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Never run more ticks than this in one frame, so a long frame
/// (e.g. a background tab) doesn't freeze the game catching up.
/// High enough for the fastest speed at 30 FPS.
const MAX_TICKS_PER_FRAME: u32 = 96;

const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Date {
    pub year: i32,
    /// 1..=12
    pub month: u8,
    /// 1..=31
    pub day: u8,
    /// 0..=23
    pub hour: u8,
}

impl Date {
    pub const fn new(year: i32, month: u8, day: u8) -> Self {
        Self {
            year,
            month,
            day,
            hour: 0,
        }
    }

    fn is_leap_year(year: i32) -> bool {
        (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
    }

    fn days_in_month(year: i32, month: u8) -> u8 {
        match month {
            2 if Self::is_leap_year(year) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }

    /// Advances by one hour.
    pub fn next_hour(&mut self) {
        self.hour += 1;
        if self.hour < 24 {
            return;
        }
        self.hour = 0;
        self.day += 1;
        if self.day <= Self::days_in_month(self.year, self.month) {
            return;
        }
        self.day = 1;
        self.month += 1;
        if self.month <= 12 {
            return;
        }
        self.month = 1;
        self.year += 1;
    }
}

impl Date {
    /// The date without the hour, e.g. "1 January 2026".
    pub fn day_month_year(&self) -> String {
        format!(
            "{} {} {}",
            self.day,
            MONTH_NAMES[usize::from(self.month - 1)],
            self.year
        )
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:02}:00, {} {} {}",
            self.hour,
            self.day,
            MONTH_NAMES[usize::from(self.month - 1)],
            self.year
        )
    }
}

#[derive(Serialize, Deserialize)]
pub struct Clock {
    pub date: Date,
    /// 1..=SPEEDS
    pub speed: u8,
    pub paused: bool,
    /// Fraction of an hour accumulated but not yet ticked.
    pending: f32,
}

impl Clock {
    pub fn new(start: Date) -> Self {
        Self {
            date: start,
            speed: DEFAULT_SPEED,
            paused: true,
            pending: 0.0,
        }
    }

    /// Game hours that pass per real second at the current speed.
    pub fn hours_per_second(&self) -> f32 {
        HOURS_PER_SECOND[usize::from(self.speed - 1)]
    }

    /// Real seconds one game day takes at the current speed.
    pub fn seconds_per_day(&self) -> f32 {
        24.0 / self.hours_per_second()
    }

    pub fn toggle_pause(&mut self) {
        self.paused = !self.paused;
    }

    /// One speed up, but not past the main interface's fastest
    /// (a faster debug speed stays as it is).
    pub fn faster(&mut self) {
        if self.speed < MAIN_SPEEDS {
            self.speed += 1;
        }
    }

    pub fn set_speed(&mut self, speed: u8) {
        self.speed = speed.clamp(1, SPEEDS);
    }

    pub fn slower(&mut self) {
        self.speed = self.speed.saturating_sub(1).max(1);
    }

    /// Advances the clock by `dt` real seconds and returns how many
    /// hourly ticks passed (for the simulation to process).
    pub fn update(&mut self, dt: f32) -> u32 {
        if self.paused {
            return 0;
        }
        self.pending += dt * self.hours_per_second();
        let ticks = (self.pending as u32).min(MAX_TICKS_PER_FRAME);
        self.pending = (self.pending - ticks as f32).min(1.0);
        for _ in 0..ticks {
            self.date.next_hour();
        }
        ticks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn advance(date: &mut Date, hours: u32) {
        for _ in 0..hours {
            date.next_hour();
        }
    }

    #[test]
    fn rolls_over_month_and_year() {
        let mut d = Date::new(2026, 12, 31);
        advance(&mut d, 24);
        assert_eq!(d, Date::new(2027, 1, 1));
    }

    #[test]
    fn handles_leap_years() {
        let mut d = Date::new(2028, 2, 28);
        advance(&mut d, 24);
        assert_eq!(d, Date::new(2028, 2, 29));
        let mut d = Date::new(2100, 2, 28);
        advance(&mut d, 24);
        assert_eq!(d, Date::new(2100, 3, 1));
    }

    #[test]
    fn year_has_8760_hours() {
        let mut d = Date::new(2026, 1, 1);
        advance(&mut d, 8760);
        assert_eq!(d, Date::new(2027, 1, 1));
    }

    #[test]
    fn new_clock_is_paused_at_the_default_speed() {
        let c = Clock::new(Date::new(2026, 1, 1));
        assert!(c.paused);
        assert_eq!(c.speed, DEFAULT_SPEED);
    }

    #[test]
    fn paused_clock_does_not_tick() {
        let mut c = Clock::new(Date::new(2026, 1, 1));
        c.set_speed(1);
        assert_eq!(c.update(10.0), 0);
        c.toggle_pause();
        assert_eq!(c.update(1.0), 4);
        assert_eq!(c.date.hour, 4);
    }

    #[test]
    fn speed_is_clamped() {
        let mut c = Clock::new(Date::new(2026, 1, 1));
        c.set_speed(1);
        c.slower();
        assert_eq!(c.speed, 1);
        for _ in 0..10 {
            c.faster();
        }
        assert_eq!(c.speed, 7);
    }

    #[test]
    fn day_lengths_per_speed() {
        let mut c = Clock::new(Date::new(2026, 1, 1));
        c.set_speed(1);
        let mut got = Vec::new();
        for _ in 0..7 {
            got.push(c.seconds_per_day());
            c.faster();
        }
        assert_eq!(got, [6.0, 3.0, 1.5, 0.75, 0.25, 0.1, 0.05]);
    }

    #[test]
    fn debug_speeds_are_set_directly() {
        let mut c = Clock::new(Date::new(2026, 1, 1));
        c.set_speed(10);
        assert_eq!(c.speed, 10);
        c.faster();
        assert_eq!(c.speed, 10);
        c.slower();
        assert_eq!(c.speed, 9);
        c.set_speed(99);
        assert_eq!(c.speed, SPEEDS);
    }

    #[test]
    fn formats_day_lengths() {
        assert_eq!(format_day_length(6.0), "6 s");
        assert_eq!(format_day_length(0.25), "0.25 s");
        assert_eq!(format_day_length(0.1), "0.1 s");
        assert_eq!(format_day_length(0.05), "50 ms");
        assert_eq!(format_day_length(seconds_per_day_at(9)), "12.5 ms");
    }

    #[test]
    fn formats_day_month_year() {
        assert_eq!(Date::new(1936, 1, 1).day_month_year(), "1 January 1936");
    }

    #[test]
    fn formats_date() {
        let mut d = Date::new(2026, 3, 7);
        d.hour = 9;
        assert_eq!(d.to_string(), "09:00, 7 March 2026");
    }
}
