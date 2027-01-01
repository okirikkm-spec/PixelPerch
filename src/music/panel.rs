//! The music panel: art, title, artist, seek bar and transport buttons, plus
//! the closed island's live activity (art + equaliser) while playing.

use crate::i18n::tr;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::SystemInformation::GetTickCount64;

use super::lyrics::{LyricLine, TrackQuery, current_line, fetch};
use super::session::MusicService;
use super::slider::PlayerSlider;
use super::timeline::{estimate_position, steady_position};
use super::{MediaSnapshot, MusicAction, empty};
use crate::config::{MusicVolume, Rgba};
use crate::controls::audio::{AppVolume, Audio};
use crate::events::{AppEvent, EventSender};
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Live, Panel, PanelId};
use crate::render::image::decode_art;
use crate::ui::brand::Brands;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const ART: f32 = 88.0;
const ART_RADIUS: f32 = 16.0;
/// Decoded art size (px); big enough for the panel at 200 % scaling.
const ART_DECODE_PX: u32 = 192;
const GLYPH_PLAY: char = '\u{E768}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_PREV: char = '\u{E892}';
const GLYPH_NEXT: char = '\u{E893}';
const GLYPH_MUSIC: char = '\u{E8D6}';

/// Redraw interval while the wave moves or a button press fades (~30 fps).
const FRAME_MS: u32 = 33;
/// How long a pressed button's glow takes to fade.
const PRESS_MS: u64 = 260;
/// Time for the seek wave to travel one wavelength.
const WAVE_PERIOD_MS: u64 = 1400;
const WAVE_LEN: f32 = 17.0;
const WAVE_AMP: f32 = 3.2;
const BUTTON_R: f32 = 22.0;

const SEEK_GAP: f32 = 24.0;
/// The buttons' column, and their centres from its right edge.
const CONTROLS_W: f32 = 156.0;
const PREV_FROM_RIGHT: f32 = 128.0;
const PLAY_FROM_RIGHT: f32 = 74.0;
const NEXT_FROM_RIGHT: f32 = 22.0;
/// The filled play/pause circle.
const PLAY_R: f32 = 23.0;
/// Clear space between the titles and the first button.
const TEXT_GAP: f32 = 16.0;
const CHIP_H: f32 = 18.0;
const CHIP_PAD: f32 = 7.0;
/// The badge's bars while paused.
const EQ_REST: f32 = 0.55;
/// The art's glow while playing.
const GLOW_ALPHA: u8 = 0x48;
/// How much the art darkens while paused.
const PAUSED_SHADE: u8 = 0x5C;
const LYRIC_H: f32 = 44.0;
/// The play buttons' centre, from the top of the controls column; the
/// volume row sits under them.
const CONTROLS_CY: f32 = 34.0;
const NO_LYRICS: &str = k!("No lyrics for this track");

const NO_SLIDER: &str = k!("No volume slider found");

/// How often an open Music tab re-reads the volume (ms).
const VOLUME_REFRESH_MS: u64 = 1000;
/// Levels read this soon after a change here may be from before it (ms).
const VOLUME_SETTLE_MS: u64 = 700;
/// What an unmuted player goes to when its level before is not known.
const UNMUTED: f32 = 0.5;

/// Whose volume the row shows (`music.volume`).
static VOLUME_MODE: Mutex<MusicVolume> = Mutex::new(MusicVolume::Mixer);

/// An open tab follows at its next read.
pub fn set_volume_mode(mode: MusicVolume) {
    if let Ok(mut m) = VOLUME_MODE.lock() {
        *m = mode;
    }
}

fn volume_mode() -> MusicVolume {
    VOLUME_MODE.lock().map(|m| *m).unwrap_or_default()
}

/// Where the mute button sends a slider that has no mute of its own: to 0,
/// and back to where it was.
fn muted_level(level: f32, before: &mut Option<f32>) -> f32 {
    if level > 0.0 {
        *before = Some(level);
        0.0
    } else {
        before.take().unwrap_or(UNMUTED)
    }
}

/// The note shown in place of lyrics once a lookup found none.
fn lyric_note(on: bool, lines: Option<&Vec<LyricLine>>) -> Option<&'static str> {
    (on && lines.is_some_and(|l| l.is_empty())).then_some(NO_LYRICS)
}
const ON_ACCENT: Rgba = Rgba(0x10, 0x10, 0x12, 0xFF);

fn v(x: f32, y: f32) -> windows::Foundation::Numerics::Vector2 {
    windows::Foundation::Numerics::Vector2 { x, y }
}

/// A filled polygon with softly rounded corners.
fn soft(p: &mut Painter, pts: &[windows::Foundation::Numerics::Vector2], c: Rgba) {
    p.fill_polygon(pts, c);
    let mut ring = pts.to_vec();
    ring.push(pts[0]);
    p.stroke(&ring, 2.5, c);
}

fn play_glyph(p: &mut Painter, cx: f32, cy: f32, s: f32, c: Rgba) {
    soft(p, &[v(cx - s * 0.36, cy - s * 0.5), v(cx + s * 0.5, cy), v(cx - s * 0.36, cy + s * 0.5)], c);
}

fn pause_glyph(p: &mut Painter, cx: f32, cy: f32, s: f32, c: Rgba) {
    let w = s * 0.3;
    for x in [cx - s * 0.12 - w, cx + s * 0.12] {
        p.round_rect(RectF { x, y: cy - s * 0.5, w, h: s }, 2.5, c);
    }
}

/// Two triangles pointing right (`dir` = 1) or left (`dir` = -1).
fn skip_glyph(p: &mut Painter, cx: f32, cy: f32, s: f32, dir: f32, c: Rgba) {
    let w = s * 0.5;
    let h = s * 0.62;
    for i in [0.0, 1.0] {
        let x0 = cx + dir * (i * w - w);
        soft(p, &[v(x0, cy - h / 2.0), v(x0 + dir * w, cy), v(x0, cy + h / 2.0)], c);
    }
}

