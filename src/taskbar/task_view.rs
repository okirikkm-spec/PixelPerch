//! Track the Explorer window used by Win+Tab, without registering a hotkey.
use super::{BarHit, Host, tray::parse::TrayId, tuck, winwatch};
use std::cell::Cell;
use windows::Win32::Foundation::{CloseHandle, HLOCAL, HWND, LocalFree};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::{
    GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetShellWindow, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetForegroundWindow, SetTimer};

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

// A redraw while Explorer is leaving Task View can change button indices.
enum Target {
    App(String),
    Tray(TrayId),
    Button(BarHit),
}

pub(super) struct Pending {
    pub bar: HWND,
    chooser: HWND,
    target: Target,
    start: u64,
    escaped: bool,
    left_at: Option<u64>,
}

#[derive(PartialEq, Debug)]
enum Step {
    Wait,
    Dismiss,
    Deliver,
    Cancel,
}

fn step(
    elapsed: u64,
    in_front: bool,
    still_visible: bool,
    escaped: bool,
    stable_ms: Option<u64>,
) -> Step {
    if elapsed >= 1100 {
        return Step::Cancel;
    }
    if in_front {
        if stable_ms.is_some() {
            return Step::Cancel;
        }
        if elapsed >= 65 && !escaped {
            return Step::Dismiss;
        }
    } else if !still_visible && stable_ms.is_some_and(|ms| ms >= 48) {
        return Step::Deliver;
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

    pub(super) fn queue_view_action(&mut self, i: usize, wp: WPARAM, lp: LPARAM) {
        let chooser = unsafe { GetForegroundWindow() };
        if !is_view(chooser) || self.view_action.is_some() {
            return;
        }
        let bar = self.bars[i].hwnd;
        let (x, y) = match wp.0 {
            1 => super::point(lp),
            0 => {
                let Some(pt) = cursor(bar) else { return };
                pt
            }
            _ => return,
        };
        let Some(hit) = self.bars[i].hit(x, y) else {
            return;
        };
        let target = match hit {
            BarHit::Task(n) => {
                let Some(g) = self.bar_groups(i).into_iter().nth(n) else {
                    return;
                };
                Target::App(g.key)
            }
            BarHit::Tray(n) => {
                let Some(icon) = self.tray_view.shown.get(n) else {
                    return;
                };
                Target::Tray(icon.id)
            }
            other => Target::Button(other),
        };
        if unsafe { SetTimer(Some(bar), ACTION_TIMER, 15, None) } == 0 {
            return;
        }
        self.view_action = Some(Pending {
            bar,
            chooser,
            target,
            start: super::buttons::now_ms(),
            escaped: false,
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
        let in_front = front == p.chooser && is_view(front);
        let blocked = front.is_invalid()
            || winwatch::class_of(front) == "ForegroundStaging"
            || is_view(p.chooser);
        let stable_ms = if !in_front && !blocked {
            Some(now.saturating_sub(*p.left_at.get_or_insert(now)))
        } else {
            None
        };
        let action = if (!in_front && is_view(front)) || (in_front && p.left_at.is_some()) {
            Step::Cancel
        } else {
            step(
                now.saturating_sub(p.start),
                in_front,
                blocked,
                p.escaped,
                stable_ms,
            )
        };
        match action {
            Step::Wait => return,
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
            let hit = match p.target {
                Target::App(key) => self
                    .bar_groups(i)
                    .iter()
                    .position(|g| g.key == key)
                    .map(BarHit::Task),
                Target::Tray(id) => self
                    .tray_view
                    .shown
                    .iter()
                    .position(|icon| icon.id == id)
                    .map(BarHit::Tray),
                Target::Button(hit) => Some(hit),
            };
            self.close_peek();
            self.left_click(i, hit, true);
        }
        self.refresh_hiding();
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

    #[test]
    fn click_waits_for_task_view_to_leave_and_dismisses_at_most_once() {
        assert_eq!(step(15, true, true, false, None), Step::Wait);
        assert_eq!(step(72, true, true, false, None), Step::Dismiss);
        assert_eq!(step(130, true, true, true, None), Step::Wait);
        assert_eq!(step(176, false, true, true, None), Step::Wait);
        assert_eq!(step(210, false, false, true, Some(12)), Step::Wait);
        assert_eq!(step(260, false, false, true, Some(62)), Step::Deliver);
        assert_eq!(step(120, false, false, false, Some(58)), Step::Deliver);
    }

    #[test]
    fn expired_or_reopened_task_view_cancels_the_click() {
        assert_eq!(step(1100, true, true, true, None), Step::Cancel);
        assert_eq!(step(160, true, true, true, Some(10)), Step::Cancel);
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
