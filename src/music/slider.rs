//! The volume slider inside the player itself (Spotify's own, not its row in
//! Windows' mixer), moved the way a screen reader moves it: UI Automation
//! finds it in the player's window by its name. No account, nothing sent
//! anywhere. Players without such a slider, or with no window, have none.
//!
//! Asking another program can take long, so it happens on a thread of its
//! own, which lives only while the Music tab is open.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationElement, IUIAutomationRangeValuePattern, TreeScope_Descendants, UIA_ControlTypePropertyId,
    UIA_RangeValuePatternId, UIA_SliderControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible};
use windows::core::{BOOL, Result};

use super::panel::player_row;
use crate::controls::audio::AppVolume;
use crate::events::{AppEvent, EventSender};
use crate::log;

/// A player that doesn't answer is given up on after this long (ms).
const ANSWER_MS: u32 = 1000;
/// Looks before saying there is no slider: Chromium apps (Spotify) build
/// what UI Automation reads only once somebody has asked.
const FIRST_LOOKS: u32 = 4;
/// Then it is looked for only this often, as a look goes through the whole window.
const LOOK_AGAIN: Duration = Duration::from_secs(5);

/// "Volume" in the languages players come in, as part of a slider's name.
const VOLUME_WORDS: [&str; 19] = [
    "volum", "громкост", "гучн", "lautstärke", "volym", "lydstyrke", "głośno", "hlasit", "hangerő", "äänenvoim", "ses düzey", "ses seviye",
    "âm lượng", "音量", "볼륨", "음량", "वॉल्यूम", "עוצמ", "مستوى الصوت",
];

/// Whether a slider is the volume, by its name or its id in the program.
/// Never a guess: the wrong one would be the place in the song.
fn is_volume(name: &str, id: &str) -> bool {
    let name = name.to_lowercase();
    VOLUME_WORDS.iter().any(|w| name.contains(w)) || id.to_lowercase().contains("volume")
}

/// A slider's value as 0..=1, and back. None for a range that is none.
fn to_level(value: f64, min: f64, max: f64) -> Option<f32> {
    (max > min).then(|| ((value - min) / (max - min)).clamp(0.0, 1.0) as f32)
}

fn to_value(level: f32, min: f64, max: f64) -> f64 {
    min + f64::from(level.clamp(0.0, 1.0)) * (max - min)
}

#[derive(Clone, Debug, PartialEq)]
enum Ask {
    Read(String),
    Set(String, f32),
}

/// What is left to do of everything asked meanwhile: the newest, but a read
/// never pushes out a change for the same player.
fn latest(first: Ask, rest: impl Iterator<Item = Ask>) -> Ask {
    rest.fold(first, |held, new| match (&held, &new) {
        (Ask::Set(a, _), Ask::Read(b)) if a == b => held,
        _ => new,
    })
}

/// Ends its thread when dropped.
pub struct PlayerSlider {
    ask: Sender<Ask>,
}

impl PlayerSlider {
    pub fn start(tx: EventSender) -> PlayerSlider {
        let (ask, asked) = channel();
        crate::net::spawn("player-volume", move || {
            if let Err(e) = Finder::new().map(|f| f.run(&asked, &tx)) {
                log::debug(&format!("player volume: {e}"));
            }
        });
        PlayerSlider { ask }
    }

    /// Asks for the level; `AppEvent::PlayerVolume` brings it.
    pub fn read(&self, app_id: &str) {
        let _ = self.ask.send(Ask::Read(app_id.to_string()));
    }

    pub fn set(&self, app_id: &str, level: f32) {
        let _ = self.ask.send(Ask::Set(app_id.to_string(), level));
    }
}

struct Slider {
    range: IUIAutomationRangeValuePattern,
    min: f64,
    max: f64,
}