/// How often the open panel must redraw: every frame while the wave moves
/// or a press glow fades, otherwise never.
fn frame_interval(moving: bool, press_age_ms: Option<u64>) -> Option<u32> {
    let fading = press_age_ms.is_some_and(|a| a <= PRESS_MS);
    (moving || fading).then_some(FRAME_MS)
}

/// The pressed button's glow strength, 1 at the press down to nothing.
fn press_glow(age_ms: u64) -> Option<f32> {
    (age_ms < PRESS_MS).then(|| 1.0 - age_ms as f32 / PRESS_MS as f32)
}

/// Where the travelling wave is at `now_ms`, in radians.
fn wave_phase(now_ms: u64) -> f32 {
    (now_ms % WAVE_PERIOD_MS) as f32 / WAVE_PERIOD_MS as f32 * std::f32::consts::TAU
}

/// Optimistic local change after a button press, so the panel reacts
/// before the app reports back; the next snapshot replaces it.
fn local_update(s: &mut MediaSnapshot, a: MusicAction, now: u64) {
    match a {
        MusicAction::PlayPause => {
            s.position_ms = estimate_position(s, now);
            s.updated_at_ms = now;
            s.playing = !s.playing;
        }
        MusicAction::Seek(f) => {
            s.position_ms = (f.clamp(0.0, 1.0) as f64 * s.duration_ms as f64) as u64;
            s.updated_at_ms = now;
        }
        MusicAction::Next | MusicAction::Prev => {
            s.position_ms = 0;
            s.updated_at_ms = now;
        }
    }
}

/// Where the art, the titles and the buttons go in a row at `top`: the
/// titles end `TEXT_GAP` before the first button, however long they are.
fn row_boxes(area: RectF, top: f32) -> (RectF, RectF, RectF) {
    let art = RectF { x: area.x, y: top, w: ART, h: ART };
    let ctl = RectF { x: area.x + area.w - CONTROLS_W, y: top, w: CONTROLS_W, h: ART };
    let tx = art.x + ART + 18.0;
    let first_button = ctl.x + ctl.w - PREV_FROM_RIGHT - BUTTON_R;
    (art, RectF { x: tx, y: top, w: first_button - TEXT_GAP - tx, h: ART }, ctl)
}

/// The three bars on the art's badge (heights, 0.25 to 1): moving with the
/// wave's `phase` while playing, low and still while paused.
fn eq_bars(phase: Option<f32>) -> [f32; 3] {
    let Some(ph) = phase else { return [EQ_REST; 3] };
    // Whole multiples of the phase: each bar is back where it was every round.
    [(1.0, 0.0), (2.0, 1.9), (3.0, 4.1)].map(|(k, off): (f32, f32)| 0.25 + 0.75 * (0.5 + 0.5 * (ph * k + off).sin()))
}

/// Dark on a light colour, white on a dark one: what reads on `c`.
fn ink_on(c: Rgba) -> Rgba {
    let lum = 0.299 * f32::from(c.0) + 0.587 * f32::from(c.1) + 0.114 * f32::from(c.2);
    if lum >= 140.0 { ON_ACCENT } else { Rgba(0xFF, 0xFF, 0xFF, 0xFF) }
}

/// A small rounded label; returns how wide it is.
fn chip(p: &mut Painter, x: f32, y: f32, label: &str, fg: Rgba, bg: Rgba) -> f32 {
    let st = TextStyle { size: 10.5, weight: 600, color: fg, align: Align::Center, ..TextStyle::default() };
    let w = p.text_width(label, &st).ceil() + 2.0 * CHIP_PAD;
    let r = RectF { x, y, w, h: CHIP_H };
    p.round_rect(r, CHIP_H / 2.0, bg);
    p.text(label, r, &st);
    w
}

/// Title, artist (in the accent colour), then the app it plays in and,
/// while paused, a "Paused" label.
fn draw_titles(p: &mut Painter, r: RectF, s: &MediaSnapshot, accent: Rgba, playing: bool) {
    let theme = p.theme.clone();
    let mid = r.y + r.h / 2.0;
    let title = TextStyle { size: 18.0, weight: 700, color: theme.text, ..TextStyle::default() };
    let name = if s.title.is_empty() { tr("Unknown title") } else { s.title.as_str() };
    p.text(name, RectF { y: mid - 32.0, h: 26.0, ..r }, &title);
    let artist = TextStyle { size: 13.5, weight: 600, color: accent, ..TextStyle::default() };
    let app = app_name(&s.app_id);
    // Browsers often send no artist: where it plays goes in its place, once.
    let (second, app_chip) = if s.artist.is_empty() { (app.as_str(), None) } else { (s.artist.as_str(), Some(app.as_str())) };
    p.text(second, RectF { y: mid - 5.0, h: 20.0, ..r }, &artist);
    let Rgba(red, green, blue, _) = theme.text;
    let faint = Rgba(red, green, blue, 0x16);
    let mut x = r.x;
    if let Some(app) = app_chip.filter(|a| !a.is_empty()) {
        x += chip(p, x, mid + 19.0, app, theme.subtext, faint) + 6.0;
    }
    if !playing {
        let Rgba(ar, ag, ab, _) = accent;
        chip(p, x, mid + 19.0, tr("Paused"), accent, Rgba(ar, ag, ab, 0x26));
    }
}

