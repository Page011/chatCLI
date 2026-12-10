//! How times and dates are written: the user's `[layout] time_format` and `date_order`, in the
//! machine's time zone. The rules for which form shows when (time today, weekday this week, date
//! older) are the terminal app's.

use chatcli_core::model::MUTE_FOREVER;
use chatcli_core::settings::{DateOrder, LayoutSettings, TimeFormat};
use chrono::{DateTime, FixedOffset, Local, NaiveDate, NaiveDateTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fmt {
    pub time: TimeFormat,
    pub date: DateOrder,
}

impl Fmt {
    pub fn from_layout(layout: &LayoutSettings) -> Fmt {
        Fmt {
            time: layout.time_format,
            date: layout.date_order,
        }
    }

    fn time_pattern(self) -> &'static str {
        match self.time {
            TimeFormat::H24 => "%H:%M",
            TimeFormat::H12 => "%I:%M %p",
        }
    }

    fn date_pattern(self) -> &'static str {
        match self.date {
            DateOrder::Dmy => "%d/%m/%y",
            DateOrder::Mdy => "%m/%d/%y",
            DateOrder::Ymd => "%Y-%m-%d",
        }
    }
}

/// "Now" and the zone every time is shown in. `tz: None` is the machine's local zone; tests pass
/// a fixed offset so they do not depend on where they run.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    pub now_ms: i64,
    pub tz: Option<FixedOffset>,
}

impl Clock {
    fn local(&self, ts_ms: i64) -> Option<NaiveDateTime> {
        let utc = DateTime::from_timestamp_millis(ts_ms)?;
        Some(match self.tz {
            Some(off) => utc.with_timezone(&off).naive_local(),
            None => utc.with_timezone(&Local).naive_local(),
        })
    }

    /// Local calendar day of a timestamp; day separators compare these.
    pub fn day(&self, ts_ms: i64) -> Option<NaiveDate> {
        self.local(ts_ms).map(|t| t.date())
    }

    /// The time of day, or dashes for a timestamp that cannot be shown.
    pub fn hm(&self, ts_ms: i64, fmt: Fmt) -> String {
        self.local(ts_ms).map_or_else(
            || match fmt.time {
                TimeFormat::H24 => "--:--".to_string(),
                TimeFormat::H12 => "--:-- --".to_string(),
            },
            |t| t.format(fmt.time_pattern()).to_string(),
        )
    }

    fn days_ago(&self, ts_ms: i64) -> Option<(NaiveDateTime, i64)> {
        let t = self.local(ts_ms)?;
        let now = self.local(self.now_ms)?;
        Some((t, (now.date() - t.date()).num_days()))
    }

    /// Chat list time: the time today, the weekday within the last week, the date older.
    pub fn list_time(&self, ts_ms: i64, fmt: Fmt) -> String {
        match self.days_ago(ts_ms) {
            None => String::new(),
            Some((t, 0)) => t.format(fmt.time_pattern()).to_string(),
            Some((t, d)) if (1..=6).contains(&d) => t.format("%a").to_string(),
            Some((t, _)) => t.format(fmt.date_pattern()).to_string(),
        }
    }

    /// What a muted chat's icon says: "Muted" for a mute with no end, else "Muted until" the
    /// time today, the weekday and time within the week, the date and time further out.
    pub fn mute_note(&self, until_ms: i64, fmt: Fmt) -> String {
        if until_ms == MUTE_FOREVER {
            return "Muted".to_string();
        }
        let (Some(t), Some(now)) = (self.local(until_ms), self.local(self.now_ms)) else {
            return "Muted".to_string();
        };
        let time = t.format(fmt.time_pattern());
        match (t.date() - now.date()).num_days() {
            0 => format!("Muted until {time}"),
            1..=6 => format!("Muted until {} {time}", t.format("%a")),
            _ => format!("Muted until {} {time}", t.format(fmt.date_pattern())),
        }
    }

    /// The month a timestamp falls in, as the side panel's Media tab heads its groups.
    pub fn month_label(&self, ts_ms: i64) -> String {
        self.local(ts_ms).map_or_else(
            || "Unknown date".to_string(),
            |t| t.format("%B %Y").to_string(),
        )
    }

    /// The label on a day separator in the conversation.
    pub fn day_label(&self, ts_ms: i64, fmt: Fmt) -> String {
        match self.days_ago(ts_ms) {
            None => "unknown date".to_string(),
            Some((_, 0)) => "Today".to_string(),
            Some((_, 1)) => "Yesterday".to_string(),
            Some((t, d)) if (2..=6).contains(&d) => t.format("%A").to_string(),
            Some((t, _)) => t.format(fmt.date_pattern()).to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn ms(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
        FixedOffset::east_opt(10 * 3600)
            .unwrap()
            .with_ymd_and_hms(y, mo, d, h, mi, 0)
            .unwrap()
            .timestamp_millis()
    }

    fn clock() -> Clock {
        Clock {
            now_ms: ms(2026, 11, 16, 9, 30),
            tz: FixedOffset::east_opt(10 * 3600),
        }
    }

    #[test]
    fn a_mute_note_says_when_it_ends() {
        let (c, f) = (clock(), Fmt::default());
        assert_eq!(c.mute_note(MUTE_FOREVER, f), "Muted");
        assert_eq!(
            c.mute_note(ms(2026, 11, 16, 17, 30), f),
            "Muted until 17:30"
        );
        assert_eq!(
            c.mute_note(ms(2026, 11, 17, 14, 0), f),
            "Muted until Tue 14:00"
        );
        assert_eq!(
            c.mute_note(ms(2026, 11, 23, 9, 30), f),
            "Muted until 23/11/26 09:30"
        );
    }

    #[test]
    fn the_list_shows_a_time_a_weekday_or_a_date() {
        let (c, f) = (clock(), Fmt::default());
        assert_eq!(c.list_time(ms(2026, 11, 16, 7, 5), f), "07:05");
        assert_eq!(c.list_time(ms(2026, 11, 13, 7, 5), f), "Fri");
        assert_eq!(c.list_time(ms(2026, 11, 9, 7, 5), f), "09/11/26");
    }

    #[test]
    fn day_labels_and_formats_follow_the_settings() {
        let c = clock();
        let f = Fmt::default();
        assert_eq!(c.day_label(ms(2026, 11, 16, 1, 0), f), "Today");
        assert_eq!(c.day_label(ms(2026, 11, 15, 1, 0), f), "Yesterday");
        assert_eq!(c.day_label(ms(2026, 11, 12, 1, 0), f), "Thursday");
        let us = Fmt {
            time: TimeFormat::H12,
            date: DateOrder::Mdy,
        };
        assert_eq!(c.hm(ms(2026, 11, 16, 15, 4), us), "03:04 PM");
        assert_eq!(c.day_label(ms(2026, 10, 1, 1, 0), us), "10/01/26");
    }

    #[test]
    fn a_month_label_is_the_month_and_year() {
        assert_eq!(clock().month_label(ms(2026, 3, 31, 23, 0)), "March 2026");
        assert_eq!(clock().month_label(i64::MAX), "Unknown date");
    }

    #[test]
    fn a_time_that_cannot_be_shown_is_dashes() {
        assert_eq!(clock().hm(i64::MAX, Fmt::default()), "--:--");
        assert_eq!(clock().list_time(i64::MAX, Fmt::default()), "");
    }
}
