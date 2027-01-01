//! The island and dock share one display zone, and the Calendar tab follows it
//! too unless `[calendar] clock_zone` is off. All other clocks follow Windows.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::OnceLock;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
use windows::Win32::System::Time::{DYNAMIC_TIME_ZONE_INFORMATION, EnumDynamicTimeZoneInformation, SystemTimeToTzSpecificLocalTimeEx, TzSpecificLocalTimeToSystemTimeEx};
use windows::core::{HSTRING, w};

use crate::calendar::dates::Day;
use crate::calendar::words::DAY_MIN;

pub struct Zone {
    pub key: String,
    pub label: String,
    rules: DYNAMIC_TIME_ZONE_INFORMATION,
}

fn wide(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&x| x == 0).unwrap_or(buf.len())])
}

// Display includes cities and the standard UTC offset in Windows' language.
fn label(key: &str) -> String {
    let path = HSTRING::from(format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones\{key}"));
    let mut buf = [0u16; 512];
    let mut size = size_of_val(&buf) as u32;
    let status = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &path, w!("Display"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size)) };
    if status.is_ok() && buf[0] != 0 { wide(&buf) } else { key.to_owned() }
}

pub fn zones() -> &'static [Zone] {
    static ALL: OnceLock<Vec<Zone>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut list = Vec::new();
        for index in 0.. {
            let mut rules = DYNAMIC_TIME_ZONE_INFORMATION::default();
            if unsafe { EnumDynamicTimeZoneInformation(index, &mut rules) } != 0 {
                break;
            }
            let key = wide(&rules.TimeZoneKeyName);
            if !key.is_empty() {
                list.push(Zone { label: label(&key), key, rules });
            }
        }
        list.sort_by(|a, b| b.rules.Bias.cmp(&a.rules.Bias).then(a.label.cmp(&b.label)));
        list
    })
}

pub fn find(key: &str) -> Option<&'static Zone> {
    if key == "system" || key.is_empty() { return None; }
    zones().iter().find(|z| z.key.eq_ignore_ascii_case(key))
}

thread_local! {
    static DISPLAY: Cell<Option<&'static Zone>> = const { Cell::new(None) };
    /// The Calendar tab's: the same zone, or none when it keeps Windows' time.
    static CALENDAR: Cell<Option<&'static Zone>> = const { Cell::new(None) };
    /// When days begin in `CALENDAR` (system minutes): a month asks for many.
    static MIDNIGHTS: RefCell<HashMap<i64, i64>> = RefCell::new(HashMap::new());
}

/// `calendar`: whether the Calendar tab follows the zone too.
pub fn apply(key: &str, calendar: bool) {
    let zone = find(key);
    DISPLAY.set(zone);
    CALENDAR.set(zone.filter(|_| calendar));
    forget_days();
}

/// Windows' own zone may have changed since the days were asked for.
pub fn forget_days() {
    MIDNIGHTS.with_borrow_mut(HashMap::clear);
}

fn convert(zone: &Zone, utc: SYSTEMTIME) -> Option<SYSTEMTIME> {
    let mut result = SYSTEMTIME::default();
    unsafe { SystemTimeToTzSpecificLocalTimeEx(Some(&zone.rules), &utc, &mut result) }.ok()?;
    Some(result)
}

pub fn now() -> SYSTEMTIME {
    DISPLAY.get().and_then(|zone| convert(zone, unsafe { GetSystemTime() })).unwrap_or_else(|| unsafe { GetLocalTime() })
}

// The calendar keeps its times as minutes of Windows' local time since 1970.
// These turn them into the minutes the Calendar tab shows, and back.

fn minutes(t: &SYSTEMTIME) -> i64 {
    let day = Day { year: t.wYear.into(), month: t.wMonth as u8, day: t.wDay as u8 };
    day.number() * DAY_MIN + i64::from(t.wHour) * 60 + i64::from(t.wMinute)
}

fn system_time(at: i64) -> SYSTEMTIME {
    let (d, m) = (Day::from_number(at.div_euclid(DAY_MIN)), at.rem_euclid(DAY_MIN) as u16);
    SYSTEMTIME { wYear: d.year as u16, wMonth: d.month.into(), wDay: d.day.into(), wHour: m / 60, wMinute: m % 60, ..Default::default() }
}