/// Previous, play/pause (a filled circle in the accent) and next, at the
/// right of `r`.
fn draw_controls(
    p: &mut Painter,
    r: RectF,
    playing: bool,
    accent: Rgba,
    glow: Option<(MusicAction, f32)>,
    hits: &mut Vec<HitRegion>,
) {
    let theme = p.theme.clone();
    let c = theme.text;
    let cy = r.y + CONTROLS_CY;
    let right = r.x + r.w;
    let (prev, play, next) = (right - PREV_FROM_RIGHT, right - PLAY_FROM_RIGHT, right - NEXT_FROM_RIGHT);
    if let Some((a, k)) = glow {
        let x = match a {
            MusicAction::Prev => Some(prev),
            MusicAction::PlayPause => Some(play),
            MusicAction::Next => Some(next),
            MusicAction::Seek(_) => None,
        };
        if let Some(x) = x {
            let alpha = (k * 64.0) as u8;
            let grow = BUTTON_R * (0.9 + 0.35 * (1.0 - k));
            p.circle(x, cy, grow, Rgba(theme.text.0, theme.text.1, theme.text.2, alpha));
        }
    }
    skip_glyph(p, prev, cy, 18.0, -1.0, c);
    p.circle(play, cy, PLAY_R, accent);
    let ink = ink_on(accent);
    if playing {
        pause_glyph(p, play, cy, 18.0, ink);
    } else {
        play_glyph(p, play + 2.0, cy, 18.0, ink);
    }
    skip_glyph(p, next, cy, 18.0, 1.0, c);
    for (x, a) in [(prev, MusicAction::Prev), (play, MusicAction::PlayPause), (next, MusicAction::Next)] {
        let rect = RectF { x: x - BUTTON_R, y: cy - BUTTON_R, w: 2.0 * BUTTON_R, h: 2.0 * BUTTON_R };
        if a != MusicAction::PlayPause {
            p.light_as(rect, BUTTON_R);
        }
        hits.push(HitRegion { rect, action: Action::Music(a), drag: false });
    }
}

/// The seek line: a wave for the played part (flat while paused), a pill
/// thumb, and a plain track for the rest. `r.y` is the line's centre.
fn draw_seek(p: &mut Painter, r: RectF, frac: f32, phase: Option<f32>, accent: Rgba) {
    let theme = p.theme.clone();
    let (x0, x1, y) = (r.x + 1.5, r.x + r.w - 1.5, r.y);
    let thumb = x0 + (x1 - x0) * frac.clamp(0.0, 1.0);
    if thumb - 6.0 > x0 {
        let (amp, ph) = phase.map_or((0.0, 0.0), |ph| (WAVE_AMP, ph));
        let pts = crate::ui::curves::wave_points(x0, thumb - 6.0, y, amp, WAVE_LEN, ph, 10.0);
        // Paused, the played part rests a little dimmer.
        let c = if phase.is_some() { accent } else { Rgba(accent.0, accent.1, accent.2, 0xA0) };
        p.stroke(&pts, 3.0, c);
    }
    if thumb + 6.0 < x1 {
        p.stroke(&[v(thumb + 6.0, y), v(x1, y)], 3.0, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x2E));
    }
    p.round_rect(RectF { x: thumb - 2.0, y: y - 8.0, w: 4.0, h: 16.0 }, 2.0, theme.text);
}

/// Lyrics kept for this many recent tracks.
const LYRICS_CACHE: usize = 20;

type TrackKey = (String, String);

/// What is left, counted in whole seconds: it changes together with the time
/// that has passed, not a moment later.
fn left_ms(duration: u64, shown: u64) -> u64 {
    (duration / 1000).saturating_sub(shown / 1000) * 1000
}

pub fn fmt_time(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// A short name for the app behind a media session (its AppUserModelID).
pub fn app_name(app_id: &str) -> String {
    let lower = app_id.to_ascii_lowercase();
    let known = [
        ("spotify", "Spotify"),
        ("chrome", "Chrome"),
        ("msedge", "Edge"),
        ("opera", "Opera"),
        ("brave", "Brave"),
        ("vivaldi", "Vivaldi"),
        ("308046b0af4a39cb", "Firefox"),
        ("firefox", "Firefox"),
        ("zunemusic", "Media Player"),
        ("applemusic", "Apple Music"),
        ("youtube", "YouTube"),
    ];
    if let Some((_, name)) = known.iter().find(|(k, _)| lower.contains(k)) {
        return (*name).to_string();
    }
    let last = app_id.rsplit(['!', '\\', '/']).next().unwrap_or(app_id);
    let stem = last.strip_suffix(".exe").or_else(|| last.strip_suffix(".EXE")).unwrap_or(last);
    let mut c = stem.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c.flat_map(|ch| ch.to_lowercase())).collect(),
        None => String::new(),
    }
}

/// Lowercase letters and digits of any script; everything else dropped, so
/// "Яндекс.Музыка", "Яндекс Музыка" and "Yandex-Music" fold alike.
fn folded(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).filter(|c| c.is_alphanumeric()).collect()
}

/// The audio row of the player behind a media session. The session's
/// AppUserModelID names it ("Spotify.exe", "Chrome", "Яндекс.Музыка",
/// "SpotifyAB.SpotifyMusic_...!Spotify"), while a row's key is its exe path
/// and its name the file description. None when nothing matches.
pub fn player_row<'a>(apps: &'a [AppVolume], app_id: &str) -> Option<&'a AppVolume> {
    let lower = app_id.trim().to_lowercase();
    if lower.is_empty() {
        return None;
    }
    // Firefox publishes a hash of its install path instead of its name.
    let lower = if lower == "308046b0af4a39cb" { "firefox".to_string() } else { lower };
    // Names to try, most specific first: the whole id (and the same without
    // ".exe"), the part after "!" of a UWP AUMID, then its words.
    let mut names: Vec<String> = Vec::new();
    let add = |s: &str, names: &mut Vec<String>| {
        let f = folded(s);
        if f.len() >= 3 && !names.contains(&f) {
            names.push(f.clone());
        }
        if let Some(stem) = f.strip_suffix("exe")
            && stem.len() >= 3
            && !names.iter().any(|n| n == stem)
        {
            names.push(stem.to_string());
        }
    };
    add(&lower, &mut names);
    if let Some((_, tail)) = lower.rsplit_once('!') {
        add(tail, &mut names);
    }
    for part in lower.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()) {
        add(part, &mut names);
    }
    apps.iter().find(|a| {
        let file = a.key.rsplit(['\\', '/']).next().unwrap_or(&a.key);
        let stem = file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file);
        // The exe name, the shown program name and the folder it lives in
        // ("...\YandexMusic\Яндекс Музыка.exe").
        let folder = a.key.rsplit(['\\', '/']).nth(1).unwrap_or("");
        let targets: Vec<String> = [folded(stem), folded(&a.name), folded(folder)].into_iter().filter(|t| !t.is_empty()).collect();
        names.iter().any(|n| {
            targets.iter().any(|t| {
                n == t
                    || (n.len() >= 4 && t.len() >= 4 && (n.starts_with(t.as_str()) || t.starts_with(n.as_str())))
                    || (n.len() >= 5 && t.contains(n.as_str()))
            })
        })
    })
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