impl Slider {
    fn of(e: &IUIAutomationElement) -> Option<Slider> {
        unsafe {
            let range: IUIAutomationRangeValuePattern = e.GetCurrentPatternAs(UIA_RangeValuePatternId).ok()?;
            let (min, max) = (range.CurrentMinimum().ok()?, range.CurrentMaximum().ok()?);
            (max > min && !range.CurrentIsReadOnly().ok()?.as_bool()).then_some(Slider { range, min, max })
        }
    }

    fn level(&self) -> Option<f32> {
        to_level(unsafe { self.range.CurrentValue() }.ok()?, self.min, self.max)
    }

    fn set(&self, level: f32) -> Result<()> {
        unsafe { self.range.SetValue(to_value(level, self.min, self.max)) }
    }
}

struct Finder {
    uia: IUIAutomation2,
    /// The player it was found in, and the slider.
    found: Option<(String, Slider)>,
    /// The player looked for in vain: how often, and when last.
    missed: Option<(String, u32, Instant)>,
}

impl Finder {
    fn new() -> Result<Finder> {
        let uia: IUIAutomation2 = unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)? };
        unsafe {
            uia.SetConnectionTimeout(ANSWER_MS)?;
            uia.SetTransactionTimeout(ANSWER_MS)?;
        }
        Ok(Finder { uia, found: None, missed: None })
    }

    fn run(mut self, asked: &Receiver<Ask>, tx: &EventSender) {
        while let Ok(first) = asked.recv() {
            match latest(first, asked.try_iter()) {
                Ask::Read(app_id) => {
                    let level = self.level(&app_id);
                    // Still looking: say nothing yet.
                    if level.is_some() || self.missed.as_ref().is_some_and(|(_, n, _)| *n >= FIRST_LOOKS) {
                        tx.send(AppEvent::PlayerVolume { app_id, level });
                    }
                }
                Ask::Set(app_id, level) => {
                    self.find(&app_id);
                    if let Some((_, slider)) = &self.found
                        && let Err(e) = slider.set(level)
                    {
                        log::debug(&format!("player volume: {e}"));
                        self.found = None;
                    }
                }
            }
        }
    }

    fn level(&mut self, app_id: &str) -> Option<f32> {
        self.find(app_id);
        if let Some(level) = self.found.as_ref().and_then(|(_, s)| s.level()) {
            return Some(level);
        }
        // The one known is gone (the player drew its window anew, or closed).
        self.found.take()?;
        self.find(app_id);
        self.found.as_ref().and_then(|(_, s)| s.level())
    }

    /// Makes `found` the player's slider, if it has one.
    fn find(&mut self, app_id: &str) {
        if self.found.as_ref().is_some_and(|(a, _)| a == app_id) {
            return;
        }
        self.found = None;
        let tries = match &self.missed {
            Some((a, n, at)) if a == app_id => {
                if *n >= FIRST_LOOKS && at.elapsed() < LOOK_AGAIN {
                    return;
                }
                *n
            }
            _ => 0,
        };
        let slider = player_windows(app_id).into_iter().find_map(|w| {
            let all = self.sliders(w).unwrap_or_default();
            all.iter().filter(|e| volume_names(e)).find_map(Slider::of)
        });
        self.missed = slider.is_none().then(|| (app_id.to_string(), tries.saturating_add(1), Instant::now()));
        self.found = slider.map(|s| (app_id.to_string(), s));
    }

    fn sliders(&self, window: HWND) -> Result<Vec<IUIAutomationElement>> {
        unsafe {
            let root = self.uia.ElementFromHandle(window)?;
            let want = self.uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_SliderControlTypeId.0))?;
            let all = root.FindAll(TreeScope_Descendants, &want)?;
            Ok((0..all.Length()?).filter_map(|i| all.GetElement(i).ok()).collect())
        }
    }
}

fn volume_names(e: &IUIAutomationElement) -> bool {
    let text = |r: Result<windows::core::BSTR>| r.map(|s| String::from_utf16_lossy(&s)).unwrap_or_default();
    unsafe { is_volume(&text(e.CurrentName()), &text(e.CurrentAutomationId())) }
}

