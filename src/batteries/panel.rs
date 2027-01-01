//! The Batteries tab: the battery levels of connected wireless devices as a
//! grid of cards. A worker thread reads the devices while the tab is open.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use super::devices::{self, DeviceBattery, DeviceKind, Via};
use crate::config::{Rgba, Theme};
use crate::controls::panel::{battery_color, battery_glyph};
use crate::events::{AppEvent, EventSender};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

/// How often the open tab reads the devices again.
const REFRESH_MS: u64 = 60_000;
const HEAD_H: f32 = 24.0;
const HEAD_GAP: f32 = 6.0;
const COLS: usize = 2;
const CARD_GAP: f32 = 8.0;
const CARD_H: f32 = 80.0;
const CARD_RADIUS: f32 = 12.0;
const CARD_ALPHA: u8 = 0x14;
const ICON_BLOCK: f32 = 34.0;
const WHEEL_STEP: f32 = CARD_H + CARD_GAP;
const GLYPH_BATTERY: char = '\u{E850}';
/// A device at 20% or less on battery.
const LOW: Rgba = Rgba(0xFF, 0x5A, 0x52, 0xFF);

enum Cmd {
    Refresh,
}

/// Polls the devices on a worker thread for as long as the tab is open.
struct Service {
    cmd: Sender<Cmd>,
}

