//! Detail panel shown when the bar is clicked: charge and capacities, health, power, history, and
//! (on Lenovo) a switch for the charging mode. Closes on focus loss or Esc.

use std::cell::Cell;

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DWMWCP_ROUND;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::battery::{Monitor, Ring, Snapshot, LEVEL_LEN, POWER_LEN};
use crate::gdi::{blend, px, rgb, round_corners, Canvas, Font};
use crate::lenovo::{ChargeMode, Date, MODES};
use crate::overlay::{mode_name, state_color, temp_color, BLUE, GREEN};
use crate::{with_monitor, OVERLAY, POPUP};

const CLASS: PCWSTR = w!("BatteryMonitor.Popup");

const BG: COLORREF = rgb(0x20, 0x20, 0x20);
const PANEL: COLORREF = rgb(0x2a, 0x2a, 0x2a);
const DIV: COLORREF = rgb(0x34, 0x34, 0x34);
const TEXT: COLORREF = rgb(0xf2, 0xf2, 0xf2);
const DIM: COLORREF = rgb(0x9a, 0x9a, 0x9a);
const ON_ACCENT: COLORREF = rgb(0x10, 0x10, 0x10);
/// Capacity bar, as in Vantage: current charge, full-charge capacity, design capacity.
const C_CHARGE: COLORREF = rgb(0x16, 0x9c, 0x6b);
const C_FULL: COLORREF = rgb(0x3d, 0xd6, 0x8c);
const C_DESIGN: COLORREF = rgb(0x5a, 0x5d, 0x66);
const C_POWER: COLORREF = rgb(0xf5, 0xa5, 0x24);

const COL_W: f32 = 320.0;
const PAD: f32 = 16.0;

thread_local! {
    static HIDDEN_AT: Cell<u64> = const { Cell::new(0) };
    /// Charging-mode buttons as drawn last: (left, top, right, bottom) per entry of MODES.
    static SEGMENTS: Cell<[(i32, i32, i32, i32); 3]> = const { Cell::new([(0, 0, 0, 0); 3]) };
}

pub unsafe fn create(hinst: HINSTANCE) -> Result<HWND> {
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        lpszClassName: CLASS,
        ..Default::default()
    };
    RegisterClassExW(&wc);
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        CLASS,
        w!("Battery Monitor"),
        WS_POPUP,
        0,
        0,
        10,
        10,
        None,
        None,
        Some(hinst),
        None,
    )?;
    round_corners(hwnd, DWMWCP_ROUND);
    Ok(hwnd)
}

pub fn toggle() {
    let p = POPUP.get();
    unsafe {
        if IsWindowVisible(p).as_bool() {
            hide(p);
            return;
        }
        // If this click just closed the popup by stealing focus, don't reopen it
        if GetTickCount64().saturating_sub(HIDDEN_AT.get()) < 250 {
            return;
        }
        place(p);
        let _ = ShowWindow(p, SW_SHOW);
        let _ = SetForegroundWindow(p);
    }
}

/// Close if open (the menu hangs off this window, so it must not stay on top of it).
pub fn close() {
    let p = POPUP.get();
    unsafe {
        if IsWindowVisible(p).as_bool() {
            hide(p);
        }
    }
}

/// Called every second: refresh if open.
pub fn refresh() {
    let p = POPUP.get();
    unsafe {
        if IsWindowVisible(p).as_bool() {
            place(p);
            let _ = InvalidateRect(Some(p), None, false);
        }
    }
}

unsafe fn hide(p: HWND) {
    let _ = ShowWindow(p, SW_HIDE);
    HIDDEN_AT.set(GetTickCount64());
}

fn scale() -> f32 {
    unsafe { GetDpiForWindow(OVERLAY.get()).max(96) as f32 / 96.0 }
}

/// Place the popup just above the bar, aligned with its outer edge, kept inside the work area.
unsafe fn place(p: HWND) {
    let s = scale();
    let w = px(2.0 * PAD + COL_W, s);
    let h = {
        let c = Canvas::new(w, 1);
        with_monitor(|m| draw(&c, s, m)).unwrap_or(px(200.0, s))
    };
    let mut a = RECT::default();
    let _ = GetWindowRect(OVERLAY.get(), &mut a);
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(MonitorFromRect(&a, MONITOR_DEFAULTTONEAREST), &mut mi);
    let work = mi.rcWork;
    let gap = px(8.0, s);
    let mon = mi.rcMonitor;
    let x = if a.left - mon.left < mon.right - a.right { a.left } else { a.right - w };
    let x = x.min(work.right - w - gap).max(work.left + gap);
    let y = (a.top.min(work.bottom) - h - gap).max(work.top + gap);
    let _ = SetWindowPos(p, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
}

unsafe fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let c = Canvas::new(rc.right, rc.bottom);
    with_monitor(|m| draw(&c, scale(), m));
    c.blit(hdc);
    let _ = EndPaint(hwnd, &ps);
}

