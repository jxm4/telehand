//! The bubble on the taskbar that says where the mouse and keyboard are.
//!
//! It is a child window of the taskbar, so it moves, hides and stacks with it. That also ties its thread to Explorer's
//! input, so the bubble has a thread of its own that never waits for anything: a stall here would stall the taskbar.
use crate::draw::{self, rect, Canvas, Font};
use crate::icons::Side;
use std::cell::RefCell;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::MapWindowPoints;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, PartialEq, Default)]
pub struct State {
    pub show: bool,
    /// The PC, then the device. Without names the bubble shows only the icon.
    pub sides: [Side; 2],
    /// True while the device has the mouse and keyboard.
    pub remote: bool,
}

pub struct Bubble { state: Arc<Mutex<State>>, thread: u32 }

const MSG_UPDATE: u32 = WM_APP + 20;
const CLASS: PCWSTR = w!("Telehand.Bubble");
const SWIPE: Duration = Duration::from_millis(340);

impl Bubble {
    /// Clicks are posted to `main` as `click` (left) and `menu` (right).
    pub fn start(main: HWND, click: u32, menu: u32) -> Bubble {
        let state = Arc::new(Mutex::new(State::default()));
        let (tx, rx) = mpsc::channel();
        let (shared, main) = (state.clone(), main.0 as isize);
        std::thread::spawn(move || unsafe {
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let _ = tx.send(GetCurrentThreadId());
            run(View { shared, main, click, menu, window: HWND::default(), now: State::default(), swipe: None, font: Font::default(), dpi: 0, width: 0, at: None, moved: None });
        });
        Bubble { state, thread: rx.recv().unwrap_or(0) }
    }

    pub fn set(&self, s: State) {
        let mut now = self.state.lock().unwrap();
        if *now == s { return; }
        *now = s;
        unsafe { let _ = PostThreadMessageW(self.thread, MSG_UPDATE, WPARAM(0), LPARAM(0)); }
    }
}

struct View {
    shared: Arc<Mutex<State>>,
    main: isize,
    click: u32,
    menu: u32,
    window: HWND,
    now: State,
    /// When the running swipe began.
    swipe: Option<Instant>,
    font: Font,
    dpi: i32,
    width: i32,
    at: Option<RECT>,
    moved: Option<Instant>,
}

thread_local!(static TARGET: RefCell<(isize, u32, u32)> = const { RefCell::new((0, 0, 0)) });

unsafe fn run(mut v: View) {
    let Ok(module) = GetModuleHandleW(None) else { return };
    TARGET.with(|t| *t.borrow_mut() = (v.main, v.click, v.menu));
    let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: module.into(), lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(), ..Default::default() };
    RegisterClassW(&class);
    let place = SetTimer(None, 0, 1000, None);
    let mut frame = 0;
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
        if msg.hwnd.is_invalid() && msg.message == MSG_UPDATE {
            let new = v.shared.lock().unwrap().clone();
            if new.remote != v.now.remote && v.now.show && animations() { v.swipe = Some(Instant::now()); }
            v.now = new;
            v.place();
            v.draw();
            if v.swipe.is_some() && frame == 0 { frame = SetTimer(None, 0, 10, None); }
        } else if msg.hwnd.is_invalid() && msg.message == WM_TIMER && msg.wParam.0 == place {
            v.place();
        } else if msg.hwnd.is_invalid() && msg.message == WM_TIMER && msg.wParam.0 == frame {
            if v.swipe.is_none_or(|s| s.elapsed() >= SWIPE) {
                v.swipe = None;
                let _ = KillTimer(None, frame);
                frame = 0;
            }
            v.draw();
        } else {
            DispatchMessageW(&msg);
        }
    }
}

fn animations() -> bool {
    let mut on = windows::core::BOOL(1);
    unsafe { let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as _), Default::default()); }
    on.as_bool()
}

