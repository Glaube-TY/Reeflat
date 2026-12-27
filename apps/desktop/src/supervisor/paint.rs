use super::*;
use crate::theme::*;
use windows_sys::Win32::UI::{
    Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
    Controls::{ODS_FOCUS, ODS_SELECTED},
};
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Appearance {
    pub(super) dark: bool,
    pub(super) contrast: bool,
}

impl Appearance {
    pub(super) fn system() -> Self {
        let mut high = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                high.cbSize,
                (&mut high as *mut HIGHCONTRASTW).cast(),
                0,
            )
        };
        Self {
            dark: system_dark(),
            contrast: ok == 0 || high.dwFlags & HCF_HIGHCONTRASTON != 0,
        }
    }
    fn tone(self, light: u32, dark: u32) -> u32 {
        if self.dark { dark } else { light }
    }
    pub(super) fn style(self) -> u32 {
        if self.contrast {
            BS_PUSHBUTTON as u32
        } else {
            BS_OWNERDRAW as u32
        }
    }
    fn canvas(self) -> u32 {
        if self.contrast {
            unsafe { GetSysColor(COLOR_WINDOW) }
        } else {
            self.tone(LIGHT_CANVAS, DARK_CANVAS)
        }
    }
    pub(super) fn text(self, muted: bool) -> u32 {
        if self.contrast {
            unsafe { GetSysColor(COLOR_WINDOWTEXT) }
        } else if muted {
            self.tone(LIGHT_SECONDARY, DARK_SECONDARY)
        } else {
            self.tone(LIGHT_TEXT, DARK_TEXT)
        }
    }
}

impl Screen {
    pub(super) fn refresh(&self) {
        let next = Appearance::system();
        if self.appearance.replace(next) == next && !next.contrast {
            return;
        }
        unsafe {
            for button in self.buttons {
                SendMessageW(button, BM_SETSTYLE, next.style() as usize, 1);
            }
            RedrawWindow(
                self.window,
                null(),
                null_mut(),
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
            );
        }
    }
    pub(super) fn background(&self, dc: HDC) -> HBRUSH {
        unsafe {
            let mode = self.appearance.get();
            if mode.contrast {
                return GetSysColorBrush(COLOR_WINDOW);
            }
            SetDCBrushColor(dc, mode.canvas());
            GetStockObject(DC_BRUSH)
        }
    }

    pub(super) fn draw(&self, item: &DRAWITEMSTRUCT) -> bool {
        let mode = self.appearance.get();
        let dc = item.hDC;
        let mut area = item.rcItem;
        if item.hwndItem == self.bar {
            unsafe {
                let (track, fill) = if mode.contrast {
                    (
                        GetSysColorBrush(COLOR_WINDOWTEXT),
                        GetSysColorBrush(COLOR_HIGHLIGHT),
                    )
                } else {
                    SetDCBrushColor(dc, mode.tone(LIGHT_BORDER, DARK_BORDER));
                    (GetStockObject(DC_BRUSH), GetStockObject(DC_BRUSH))
                };
                FillRect(dc, &area, track);
                area.right = area.right * self.progress.get() / 7;
                if !mode.contrast {
                    SetDCBrushColor(dc, mode.tone(LIGHT_PRIMARY, DARK_PRIMARY));
                }
                FillRect(dc, &area, fill);
            }
            return true;
        }
        let Some(index) = self.buttons.iter().position(|b| *b == item.hwndItem) else {
            return false;
        };
        if mode.contrast {
            return false;
        }
        let active = item.itemState & ODS_SELECTED != 0;
        let hover = self.hovered.get() == item.hwndItem;
        let weak = index == 3;
        let primary = index == 0 || (index == 1 && self.commands.get().actions[0].is_empty());
        let tone = |light, dark| mode.tone(light, dark);
        let fill = match (primary, active, hover) {
            (true, true, _) => tone(LIGHT_PRESSED, DARK_PRESSED),
            (true, _, true) => tone(LIGHT_HOVER, DARK_HOVER),
            (true, _, _) => tone(LIGHT_PRIMARY, DARK_PRIMARY),
            (_, true, _) => tone(LIGHT_SELECTED, DARK_SELECTED),
            (_, _, true) => tone(LIGHT_HOT, DARK_HOT),
            _ if weak => mode.canvas(),
            _ => tone(LIGHT_SURFACE, DARK_SURFACE),
        };
        let edge = if primary || weak {
            fill
        } else {
            tone(LIGHT_OUTLINE, DARK_OUTLINE)
        };
        let ink = if primary {
            tone(LIGHT_ON_PRIMARY, DARK_ON_PRIMARY)
        } else {
            mode.text(weak && !hover)
        };
        let radius = scaled(14, self.scale.get());
        unsafe {
            let saved = SaveDC(dc);
            FillRect(dc, &area, self.background(dc));
            SelectObject(dc, GetStockObject(DC_PEN));
            if self.keyboard.get() && item.itemState & ODS_FOCUS != 0 {
                SelectObject(dc, GetStockObject(NULL_BRUSH));
                SetDCPenColor(dc, tone(LIGHT_FOCUS, DARK_FOCUS));
                RoundRect(
                    dc,
                    area.left,
                    area.top,
                    area.right,
                    area.bottom,
                    radius + 4,
                    radius + 4,
                );
            }
            let inset = scaled(3, self.scale.get());
            InflateRect(&mut area, -inset, -inset);
            SelectObject(dc, GetStockObject(DC_BRUSH));
            SetDCPenColor(dc, edge);
            SetDCBrushColor(dc, fill);
            RoundRect(
                dc,
                area.left,
                area.top,
                area.right,
                area.bottom,
                radius,
                radius,
            );
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, ink);
            SelectObject(dc, self.fonts.get()[0]);
            let mut caption = [0u16; 96];
            let n = GetWindowTextW(item.hwndItem, caption.as_mut_ptr(), caption.len() as i32);
            DrawTextW(
                dc,
                caption.as_ptr(),
                n,
                &mut area,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            RestoreDC(dc, saved);
        }
        true
    }

    pub(super) fn pointer(&self, window: HWND, inside: bool) {
        if !self.buttons.contains(&window) {
            return;
        }
        let next = if inside { window } else { null_mut() };
        if self.hovered.get() == next || (!inside && self.hovered.get() != window) {
            return;
        }
        unsafe {
            let previous = self.hovered.replace(next);
            if !previous.is_null() {
                InvalidateRect(previous, null(), 0);
            }
            if inside {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: window,
                    ..Default::default()
                };
                TrackMouseEvent(&mut track);
                InvalidateRect(window, null(), 0);
            }
        }
    }
}