/// Draw all content and return the height needed. Call with a 1px-tall canvas to measure.
fn draw(c: &Canvas, s: f32, m: &Monitor) -> i32 {
    let sn = &m.snap;
    c.fill(0, 0, c.w, c.h, BG);
    let pad = px(PAD, s);
    let mut d = Doc::new(c, s, pad, px(COL_W, s));

    if !sn.present {
        d.header(tr!("Battery", "Pin"), "–", DIM);
        d.line(tr!("No battery found", "Không tìm thấy pin"), "");
        return d.y + pad;
    }

    d.header(tr!("Battery", "Pin"), &format!("{:.0}%", sn.percent), state_color(sn));
    d.line(&state_text(sn), &time_text(sn));
    d.capacity(sn);
    d.legend(C_CHARGE, tr!("Current charge", "Dung lượng hiện tại"), &wh(sn.remaining_mwh));
    d.legend(C_FULL, tr!("Full charge capacity", "Dung lượng sạc đầy"), &wh(sn.full_mwh));
    d.legend(C_DESIGN, tr!("Design capacity", "Dung lượng thiết kế"), &wh(sn.design_mwh));
    if let Some(h) = sn.health() {
        let wear = (100.0 - h).max(0.0);
        d.line(
            tr!("Health", "Sức khỏe pin"),
            &tr!(format!("{h:.0}% (wear {wear:.0}%)"), format!("{h:.0}% (chai {wear:.0}%)")),
        );
    }
    if let Some(n) = sn.cycles {
        d.line(tr!("Charge cycles", "Số lần sạc (chu kỳ)"), &n.to_string());
    }

    d.divider();
    let (power, power_color) = match sn.rate_mw {
        Some(r) if r > 0 => (format!("+{:.1} W", r as f32 / 1000.0), GREEN),
        Some(r) if r < 0 => (format!("−{:.1} W", -r as f32 / 1000.0), TEXT),
        Some(_) => ("0 W".into(), DIM),
        None => ("–".into(), DIM),
    };
    d.header(tr!("Power", "Công suất"), &power, power_color);
    let peak = m.power_hist.iter().copied().fold(10.0f32, f32::max);
    let scaled: Ring = m.power_hist.iter().map(|v| v / peak * 100.0).collect();
    d.caption(&tr!(format!("Last 2 minutes · scale {peak:.0} W"), format!("2 phút qua · thang {peak:.0} W")));
    d.spark(&scaled, POWER_LEN, if sn.charging { GREEN } else { C_POWER });
    if let Some(v) = sn.voltage_mv {
        d.line(tr!("Voltage", "Điện áp"), &format!("{:.2} V", v as f32 / 1000.0));
    }
    if let Some(t) = sn.extras.temp_c {
        d.line_color(tr!("Temperature", "Nhiệt độ"), &format!("{t:.1} °C"), temp_color(t));
    }

    d.divider();
    d.caption(tr!("Battery level, last 2 hours", "Mức pin 2 giờ qua"));
    d.spark(&m.level_hist, LEVEL_LEN, BLUE);

    if m.lenovo() {
        d.divider();
        d.header(tr!("Charging mode", "Chế độ sạc"), "", TEXT);
        d.segments(sn.mode);
        let about = match sn.mode {
            Some(ChargeMode::Normal) => tr!(
                "Charges to 100%. Best when you often run on battery.",
                "Sạc đầy 100%. Hợp khi bạn hay dùng máy không cắm sạc.",
            ),
            Some(ChargeMode::Conservation) => tr!(
                "Stops at 80% and starts again below 75%, so the battery wears more slowly. Best when the laptop stays plugged in.",
                "Dừng sạc ở 80%, sạc lại khi xuống dưới 75%, giúp pin chai chậm hơn. Nên bật khi máy hay cắm sạc cả ngày.",
            ),
            Some(ChargeMode::Rapid) => tr!(
                "Charges faster, most of all while asleep or shut down. Wears the battery a little faster.",
                "Sạc nhanh hơn, rõ nhất khi máy ngủ hoặc tắt. Pin hao mòn nhanh hơn một chút.",
            ),
            None => tr!("Couldn't read the charging mode.", "Không đọc được chế độ sạc."),
        };
        d.wrap(about);
    }

    d.divider();
    if !sn.chemistry.is_empty() {
        d.line(tr!("Chemistry", "Loại pin"), &sn.chemistry);
    }
    if !sn.maker.is_empty() {
        d.line(tr!("Manufacturer", "Hãng sản xuất"), &sn.maker);
    }
    if !sn.name.is_empty() {
        d.line(tr!("Model", "Mã pin"), &sn.name);
    }
    if let Some(dt) = sn.extras.manufactured {
        d.line(tr!("Manufactured", "Ngày sản xuất"), &date(dt));
    }
    if let Some(dt) = sn.extras.first_use {
        d.line(tr!("First used", "Ngày dùng đầu tiên"), &date(dt));
    }
    d.y - d.p(8.0) + pad
}