impl Service {
    fn start(tx: EventSender) -> Service {
        let (cmd, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("batteries".into()).spawn(move || run(tx, rx));
        if let Err(e) = spawned {
            log::debug(&format!("battery thread failed to start: {e}"));
        }
        Service { cmd }
    }

    fn refresh(&self) {
        let _ = self.cmd.send(Cmd::Refresh);
    }
}

fn run(tx: EventSender, rx: mpsc::Receiver<Cmd>) {
    loop {
        let list = devices::poll();
        tx.send(AppEvent::Batteries(list));
        match rx.recv_timeout(Duration::from_millis(REFRESH_MS)) {
            Ok(Cmd::Refresh) | Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

pub struct BatteryPanel {
    devices: Vec<DeviceBattery>,
    loading: bool,
    loaded: bool,
    active: bool,
    scroll: f32,
    service: Option<Service>,
}

impl Default for BatteryPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl BatteryPanel {
    pub fn new() -> Self {
        Self { devices: Vec::new(), loading: false, loaded: false, active: false, scroll: 0.0, service: None }
    }

    /// Asks the worker for a fresh reading, starting it if it isn't running.
    fn ask(&mut self, tx: &EventSender) {
        self.loading = true;
        match &self.service {
            Some(s) => s.refresh(),
            None => self.service = Some(Service::start(tx.clone())),
        }
    }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn kind_glyph(kind: DeviceKind) -> char {
    match kind {
        DeviceKind::Mouse => '\u{E962}',
        DeviceKind::Keyboard => '\u{E765}',
        DeviceKind::Headset => '\u{E7F6}',
        DeviceKind::Gamepad => '\u{E7FC}',
        DeviceKind::Phone => '\u{E717}',
        DeviceKind::Speaker => '\u{E7F5}',
        DeviceKind::Other => '\u{ECAA}',
    }
}

fn via_label(via: Via) -> &'static str {
    match via {
        Via::Cable | Via::Usb => "USB",
        Via::Receiver => tr("2.4 GHz"),
        Via::Bluetooth => "Bluetooth",
        Via::Xbox => "Xbox Wireless",
    }
}

/// A coarse battery level from `devices` as words; the keys are marked here.
fn level_label(level: &str) -> &'static str {
    match level {
        "Empty" => tr("Empty"),
        "Low" => tr("Low"),
        "Medium" => tr("Medium"),
        "Full" => tr("Full"),
        _ => "",
    }
}

fn card_width(area: RectF) -> f32 {
    (area.w - CARD_GAP * (COLS - 1) as f32) / COLS as f32
}

/// Where card `index` sits inside `content` for a scroll of `scroll` DIP.
fn card_rect(area: RectF, content: RectF, index: usize, scroll: f32) -> RectF {
    let w = card_width(area);
    let col = index % COLS;
    let row = index / COLS;
    RectF { x: area.x + col as f32 * (w + CARD_GAP), y: content.y + row as f32 * (CARD_H + CARD_GAP) - scroll, w, h: CARD_H }
}

fn grid_height(n: usize) -> f32 {
    if n == 0 {
        return 0.0;
    }
    let rows = n.div_ceil(COLS);
    rows as f32 * CARD_H + rows.saturating_sub(1) as f32 * CARD_GAP
}

fn draw_card(p: &mut Painter, r: RectF, d: &DeviceBattery, theme: &Theme) {
    p.round_rect(r, CARD_RADIUS, faint(theme.text, CARD_ALPHA));
    let block = RectF { x: r.x + 12.0, y: r.y + 12.0, w: ICON_BLOCK, h: ICON_BLOCK };
    p.round_rect(block, 9.0, faint(theme.text, 0x1C));
    p.icon(kind_glyph(d.kind), block, 17.0, theme.text);

    let right = r.x + r.w - 12.0;
    let text = d
        .level
        .map(level_label)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| d.percent.map(|v| format!("{v}%")))
        .unwrap_or_else(|| "—".to_string());
    let color = if d.charging {
        battery_color(true, theme)
    } else if d.level.is_none() && d.percent.is_some_and(|v| v <= 20) {
        LOW
    } else {
        theme.text
    };
    let value_style = TextStyle { size: 12.5, weight: 600, color, align: Align::Left, ellipsis: false, ..TextStyle::default() };
    let tw = p.text_width(&text, &value_style).max(8.0).min(56.0);
    let tx = right - tw;
    p.text(&text, RectF { x: tx, y: r.y + 30.0, w: tw + 2.0, h: 18.0 }, &value_style);

    let icon_left = if let Some(pct) = d.percent {
        let x = tx - 21.0;
        p.icon(battery_glyph(pct, d.charging), RectF { x, y: r.y + 30.0, w: 17.0, h: 18.0 }, 13.5, color);
        x
    } else {
        tx
    };

    let name_style = TextStyle { size: 12.5, weight: 600, color: theme.text, align: Align::Left, ellipsis: true, ..TextStyle::default() };
    p.text(&d.name, RectF { x: r.x + 54.0, y: r.y + 10.0, w: right - (r.x + 54.0), h: 18.0 }, &name_style);
    let via_style = TextStyle { size: 11.0, weight: 400, color: theme.subtext, align: Align::Left, ellipsis: true, ..TextStyle::default() };
    let via_w = (icon_left - 6.0 - (r.x + 54.0)).max(8.0);
    p.text(via_label(d.via), RectF { x: r.x + 54.0, y: r.y + 31.0, w: via_w, h: 16.0 }, &via_style);

    let bar = RectF { x: r.x + 12.0, y: r.y + CARD_H - 17.0, w: r.w - 24.0, h: 4.0 };
    p.round_rect(bar, 2.0, faint(theme.text, 0x24));
    if let Some(pct) = d.percent {
        let frac = f32::from(pct.min(100)) / 100.0;
        if frac > 0.0 {
            let fill = RectF { w: (bar.w * frac).max(4.0).min(bar.w), ..bar };
            let bar_color = if d.charging {
                battery_color(true, theme)
            } else if pct <= 20 {
                LOW
            } else {
                theme.accent
            };
            p.round_rect(fill, 2.0, bar_color);
        }
    }
}

impl Panel for BatteryPanel {
    fn id(&self) -> PanelId {
        PanelId::Batteries
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.active = true;
        self.ask(ctx.tx);
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        // Dropping the service lets its thread end after the current read.
        self.active = false;
        self.service = None;
        self.loading = false;
        self.scroll = 0.0;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, _hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let title_style = TextStyle { size: 13.5, weight: 600, color: theme.text, align: Align::Left, ..TextStyle::default() };
        let title = tr("Devices");
        p.text(title, RectF { x: area.x, y: area.y, w: area.w * 0.5, h: HEAD_H }, &title_style);
        if self.loaded {
            let tw = p.text_width(title, &title_style);
            // Same size and line box as the title, so both sit on one level.
            let count_style = TextStyle { size: 13.5, weight: 400, color: theme.subtext, align: Align::Left, ..TextStyle::default() };
            p.text(&format!("{}", self.devices.len()), RectF { x: area.x + tw + 8.0, y: area.y, w: 60.0, h: HEAD_H }, &count_style);
        }

        let content = RectF { x: area.x, y: area.y + HEAD_H + HEAD_GAP, w: area.w, h: area.h - HEAD_H - HEAD_GAP };
        if self.devices.is_empty() {
            if self.loading || !self.loaded {
                let st = TextStyle { size: 12.5, weight: 400, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
                return p.text(tr("Looking…"), content, &st);
            }
            let glyph_box = RectF { x: content.x + content.w / 2.0 - 18.0, y: content.y + 22.0, w: 36.0, h: 36.0 };
            p.icon(GLYPH_BATTERY, glyph_box, 30.0, faint(theme.subtext, 0xB0));
            let t = TextStyle { size: 13.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
            p.text(tr("No devices with a battery found"), RectF { x: content.x, y: content.y + 66.0, w: content.w, h: 22.0 }, &t);
            let hst = TextStyle { size: 11.5, weight: 400, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
            p.text(
                tr("Wireless mice, keyboards, headsets and controllers show up here."),
                RectF { x: content.x + 24.0, y: content.y + 92.0, w: content.w - 48.0, h: 20.0 },
                &hst,
            );
            return;
        }

        let total = grid_height(self.devices.len());
        let max_scroll = (total - content.h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, max_scroll);
        crate::ui::scroll::report(content, self.scroll, total, false, WHEEL_STEP);
        p.push_clip(content);
        for (i, d) in self.devices.iter().enumerate() {
            let r = card_rect(area, content, i, self.scroll);
            if r.y + r.h <= content.y || r.y >= content.y + content.h {
                continue;
            }
            draw_card(p, r, d, &theme);
        }
        p.pop_clip();
    }

    fn on_action(&mut self, _a: &Action, _ctx: &mut Ctx) -> bool {
        false
    }

    fn on_event(&mut self, e: &AppEvent, _ctx: &mut Ctx) -> bool {
        let AppEvent::Batteries(list) = e else { return false };
        let changed = *list != self.devices || self.loading || !self.loaded;
        self.devices = list.clone();
        self.loading = false;
        self.loaded = true;
        self.active && changed
    }

    fn smooth_wheel(&self) -> bool {
        true
    }

    fn set_scroll(&mut self, offset: f32) {
        self.scroll = offset;
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        // The next draw keeps it within the grid.
        self.scroll = (self.scroll - delta as f32 / 120.0 * WHEEL_STEP).max(0.0);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(key: &str, name: &str, kind: DeviceKind, via: Via, percent: u8, charging: bool, level: Option<&'static str>) -> DeviceBattery {
        DeviceBattery { key: key.into(), name: name.into(), kind, via, percent: Some(percent), charging, level }
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_batteries() {
        let mut panel = BatteryPanel::new();
        panel.loaded = true;
        panel.devices = vec![
            sample("a", "Logitech G502 X PLUS", DeviceKind::Mouse, Via::Cable, 92, true, None),
            sample("b", "HyperX Cloud Alpha Wireless", DeviceKind::Headset, Via::Receiver, 59, false, None),
            sample("c", "SteelSeries Arctis Nova Pro Wireless", DeviceKind::Headset, Via::Receiver, 78, false, None),
            sample("d", "Xbox controller 1", DeviceKind::Gamepad, Via::Xbox, 60, false, Some("Medium")),
        ];
        crate::ui::painter::shot::tab(PanelId::Batteries, |p, area, hits| panel.draw(p, area, hits));
        crate::ui::painter::shot::tab_as("tab-batteries-unselected", PanelId::Calendar, |_p, _area, _hits| {});
    }
}
