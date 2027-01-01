//! Carries out the docks' hiding (see `hide`): reads the windows on each
//! screen, slides docks in and out, and watches the pointer while one is
//! out over a window.

use std::collections::HashSet;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GWL_STYLE, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsIconic,
    IsWindowArranged, IsWindowVisible, IsZoomed, KillTimer, SM_CXSCREEN, SM_CYSCREEN, SetTimer, WS_CAPTION, WS_POPUP, WS_THICKFRAME,
};
use windows::core::{BOOL, w};

use super::hide::{Hiding, Place, Seen, cover_of};
use super::{Host, winwatch};
use crate::config::BarWidth;
use crate::layout::RectI;
use crate::{log, monitors};

/// The pointer has rested against a tucked dock's edge.
pub(super) const TIMER_EDGE: usize = 3;
/// Looks whether the pointer has left a dock that is out over a window.
pub(super) const TIMER_AWAY: usize = 4;
/// How long the pointer must push before the dock comes (a pointer only
/// passing along the edge doesn't call it).
const EDGE_MS: u32 = 120;
const AWAY_MS: u32 = 250;
const BOTTOM_AWAY_MS: u32 = 80;

/// The desktop (there are small helper windows of its class too).
fn is_whole_desktop(hwnd: HWND) -> bool {
    let mut r = RECT::default();
    unsafe {
        IsWindowVisible(hwnd).as_bool()
            && monitors::is_desktop(&winwatch::class_of(hwnd))
            && GetWindowRect(hwnd, &mut r).is_ok()
            && r.right - r.left >= GetSystemMetrics(SM_CXSCREEN)
            && r.bottom - r.top >= GetSystemMetrics(SM_CYSCREEN)
    }
}

/// How near a dock a menu may end and still be one opened from it (px).
const MENU_REACH: i32 = 8;

/// Whether `menu` lies on `dock` or against its edge.
fn touches(dock: RectI, menu: RectI) -> bool {
    menu.left < dock.right + MENU_REACH && menu.right > dock.left - MENU_REACH && menu.top < dock.bottom + MENU_REACH && menu.bottom > dock.top - MENU_REACH
}

/// Small enough to be a menu: no wider than half `screen`, no taller than
/// three quarters (a borderless game or video is neither).
fn menu_sized(r: RectI, screen: RectI) -> bool {
    (r.right - r.left) * 2 <= screen.right - screen.left && (r.bottom - r.top) * 4 <= (screen.bottom - screen.top) * 3
}

pub(super) fn rect_of(hwnd: HWND) -> Option<RectI> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) }.ok()?;
    Some(RectI { left: r.left, top: r.top, right: r.right, bottom: r.bottom })
}

/// A menu is open on or against the dock at `dock` (#53): one of Windows'
/// own menus, or another app's own small popup in front (many tray icons
/// draw their menus themselves). Windows' taskbar stays while one is.
pub(super) fn menu_against(dock: RectI, screen: RectI) -> bool {
    let near = |h: HWND| unsafe { IsWindowVisible(h) }.as_bool() && rect_of(h).is_some_and(|r| touches(dock, r) && menu_sized(r, screen));
    let mut after = None;
    while let Ok(m) = unsafe { FindWindowExW(None, after, w!("#32768"), None) } {
        if near(m) {
            return true;
        }
        after = Some(m);
    }
    let front = unsafe { GetForegroundWindow() };
    if front.is_invalid() {
        return false;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(front, Some(&mut pid)) };
    let style = unsafe { GetWindowLongW(front, GWL_STYLE) } as u32;
    let popup = style & WS_POPUP.0 != 0 && style & WS_CAPTION.0 != WS_CAPTION.0;
    pid != unsafe { GetCurrentProcessId() } && popup && near(front)
}

fn at_edge(b: &super::bar::Bar) -> bool {
    pointer_in(b.strip()) || (b.side == super::Side::Bottom && pointer_in(b.handle()))
}

fn pointer_in(r: RectI) -> bool {
    let mut p = POINT::default();
    let ok = unsafe { GetCursorPos(&mut p) }.is_ok();
    ok && p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

/// `wanted` windows that are on screen and the desktop, the front one first.
fn in_front_order(wanted: &HashSet<isize>) -> Vec<HWND> {
    struct Walk<'a>(&'a HashSet<isize>, Vec<HWND>);
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: lp is the &mut Walk passed below, alive for the call.
        let walk = unsafe { &mut *(lp.0 as *mut Walk) };
        let on_screen = if walk.0.contains(&(hwnd.0 as isize)) { !unsafe { IsIconic(hwnd) }.as_bool() } else { is_whole_desktop(hwnd) };
        if on_screen {
            walk.1.push(hwnd);
        }
        BOOL(1)
    }
    let mut walk = Walk(wanted, Vec::new());
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut walk as *mut Walk as isize));
    }
    walk.1
}

