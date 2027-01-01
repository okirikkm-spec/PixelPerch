//! Track the Explorer window used by Win+Tab, without registering a hotkey.
use super::{BarHit, Host, RightMenu, buttons::MenuCmd, right_menu, tray::parse::TrayId, tuck, winwatch};
use crate::layout::RectI;
use std::cell::Cell;
use windows::Win32::Foundation::{CloseHandle, HLOCAL, HWND, LocalFree};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::{
    GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetShellWindow, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetForegroundWindow, SetTimer, WM_LBUTTONUP, WM_RBUTTONUP};

thread_local! {
    static VIEW: Cell<isize> = const { Cell::new(0) };
}

fn matches_view(class: &str, thread: &str, large: bool) -> bool {
    matches!(class, "MultitaskingViewFrame" | "TaskViewWnd")
        || (large && (thread == "MultitaskingView" || class == "XamlExplorerHostIslandWindow"))
}

fn is_view(hwnd: HWND) -> bool {
    if hwnd.is_invalid() || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return false;
    }
    let mut pid = 0;
    let mut shell = 0;
    let tid = unsafe {
        GetWindowThreadProcessId(GetShellWindow(), Some(&mut shell));
        GetWindowThreadProcessId(hwnd, Some(&mut pid))
    };
    if pid == 0 || pid != shell || tid == 0 {
        return false;
    }
    let class = winwatch::class_of(hwnd);
    if matches_view(&class, "", false) {
        return !winwatch::facts(hwnd).cloaked;
    }
    let Some(rect) = tuck::rect_of(hwnd) else {
        return false;
    };
    if rect.width() < 320 || rect.height() < 240 {
        return false;
    }
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    let Some(mon) =
        crate::monitors::info_for(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })
    else {
        return false;
    };
    let large =
        rect.width() >= mon.rect.width() * 9 / 10 && rect.height() >= mon.rect.height() * 4 / 5;
    if !large {
        return false;
    }
    let thread = unsafe {
        let Ok(handle) = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, tid) else {
            return false;
        };
        let name = GetThreadDescription(handle);
        let _ = CloseHandle(handle);
        name.map(|ptr| {
            let text = ptr.to_string().unwrap_or_default();
            let _ = LocalFree(Some(HLOCAL(ptr.0.cast())));
            text
        })
        .unwrap_or_default()
    };
    matches_view(&class, &thread, large) && !winwatch::facts(hwnd).cloaked
}

/// Explorer's show notification may precede its foreground notification.
pub(super) fn shown(hwnd: HWND) {
    if is_view(hwnd) {
        VIEW.set(hwnd.0 as isize);
        super::on_foreground();
    }
}

pub(super) fn active() -> bool {
    let old = VIEW.get();
    let front = unsafe { GetForegroundWindow() };
    if old != 0 && is_view(HWND(old as *mut _)) {
        return true;
    }
    let active = is_view(front);
    VIEW.set(if active { front.0 as isize } else { 0 });
    active
}

/// The optional magnifier can request one action on a physical dock button.
/// The main app does its own hit test and handles the app switch.
pub(super) const LENS_CLICK: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 73;

pub(super) fn cursor(hwnd: HWND) -> Option<(i32, i32)> {
    let mut pt = windows::Win32::Foundation::POINT::default();
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt).ok()?;
        windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt)
            .ok()
            .ok()?;
    }
    Some((pt.x, pt.y))
}

pub(super) const ACTION_TIMER: usize = 20;
pub(super) const HOVER_TIMER: usize = 21;
/// Springs the bottom dock out once Task View's own opening animation has
/// finished covering the screen.
pub(super) const OPEN_TIMER: usize = 22;
/// A beat after Task View takes the foreground: its opening animation has
/// covered the screen and the lens is mirroring the folded dock.
pub(super) const OPEN_DELAY_MS: u32 = 120;
/// How long its spring takes in Task View, next to the usual one.
pub(super) const OPEN_PACE: f32 = 0.8;
/// A dock that was out folds only now: Task View covers it, so nobody sees it.
pub(super) const COVERED_MS: u32 = 200;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct Pointer {
    pub hit: Option<BarHit>,
    pub down: bool,
}