pub struct MusicPanel {
    svc: MusicService,
    snap: Option<MediaSnapshot>,
    art_src: Option<Arc<Vec<u8>>>,
    art: Option<ID2D1Bitmap1>,
    art_accent: Option<Rgba>,
    /// Seek fraction while the user drags the bar.
    drag: Option<f32>,
    lyrics_on: bool,
    /// Recent tracks' lyrics (empty = looked up, none found).
    lyrics: VecDeque<(TrackKey, Vec<LyricLine>)>,
    lyrics_pending: Option<TrackKey>,
    /// The last button pressed and when, for its fading glow.
    pressed: Option<(MusicAction, u64)>,
    /// The position last shown, for the track it belongs to.
    shown_pos: Option<(TrackKey, u64)>,
    /// The volume row's level and mute: of what `volume_mode` says. None
    /// until that is found. In the mixer, `volume_key` is the player's exe path.
    audio: Option<Audio>,
    volume: Option<(f32, bool)>,
    volume_key: Option<String>,
    /// The player and the setting the volume row was read for.
    volume_app: String,
    volume_mode: MusicVolume,
    /// The player's own slider, while the tab is open and the setting asks for it.
    slider: Option<PlayerSlider>,
    /// The player has no slider we can reach.
    no_slider: bool,
    /// The level of the player's own slider before it was muted here.
    before_mute: Option<f32>,
    /// When the volume was last changed here (ms).
    volume_set_ms: Option<u64>,
    tx: EventSender,
    open: bool,
    /// When the player's volume was last read (ms).
    volume_checked_ms: u64,
    /// For while nothing plays.
    last: Option<empty::Last>,
    places: Vec<empty::Place>,
    brands: Brands,
}

impl MusicPanel {
    pub fn new(tx: EventSender) -> Self {
        MusicPanel {
            svc: MusicService::start(tx.clone()),
            snap: None,
            art_src: None,
            art: None,
            art_accent: None,
            drag: None,
            lyrics_on: false,
            lyrics: VecDeque::new(),
            lyrics_pending: None,
            pressed: None,
            shown_pos: None,
            audio: None,
            volume: None,
            volume_key: None,
            volume_app: String::new(),
            volume_mode: volume_mode(),
            slider: None,
            no_slider: false,
            before_mute: None,
            volume_set_ms: None,
            tx,
            open: false,
            volume_checked_ms: 0,
            last: None,
            places: Vec::new(),
            brands: Brands::default(),
        }
    }

    /// Re-reads the level the volume row shows: the PC's, the player's in
    /// Windows' mixer, or its own slider's (which answers later, with
    /// `AppEvent::PlayerVolume`).
    fn refresh_volume(&mut self) {
        self.volume_checked_ms = now_ms();
        let mode = volume_mode();
        let app_id = self.snap.as_ref().map(|s| s.app_id.clone()).unwrap_or_default();
        if mode != self.volume_mode || app_id != self.volume_app {
            self.volume_mode = mode;
            self.volume_app = app_id.clone();
            self.volume = None;
            self.volume_key = None;
            self.no_slider = false;
            self.before_mute = None;
            self.volume_set_ms = None;
        }
        if mode != MusicVolume::Player {
            self.slider = None;
        }
        if self.snap.is_none() {
            self.volume = None;
            return;
        }
        match mode {
            MusicVolume::System => {
                self.audio = Audio::new().ok();
                self.volume = self.audio.as_ref().and_then(Audio::volume);
            }
            MusicVolume::Mixer => self.refresh_mixer(&app_id),
            // Only while the tab is open: it costs the player a little too.
            MusicVolume::Player if self.open => {
                let tx = &self.tx;
                self.slider.get_or_insert_with(|| PlayerSlider::start(tx.clone())).read(&app_id);
            }
            MusicVolume::Player => {}
        }
    }

    /// The player's own audio session. Once bound to a program, later reads
    /// use only its sessions, which is cheap enough to do while the tab is open.
    fn refresh_mixer(&mut self, app_id: &str) {
        self.audio = Audio::new().ok();
        let Some(audio) = self.audio.as_ref() else {
            self.volume = None;
            self.volume_key = None;
            return;
        };
        if let Some(now) = self.volume_key.as_ref().and_then(|key| audio.app_level(key)) {
            self.volume = Some(now);
            return;
        }
        // The player's session is not known yet: find its row by the media
        // session's name.
        self.volume = None;
        self.volume_key = None;
        if let Some(r) = player_row(&audio.apps(), app_id) {
            self.volume = Some((r.level, r.muted));
            self.volume_key = Some(r.key.clone());
        }
    }

