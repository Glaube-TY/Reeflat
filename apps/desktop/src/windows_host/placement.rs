use reeflat_core::workspace::{ApplicationSettings, Rectangle, WindowGeometry};
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
        MonitorFromPoint, MonitorFromWindow,
    },
    UI::HiDpi::GetDpiForWindow,
    UI::Shell::{
        ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETAUTOHIDEBAREX, APPBARDATA, SHAppBarMessage,
    },
    UI::WindowsAndMessaging::{
        GetWindowRect, IsIconic, IsWindowVisible, IsZoomed, MINMAXINFO, SW_MAXIMIZE, SW_RESTORE,
        SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow,
    },
};

static PENDING_BACKGROUND_MAXIMIZE: AtomicUsize = AtomicUsize::new(0);

pub(super) fn resume_background_maximize(window: HWND) {
    if PENDING_BACKGROUND_MAXIMIZE
        .compare_exchange(window.0 as usize, 0, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        unsafe {
            let _ = ShowWindow(window, SW_MAXIMIZE);
        }
    }
}

pub(super) struct WindowPlacement {
    geometry: Option<WindowGeometry>,
}

fn rectangle(bounds: RECT) -> Option<Rectangle> {
    let width = i64::from(bounds.right) - i64::from(bounds.left);
    let height = i64::from(bounds.bottom) - i64::from(bounds.top);
    (width > 0 && height > 0).then_some(Rectangle {
        x: bounds.left,
        y: bounds.top,
        width,
        height,
    })
}

fn top_left(bounds: Rectangle) -> POINT {
    POINT {
        x: bounds.x,
        y: bounds.y,
    }
}

fn workspace(point: POINT) -> Option<Rectangle> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY);
        GetMonitorInfoW(monitor, &mut info).ok().ok()?;
    }
    rectangle(info.rcWork)
}

fn monitor_info(window: HWND) -> Option<MONITORINFO> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetMonitorInfoW(
            MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
            &mut info,
        )
        .ok()
        .ok()?;
    }
    Some(info)
}

fn maximize_area(monitor: RECT, mut work: RECT, hidden: impl Fn(u32) -> bool) -> RECT {
    if work.left == monitor.left && hidden(ABE_LEFT) {
        work.left += 1;
    }
    if work.top == monitor.top && hidden(ABE_TOP) {
        work.top += 1;
    }
    if work.right == monitor.right && hidden(ABE_RIGHT) {
        work.right -= 1;
    }
    if work.bottom == monitor.bottom && hidden(ABE_BOTTOM) {
        work.bottom -= 1;
    }
    work
}

fn maximized_bounds(window: HWND) -> Option<(RECT, RECT)> {
    let info = monitor_info(window)?;
    let work = maximize_area(info.rcMonitor, info.rcWork, |edge| {
        let mut bar = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            uEdge: edge,
            rc: info.rcMonitor,
            ..Default::default()
        };
        unsafe { SHAppBarMessage(ABM_GETAUTOHIDEBAREX, &mut bar) != 0 }
    });
    Some((info.rcMonitor, work))
}

fn configure_maximize(limits: &mut MINMAXINFO, monitor: RECT, work: RECT) {
    limits.ptMaxPosition = POINT {
        x: work.left - monitor.left,
        y: work.top - monitor.top,
    };
    limits.ptMaxSize = POINT {
        x: work.right - work.left,
        y: work.bottom - work.top,
    };
}

fn minimum_size(dpi: u32) -> POINT {
    let scale = |logical: u32| (logical * dpi.max(96)).div_ceil(96) as i32;
    POINT {
        x: scale(760),
        y: scale(540),
    }
}

fn window_minimum(window: HWND) -> POINT {
    minimum_size(unsafe { GetDpiForWindow(window) })
}

pub(super) fn track_limits(window: HWND, limits: &mut MINMAXINFO) {
    limits.ptMinTrackSize = window_minimum(window);
    if let Some((monitor, work)) = maximized_bounds(window) {
        configure_maximize(limits, monitor, work);
    }
}

pub(super) fn fullscreen(window: HWND) -> bool {
    let mut frame = RECT::default();
    unsafe {
        !IsZoomed(window).as_bool()
            && !IsIconic(window).as_bool()
            && GetWindowRect(window, &mut frame).is_ok()
            && monitor_info(window).is_some_and(|info| frame == info.rcMonitor)
    }
}

