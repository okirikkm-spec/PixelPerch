//! The island and dock share one display zone. All other clocks follow Windows.
use std::cell::Cell;
use std::sync::OnceLock;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
use windows::Win32::System::Time::{DYNAMIC_TIME_ZONE_INFORMATION, EnumDynamicTimeZoneInformation, SystemTimeToTzSpecificLocalTimeEx};
use windows::core::{HSTRING, w};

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
}

pub fn apply(key: &str) {
    DISPLAY.set(find(key));
}

fn convert(zone: &Zone, utc: SYSTEMTIME) -> Option<SYSTEMTIME> {
    let mut result = SYSTEMTIME::default();
    unsafe { SystemTimeToTzSpecificLocalTimeEx(Some(&zone.rules), &utc, &mut result) }.ok()?;
    Some(result)
}

pub fn now() -> SYSTEMTIME {
    DISPLAY.get().and_then(|zone| convert(zone, unsafe { GetSystemTime() })).unwrap_or_else(|| unsafe { GetLocalTime() })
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
        apply("UTC");
        assert_eq!(DISPLAY.get().unwrap().key, "UTC");
        for key in ["system", "", "Unknown"] {
            apply(key);
            assert!(DISPLAY.get().is_none());
        }
    }
}
