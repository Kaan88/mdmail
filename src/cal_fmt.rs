//! User-facing dates and times, following General > Date format region and Time format.
//! Protocol values and editable date syntax are separate. Ranges take an en dash.
use crate::calendar::Occ;
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime};

/// The date region: day before month (en-GB, also "auto"), month first (en-US), or ISO numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Region { #[default] Gb, Us, Iso }

impl Region {
    pub fn of(locale: &str) -> Region { match locale { "en-US" => Region::Us, "iso" => Region::Iso, _ => Region::Gb } }
    fn pattern(self, year: bool, weekday: bool) -> &'static str {
        match (self, year, weekday) {
            (Region::Gb, false, false) => "%-d %b",
            (Region::Gb, false, true) => "%a %-d %b",
            (Region::Gb, true, false) => "%-d %b %Y",
            (Region::Gb, true, true) => "%a %-d %b %Y",
            (Region::Us, false, false) => "%b %-d",
            (Region::Us, false, true) => "%a %b %-d",
            (Region::Us, true, false) => "%b %-d, %Y",
            (Region::Us, true, true) => "%a %b %-d, %Y",
            (Region::Iso, false, false) => "%m-%d",
            (Region::Iso, false, true) => "%a %m-%d",
            (Region::Iso, true, false) => "%Y-%m-%d",
            (Region::Iso, true, true) => "%a %Y-%m-%d",
        }
    }
}

/// The en dash a range is written with, spaced.
pub const DASH: &str = " \u{2013} ";

/// Compact elapsed time for an event preview. All-day events count calendar days.
pub fn event_duration(span: Duration, all_day: bool) -> String {
    if all_day {
        let days = span.num_days().max(1);
        return format!("{days} {}", if days == 1 { "day" } else { "days" });
    }
    let minutes = span.num_minutes().max(0);
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} hr"),
        (h, m) => format!("{h} hr {m} min"),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DateFmt { pub region: Region, pub h12: bool }

impl DateFmt {
    pub fn new(region: Region, h12: bool) -> DateFmt { DateFmt { region, h12 } }

    /// As the settings say now.
    pub fn current() -> DateFmt { DateFmt { region: Region::of(&crate::settings::date_locale()), h12: crate::settings::h12() } }

    pub fn time(&self, t: NaiveDateTime) -> String {
        t.format(if self.h12 { "%-I:%M %p" } else { "%H:%M" }).to_string()
    }

    /// A date and time in one label, with context determining whether the year or weekday fits.
    pub fn stamp(&self, t: NaiveDateTime, year: bool, weekday: bool) -> String {
        format!("{}, {}", t.format(self.region.pattern(year, weekday)), self.time(t))
    }

    /// The all-numeric stamp used by Mail's "Always full date" option.
    pub fn numeric_stamp(&self, t: NaiveDateTime) -> String {
        let pattern = match self.region { Region::Gb => "%d/%m/%Y", Region::Us => "%m/%d/%Y", Region::Iso => "%Y-%m-%d" };
        format!("{}, {}", t.format(pattern), self.time(t))
    }

    /// Contacts dates can omit the year or the day. Preserve the precision the contact supplied.
    pub fn contact_date(&self, year: Option<i32>, month: u32, day: Option<u32>) -> Option<String> {
        let d = NaiveDate::from_ymd_opt(year.unwrap_or(2000), month, day.unwrap_or(1))?;
        let pattern = match (self.region, year.is_some(), day.is_some()) {
            (Region::Gb, true, true) => "%-d %B %Y",
            (Region::Gb, false, true) => "%-d %B",
            (Region::Us, true, true) => "%B %-d, %Y",
            (Region::Us, false, true) => "%B %-d",
            (Region::Iso, true, true) => "%Y-%m-%d",
            (Region::Iso, false, true) => "%m-%d",
            (Region::Iso, true, false) => "%Y-%m",
            (_, true, false) => "%B %Y",
            _ => "%B",
        };
        Some(d.format(pattern).to_string())
    }

    /// "10:00 – 11:30".
    pub fn time_range(&self, a: NaiveDateTime, b: NaiveDateTime) -> String { format!("{}{DASH}{}", self.time(a), self.time(b)) }

    /// "Thu 26 Nov", "Thu Nov 26", "Thu 11-26".
    pub fn day(&self, d: NaiveDate) -> String { d.format(&self.region.pattern(false, true)).to_string() }

    /// "26 Nov", "Nov 26", "11-26".
    pub fn day_month(&self, d: NaiveDate) -> String { d.format(&self.region.pattern(false, false)).to_string() }