fn state_text(s: &Snapshot) -> String {
    let text = if s.charging {
        tr!("Charging", "Đang sạc")
    } else if s.ac && s.percent >= 99.0 {
        tr!("Fully charged", "Đã sạc đầy")
    } else if s.ac && s.mode == Some(ChargeMode::Conservation) {
        tr!("Plugged in · held by conservation", "Đang cắm sạc · giữ ở mức bảo vệ")
    } else if s.ac {
        tr!("Plugged in, not charging", "Đang cắm sạc, không sạc")
    } else {
        tr!("On battery", "Đang dùng pin")
    };
    text.to_string()
}

fn duration(secs: u32) -> String {
    let (h, m) = (secs / 3600, secs / 60 % 60);
    match h {
        0 => tr!(format!("{m} min"), format!("{m} phút")),
        _ => tr!(format!("{h} h {m:02} min"), format!("{h} giờ {m:02} phút")),
    }
}

fn time_text(s: &Snapshot) -> String {
    match (s.secs_left, s.secs_to_full) {
        (Some(t), _) => tr!(format!("{} left", duration(t)), format!("còn {}", duration(t))),
        (_, Some(t)) => tr!(format!("full in {}", duration(t)), format!("đầy sau {}", duration(t))),
        _ => String::new(),
    }
}

fn wh(mwh: Option<u32>) -> String {
    match mwh {
        Some(v) => format!("{:.2} Wh", v as f32 / 1000.0),
        None => "–".into(),
    }
}

fn date((y, m, d): Date) -> String {
    tr!(format!("{y}-{m:02}-{d:02}"), format!("{d:02}/{m:02}/{y}"))
}

/// Line-by-line drawing cursor.
struct Doc<'a> {
    c: &'a Canvas,
    s: f32,
    x: i32,
    y: i32,
    w: i32,
    title: Font,
    big: Font,
    body: Font,
    small: Font,
}

impl<'a> Doc<'a> {
    fn new(c: &'a Canvas, s: f32, pad: i32, w: i32) -> Self {
        Self {
            c,
            s,
            x: pad,
            y: pad,
            w,
            title: Font::new(px(14.0, s), 700),
            big: Font::new(px(20.0, s), 700),
            body: Font::new(px(12.5, s), 400),
            small: Font::new(px(11.0, s), 400),
        }
    }

    fn p(&self, v: f32) -> i32 {
        px(v, self.s)
    }

    fn header(&mut self, label: &str, value: &str, color: COLORREF) {
        self.c.font(&self.title);
        self.c.text(self.x, self.y + self.p(5.0), label, TEXT);
        self.c.font(&self.big);
        self.c.text_right(self.x + self.w, self.y, value, color);
        self.y += self.p(30.0);
    }

    /// Dim label on the left, bright value on the right.
    fn line(&mut self, left: &str, right: &str) {
        self.line_color(left, right, TEXT);
    }

    fn line_color(&mut self, left: &str, right: &str, color: COLORREF) {
        self.c.font(&self.body);
        let rw = if right.is_empty() { 0 } else { self.c.measure(right).0 + self.p(8.0) };
        self.c.text_fit(self.x, self.y, self.w - rw, self.p(18.0), left, DIM);
        if !right.is_empty() {
            self.c.text_right(self.x + self.w, self.y, right, color);
        }
        self.y += self.p(19.0);
    }