impl Pointer {
    fn on_button(hit: Option<BarHit>, down: bool) -> Self {
        Self {
            hit,
            down: down && hit.is_some(),
        }
    }
}

/// The DWM thumbnail uses a 1:1 copy of the dock. Its client coordinates
/// therefore follow the exact path used by LENS_CLICK, even at mixed DPI.
pub(super) fn pointer(bar: &super::Bar) -> Pointer {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetSystemMetrics, SM_SWAPBUTTON, WindowFromPoint,
    };
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_err() {
        return Pointer::default();
    }
    let r = bar.rect;
    if pt.x < r.left || pt.x >= r.right || pt.y < r.top || pt.y >= r.bottom {
        return Pointer::default();
    }
    let top = unsafe { WindowFromPoint(pt) };
    if top != bar.hwnd && winwatch::class_of(top) != "PixelPerchDockLens" {
        return Pointer::default();
    }
    let hit = bar.hit(pt.x - r.left, pt.y - r.top);
    let primary = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
        VK_RBUTTON
    } else {
        VK_LBUTTON
    };
    let down = hit.is_some() && unsafe { GetAsyncKeyState(primary.0 as i32) } < 0;
    Pointer::on_button(hit, down)
}

/// How often to look whether the mirror is up once `OPEN_DELAY_MS` is over.
pub(super) const MIRROR_LOOK_MS: u32 = 15;
/// The dock opens by then even without a mirror (Dock Lens isn't installed,
/// or it shows another screen's dock).
const MIRROR_WAIT_MS: u64 = 800;

/// Alt+Tab shows the same Explorer window as Win+Tab, so the key held down
/// tells them apart. It has no desktops to wait for: the dock is there at once.
pub(super) fn opened_by_alt_tab() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LWIN, VK_MENU, VK_RWIN};
    let down = |k: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(k.0)) } < 0;
    is_alt_tab(down(VK_MENU), down(VK_LWIN) || down(VK_RWIN))
}

fn is_alt_tab(alt: bool, win: bool) -> bool {
    alt && !win
}

/// Whether the folded dock may spring out after `waited` ms.
pub(super) fn opens_now(waited: u64, mirrored: bool) -> bool {
    mirrored || waited >= MIRROR_WAIT_MS
}

/// Whether Dock Lens is showing the dock at `dock` above Task View.
pub(super) fn mirrored(dock: RectI) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    use windows::core::w;
    let Ok(lens) = (unsafe { FindWindowW(w!("PixelPerchDockLens"), None) }) else {
        return false;
    };
    unsafe { IsWindowVisible(lens) }.as_bool()
        && tuck::rect_of(lens).is_some_and(|r| {
            r.left < dock.right && r.right > dock.left && r.top < dock.bottom && r.bottom > dock.top
        })
}

/// The mouse button Dock Lens passes on (`wParam` of `LENS_CLICK`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Press {
    Left,
    Right,
    Middle,
}

impl Press {
    pub(super) fn of(wp: usize) -> Option<Press> {
        match wp {
            0 | 1 => Some(Press::Left),
            2 => Some(Press::Right),
            3 => Some(Press::Middle),
            _ => None,
        }
    }
}

/// Whether a click opens one of our own flyouts, which Dock Lens can show
/// above Task View. Everything else has to wait until Task View has gone.
fn opens_in_view(press: Press, hit: Option<BarHit>) -> bool {
    match press {
        Press::Left => matches!(hit, Some(BarHit::Chevron | BarHit::More)),
        Press::Right => matches!(right_menu(hit), RightMenu::Task(_) | RightMenu::Dock),
        Press::Middle => false,
    }
}

/// The pointer on `window` (client px), when that or its mirror is what it is
/// really over.
pub(super) fn mirror_pointer(window: HWND) -> Option<(i32, i32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, WindowFromPoint};
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt) }.ok()?;
    let r = tuck::rect_of(window)?;
    if !r.contains(pt.x, pt.y) {
        return None;
    }
    let top = unsafe { WindowFromPoint(pt) };
    let class = winwatch::class_of(top);
    (top == window || class == "PixelPerchDockLens" || class == "PixelPerchDockMenu")
        .then_some((pt.x - r.left, pt.y - r.top))
}

