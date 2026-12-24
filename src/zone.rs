//! Named zones for chrono dates. Use the same bundled IANA rules everywhere,
//! including hosts whose system zoneinfo predates a calendar change.
use chrono::{FixedOffset, LocalResult, NaiveDate, NaiveDateTime, Offset, TimeZone};
use jiff::{tz::{AmbiguousOffset, TimeZone as Zone}, Timestamp};
use std::{collections::HashMap, fmt, str::FromStr, sync::{LazyLock, OnceLock}};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tz(&'static str, &'static Zone);

impl Tz {
    pub fn name(self) -> &'static str { self.0 }

    fn offset(self, offset: jiff::tz::Offset) -> ZoneOffset {
        ZoneOffset(self, FixedOffset::east_opt(offset.seconds()).expect("IANA offset within a day"))
    }
}

impl FromStr for Tz {
    type Err = ();

    fn from_str(name: &str) -> Result<Self, ()> {
        // Bound the cache by the bundled names, never by strings from a message.
        static ZONES: LazyLock<HashMap<&str, OnceLock<Zone>>> = LazyLock::new(||
            jiff_tzdb::available().map(|name| (name, OnceLock::new())).collect());
        let (&name, slot) = ZONES.get_key_value(name).ok_or(())?;
        let zone = slot.get_or_init(|| {
            let (_, data) = jiff_tzdb::get(name).expect("bundled zone");
            Zone::tzif(name, data).expect("valid bundled TZif")
        });
        Ok(Self(name, zone))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ZoneOffset(Tz, FixedOffset);

impl Offset for ZoneOffset {
    fn fix(&self) -> FixedOffset { self.1 }
}

impl fmt::Display for ZoneOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { self.1.fmt(f) }
}

impl TimeZone for Tz {
    type Offset = ZoneOffset;
    fn from_offset(offset: &ZoneOffset) -> Self { offset.0 }

    fn offset_from_local_date(&self, date: &NaiveDate) -> LocalResult<ZoneOffset> {
        self.offset_from_local_datetime(&date.and_time(chrono::NaiveTime::MIN))
    }

    fn offset_from_utc_date(&self, date: &NaiveDate) -> ZoneOffset {
        self.offset_from_utc_datetime(&date.and_time(chrono::NaiveTime::MIN))
    }

    fn offset_from_local_datetime(&self, wall: &NaiveDateTime) -> LocalResult<ZoneOffset> {
        // Read the wall fields without applying a zone. Transitions have second precision.
        let Ok(stamp) = Timestamp::from_second(wall.and_utc().timestamp()) else { return LocalResult::None };
        let civil = Zone::UTC.to_datetime(stamp);
        match self.1.to_ambiguous_timestamp(civil).offset() {
            AmbiguousOffset::Unambiguous { offset } => LocalResult::Single(self.offset(offset)),
            AmbiguousOffset::Gap { .. } => LocalResult::None,
            AmbiguousOffset::Fold { before, after } => LocalResult::Ambiguous(self.offset(before), self.offset(after)),
        }
    }

    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> ZoneOffset {
        // Chrono can represent years beyond Jiff's range. Use the closest rules there.
        let seconds = utc.and_utc().timestamp();
        let stamp = Timestamp::from_second(seconds)
            .unwrap_or(if seconds < 0 { Timestamp::MIN } else { Timestamp::MAX });
        self.offset(self.1.to_offset(stamp))
    }
}