    /// Moves whatever the volume row stands for.
    fn set_level(&mut self, f: f32) {
        self.volume_checked_ms = now_ms();
        let Some(shown) = self.volume else { return };
        let done = match self.volume_mode {
            MusicVolume::System => self.audio.as_ref().map(|a| a.set_volume(f)),
            MusicVolume::Mixer => self.audio.as_ref().zip(self.volume_key.as_ref()).map(|(a, key)| a.set_app_volume(key, f)),
            MusicVolume::Player => self.slider.as_ref().map(|s| {
                s.set(&self.volume_app, f);
                Ok(())
            }),
        };
        let Some(done) = done else { return };
        if let Err(e) = done {
            log::debug(&format!("music volume: {e}"));
        }
        self.volume_set_ms = Some(now_ms());
        // At 0 the PC is muted with it; a player's slider has no mute of its own.
        let muted = match self.volume_mode {
            MusicVolume::System | MusicVolume::Player => f <= 0.0,
            MusicVolume::Mixer => shown.1 && f <= 0.0,
        };
        self.volume = Some((f, muted));
    }

    fn toggle_mute(&mut self) {
        let Some((level, muted)) = self.volume else { return };
        let on = !muted;
        let done = match self.volume_mode {
            MusicVolume::System => self.audio.as_ref().map(|a| a.set_speaker_mute(on)),
            MusicVolume::Mixer => self.audio.as_ref().zip(self.volume_key.as_ref()).map(|(a, key)| a.set_app_mute(key, on)),
            MusicVolume::Player => {
                let to = muted_level(level, &mut self.before_mute);
                return self.set_level(to);
            }
        };
        match done {
            Some(Ok(())) => self.volume = Some((level, on)),
            Some(Err(e)) => log::debug(&format!("music mute: {e}")),
            None => {}
        }
    }

    /// The volume row under the play buttons: a mute button and a bar.
    fn draw_volume(&self, p: &mut Painter, r: RectF, accent: Rgba, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let Some((level, muted)) = self.volume else {
            if self.no_slider {
                let st = TextStyle { size: 11.0, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
                p.text(tr(NO_SLIDER), RectF { y: r.y + r.h - 20.0, h: 20.0, ..r }, &st);
            }
            return;
        };
        let y = r.y + r.h - 10.0;
        let icon = RectF { x: r.x + 4.0, y: y - 10.0, w: 20.0, h: 20.0 };
        p.icon(crate::controls::panel::volume_glyph(level, muted), icon, 12.0, theme.subtext);
        hits.push(HitRegion { rect: icon, action: Action::ToggleMute, drag: false });
        let x = icon.x + icon.w + 8.0;
        let bar = RectF { x, y: y - 6.0, w: r.x + r.w - 10.0 - x, h: 12.0 };
        p.slider(bar, level, if muted { theme.subtext } else { accent });
        // A taller grab area than the bar; x and width must match the bar.
        hits.push(HitRegion { rect: RectF { y: bar.y - 5.0, h: bar.h + 10.0, ..bar }, action: Action::VolumeBar, drag: true });
    }

    /// The level was changed here a moment ago: what is read now may be from
    /// before that.
    fn just_set(&self) -> bool {
        self.volume_set_ms.is_some_and(|at| now_ms().saturating_sub(at) < VOLUME_SETTLE_MS)
    }

    fn lines_for(&self, key: &TrackKey) -> Option<&Vec<LyricLine>> {
        self.lyrics.iter().find(|(k, _)| k == key).map(|(_, l)| l)
    }

    /// Asks LRCLIB once per track, only when lyrics are turned on.
    fn maybe_fetch_lyrics(&mut self, ctx: &Ctx) {
        self.lyrics_on = ctx.cfg.music.lyrics;
        let Some(s) = &self.snap else { return };
        if !self.lyrics_on || s.title.is_empty() {
            return;
        }
        let key = (s.title.clone(), s.artist.clone());
        if self.lines_for(&key).is_some() || self.lyrics_pending.as_ref() == Some(&key) {
            return;
        }
        self.lyrics_pending = Some(key.clone());
        fetch(ctx.tx.clone(), TrackQuery { key, album: s.album.clone(), duration_ms: s.duration_ms });
    }

    /// The current and next lyric lines, when lyrics are on and known.
    fn lyric_pair(&self, s: &MediaSnapshot, pos_ms: u64) -> Option<(String, String)> {
        if !self.lyrics_on {
            return None;
        }
        let lines = self.lines_for(&(s.title.clone(), s.artist.clone()))?;
        let i = current_line(lines, pos_ms)?;
        let next = lines.get(i + 1).map(|l| l.text.clone()).unwrap_or_default();
        Some((lines[i].text.clone(), next))
    }

    fn accent(&self, theme_accent: Rgba) -> Rgba {
        self.art_accent.unwrap_or(theme_accent)
    }

    fn update_art(&mut self, ctx: &Ctx) {
        let src = self.snap.as_ref().and_then(|s| s.art.clone());
        let same = match (&src, &self.art_src) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.art = None;
        self.art_accent = None;
        if let Some(bytes) = &src {
            match decode_art(ctx.dev, bytes, ART_DECODE_PX) {
                Ok(a) => {
                    self.art = Some(a.bitmap);
                    self.art_accent = a.accent;
                }
                Err(e) => log::debug(&format!("album art decode failed: {e}")),
            }
        }
        self.art_src = src;
    }

    /// Optimistic local update so buttons feel instant; the next snapshot
    /// from the session replaces it.
    fn apply_local(&mut self, a: MusicAction) {
        let now = now_ms();
        if !matches!(a, MusicAction::Seek(_)) {
            self.pressed = Some((a, now));
        }
        if let Some(s) = &mut self.snap {
            local_update(s, a, now);
        }
        // A seek or track change is a real jump: don't hold the old time.
        self.shown_pos = None;
    }

    /// Album art (or a placeholder): glowing in the accent while playing,
    /// darker while paused, with a badge of bars on its corner that move
    /// with the music (`phase`).
    fn draw_art(&self, p: &mut Painter, art: RectF, accent: Rgba, phase: Option<f32>) {
        let theme = p.theme.clone();
        if phase.is_some() {
            p.glow(art.x + art.w / 2.0, art.y + art.h / 2.0, art.w * 0.9, Rgba(accent.0, accent.1, accent.2, GLOW_ALPHA));
        }
        match &self.art {
            Some(bmp) => p.image(bmp, art, ART_RADIUS),
            _ => {
                p.round_rect(art, ART_RADIUS, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x14));
                p.icon(GLYPH_MUSIC, art, 28.0, theme.subtext);
            }
        }
        if phase.is_none() {
            p.round_rect(art, ART_RADIUS, Rgba(0, 0, 0, PAUSED_SHADE));
        }
        let ring = RectF { x: art.x + art.w - 22.0, y: art.y + art.h - 22.0, w: 30.0, h: 30.0 };
        p.round_rect(ring, 10.0, Rgba(theme.tint.0, theme.tint.1, theme.tint.2, 0xFF));
        let badge = ring.inset(3.0);
        p.round_rect(badge, 8.0, accent);
        let ink = ink_on(accent);
        let (bar_w, gap, tall) = (2.6, 2.4, badge.h * 0.56);
        let x0 = badge.x + (badge.w - 3.0 * bar_w - 2.0 * gap) / 2.0;
        let bottom = badge.y + (badge.h + tall) / 2.0;
        for (i, h) in eq_bars(phase).into_iter().enumerate() {
            let x = x0 + i as f32 * (bar_w + gap);
            p.round_rect(RectF { x, y: bottom - tall * h, w: bar_w, h: tall * h }, bar_w / 2.0, ink);
        }
    }
}