/// Whether a mouse button is down right now.
pub(super) fn pressing() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    [VK_LBUTTON, VK_RBUTTON]
        .iter()
        .any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0)
}

// A redraw while Explorer is leaving Task View can change button indices.
pub(super) enum Target {
    App(String),
    Tray(TrayId),
    /// An icon in the "^" flyout.
    Hidden(TrayId),
    /// A line of a menu that was open in Task View.
    Menu(MenuCmd),
    Button(BarHit),
    /// The dock itself, beside its buttons (its menu).
    Dock,
}

pub(super) struct Pending {
    pub bar: HWND,
    chooser: HWND,
    press: Press,
    target: Target,
    /// Where on the dock it was clicked.
    at: (i32, i32),
    start: u64,
    escaped: bool,
    refocused: bool,
    left_at: Option<u64>,
}

#[derive(PartialEq, Debug)]
enum Step {
    Wait,
    /// Task View has the keyboard: Escape closes it.
    Dismiss,
    /// It is still there without the keyboard: give it back, for Escape.
    Refocus,
    Deliver,
    Cancel,
}

/// How long Task View may take to leave before the click goes through anyway.
const LEAVE_MS: u64 = 1100;
/// A click this old is not what the user wants any more (a hung PC).
const STALE_MS: u64 = 2500;
/// Task View normally closes on losing the keyboard; after this it didn't.
const REFOCUS_MS: u64 = 250;

/// What a waiting click sees of Task View.
#[derive(Clone, Copy, Default)]
struct Now {
    elapsed: u64,
    /// Task View is in front.
    in_front: bool,
    /// Task View, or Explorer's stand-in for the next window, still shows.
    still_visible: bool,
    /// The dock has the keyboard while Task View still shows.
    ours_over_view: bool,
    escaped: bool,
    refocused: bool,
    stable_ms: Option<u64>,
}

fn step(n: Now) -> Step {
    if n.elapsed >= STALE_MS || (n.in_front && n.stable_ms.is_some()) {
        return Step::Cancel;
    }
    if n.elapsed >= LEAVE_MS {
        return Step::Deliver;
    }
    if n.in_front {
        if n.elapsed >= 65 && !n.escaped {
            return Step::Dismiss;
        }
    } else if !n.still_visible {
        if n.stable_ms.is_some_and(|ms| ms >= 48) {
            return Step::Deliver;
        }
    } else if n.ours_over_view && n.elapsed >= REFOCUS_MS && !n.refocused && !n.escaped {
        return Step::Refocus;
    }
    Step::Wait
}

impl Host {
    pub(super) fn cancel_view_action(&mut self) {
        if let Some(p) = self.view_action.take() {
            unsafe {
                let _ = KillTimer(Some(p.bar), ACTION_TIMER);
            }
        }
    }

    /// What was clicked, to find again once Task View has gone.
    fn view_target(&self, i: usize, press: Press, at: (i32, i32)) -> Option<Target> {
        Some(match self.bars[i].hit(at.0, at.1) {
            Some(BarHit::Task(n)) => Target::App(self.bar_groups(i).into_iter().nth(n)?.key),
            Some(BarHit::Tray(n)) => Target::Tray(self.tray_view.shown.get(n)?.id),
            Some(other) => Target::Button(other),
            None if press == Press::Right => Target::Dock,
            None => return None,
        })
    }

    pub(super) fn queue_view_action(&mut self, i: usize, wp: WPARAM, lp: LPARAM) {
        let Some(press) = Press::of(wp.0) else { return };
        let bar = self.bars[i].hwnd;
        let at = if wp.0 == 0 {
            let Some(pt) = cursor(bar) else { return };
            pt
        } else {
            super::point(lp)
        };
        let hit = self.bars[i].hit(at.0, at.1);
        // Our own menus and the tray open above Task View, which stays.
        if self.view_action.is_none() && active() && opens_in_view(press, hit) {
            if press == Press::Right {
                self.right_click(i, hit, at.0, at.1);
            } else {
                self.left_click(i, hit, true);
            }
            return;
        }
        let Some(target) = self.view_target(i, press, at) else {
            return;
        };
        self.close_view_flyout();
        self.start_view_action(i, press, target, at);
    }

