use reeflat_core::workspace::{ApplicationSettings, Rectangle, WindowGeometry};
use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
        MonitorFromPoint, MonitorFromWindow,
    },
    UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
    UI::Shell::{
        ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETAUTOHIDEBAREX, APPBARDATA, SHAppBarMessage,
    },
    UI::WindowsAndMessaging::{
        GetClientRect, GetWindowRect, IsIconic, IsWindowVisible, IsZoomed, MINMAXINFO,
        SM_CXPADDEDBORDER, SM_CXSIZEFRAME, SM_CYSIZEFRAME, SW_MAXIMIZE, SW_RESTORE, SW_SHOW,
        SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow,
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

#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientSize {
    width: u32,
    height: u32,
}

struct WorkbenchLimits {
    minimum: ClientSize,
    zoom: u32,
}

static WORKBENCH: Mutex<WorkbenchLimits> = Mutex::new(WorkbenchLimits {
    minimum: ClientSize {
        width: 0,
        height: 0,
    },
    zoom: 100,
});

pub(super) fn set_zoom(scale: f32) {
    WORKBENCH.lock().unwrap().zoom = (scale * 100.0).round() as u32;
}

pub(super) fn clear_minimum() {
    WORKBENCH.lock().unwrap().minimum = ClientSize::default();
}

fn client_limits(
    request: ClientSize,
    dpi: u32,
    zoom: u32,
    frame: POINT,
    work: Rectangle,
) -> (POINT, ClientSize) {
    const UNIT: u64 = 96 * 100;
    let shell = minimum_size(dpi);
    let scale = u64::from(dpi.max(96)) * u64::from(zoom.max(1));
    let axis = |logical: u32, floor: i32, border: i32, room: i64| {
        let room = room.min(i64::from(i32::MAX)) as u64;
        let border = border as u64;
        let physical = (u64::from(logical) * scale).div_ceil(UNIT) + border;
        let limit = physical.max(floor as u64).min(room) as i32;
        let available = (room.saturating_sub(border) * UNIT / scale) as u32;
        (limit, available)
    };
    let (x, width) = axis(request.width, shell.x, frame.x, work.width);
    let (y, height) = axis(request.height, shell.y, frame.y, work.height);
    (POINT { x, y }, ClientSize { width, height })
}

fn monitor_work(window: HWND) -> Option<Rectangle> {
    monitor_info(window).and_then(|info| rectangle(info.rcWork))
}

fn restore_frame(window: HWND, dpi: u32) -> POINT {
    unsafe {
        let mut client = RECT::default();
        if !IsZoomed(window).as_bool()
            && !IsIconic(window).as_bool()
            && let Some(bounds) = outer(window)
            && GetClientRect(window, &mut client).is_ok()
            && let Some(area) = rectangle(client)
            && bounds.width >= area.width
            && bounds.height >= area.height
        {
            return POINT {
                x: (bounds.width - area.width) as i32,
                y: (bounds.height - area.height) as i32,
            };
        }
        let padding = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
        POINT {
            x: (GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + padding) * 2,
            y: GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + padding,
        }
    }
}

fn window_limits(window: HWND, work: Rectangle) -> (POINT, ClientSize) {
    let dpi = unsafe { GetDpiForWindow(window) }.max(96);
    let frame = restore_frame(window, dpi);
    let active = WORKBENCH.lock().unwrap();
    client_limits(active.minimum, dpi, active.zoom, frame, work)
}

pub(super) fn request_minimum(parent: usize, surface: usize, call: super::HostCall) {
    let Some(request) = call
        .data()
        .as_str()
        .filter(|text| text.len() <= 128 && text.trim_start().starts_with('{'))
        .and_then(|text| serde_json::from_str::<ClientSize>(text).ok())
    else {
        return call.reject("invalid_argument");
    };
    let window = HWND(parent as *mut _);
    let Some(work) = monitor_work(window) else {
        return call.reject("capability_unavailable");
    };
    {
        let mut active = WORKBENCH.lock().unwrap();
        if surface != super::PRIMARY_SURFACE.load(Ordering::Acquire) {
            drop(active);
            return call.reject("capability_unavailable");
        }
        active.minimum = request;
    }
    let (_, available) = window_limits(window, work);
    super::notify(super::RESIZE);
    let limited = request.width > available.width || request.height > available.height;
    let reply = serde_json::json!({
        "width": available.width, "height": available.height, "limited": limited
    });
    call.resolve(reply.to_string().into());
}

pub(super) fn track_limits(window: HWND, limits: &mut MINMAXINFO) {
    if let Some((monitor, work)) = maximized_bounds(window) {
        if let Some(area) = rectangle(work) {
            limits.ptMinTrackSize = window_limits(window, area).0;
        }
        configure_maximize(limits, monitor, work);
    } else {
        limits.ptMinTrackSize = minimum_size(unsafe { GetDpiForWindow(window) });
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
        .max(i64::from(minimum.x))
        .min(work.width);
    let height = preferred
        .map_or(800, |value| value.height)
        .max(i64::from(minimum.y))
        .min(work.height);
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
                window_limits(window, work_area).0,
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
            let was_maximized = self.geometry.is_some_and(|state| state.maximized);
            if maximized {
                if let Some(state) = &mut self.geometry {
                    state.maximized = true;
                }
            } else if let Some(mut bounds) = outer(window)
                && let Some(work_area) = monitor_work(window)
            {
                let minimum = window_limits(window, work_area).0;
                if bounds.width < i64::from(minimum.x) || bounds.height < i64::from(minimum.y) {
                    bounds = clamp_bounds(Some(bounds), work_area, false, minimum);
                    if !position(window, bounds) {
                        return false;
                    }
                }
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
            && let Some(work) = monitor_work(window)
        {
            let fitted = clamp_bounds(Some(bounds), work, false, window_limits(window, work).0);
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
    fn workbench_minimum_counts_zoom_and_only_the_three_native_edges() {
        let work = Rectangle {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let request = ClientSize {
            width: 899,
            height: 549,
        };
        let frame = POINT { x: 24, y: 12 };
        let (limit, available) = client_limits(request, 144, 125, frame, work);
        assert_eq!((limit.x, limit.y), (1710, 1042));
        assert_eq!((available.width, available.height), (1011, 569));
        let released = client_limits(ClientSize::default(), 144, 125, frame, work).0;
        assert_eq!((released.x, released.y), (1140, 810));
    }

    #[test]
    fn oversize_minimum_never_strands_a_window_on_a_small_monitor() {
        let work = Rectangle {
            x: 12,
            y: 0,
            width: 640,
            height: 480,
        };
        let request = ClientSize {
            width: u32::MAX,
            height: 700,
        };
        let frame = POINT { x: 16, y: 8 };
        let (limit, available) = client_limits(request, 96, 100, frame, work);
        assert_eq!((limit.x, limit.y), (640, 480));
        assert_eq!((available.width, available.height), (624, 472));
        let fitted = clamp_bounds(None, work, true, minimum_size(96));
        assert_eq!((fitted.width, fitted.height), (640, 480));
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