impl Panel for MusicPanel {
    fn id(&self) -> PanelId {
        PanelId::Music
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        if self.snap.is_none() {
            self.places = empty::places(ctx.dev, &ctx.cfg.music.player, ctx.cfg.taskbar.pinned.as_deref().unwrap_or_default(), ctx.cfg.music.icons_only);
        }
        self.open = true;
        // Read the volume now, including changes made in the player
        // while the island was closed.
        self.refresh_volume();
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.drag = None;
        self.open = false;
        // Its thread ends with it.
        self.slider = None;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let Some(s) = self.snap.clone() else { return empty::draw(p, area, self.last.as_ref(), &self.places, &mut self.brands, hits) };
        let accent = self.accent(theme.accent);
        let now = now_ms();
        if now.saturating_sub(self.volume_checked_ms) >= VOLUME_REFRESH_MS {
            self.refresh_volume();
        }
        let key = (s.title.clone(), s.artist.clone());
        let last = self.shown_pos.as_ref().filter(|(k, _)| *k == key).map(|(_, p)| *p);
        let pos = steady_position(last, estimate_position(&s, now), s.playing);
        let lyric = self.lyric_pair(&s, pos);
        let note = lyric_note(self.lyrics_on, self.lines_for(&key));
        self.shown_pos = Some((key, pos));
        let block = ART + SEEK_GAP + 26.0 + if lyric.is_some() || note.is_some() { LYRIC_H } else { 0.0 };
        let top = (area.y + (area.h - block) / 2.0).max(area.y).round();
        let (art, text, ctl) = row_boxes(area, top);
        let phase = s.playing.then(|| wave_phase(now));
        self.draw_art(p, art, accent, phase);
        draw_titles(p, text, &s, accent, s.playing);
        let glow = self.pressed.and_then(|(a, at)| press_glow(now.saturating_sub(at)).map(|k| (a, k)));
        draw_controls(p, ctl, s.playing, accent, glow, hits);
        self.draw_volume(p, ctl, accent, hits);

        let duration = s.duration_ms;
        let frac = match (self.drag, duration) {
            (Some(f), _) => f,
            (None, 0) => 0.0,
            (None, d) => pos as f32 / d as f32,
        };
        let seek_y = art.y + ART + SEEK_GAP;
        draw_seek(p, RectF { x: area.x, y: seek_y, w: area.w, h: 0.0 }, frac, phase, accent);
        if duration > 0 {
            hits.push(HitRegion {
                rect: RectF { x: area.x, y: seek_y - 12.0, w: area.w, h: 24.0 },
                action: Action::Music(MusicAction::Seek(0.0)),
                drag: true,
            });
        }
        let shown_ms = (frac.clamp(0.0, 1.0) as f64 * duration as f64) as u64;
        let times = RectF { x: area.x, y: seek_y + 9.0, w: area.w, h: 18.0 };
        let mono = TextStyle { size: 12.5, weight: 600, color: theme.subtext, mono: true, ..TextStyle::default() };
        p.text(&fmt_time(shown_ms), times, &mono);
        let rem = format!("-{}", fmt_time(left_ms(duration, shown_ms)));
        p.text(&rem, times, &TextStyle { align: Align::Right, ..mono });

        if let Some((cur, next)) = lyric {
            let y = times.y + 24.0;
            let st = TextStyle { size: 14.0, weight: 700, color: theme.text, align: Align::Center, ..TextStyle::default() };
            p.text(&cur, RectF { x: area.x, y, w: area.w, h: 20.0 }, &st);
            let nx = TextStyle { size: 12.0, weight: 400, color: theme.subtext, ..st };
            p.text(&next, RectF { x: area.x, y: y + 20.0, w: area.w, h: 18.0 }, &nx);
        } else if let Some(n) = note {
            let st = TextStyle { size: 12.0, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
            p.text(tr(n), RectF { x: area.x, y: times.y + 32.0, w: area.w, h: 18.0 }, &st);
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        match a {
            Action::Listen(i) => {
                if let Some(place) = self.places.get(*i) {
                    crate::controls::system::open(&place.target);
                    ctx.tx.send(AppEvent::CloseIsland);
                }
                false
            }
            Action::Music(m) => {
                self.drag = None;
                self.svc.act(*m);
                self.apply_local(*m);
                true
            }
            Action::SeekPreview(f) => {
                self.drag = Some(f.clamp(0.0, 1.0));
                true
            }
            Action::SetVolume(f) => {
                self.set_level(f.clamp(0.0, 1.0));
                true
            }
            Action::ToggleMute => {
                self.toggle_mute();
                true
            }
            _ => false,
        }
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::Media(snap) => {
                let before = std::mem::replace(&mut self.snap, snap.clone());
                if let (Some(s), None) = (before, snap) {
                    self.last = Some(empty::Last { title: s.title, artist: s.artist, art: self.art.clone() });
                    self.places = empty::places(ctx.dev, &ctx.cfg.music.player, ctx.cfg.taskbar.pinned.as_deref().unwrap_or_default(), ctx.cfg.music.icons_only);
                }
                self.update_art(ctx);
                self.maybe_fetch_lyrics(ctx);
                self.refresh_volume();
                true
            }
            // The PC's volume is this row's only when Settings says so.
            AppEvent::Volume { level, muted } => {
                let ours = self.open && self.snap.is_some() && self.volume_mode == MusicVolume::System && !self.just_set();
                if ours {
                    self.volume = Some((*level, *muted));
                }
                ours
            }
            AppEvent::PlayerVolume { app_id, level } => {
                let ours = self.open && self.volume_mode == MusicVolume::Player && *app_id == self.volume_app && !self.just_set();
                if ours {
                    self.volume = level.map(|l| (l, l <= 0.0));
                    self.no_slider = level.is_none();
                }
                ours
            }
            AppEvent::Lyrics { key, lines } => {
                if self.lyrics_pending.as_ref() == Some(key) {
                    self.lyrics_pending = None;
                }
                if self.lyrics.len() >= LYRICS_CACHE {
                    self.lyrics.pop_front();
                }
                self.lyrics.push_back((key.clone(), lines.clone()));
                true
            }
            _ => false,
        }
    }

    fn tick_ms(&self) -> Option<u32> {
        if self.snap.is_none() {
            return None;
        }
        let moving = self.snap.as_ref().is_some_and(|s| s.playing && s.duration_ms > 0);
        let age = self.pressed.map(|(_, at)| now_ms().saturating_sub(at));
        // Paused, the row still re-reads the player's volume now and then.
        frame_interval(moving, age).or(Some(VOLUME_REFRESH_MS as u32))
    }

    fn live(&self) -> Option<Live> {
        let s = self.snap.as_ref()?;
        if !s.playing {
            return None;
        }
        Some(Live {
            art: self.art.clone(),
            color: self.art_accent.unwrap_or(Rgba(0xFF, 0xFF, 0xFF, 0xFF)),
            playing: true,
            title: s.title.clone(),
            artist: s.artist.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::painter::shot;

    #[test]
    fn no_lyrics_note_shows_only_after_a_lookup_found_none() {
        let line = LyricLine { at_ms: 0, text: "la".into() };
        assert_eq!(lyric_note(true, Some(&Vec::new())), Some(NO_LYRICS));
        assert_eq!(lyric_note(true, Some(&vec![line])), None);
        assert_eq!(lyric_note(true, None), None);
        assert_eq!(lyric_note(false, Some(&Vec::new())), None);
    }

    #[test]
    fn redraws_fast_only_while_playing_or_a_press_fades() {
        assert_eq!(frame_interval(true, None), Some(FRAME_MS));
        assert_eq!(frame_interval(false, None), None);
        assert_eq!(frame_interval(false, Some(50)), Some(FRAME_MS));
        assert_eq!(frame_interval(false, Some(PRESS_MS + 1)), None);
    }

    #[test]
    fn press_glow_fades_out() {
        assert_eq!(press_glow(0), Some(1.0));
        let mid = press_glow(PRESS_MS / 2).unwrap();
        assert!(mid > 0.0 && mid < 1.0);
        assert_eq!(press_glow(PRESS_MS), None);
    }

    #[test]
    fn wave_phase_advances_with_time() {
        assert!(wave_phase(100) != wave_phase(400));
        assert!((0.0..std::f32::consts::TAU).contains(&wave_phase(123_456)));
    }

    #[test]
    fn skipping_restarts_the_bar_at_once() {
        for a in [MusicAction::Next, MusicAction::Prev] {
            let mut s = MediaSnapshot {
                playing: true,
                position_ms: 90_000,
                duration_ms: 200_000,
                updated_at_ms: 1_000,
                rate: 1.0,
                ..Default::default()
            };
            local_update(&mut s, a, 5_000);
            assert_eq!(estimate_position(&s, 5_000), 0);
        }
    }

    #[test]
    fn time_formats_as_minutes_and_hours() {
        // Both change at the same moment.
        assert_eq!((left_ms(10_700, 2_999), left_ms(10_700, 3_000), left_ms(0, 5)), (8_000, 7_000, 0));
        assert_eq!(fmt_time(0), "0:00");
        assert_eq!(fmt_time(187_400), "3:07");
        assert_eq!(fmt_time(3_725_000), "1:02:05");
    }

    #[test]
    fn app_names_are_friendly() {
        assert_eq!(app_name("Spotify.exe"), "Spotify");
        assert_eq!(app_name("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(app_name("Chrome"), "Chrome");
        assert_eq!(app_name("Opera.exe"), "Opera");
        assert_eq!(app_name("MSEdge"), "Edge");
        assert_eq!(app_name("308046B0AF4A39CB"), "Firefox");
        assert_eq!(app_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "Media Player");
        assert_eq!(app_name("vlc.exe"), "Vlc");
    }

    #[test]
    fn the_player_row_is_found_by_program_name() {
        let app = |key: &str| AppVolume { key: key.into(), name: String::new(), level: 0.5, muted: false };
        let apps = vec![
            app(r"c:\apps\Spotify.exe"),
            app(r"c:\apps\chrome.exe"),
            app(r"c:\apps\msedge.exe"),
            app(r"c:\apps\firefox.exe"),
            app(r"c:\users\me\appdata\local\programs\yandexmusic\Яндекс Музыка.exe"),
        ];
        let key = |id| player_row(&apps, id).map(|r| r.key.as_str());
        assert_eq!(key("Spotify.exe"), Some(r"c:\apps\Spotify.exe"));
        assert_eq!(key("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), Some(r"c:\apps\Spotify.exe"));
        assert_eq!(key("Chrome"), Some(r"c:\apps\chrome.exe"));
        assert_eq!(key("MSEdge"), Some(r"c:\apps\msedge.exe"));
        assert_eq!(key("308046B0AF4A39CB"), Some(r"c:\apps\firefox.exe"));
        assert_eq!(key("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), None);
        assert_eq!(key(""), None);
        // Cyrillic exe names and ids that differ only in script or case.
        assert_eq!(key("Яндекс.Музыка"), Some(r"c:\users\me\appdata\local\programs\yandexmusic\Яндекс Музыка.exe"));
        assert_eq!(key("Яндекс Музыка.exe"), Some(r"c:\users\me\appdata\local\programs\yandexmusic\Яндекс Музыка.exe"));
        assert_eq!(key("Yandex.Music"), Some(r"c:\users\me\appdata\local\programs\yandexmusic\Яндекс Музыка.exe"));
    }

    #[test]
    fn muting_a_players_own_slider_remembers_where_it_was() {
        let mut before = None;
        assert_eq!(muted_level(0.62, &mut before), 0.0);
        assert_eq!(muted_level(0.0, &mut before), 0.62);
        assert_eq!(muted_level(0.0, &mut before), UNMUTED, "was at 0 already");
    }

    fn playing() -> MusicPanel {
        let (tx, _rx) = EventSender::new(Default::default());
        let mut m = MusicPanel::new(tx);
        m.snap = Some(MediaSnapshot {
            app_id: String::new(),
            title: "Evening over the hills".into(),
            artist: "The Paper Lanterns".into(),
            album: "Slow Roads".into(),
            playing: true,
            position_ms: 83_000,
            duration_ms: 214_000,
            updated_at_ms: now_ms(),
            rate: 1.0,
            art: None,
        });
        m.art_accent = Some(Rgba(0xFF, 0xA8, 0x8C, 0xFF));
        m.volume = Some((0.62, false));
        m.lyrics_on = true;
        let line = |at_ms, text: &str| LyricLine { at_ms, text: text.into() };
        m.lyrics.push_back((("Evening over the hills".into(), "The Paper Lanterns".into()), vec![line(80_000, "And the lights come on below"), line(88_000, "One by one by one")]));
        m
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_music() {
        let mut m = playing();
        shot::tab(PanelId::Music, |p, area, hits| {
            m.art = Some(shot::landscape(p, 320, 320, 0));
            m.draw(p, area, hits);
        });
    }

    #[test]
    fn the_title_ends_well_before_the_buttons_at_any_width() {
        for w in [488.0, 504.0, 640.0, 760.0] {
            let area = RectF { x: 16.0, y: 46.0, w, h: 200.0 };
            let (art, text, ctl) = row_boxes(area, 60.0);
            let first_button = ctl.x + ctl.w - PREV_FROM_RIGHT - BUTTON_R;
            assert!(text.x + text.w + TEXT_GAP <= first_button, "{w}");
            assert!(text.x >= art.x + art.w + 16.0 && ctl.x + ctl.w <= area.x + area.w, "{w}");
        }
    }

    #[test]
    fn the_play_button_icon_reads_on_light_and_dark_colours() {
        assert_eq!(ink_on(Rgba(0xFF, 0xA8, 0x8C, 0xFF)), ON_ACCENT);
        assert_eq!(ink_on(Rgba(0x2B, 0xE4, 0xEA, 0xFF)), ON_ACCENT);
        assert_eq!(ink_on(Rgba(0x5A, 0x2D, 0x82, 0xFF)), Rgba(0xFF, 0xFF, 0xFF, 0xFF));
    }

    #[test]
    fn the_badge_bars_move_while_playing_and_rest_when_paused() {
        let rest = eq_bars(None);
        assert!(rest.iter().all(|h| *h == rest[0]));
        let (a, b) = (eq_bars(Some(0.4)), eq_bars(Some(2.1)));
        assert_ne!(a, b);
        assert!(a.iter().chain(&b).all(|h| (0.25..=1.0).contains(h)));
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_music_long_title_paused() {
        let mut m = playing();
        if let Some(s) = m.snap.as_mut() {
            s.title = "Evening over the hills (the long version, live)".into();
            s.playing = false;
            s.app_id = "Spotify.exe".into();
        }
        shot::tab_as("tab-music-paused", PanelId::Music, |p, area, hits| {
            m.art = Some(shot::landscape(p, 320, 320, 0));
            m.draw(p, area, hits);
        });
    }

    /// The wave once round, a picture every 40 ms. It goes by the clock, so
    /// each waits a whole round and those 40 ms.
    #[test]
    #[ignore = "for scripts/film.py; takes a minute"]
    fn film_music() {
        // As in the app: the music service needs COM on the thread that drops it.
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
        let mut m = playing();
        let start = std::time::Instant::now();
        for i in 0..(WAVE_PERIOD_MS / 40) {
            let at = std::time::Duration::from_millis(i * (WAVE_PERIOD_MS + 40));
            std::thread::sleep(at.saturating_sub(start.elapsed()));
            shot::tab_as(&format!("film-music-{i:03}"), PanelId::Music, |p, area, hits| {
                m.art = Some(shot::landscape(p, 320, 320, 0));
                m.snap.as_mut().unwrap().updated_at_ms = now_ms();
                m.draw(p, area, hits);
            });
        }
    }
}