fn clamp_bounds(
    preferred: Option<Rectangle>,
    work: Rectangle,
    center: bool,
    minimum: POINT,
) -> Rectangle {
    let width = preferred
        .map_or(1280, |value| value.width)
        .min(work.width)
        .max(i64::from(minimum.x));
    let height = preferred
        .map_or(800, |value| value.height)
        .min(work.height)
        .max(i64::from(minimum.y));
    let axis = |preferred: Option<i32>, start: i32, room: i64| {
        let room = room.max(0);
        let start = i64::from(start);
        preferred
            .filter(|_| !center)
            .map_or(start + room / 2, i64::from)
            .clamp(start, start + room) as i32
    };
    Rectangle {
        x: axis(preferred.map(|value| value.x), work.x, work.width - width),
        y: axis(preferred.map(|value| value.y), work.y, work.height - height),
        width,
        height,
    }
}

fn position(window: HWND, bounds: Rectangle) -> bool {
    unsafe {
        SetWindowPos(
            window,
            None,
            bounds.x,
            bounds.y,
            bounds.width as i32,
            bounds.height as i32,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
        .is_ok()
    }
}

fn outer(window: HWND) -> Option<Rectangle> {
    let mut bounds = RECT::default();
    unsafe { GetWindowRect(window, &mut bounds).ok()? };
    rectangle(bounds)
}

impl WindowPlacement {
    pub(super) fn prepare(window: HWND, profile: &Path) -> Self {
        let saved = ApplicationSettings::open(profile)
            .and_then(|settings| settings.geometry(None))
            .ok()
            .flatten();
        let point = saved
            .map(|state| top_left(state.bounds))
            .unwrap_or_default();
        let geometry = workspace(point).and_then(|work_area| {
            let x = i64::from(point.x) - i64::from(work_area.x);
            let y = i64::from(point.y) - i64::from(work_area.y);
            let center = x < 0 || y < 0 || x >= work_area.width || y >= work_area.height;
            let bounds = clamp_bounds(
                saved.map(|state| state.bounds),
                work_area,
                center,
                window_minimum(window),
            );
            position(window, bounds).then_some(WindowGeometry {
                format: 1,
                bounds,
                work_area,
                maximized: saved.is_some_and(|state| state.maximized),
            })
        });
        Self { geometry }
    }

    pub(super) fn observe(&mut self, window: HWND) -> bool {
        if PENDING_BACKGROUND_MAXIMIZE.load(Ordering::Acquire) == window.0 as usize {
            return false;
        }
        unsafe {
            if IsIconic(window).as_bool() || !IsWindowVisible(window).as_bool() {
                return false;
            }
            let maximized = IsZoomed(window).as_bool();
            let minimum = window_minimum(window);
            let was_maximized = self.geometry.is_some_and(|state| state.maximized);
            if maximized {
                if let Some(state) = &mut self.geometry {
                    state.maximized = true;
                }
            } else if let Some(bounds) = outer(window)
                && let Some(work_area) = workspace(top_left(bounds))
                && bounds.width >= i64::from(minimum.x)
                && bounds.height >= i64::from(minimum.y)
            {
                self.geometry = Some(WindowGeometry {
                    format: 1,
                    bounds,
                    work_area,
                    maximized: false,
                });
            }
            maximized != was_maximized
        }
    }

    pub(super) fn show_in_background(&self, window: HWND) -> windows::core::Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::{
            HWND_BOTTOM, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
        };
        if self.geometry.is_some_and(|state| state.maximized) {
            PENDING_BACKGROUND_MAXIMIZE.store(window.0 as usize, Ordering::Release);
        }
        unsafe {
            SetWindowPos(
                window,
                Some(HWND_BOTTOM),
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            )
        }
    }

    pub(super) fn show(&self, window: HWND) {
        unsafe {
            if IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() {
                return;
            }
            let mode = if IsZoomed(window).as_bool()
                || self.geometry.is_some_and(|state| state.maximized)
            {
                SW_MAXIMIZE
            } else if IsIconic(window).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            let _ = ShowWindow(window, mode);
        }
    }

    pub(super) fn refit(&self, window: HWND) {
        unsafe {
            if IsIconic(window).as_bool() {
                return;
            }
            if IsZoomed(window).as_bool() {
                if let Some((_, target)) = maximized_bounds(window)
                    && let Some(bounds) = rectangle(target)
                    && outer(window).is_some_and(|actual| {
                        (actual.x, actual.y, actual.width, actual.height)
                            != (bounds.x, bounds.y, bounds.width, bounds.height)
                    })
                {
                    position(window, bounds);
                }
                return;
            }
        }
        if let Some(bounds) = outer(window)
            && let Some(work) = workspace(top_left(bounds))
        {
            let fitted = clamp_bounds(Some(bounds), work, false, window_minimum(window));
            if (fitted.x, fitted.y, fitted.width, fitted.height)
                != (bounds.x, bounds.y, bounds.width, bounds.height)
            {
                position(window, fitted);
            }
        }
    }

    pub(super) fn save(&self, profile: &Path) {
        if let Some(state) = self.geometry {
            let _ = ApplicationSettings::open(profile)
                .and_then(|settings| settings.geometry(Some(state)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maximize_uses_each_monitors_current_work_area_without_changing_restore_or_track_limits() {
        for (x, y, width, height, inset) in [
            (0, 0, 3840, 2160, [141, 0, 0, 0]),
            (-2560, -240, 2560, 1440, [0, 67, 0, 0]),
            (1920, 300, 1920, 1080, [0, 0, 45, 0]),
            (0, -1200, 1600, 1200, [0, 0, 0, 44]),
        ] {
            let monitor = RECT {
                left: x,
                top: y,
                right: x + width,
                bottom: y + height,
            };
            let work = RECT {
                left: x + inset[0],
                top: y + inset[1],
                right: x + width - inset[2],
                bottom: y + height - inset[3],
            };
            let mut limits = MINMAXINFO {
                ptMinTrackSize: POINT { x: 200, y: 160 },
                ..Default::default()
            };
            configure_maximize(
                &mut limits,
                monitor,
                maximize_area(monitor, work, |_| false),
            );
            assert_eq!(
                (limits.ptMaxPosition.x, limits.ptMaxPosition.y),
                (inset[0], inset[1])
            );
            assert_eq!(
                (limits.ptMaxSize.x, limits.ptMaxSize.y),
                (width - inset[0] - inset[2], height - inset[1] - inset[3])
            );
            assert_eq!(
                (limits.ptMinTrackSize.x, limits.ptMinTrackSize.y),
                (200, 160)
            );
        }
    }

    #[test]
    fn automatic_bars_reserve_only_the_unreserved_reveal_edge() {
        let m = RECT {
            left: -1400,
            top: 100,
            right: 0,
            bottom: 1000,
        };
        for (edge, expected) in [
            (
                ABE_LEFT,
                RECT {
                    left: m.left + 1,
                    ..m
                },
            ),
            (
                ABE_TOP,
                RECT {
                    top: m.top + 1,
                    ..m
                },
            ),
            (
                ABE_RIGHT,
                RECT {
                    right: m.right - 1,
                    ..m
                },
            ),
            (
                ABE_BOTTOM,
                RECT {
                    bottom: m.bottom - 1,
                    ..m
                },
            ),
        ] {
            assert_eq!(maximize_area(m, m, |value| value == edge), expected);
            assert_eq!(maximize_area(m, expected, |value| value == edge), expected);
        }
    }

    #[test]
    fn minimum_tracks_dpi_and_repairs_small_saved_windows() {
        let work = Rectangle {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let tiny = Rectangle {
            width: 1,
            height: 1,
            ..work
        };
        for (dpi, width, height) in [
            (96, 760, 540),
            (120, 950, 675),
            (144, 1140, 810),
            (192, 1520, 1080),
        ] {
            let fitted = clamp_bounds(Some(tiny), work, false, minimum_size(dpi));
            assert_eq!((fitted.width, fitted.height), (width, height));
        }
    }

    #[test]
    fn ordinary_bounds_survive_on_a_monitor_with_negative_coordinates() {
        let display = Rectangle {
            x: -1600,
            y: -80,
            width: 1600,
            height: 970,
        };
        let ordinary = Rectangle {
            x: -1430,
            y: 42,
            width: 970,
            height: 680,
        };
        let actual = clamp_bounds(Some(ordinary), display, false, minimum_size(96));
        assert_eq!(
            (actual.x, actual.y, actual.width, actual.height),
            (-1430, 42, 970, 680)
        );
    }

    #[test]
    fn missing_monitor_centers_the_old_dimensions_in_the_available_space() {
        let display = Rectangle {
            x: 0,
            y: 38,
            width: 800,
            height: 637,
        };
        let previous = Rectangle {
            x: 1700,
            y: -300,
            width: 640,
            height: 500,
        };
        let result = clamp_bounds(Some(previous), display, true, minimum_size(96));
        assert_eq!(
            (result.x, result.y, result.width, result.height),
            (20, 86, 760, 540)
        );
        let default = clamp_bounds(None, display, false, minimum_size(96));
        assert_eq!(
            (default.x, default.y, default.width, default.height),
            (0, 38, 800, 637)
        );
    }
}