    /// Closes Task View, then does `target`.
    pub(super) fn start_view_action(&mut self, i: usize, press: Press, target: Target, at: (i32, i32)) {
        let bar = self.bars[i].hwnd;
        // The last click counts: one made while Task View is still leaving
        // takes the place of the one before, and keeps waiting for it.
        if let Some(p) = self.view_action.as_mut().filter(|p| p.bar == bar) {
            (p.press, p.target, p.at) = (press, target, at);
            return;
        }
        self.cancel_view_action();
        // Our own dock may have taken the front from it already.
        let front = unsafe { GetForegroundWindow() };
        let last = HWND(VIEW.get() as *mut _);
        let chooser = if !is_view(front) && is_view(last) { last } else { front };
        if unsafe { SetTimer(Some(bar), ACTION_TIMER, 15, None) } == 0 {
            return;
        }
        self.view_action = Some(Pending {
            bar,
            chooser,
            press,
            target,
            at,
            start: super::buttons::now_ms(),
            escaped: false,
            refocused: false,
            left_at: None,
        });
        // The helper grants foreground permission for this click. Activate our
        // own bar first to dismiss Explorer, never the chosen app underneath it.
        unsafe {
            let _ = SetForegroundWindow(bar);
        }
    }

    pub(super) fn finish_view_action(&mut self, i: usize) {
        let bar = self.bars[i].hwnd;
        let Some(p) = self.view_action.as_mut().filter(|p| p.bar == bar) else {
            unsafe {
                let _ = KillTimer(Some(bar), ACTION_TIMER);
            }
            return;
        };
        let now = super::buttons::now_ms();
        let front = unsafe { GetForegroundWindow() };
        let chooser_shows = is_view(p.chooser);
        let in_front = front == p.chooser && chooser_shows;
        let blocked = front.is_invalid()
            || winwatch::class_of(front) == "ForegroundStaging"
            || chooser_shows;
        let stable_ms = if !in_front && !blocked {
            Some(now.saturating_sub(*p.left_at.get_or_insert(now)))
        } else {
            // Gone once and back in front: it was opened again.
            p.left_at.filter(|_| in_front).map(|at| now.saturating_sub(at))
        };
        let action = if !in_front && is_view(front) {
            Step::Cancel
        } else {
            step(Now {
                elapsed: now.saturating_sub(p.start),
                in_front,
                still_visible: blocked,
                ours_over_view: chooser_shows && front == p.bar,
                escaped: p.escaped,
                refocused: p.refocused,
                stable_ms,
            })
        };
        match action {
            Step::Wait => return,
            Step::Refocus => {
                p.refocused = true;
                let chooser = p.chooser;
                unsafe {
                    let _ = SetForegroundWindow(chooser);
                }
                return;
            }
            Step::Dismiss => {
                p.escaped = true;
                // Only if that same chooser still has the keyboard. Never
                // send Escape to the app that becomes active behind it.
                if unsafe { GetForegroundWindow() } == p.chooser {
                    crate::controls::system::send_keys(&[
                        windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE.0,
                    ]);
                }
                return;
            }
            Step::Cancel | Step::Deliver => {}
        }
        let Some(p) = self.view_action.take() else {
            return;
        };
        unsafe {
            let _ = KillTimer(Some(bar), ACTION_TIMER);
        }
        if action == Step::Deliver {
            self.deliver(i, p);
        } else {
            crate::log::debug("taskbar: a click in Task View was dropped");
        }
        self.refresh_hiding();
    }