/// Whether a dock runs along its screen's whole edge (#21): always, never,
/// or while a window on that screen is maximised.
pub(super) fn wants_full(width: BarWidth, maximised_here: bool) -> bool {
    match width {
        BarWidth::Fit => false,
        BarWidth::Full => true,
        BarWidth::Maximized => maximised_here,
    }
}

/// Whether Start or Search is open in front on the screen `id`.
fn panel_here(id: &str) -> bool {
    winwatch::shell_panel_in_front().is_some()
        && winwatch::foreground().and_then(|h| see(HWND(h as *mut _))).is_some_and(|(on, _)| on == id)
}

/// A window and the screen it is on.
fn see(hwnd: HWND) -> Option<(String, Seen)> {
    let mut r = RECT::default();
    unsafe {
        GetWindowRect(hwnd, &mut r).ok()?;
        let screen = monitors::info_for(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST))?;
        let seen = Seen {
            rect: RectI { left: r.left, top: r.top, right: r.right, bottom: r.bottom },
            maximised: IsZoomed(hwnd).as_bool(),
            snapped: IsWindowArranged(hwnd).as_bool(),
            framed: GetWindowLongW(hwnd, GWL_STYLE) as u32 & (WS_THICKFRAME.0 | WS_CAPTION.0) != 0,
            class: winwatch::class_of(hwnd),
        };
        Some((screen.id, seen))
    }
}

impl Host {
    /// The windows changed: docks go or come back as `hide` says.
    pub(super) fn refresh_hiding(&mut self) {
        let wanted: HashSet<isize> = self.tasks.handles().collect();
        let seen: Vec<(isize, String, Seen)> = in_front_order(&wanted).into_iter().filter_map(|h| see(h).map(|(id, s)| (h.0 as isize, id, s))).collect();
        self.note_screens(seen.iter().filter(|(_, _, s)| !monitors::is_desktop(&s.class)).map(|(h, id, _)| (*h, id.clone())).collect());
        let windows: Vec<(String, Seen)> = seen.into_iter().map(|(_, id, s)| (id, s)).collect();
        let game = monitors::game_holds_screen();
        let was_view = self.task_view;
        self.task_view = super::task_view::active();
        let entering = !was_view && self.task_view;
        let leaving = was_view && !self.task_view;
        let alt_tab = entering && super::task_view::opened_by_alt_tab();
        if leaving {
            self.close_view_flyout();
        }
        let mut reshaped = false;
        for i in 0..self.bars.len() {
            let Some(dock) = self.bars[i].dock() else { continue };
            let screen = &self.bars[i].monitor;
            // The desktop is one window over all screens.
            let here: Vec<Seen> = windows.iter().filter(|(id, s)| *id == screen.id || monitors::is_desktop(&s.class)).map(|(_, s)| s.clone()).collect();
            let cover = cover_of(&here, screen.rect, dock, self.cfg.hiding(), game);
            let busy = self.in_use(i);
            let keep = self.task_view || self.view_action.as_ref().is_some_and(|p| p.bar == self.bars[i].hwnd);
            let next = self.bars[i].hiding.set_cover(cover, busy).set_panel(keep || panel_here(&screen.id), busy);
            let was_out = self.bars[i].hiding.place() == Place::Out;
            self.apply_hiding(i, next);
            let mirror = self.task_view && self.side == super::Side::Bottom && next.place() == Place::Out;
            self.bars[i].watch_view_pointer(mirror, &self.theme);
            if entering && self.task_view {
                // Explorer's opening animation still hides the screen at
                // first. Hold the bottom dock folded and spring it out a
                // moment later, when Task View is there to be seen and its
                // desktops have slid past the dock's place. One that was out
                // already folds once it is covered: before, that was a blink.
                // Alt+Tab has no desktops: there the dock is simply out.
                if next.place() == Place::Out && !alt_tab {
                    self.arm_view_open(i, was_out);
                } else if next.place() == Place::Out && !was_out && let Err(e) = self.bars[i].show_at_once() {
                    log::debug(&format!("taskbar view open failed: {e}"));
                }
                self.bars[i].raise_for_task_view();
            } else if leaving && self.bars[i].pending_view_open {
                self.cancel_view_open(i);
                // One that was out and never folded is still as it was.
                if self.bars[i].view_folded && self.bars[i].hiding.place() == Place::Out {
                    self.open_dock(i);
                }
            }
            let full = wants_full(self.cfg.width, here.iter().any(|s| s.maximised));
            if self.bars[i].full != full {
                self.bars[i].full = full;
                // Flat on the edge it keeps a thinner strip (#37).
                if let Err(e) = self.bars[i].place(&self.dev) {
                    crate::log::debug(&format!("taskbar: re-placing a dock failed: {e}"));
                }
                reshaped = true;
                self.redraw(i);
            }
        }
        if reshaped {
            self.keep_space();
        }
    }