    /// "26 Nov 2026", "Nov 26, 2026", "2026-11-26".
    pub fn date(&self, d: NaiveDate) -> String { d.format(&self.region.pattern(true, false)).to_string() }

    pub fn date_with_weekday(&self, d: NaiveDate) -> String { d.format(&self.region.pattern(true, true)).to_string() }

    /// A date without its year when it is in `this_year`: "26 Nov", else "26 Nov 2027".
    pub fn date_near(&self, d: NaiveDate, this_year: i32) -> String { if d.year() == this_year { self.day_month(d) } else { self.date(d) } }

    /// "Thursday 26 November", "Thursday, November 26", "Thursday 2026-11-26".
    pub fn long_day(&self, d: NaiveDate) -> String {
        match self.region { Region::Gb => d.format("%A %-d %B"), Region::Us => d.format("%A, %B %-d"), Region::Iso => d.format("%A %Y-%m-%d") }.to_string()
    }

    /// "Thursday 26 November 2026", "Thursday, November 26, 2026", "Thursday 2026-11-26".
    pub fn long_day_year(&self, d: NaiveDate) -> String {
        match self.region { Region::Gb => d.format("%A %-d %B %Y"), Region::Us => d.format("%A, %B %-d, %Y"), Region::Iso => d.format("%A %Y-%m-%d") }.to_string()
    }

    /// "November 2026" or "2026-11".
    pub fn month_year(&self, d: NaiveDate) -> String {
        d.format(if self.region == Region::Iso { "%Y-%m" } else { "%B %Y" }).to_string()
    }

    /// A week (or any run of days, `last` included): "23–29 November 2026", "30 November –
    /// 6 December 2026", "November 23–29, 2026", "2026-11-23 – 2026-11-29".
    pub fn day_range(&self, from: NaiveDate, last: NaiveDate) -> String {
        let same_y = from.year() == last.year();
        let same_m = same_y && from.month() == last.month();
        match self.region {
            Region::Iso => format!("{}{DASH}{}", from.format("%Y-%m-%d"), last.format("%Y-%m-%d")),
            Region::Gb if same_m => format!("{}\u{2013}{} {}", from.day(), last.day(), last.format("%B %Y")),
            Region::Gb if same_y => format!("{} {}{DASH}{} {}", from.day(), from.format("%B"), last.day(), last.format("%B %Y")),
            Region::Gb => format!("{}{DASH}{}", from.format("%-d %B %Y"), last.format("%-d %B %Y")),
            Region::Us if same_m => format!("{} {}\u{2013}{}, {}", from.format("%B"), from.day(), last.day(), last.year()),
            Region::Us if same_y => format!("{}{DASH}{}, {}", from.format("%B %-d"), last.format("%B %-d"), last.year()),
            Region::Us => format!("{}{DASH}{}", from.format("%B %-d, %Y"), last.format("%B %-d, %Y")),
        }
    }