    /// Does what the click asked for, if what it was on is still there.
    fn deliver(&mut self, i: usize, p: Pending) {
        let hit = match p.target {
            Target::Menu(MenuCmd::Open(ref key)) => {
                // As on the dock: the app comes forward, never minimises.
                let only = self.bar_groups(i).iter().find(|g| g.key == *key).and_then(|g| match g.windows.as_slice() {
                    [only] => Some(*only),
                    _ => None,
                });
                match only {
                    Some(w) => winwatch::activate(w),
                    None => self.run_menu(i, MenuCmd::Open(key.clone())),
                }
                return;
            }
            Target::Menu(cmd) => return self.run_menu(i, cmd),
            Target::Hidden(id) => {
                let icon = self.tray_view.more.iter().find(|icon| icon.id == id).cloned();
                if let Some(icon) = icon {
                    let msg = if p.press == Press::Right { WM_RBUTTONUP } else { WM_LBUTTONUP };
                    self.tray_click(i, &icon, msg);
                }
                return;
            }
            Target::App(ref key) => self
                .bar_groups(i)
                .iter()
                .position(|g| g.key == *key)
                .map(BarHit::Task),
            Target::Tray(id) => self
                .tray_view
                .shown
                .iter()
                .position(|icon| icon.id == id)
                .map(BarHit::Tray),
            Target::Button(hit) => Some(hit),
            Target::Dock => None,
        };
        // An app or icon that has gone has no menu, and the dock's own isn't
        // what was asked for.
        if hit.is_none() && !matches!(p.target, Target::Dock) {
            return;
        }
        self.close_peek();
        match p.press {
            Press::Left => self.left_click(i, hit, true),
            Press::Middle => self.middle_click(i, hit),
            Press::Right => self.right_click(i, hit, p.at.0, p.at.1),
        }
    }
}