    /// Where the windows on screen are now. Minimised ones stay with the
    /// screen they were last on.
    fn note_screens(&mut self, now: Vec<(isize, String)>) {
        let mut next = self.screens.clone();
        next.extend(now);
        next.retain(|h, _| self.tasks.window(*h).is_some());
        if next != self.screens {
            self.screens = next;
            if self.apart() {
                self.redraw_all();
            }
        }
    }

    /// The pointer is on dock `i` or still at the edge that called it, or a
    /// menu of it is open (its own, or a tray icon's).
    fn in_use(&self, i: usize) -> bool {
        let b = &self.bars[i];
        let out = b.hiding.place() == Place::Out;
        (out && pointer_in(b.rect))
            || (b.hiding.watching() && at_edge(b))
            || self.flyout.as_ref().is_some_and(|f| f.bar == i)
            || self.peek.as_ref().is_some_and(|p| p.bar == i)
            || (out && menu_against(b.rect, b.monitor.rect))
    }

    fn apply_hiding(&mut self, i: usize, next: Hiding) {
        let was = std::mem::replace(&mut self.bars[i].hiding, next);
        if was.watching() != next.watching() {
            let hwnd = Some(self.bars[i].hwnd);
            unsafe {
                if next.watching() {
                    let interval = if self.bars[i].side == super::Side::Bottom { BOTTOM_AWAY_MS } else { AWAY_MS };
                    SetTimer(hwnd, TIMER_AWAY, interval, None);
                } else {
                    let _ = KillTimer(hwnd, TIMER_AWAY);
                }
            }
        }
        if was.place() == next.place() {
            return;
        }
        if next.place() == Place::Out {
            self.open_dock(i);
            return;
        }
        self.tip.hide();
        self.close_peek();
        self.set_hover(i, None);
        if self.flyout.as_ref().is_some_and(|f| f.bar == i) {
            self.close_flyout();
        }
        if let Err(e) = self.bars[i].put_away(was.place()) {
            log::debug(&format!("taskbar hide failed: {e}"));
        }
    }

    /// Opens dock `i` from its edge: the glass springs out, then the icons
    /// fade in. Drawn before it slides in: it may be out of date.
    fn open_dock(&mut self, i: usize) {
        let ready = if self.task_view { self.bars[i].open_up_in_view() } else { self.bars[i].open_up() };
        self.redraw(i);
        if let Err(e) = ready.and_then(|_| self.bars[i].slide_in()) {
            log::debug(&format!("taskbar hide failed: {e}"));
        }
    }

    /// Sets the timer that opens the dock in Task View, and folds it at its
    /// edge for that: at once, or when Task View covers it if it `was_out`.
    fn arm_view_open(&mut self, i: usize, was_out: bool) {
        use super::task_view::{COVERED_MS, OPEN_DELAY_MS, OPEN_TIMER};
        if self.bars[i].side != super::Side::Bottom {
            return;
        }
        self.bars[i].view_folded = false;
        if !was_out && !self.fold_for_view(i) {
            return;
        }
        let wait = if was_out { COVERED_MS } else { OPEN_DELAY_MS };
        let armed = unsafe { SetTimer(Some(self.bars[i].hwnd), OPEN_TIMER, wait, None) } != 0;
        self.bars[i].pending_view_open = armed;
        self.bars[i].view_folded_at = super::buttons::now_ms();
        if !armed && self.bars[i].view_folded {
            self.open_dock(i);
        }
    }

    fn fold_for_view(&mut self, i: usize) -> bool {
        let folded = self.bars[i].fold_for_open().unwrap_or_else(|e| {
            log::debug(&format!("taskbar view open failed: {e}"));
            false
        });
        self.bars[i].view_folded = folded;
        folded
    }