    /// When an occurrence is, for its details: "Thu 26 Nov · 10:00 – 11:30", "Mon 23 Nov –
    /// Tue 24 Nov · all day", "Thu 26 Nov 22:00 – Fri 27 Nov 07:30".
    pub fn when(&self, o: &Occ) -> String {
        if o.all_day {
            let last = crate::calendar::covers_last(o);
            return if last > o.start.date() { format!("{}{DASH}{} \u{b7} all day", self.day(o.start.date()), self.day(last)) } else { format!("{} \u{b7} all day", self.day(o.start.date())) };
        }
        let ends_at_midnight = o.end.date() == o.start.date() + Duration::days(1) && o.end.time() == chrono::NaiveTime::MIN;
        if o.end.date() > o.start.date() && !ends_at_midnight {
            return format!("{} {}{DASH}{} {}", self.day(o.start.date()), self.time(o.start), self.day(o.end.date()), self.time(o.end));
        }
        format!("{} \u{b7} {}", self.day(o.start.date()), self.time_range(o.start, o.end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_duration_is_compact_and_counts_all_day_dates() {
        assert_eq!(event_duration(Duration::hours(3), false), "3 hr");
        assert_eq!(event_duration(Duration::minutes(95), false), "1 hr 35 min");
        assert_eq!(event_duration(Duration::minutes(15), false), "15 min");
        assert_eq!(event_duration(Duration::zero(), false), "0 min");
        assert_eq!(event_duration(Duration::zero(), true), "1 day");
        assert_eq!(event_duration(Duration::days(2), true), "2 days");
    }

    fn d(y: i32, m: u32, day: u32) -> NaiveDate { NaiveDate::from_ymd_opt(y, m, day).unwrap() }

    #[test]
    fn one_region_writes_every_kind_of_date_the_same_way() {
        let gb = DateFmt::new(Region::Gb, false);
        let us = DateFmt::new(Region::Us, true);
        let iso = DateFmt::new(Region::Iso, false);
        let thu = d(2026, 11, 26);
        assert_eq!((gb.long_day(thu), us.long_day(thu), iso.long_day(thu)), ("Thursday 26 November".into(), "Thursday, November 26".into(), "Thursday 2026-11-26".into()));
        assert_eq!((gb.long_day_year(thu), us.long_day_year(thu)), ("Thursday 26 November 2026".into(), "Thursday, November 26, 2026".into()));
        assert_eq!((gb.day(thu), us.day(thu), iso.day(thu)), ("Thu 26 Nov".into(), "Thu Nov 26".into(), "Thu 11-26".into()));
        assert_eq!((gb.day_month(d(2026, 11, 3)), us.day_month(d(2026, 11, 3))), ("3 Nov".into(), "Nov 3".into()));
        assert_eq!((gb.date_near(d(2027, 1, 4), 2026), gb.date_near(d(2026, 1, 4), 2026)), ("4 Jan 2027".into(), "4 Jan".into()));
        // ISO keeps its zeros on single-digit days and months
        let nov3 = d(2026, 11, 3);
        assert_eq!((iso.day(nov3), iso.day_month(nov3), iso.date(nov3), iso.date(d(2026, 1, 4))), ("Tue 11-03".into(), "11-03".into(), "2026-11-03".into(), "2026-01-04".into()));
        assert_eq!(iso.day_range(nov3, d(2026, 11, 9)), "2026-11-03 \u{2013} 2026-11-09");
        assert_eq!(iso.long_day(nov3), "Tuesday 2026-11-03");
        let (a, b) = (thu.and_hms_opt(10, 0, 0).unwrap(), thu.and_hms_opt(13, 30, 0).unwrap());
        assert_eq!(gb.time_range(a, b), "10:00 \u{2013} 13:30");
        assert_eq!(us.time_range(a, b), format!("{}{DASH}{}", crate::calendar::fmt_time(a, true), crate::calendar::fmt_time(b, true)));
    }

    #[test]
    fn weeks_are_written_with_an_en_dash() {
        let gb = DateFmt::new(Region::Gb, false);
        let us = DateFmt::new(Region::Us, false);
        assert_eq!(gb.day_range(d(2026, 11, 23), d(2026, 11, 29)), "23\u{2013}29 November 2026");
        assert_eq!(gb.day_range(d(2026, 11, 30), d(2026, 12, 6)), "30 November \u{2013} 6 December 2026");
        assert_eq!(gb.day_range(d(2026, 12, 28), d(2027, 1, 3)), "28 December 2026 \u{2013} 3 January 2027");
        assert_eq!(us.day_range(d(2026, 11, 23), d(2026, 11, 29)), "November 23\u{2013}29, 2026");
        assert_eq!(us.day_range(d(2026, 11, 30), d(2026, 12, 6)), "November 30 \u{2013} December 6, 2026");
        assert_eq!(DateFmt::new(Region::Iso, false).day_range(d(2026, 11, 23), d(2026, 11, 29)), "2026-11-23 \u{2013} 2026-11-29");
        assert_eq!((Region::of("auto"), Region::of("en-US"), Region::of("iso")), (Region::Gb, Region::Us, Region::Iso));
    }

    #[test]
    fn the_details_say_when_in_the_same_words() {
        let gb = DateFmt::new(Region::Gb, false);
        let s = d(2026, 11, 26).and_hms_opt(10, 0, 0).unwrap();
        let o = |start: NaiveDateTime, mins: i64, all_day: bool| Occ { id: "e".into(), base: "e".into(), rid: None, title: "T".into(), start, end: start + Duration::minutes(mins), all_day, calendar: "c".into(), location: "".into(), kind: 0, done: false };
        assert_eq!(gb.when(&o(s, 90, false)), "Thu 26 Nov \u{b7} 10:00 \u{2013} 11:30");
        let day = d(2026, 11, 23).and_hms_opt(0, 0, 0).unwrap();
        assert_eq!(gb.when(&o(day, 24 * 60, true)), "Mon 23 Nov \u{b7} all day");
        assert_eq!(gb.when(&o(day, 2 * 24 * 60, true)), "Mon 23 Nov \u{2013} Tue 24 Nov \u{b7} all day");
        let late = d(2026, 11, 26).and_hms_opt(22, 0, 0).unwrap();
        assert_eq!(gb.when(&o(late, 9 * 60 + 30, false)), "Thu 26 Nov 22:00 \u{2013} Fri 27 Nov 07:30");
    }
}