/// The titled windows of the program behind a media session, those on screen
/// first (a player in the tray only hides its window).
fn player_windows(app_id: &str) -> Vec<HWND> {
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        if unsafe { GetWindowTextLengthW(hwnd) } > 0 {
            unsafe { &mut *(lp.0 as *mut Vec<HWND>) }.push(hwnd);
        }
        BOOL(1)
    }
    let mut windows: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&raw mut windows as isize));
    }
    let mut paths: HashMap<u32, Option<String>> = HashMap::new();
    let mut owned: Vec<(HWND, String)> = Vec::new();
    for w in windows {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(w, Some(&mut pid)) };
        if let Some(path) = paths.entry(pid).or_insert_with(|| crate::taskmgr::sys::exe_path(pid)) {
            owned.push((w, path.clone()));
        }
    }
    let programs: Vec<AppVolume> = owned.iter().map(|(_, k)| AppVolume { key: k.clone(), name: String::new(), level: 0.0, muted: false }).collect();
    let Some(key) = player_row(&programs, app_id).map(|r| r.key.clone()) else { return Vec::new() };
    let mut out: Vec<HWND> = owned.into_iter().filter(|(_, k)| k.eq_ignore_ascii_case(&key)).map(|(w, _)| w).collect();
    out.sort_by_key(|w| !unsafe { IsWindowVisible(*w) }.as_bool());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_slider_named_volume_is_taken() {
        for name in ["Change volume", "Volume", "Изменить громкость", "Lautstärke ändern", "Cambiar volumen", "音量を変更"] {
            assert!(is_volume(name, ""), "{name}");
        }
        assert!(is_volume("", "VolumeSlider"));
        for name in ["", "Change progress", "Seek slider", "Перемотать", "Zoom"] {
            assert!(!is_volume(name, "progress"), "{name}");
        }
    }

    #[test]
    fn levels_fit_the_players_own_range() {
        assert_eq!(to_level(0.5, 0.0, 1.0), Some(0.5));
        assert_eq!(to_level(25.0, 0.0, 100.0), Some(0.25));
        assert_eq!(to_level(3.0, 0.0, 0.0), None, "no range");
        assert_eq!(to_value(0.25, 0.0, 100.0), 25.0);
        assert_eq!(to_value(2.0, -10.0, 10.0), 10.0);
    }

    #[test]
    fn dragging_keeps_only_the_newest_level_and_reads_never_replace_it() {
        let set = |f| Ask::Set("Spotify.exe".into(), f);
        let read = |a: &str| Ask::Read(a.into());
        assert_eq!(latest(set(0.1), [set(0.2), set(0.3), read("Spotify.exe")].into_iter()), set(0.3));
        assert_eq!(latest(read("Spotify.exe"), [set(0.4)].into_iter()), set(0.4));
        assert_eq!(latest(set(0.1), [read("Chrome")].into_iter()), read("Chrome"), "another player now");
    }

    /// Live look at Spotify on this PC (run with --ignored): changes nothing,
    /// and prints its sliders only.
    #[test]
    #[ignore = "looks at the running Spotify"]
    fn live_spotify_slider() {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut f = Finder::new().expect("UI Automation");
        let windows = player_windows("Spotify.exe");
        println!("windows: {}", windows.len());
        for look in 1..=FIRST_LOOKS {
            println!("look {look}: volume {:?}", f.level("Spotify.exe"));
            for e in windows.iter().flat_map(|w| f.sliders(*w).unwrap_or_default()) {
                let name = unsafe { e.CurrentName() }.map(|n| String::from_utf16_lossy(&n)).unwrap_or_default();
                let range = Slider::of(&e).map(|s| (s.min, s.max, unsafe { s.range.CurrentSmallChange() }.ok(), s.level()));
                println!("  slider {name:?}: min, max, step, level {range:?}");
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}