/// A separate, signed, fixed-path application. Its absence is normal.
pub(super) fn start_lens() {
    crate::net::spawn("dock lens", || {
        use windows::Win32::UI::Shell::{
            SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
        };
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE;
        use windows::core::{HSTRING, PCWSTR, w};
        let Some(root) = super::pins::known_folder("{6D809377-6AF0-444B-8957-A3773F02200E}") else {
            return;
        };
        let dir = std::path::PathBuf::from(root).join("PixelPerch Dock Lens");
        let exe = dir.join("PixelPerchDockLens.exe");
        if !exe.is_file() {
            return;
        }
        let cwd = HSTRING::from(dir.as_os_str());
        let path = HSTRING::from(exe.as_os_str());
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
            lpVerb: w!("open"),
            lpFile: PCWSTR(path.as_ptr()),
            lpDirectory: PCWSTR(cwd.as_ptr()),
            nShow: SW_SHOWNOACTIVATE.0,
            ..Default::default()
        };
        if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
            crate::log::debug(&format!("dock lens unavailable: {e}"));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::taskbar::hide::{Cover, Hiding, Place};

    #[test]
    fn mirror_highlight_moves_without_a_popup_and_resets_outside() {
        let a = Pointer::on_button(Some(BarHit::Task(0)), false);
        assert_ne!(a, Pointer::default());
        assert_eq!(a, Pointer::on_button(Some(BarHit::Task(0)), false));
        assert_ne!(a, Pointer::on_button(Some(BarHit::Task(1)), false));
        assert_ne!(a, Pointer::on_button(Some(BarHit::Task(0)), true));
        assert!(Pointer::on_button(Some(BarHit::Chevron), true).down);
        assert_eq!(Pointer::default(), Pointer::on_button(None, true));
    }

    const ASKED: Now = Now {
        elapsed: 0,
        in_front: true,
        still_visible: true,
        ours_over_view: false,
        escaped: false,
        refocused: false,
        stable_ms: None,
    };
    /// Task View lost the front to the dock but still shows.
    const LINGERS: Now = Now { in_front: false, ours_over_view: true, ..ASKED };
    const GONE: Now = Now { in_front: false, still_visible: false, ..ASKED };

    #[test]
    fn click_waits_for_task_view_to_leave_and_dismisses_at_most_once() {
        assert_eq!(step(Now { elapsed: 15, ..ASKED }), Step::Wait);
        assert_eq!(step(Now { elapsed: 72, ..ASKED }), Step::Dismiss);
        assert_eq!(step(Now { elapsed: 130, escaped: true, ..ASKED }), Step::Wait);
        assert_eq!(step(Now { elapsed: 176, escaped: true, ..LINGERS }), Step::Wait);
        assert_eq!(step(Now { elapsed: 210, stable_ms: Some(12), ..GONE }), Step::Wait);
        assert_eq!(step(Now { elapsed: 260, stable_ms: Some(62), ..GONE }), Step::Deliver);
    }

    #[test]
    fn task_view_that_lingers_without_the_keyboard_gets_it_back_once() {
        assert_eq!(step(Now { elapsed: 200, ..LINGERS }), Step::Wait);
        assert_eq!(step(Now { elapsed: 260, ..LINGERS }), Step::Refocus);
        assert_eq!(step(Now { elapsed: 275, refocused: true, ..ASKED }), Step::Dismiss);
        assert_eq!(step(Now { elapsed: 300, refocused: true, ..LINGERS }), Step::Wait);
        // Explorer's stand-in is in front, not the dock: nothing to give back.
        assert_eq!(step(Now { elapsed: 300, ours_over_view: false, ..LINGERS }), Step::Wait);
    }

    #[test]
    fn a_slow_task_view_does_not_lose_the_click_but_a_stale_one_is_dropped() {
        assert_eq!(step(Now { elapsed: 1100, escaped: true, ..ASKED }), Step::Deliver);
        assert_eq!(step(Now { elapsed: 1100, ..LINGERS }), Step::Deliver);
        assert_eq!(step(Now { elapsed: 2500, ..LINGERS }), Step::Cancel);
    }

    #[test]
    fn reopened_task_view_cancels_the_click() {
        assert_eq!(step(Now { elapsed: 160, stable_ms: Some(10), ..ASKED }), Step::Cancel);
        assert_eq!(step(Now { elapsed: 1200, stable_ms: Some(10), ..ASKED }), Step::Cancel);
    }

    #[test]
    fn the_folded_dock_waits_for_the_mirror_but_not_forever() {
        assert!(!opens_now(120, false));
        assert!(opens_now(120, true));
        // Dock Lens waits 270 ms for the desktops to slide into place.
        assert!(!opens_now(400, false));
        assert!(opens_now(800, false));
    }

    #[test]
    fn only_alt_without_win_is_alt_tab() {
        assert!(is_alt_tab(true, false));
        assert!(!is_alt_tab(false, true));
        assert!(!is_alt_tab(true, true));
        // Opened by a touchpad gesture or a button: Task View.
        assert!(!is_alt_tab(false, false));
    }

    #[test]
    fn our_own_menus_and_the_tray_open_without_leaving_task_view() {
        assert!(opens_in_view(Press::Right, Some(BarHit::Task(0))));
        assert!(opens_in_view(Press::Right, None));
        assert!(opens_in_view(Press::Left, Some(BarHit::Chevron)));
        // Other programs' menus and windows would lie under Task View.
        assert!(!opens_in_view(Press::Right, Some(BarHit::Tray(0))));
        assert!(!opens_in_view(Press::Right, Some(BarHit::Start)));
        assert!(!opens_in_view(Press::Left, Some(BarHit::Task(0))));
        assert!(!opens_in_view(Press::Middle, Some(BarHit::Task(0))));
    }

    #[test]
    fn dock_lens_names_the_mouse_button() {
        assert_eq!(Press::of(1), Some(Press::Left));
        assert_eq!(Press::of(2), Some(Press::Right));
        assert_eq!(Press::of(3), Some(Press::Middle));
        assert_eq!(Press::of(4), None);
    }

    #[test]
    fn explorer_windows_and_small_shell_popups_do_not_open_the_dock() {
        assert!(!matches_view("CabinetWClass", "", true));
        assert!(!matches_view("XamlExplorerHostIslandWindow", "", false));
        assert!(!matches_view("WorkerW", "", true));
        assert!(matches_view("MultitaskingViewFrame", "", true));
        assert!(matches_view(
            "XamlExplorerHostIslandWindow",
            "MultitaskingView",
            true
        ));
        assert!(matches_view(
            "Windows.UI.Core.CoreWindow",
            "MultitaskingView",
            true
        ));
    }

    #[test]
    fn win_tab_temporarily_opens_the_dock_and_respects_the_new_desktop() {
        for cover in [Cover::Clear, Cover::Window, Cover::Fullscreen] {
            let state = Hiding::default().set_cover(cover, false);
            let open = state.set_panel(true, false);
            assert_eq!(open.place(), Place::Out);
            assert!(!open.watching());
            assert_eq!(open.set_panel(false, false).place(), state.place());
            assert_eq!(
                open.set_cover(Cover::Window, false)
                    .set_panel(false, false)
                    .place(),
                Place::Tucked
            );
        }
    }
}