    /// Line with a colour dot before the label (legend of the capacity bar).
    fn legend(&mut self, color: COLORREF, left: &str, right: &str) {
        let d = self.p(8.0);
        self.c.dot(self.x, self.y + self.p(5.0), d, color);
        self.x += d + self.p(6.0);
        self.w -= d + self.p(6.0);
        self.line(left, right);
        self.x -= d + self.p(6.0);
        self.w += d + self.p(6.0);
    }

    fn caption(&mut self, text: &str) {
        self.c.font(&self.small);
        self.c.text(self.x, self.y, text, DIM);
        self.y += self.p(15.0);
    }

    fn wrap(&mut self, text: &str) {
        self.c.font(&self.body);
        self.y += self.c.text_wrap(self.x, self.y, self.w, text, DIM) + self.p(4.0);
    }

    /// Three-layer bar: current charge over full-charge capacity over design capacity.
    fn capacity(&mut self, sn: &Snapshot) {
        let (y, h) = (self.y + self.p(4.0), self.p(10.0));
        let (r, f, d) = (sn.remaining_mwh.unwrap_or(0), sn.full_mwh.unwrap_or(0), sn.design_mwh.unwrap_or(0));
        let total = r.max(f).max(d).max(1) as f32;
        let part = |v: u32| (self.w as f32 * v as f32 / total).round() as i32;
        self.c.fill(self.x, y, self.w, h, C_DESIGN);
        self.c.fill(self.x, y, part(f), h, C_FULL);
        self.c.fill(self.x, y, part(r), h, C_CHARGE);
        self.y = y + h + self.p(10.0);
    }

    fn spark(&mut self, data: &Ring, cap: usize, color: COLORREF) {
        let (y, h) = (self.y + self.p(2.0), self.p(44.0));
        self.c.fill(self.x, y, self.w, h, PANEL);
        self.c.spark(self.x, y, self.w, h, data, cap, color, Some(blend(color, PANEL, 0.22)), self.p(1.5));
        self.y = y + h + self.p(8.0);
    }

    /// The three charging modes as buttons; the current one highlighted.
    fn segments(&mut self, cur: Option<ChargeMode>) {
        self.c.font(&self.body);
        let (h, gap) = (self.p(30.0), self.p(4.0));
        let sw = (self.w - 2 * gap) / 3;
        let mut rects = [(0, 0, 0, 0); 3];
        for (i, &m) in MODES.iter().enumerate() {
            let x = self.x + i as i32 * (sw + gap);
            let sel = cur == Some(m);
            self.c.fill(x, self.y, sw, h, if sel { C_FULL } else { PANEL });
            let label = mode_name(m);
            let (tw, th) = self.c.measure(label);
            self.c.text(x + (sw - tw) / 2, self.y + (h - th) / 2, label, if sel { ON_ACCENT } else { TEXT });
            rects[i] = (x, self.y, x + sw, self.y + h);
        }
        SEGMENTS.set(rects);
        self.y += h + self.p(8.0);
    }

    fn divider(&mut self) {
        self.y += self.p(8.0);
        self.c.fill(self.x, self.y, self.w, self.p(1.0).max(1), DIV);
        self.y += self.p(12.0);
    }
}

impl Drop for Doc<'_> {
    // Deselect Doc's fonts before they are deleted (DeleteObject fails on a selected font)
    fn drop(&mut self) {
        self.c.release_font();
    }
}

unsafe fn on_click(hwnd: HWND, lp: LPARAM) {
    let (x, y) = ((lp.0 & 0xffff) as i16 as i32, ((lp.0 >> 16) & 0xffff) as i16 as i32);
    let hit = SEGMENTS.get().iter().position(|&(l, t, r, b)| x >= l && x < r && y >= t && y < b);
    let Some(i) = hit else { return };
    let lenovo = with_monitor(|m| m.lenovo() && m.snap.mode != Some(MODES[i])).unwrap_or(false);
    if lenovo {
        crate::overlay::set_mode(MODES[i]);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONUP => on_click(hwnd, lp),
        WM_ACTIVATE if (wp.0 & 0xffff) as u32 == WA_INACTIVE => hide(hwnd),
        WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => hide(hwnd),
        WM_CLOSE => crate::overlay::quit_app(),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}