/// A local time of one zone as another's; `None` is Windows' own zone.
fn between(at: i64, from: Option<&Zone>, to: Option<&Zone>) -> Option<i64> {
    let rules = |z: Option<&Zone>| z.map(|z| &raw const z.rules);
    let (mut utc, mut out) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        TzSpecificLocalTimeToSystemTimeEx(rules(from), &system_time(at), &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTimeEx(rules(to), &utc, &mut out).ok()?;
    }
    Some(minutes(&out))
}

/// Now, as the Calendar tab shows it.
pub fn calendar_now() -> i64 {
    let own = CALENDAR.get().and_then(|zone| convert(zone, unsafe { GetSystemTime() }));
    minutes(&own.unwrap_or_else(|| unsafe { GetLocalTime() }))
}

/// A kept time, as the Calendar tab shows it.
pub fn to_calendar(at: i64) -> i64 {
    CALENDAR.get().and_then(|zone| between(at, None, Some(zone))).unwrap_or(at)
}

/// A time shown or written in the Calendar tab, as it is kept.
pub fn from_calendar(at: i64) -> i64 {
    CALENDAR.get().and_then(|zone| between(at, Some(zone), None)).unwrap_or(at)
}

/// The kept times that are on day `d` of the Calendar tab: from, and up to.
pub fn calendar_day(d: Day) -> (i64, i64) {
    let begins = |n: i64| {
        if CALENDAR.get().is_none() {
            return n * DAY_MIN;
        }
        MIDNIGHTS.with_borrow_mut(|m| *m.entry(n).or_insert_with(|| from_calendar(n * DAY_MIN)))
    };
    (begins(d.number()), begins(d.number() + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(key: &str, month: u16) -> SYSTEMTIME {
        let utc = SYSTEMTIME { wYear: 2026, wMonth: month, wDay: 1, wHour: 2, wMinute: 30, ..Default::default() };
        convert(find(key).unwrap(), utc).unwrap()
    }

    #[test]
    fn dates_roll_over_and_dst_and_fractional_offsets_are_applied() {
        let winter = at("Pacific Standard Time", 1);
        assert_eq!((winter.wYear, winter.wMonth, winter.wDay, winter.wHour), (2025, 12, 31, 18));
        assert_eq!(at("Pacific Standard Time", 7).wHour, 19);
        let india = at("India Standard Time", 1);
        assert_eq!((india.wHour, india.wMinute), (8, 0));
        assert_eq!(at("Russian Standard Time", 1).wHour, 5);
    }

    #[test]
    fn only_a_known_choice_overrides_the_system() {
        apply("UTC", true);
        assert_eq!(DISPLAY.get().unwrap().key, "UTC");
        for key in ["system", "", "Unknown"] {
            apply(key, true);
            assert!(DISPLAY.get().is_none() && CALENDAR.get().is_none());
        }
    }

    #[test]
    fn times_go_from_one_zone_to_another_over_midnight_and_back() {
        let (tokyo, york) = (find("Tokyo Standard Time"), find("Eastern Standard Time"));
        let at = |year, month, day, hour: i64| Day { year, month, day }.number() * DAY_MIN + hour * 60;
        // New York is 14 hours behind in winter, 13 in summer.
        for (there, here) in [(at(2027, 1, 2, 8), at(2027, 1, 1, 18)), (at(2027, 7, 2, 8), at(2027, 7, 1, 19))] {
            assert_eq!(between(there, tokyo, york), Some(here));
            assert_eq!(between(here, york, tokyo), Some(there));
        }
    }

    #[test]
    fn the_calendar_follows_the_zone_only_when_asked() {
        let d = Day { year: 2027, month: 1, day: 15 };
        let noon = d.number() * DAY_MIN + 720;
        let plain = (d.number() * DAY_MIN, (d.number() + 1) * DAY_MIN);
        apply("Tokyo Standard Time", false);
        assert!(DISPLAY.get().is_some());
        assert_eq!((to_calendar(noon), from_calendar(noon), calendar_day(d)), (noon, noon, plain));
        for key in ["Tokyo Standard Time", "Hawaiian Standard Time", "India Standard Time"] {
            apply(key, true);
            assert_eq!(to_calendar(from_calendar(noon)), noon, "{key}");
            let (from, to) = calendar_day(d);
            assert_eq!((to_calendar(from), to_calendar(to)), plain, "{key}");
            let zone = minutes(&now());
            assert!((calendar_now() - zone).abs() <= 1);
        }
        apply("system", true);
        assert_eq!(calendar_day(d), plain);
    }
}