    /// Drops a waiting Task View opening (the dock is opened by the caller if
    /// it stays out).
    fn cancel_view_open(&mut self, i: usize) {
        if std::mem::take(&mut self.bars[i].pending_view_open) {
            unsafe {
                let _ = KillTimer(Some(self.bars[i].hwnd), super::task_view::OPEN_TIMER);
            }
        }
    }

    /// Task View has settled: the folded dock springs out, icons fading in.
    pub(super) fn on_view_open_timer(&mut self, i: usize) {
        if !self.bars.get(i).is_some_and(|b| b.pending_view_open) {
            return;
        }
        if self.task_view && !self.bars[i].view_folded && !self.fold_for_view(i) {
            // Nothing to spring out: it stays as it is.
            self.cancel_view_open(i);
            return;
        }
        let waited = super::buttons::now_ms().saturating_sub(self.bars[i].view_folded_at);
        if self.task_view && !super::task_view::opens_now(waited, super::task_view::mirrored(self.bars[i].rect)) {
            // Springing out before the mirror shows would be seen halfway.
            unsafe {
                SetTimer(Some(self.bars[i].hwnd), super::task_view::OPEN_TIMER, super::task_view::MIRROR_LOOK_MS, None);
            }
            return;
        }
        self.bars[i].pending_view_open = false;
        unsafe {
            let _ = KillTimer(Some(self.bars[i].hwnd), super::task_view::OPEN_TIMER);
        }
        if self.task_view && self.bars[i].hiding.place() == Place::Out {
            self.open_dock(i);
        }
    }

    /// The pointer touched the window of a tucked dock. The time runs from
    /// the first touch: a hand is never quite still, and starting again with
    /// every move would keep the dock away for as long as it pushes.
    pub(super) fn on_edge_touch(&mut self, i: usize) {
        let b = &mut self.bars[i];
        if !b.edge_touched && b.hiding.place() == Place::Tucked && at_edge(b) {
            b.edge_touched = unsafe { SetTimer(Some(b.hwnd), TIMER_EDGE, EDGE_MS, None) } != 0;
        }
    }

    /// Still pushing after a moment: the dock comes.
    pub(super) fn on_edge_timer(&mut self, i: usize) {
        unsafe {
            let _ = KillTimer(Some(self.bars[i].hwnd), TIMER_EDGE);
        }
        self.bars[i].edge_touched = false;
        if at_edge(&self.bars[i]) {
            self.call_out(i);
        }
    }

    /// Brings a tucked dock out over the window.
    pub(super) fn call_out(&mut self, i: usize) {
        let next = self.bars[i].hiding.call();
        self.apply_hiding(i, next);
    }

    pub(super) fn on_away_timer(&mut self, i: usize) {
        let next = self.bars[i].hiding.look(self.in_use(i));
        self.apply_hiding(i, next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: RectI = RectI { left: 0, top: 0, right: 1920, bottom: 1080 };
    const DOCK: RectI = RectI { left: 600, top: 1020, right: 1320, bottom: 1072 };

    #[test]
    fn a_menu_opened_from_the_dock_keeps_it_out() {
        // A tray icon's menu, opened upward from where the pointer was.
        let menu = RectI { left: 1100, top: 760, right: 1340, bottom: 1040 };
        assert!(touches(DOCK, menu));
        // Just above it, as menus that open at the dock's edge are.
        assert!(touches(DOCK, RectI { top: 800, bottom: 1016, ..menu }));
        // A menu somewhere else on the screen is not the dock's.
        assert!(!touches(DOCK, RectI { left: 100, top: 100, right: 300, bottom: 400 }));
        assert!(!touches(DOCK, RectI { top: 700, bottom: 1000, ..menu }));
    }

    #[test]
    fn only_something_menu_sized_counts_as_a_menu() {
        assert!(menu_sized(RectI { left: 1100, top: 760, right: 1340, bottom: 1040 }, SCREEN));
        // A borderless game or a video over the whole screen is no menu.
        assert!(!menu_sized(SCREEN, SCREEN));
        assert!(!menu_sized(RectI { left: 0, top: 500, right: 1920, bottom: 1080 }, SCREEN));
    }

    #[test]
    fn the_dock_goes_full_width_as_its_setting_says() {
        use crate::config::BarWidth;
        assert!(!wants_full(BarWidth::Fit, true));
        assert!(wants_full(BarWidth::Full, false));
        assert!(wants_full(BarWidth::Maximized, true));
        assert!(!wants_full(BarWidth::Maximized, false));
    }
}