impl View {
    fn px(&self, v: i32) -> i32 { v * self.dpi / 96 }

    /// Make sure the bubble exists and sits in a free spot. Explorer may have restarted, or another widget moved.
    unsafe fn place(&mut self) {
        let Ok(bar) = FindWindowW(w!("Shell_TrayWnd"), None) else { return };
        if !self.now.show {
            if IsWindow(Some(self.window)).as_bool() { let _ = ShowWindow(self.window, SW_HIDE); }
            return;
        }
        let mut fresh = false;
        if !IsWindow(Some(self.window)).as_bool() {
            let module = GetModuleHandleW(None).unwrap_or_default();
            let Ok(h) = CreateWindowExW(WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, CLASS, w!("Telehand"), WS_CHILD, 0, 0, 1, 1, Some(bar), None, Some(module.into()), None) else { return };
            self.window = h;
            (self.at, self.moved, fresh) = (None, None, true);
        }
        let dpi = GetDpiForWindow(bar) as i32;
        if dpi != self.dpi {
            self.dpi = dpi;
            self.font.delete();
            self.font = draw::font(self.px(13), 600);
            fresh = true;
        }
        let (w, h) = (width(&self.now.sides, self.font, self.dpi as f32 / 96.0), self.px(30));
        let mut area = RECT::default();
        let _ = GetClientRect(bar, &mut area);
        if area.right < area.bottom { return; } // a vertical taskbar has no room for it
        let y = (area.bottom - h) / 2;
        let x = self.free_spot(bar, w, area.right);
        let want = RECT { left: x, top: y, right: x + w, bottom: y + h };
        let resized = w != self.width;
        // Other widgets also make room, so don't chase them back and forth.
        let may_move = fresh || resized || self.moved.is_none_or(|t| t.elapsed() > Duration::from_secs(4));
        if self.at != Some(want) && may_move {
            self.width = w;
            self.at = Some(want);
            self.moved = Some(Instant::now());
            let _ = SetWindowPos(self.window, Some(HWND_TOP), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            self.draw();
        } else {
            let _ = SetWindowPos(self.window, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        }
        if fresh { self.draw(); }
    }

    /// Left edge of the first free place to the left of the tray icons, skipping other programs' widgets.
    unsafe fn free_spot(&self, bar: HWND, w: i32, bar_width: i32) -> i32 {
        let gap = self.px(6);
        let local = |h: HWND| {
            let mut r = [POINT::default(); 2];
            let mut s = RECT::default();
            let _ = GetWindowRect(h, &mut s);
            r[0] = POINT { x: s.left, y: s.top };
            r[1] = POINT { x: s.right, y: s.bottom };
            MapWindowPoints(None, Some(bar), &mut r);
            (r[0].x, r[1].x)
        };
        let tray = FindWindowExW(Some(bar), None, w!("TrayNotifyWnd"), None).map(|h| local(h).0).unwrap_or(bar_width - self.px(240));
        let mut explorer = 0;
        GetWindowThreadProcessId(bar, Some(&mut explorer));
        let mut others = Vec::new();
        let mut next = GetWindow(bar, GW_CHILD);
        while let Ok(h) = next {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if h != self.window && pid != explorer && IsWindowVisible(h).as_bool() { others.push(local(h)); }
            next = GetWindow(h, GW_HWNDNEXT);
        }
        spot(tray - gap, w, gap, &others).filter(|&x| x > bar_width / 2).unwrap_or(tray - gap - w)
    }

    fn draw(&self) {
        if self.width == 0 || !unsafe { IsWindow(Some(self.window)).as_bool() } { return; }
        // 0 = the PC's side is showing, 1 = the device's.
        let t = self.swipe.map_or(1.0, |s| draw::ease(s.elapsed().as_secs_f32() / SWIPE.as_secs_f32()));
        let shown = if self.now.remote { t } else { 1.0 - t };
        let h = self.px(30);
        render(&self.now.sides, shown, self.width, h, self.dpi as f32 / 96.0, self.font).show(self.window);
    }
}

/// Going left from `right`, the first place `w` wide that touches none of `others` (left, right pairs).
fn spot(mut right: i32, w: i32, gap: i32, others: &[(i32, i32)]) -> Option<i32> {
    for _ in 0..=others.len() {
        match others.iter().filter(|o| o.0 < right && o.1 > right - w && o.1 > o.0).map(|o| o.0).min() {
            Some(left) => right = left - gap,
            None => return Some(right - w),
        }
    }
    None
}

/// As wide as the longer name, so nothing next to it shifts when switching.
pub fn width(sides: &[Side; 2], font: Font, scale: f32) -> i32 {
    let text = sides.iter().map(|s| if s.name.is_empty() { 0 } else { draw::measure(font, &s.name).0 }).max().unwrap_or(0);
    text + ((if text == 0 { 38.0 } else { 46.0 }) * scale) as i32
}

/// Both sides lie next to each other, PC on the left, and the bubble is a window onto them that slides across.
pub fn render(sides: &[Side; 2], shown: f32, w: i32, h: i32, scale: f32, font: Font) -> Canvas {
    let mut c = Canvas::new(w, h, None);
    let (fw, fh) = (w as f32, h as f32);
    for (i, Side { name, color, icon }) in sides.iter().enumerate() {
        let x = (i as f32 - shown) * fw;
        if x.abs() >= fw { continue; }
        c.fill(rect(x, -8.0, fw + 1.0, fh + 16.0), 0.0, *color, 1.0);
        let ink = draw::ink(*color);
        let (tw, th) = if name.is_empty() { (0, 0) } else { draw::measure(font, name) };
        let size = 18.0 * scale;
        let gap = if name.is_empty() { 0.0 } else { 7.0 * scale };
        let left = x + (fw - tw as f32 - size - gap) / 2.0;
        c.icon(icon, left, (fh - size) / 2.0, size, 1.7 * scale, ink, None, 1.0);
        if !name.is_empty() { c.text(font, name, (left + size + gap) as i32, (h - th) / 2, ink, 1.0); }
    }
    c.clip(rect(0.0, 0.0, fw, fh), 5.0 * scale);
    c
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let post = |right: bool| TARGET.with(|t| {
        let (main, click, menu) = *t.borrow();
        let _ = PostMessageW(Some(HWND(main as _)), if right { menu } else { click }, WPARAM(0), LPARAM(0));
    });
    match msg {
        WM_LBUTTONUP => post(false),
        WM_RBUTTONUP => post(true),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        _ => return DefWindowProcW(h, msg, w, l),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_room_beside_other_widgets() {
        assert_eq!(spot(1000, 100, 6, &[]), Some(900));
        assert_eq!(spot(1000, 100, 6, &[(820, 998)]), Some(714));
        assert_eq!(spot(1000, 100, 6, &[(820, 998), (700, 800)]), Some(594));
        assert_eq!(spot(1000, 100, 6, &[(100, 300)]), Some(900));
    }

    #[test]
    fn swipe_shows_both_colours_halfway() {
        let sides = [Side { name: "This PC".into(), color: 0x475569, icon: "monitor" }, Side { name: "iPad".into(), color: 0x2563EB, icon: "tablet" }];
        let f = draw::font(13, 600);
        let at = |shown| { let c = render(&sides, shown, 100, 30, 1.0, f); (c.pixel(6, 3), c.pixel(93, 3), c.pixel(0, 0) >> 24) };
        assert_eq!(at(0.0), (0xFF475569, 0xFF475569, at(0.0).2));
        assert_eq!((at(0.5).0, at(0.5).1), (0xFF475569, 0xFF2563EB));
        assert_eq!(at(1.0).0, 0xFF2563EB);
        assert!(at(1.0).2 < 60, "corners are cut");
    }
}
