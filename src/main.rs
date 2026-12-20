//! Telehand: use this PC's mouse and keyboard on an iPad (or phone, Mac, PC) over Bluetooth.
#![cfg_attr(not(test), windows_subsystem = "windows")]
mod audio;
mod ble;
mod bubble;
mod capture;
mod clip;
mod draw;
mod hid;
mod icons;
mod store;
mod view;

use audio::{Audio, Want};
use ble::{Ble, Host};
use bubble::Bubble;
use capture::{Capture, Event, Options, SideButton, ALT, CTRL, NEXT, SHIFT};
use clip::Step;
use draw::Canvas;
use icons::Side;
use view::{Act, Device, Fonts, Model, Page};
use hid::Report;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use store::*;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::Controls::{EM_SETLIMITTEXT, EM_SETSEL, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_BLE_CHANGED: u32 = WM_APP + 2;
const WM_BLE_FAILED: u32 = WM_APP + 3;
const WM_EVENT: u32 = WM_APP + 4;
const WM_SHOW: u32 = WM_APP + 5;
const WM_TOGGLE: u32 = WM_APP + 6;
const WM_MENU: u32 = WM_APP + 7;
const WM_AUDIO_CHANGED: u32 = WM_APP + 8;
const WM_PAUSE: u32 = WM_APP + 9;
const WM_RECEIVED: u32 = WM_APP + 10;

const TIMER_ENTER: usize = 1;
const TIMER_WATCH: usize = 2;
const TIMER_SLIDE: usize = 3;
const TIMER_EDGE: usize = 4;
const TIMER_SAVE: usize = 5;

const ID_OPEN: usize = 30;
const ID_QUIT: usize = 31;
const ID_NAME: usize = 33;
const ID_RECONNECT: usize = 34;
const ID_CONTROL: usize = 100; // one for each device

const CLASS: PCWSTR = w!("Telehand.Main");
const HOTKEYS: [(u8, u32); 4] = [(CTRL | ALT, 0x42), (CTRL | ALT, 0x49), (CTRL | ALT, 0x20), (CTRL | ALT, 0x7B)];
const PORT: u16 = 47821;
const SHORTCUT: &str = "Send to PC";
const MAX_PASTE: usize = 5000;

const SLIDE: Duration = Duration::from_millis(340);
/// Mouse travel against the screen edge that switches, if made within PUSH_TIME.
const PUSH_TO_ENTER: i32 = 350;
const PUSH_TIME: Duration = Duration::from_millis(700);

struct App {
    main: HWND,
    banner: HWND,
    /// The text box for a device's name. Everything else in the window is drawn by `view`.
    name_box: HWND,
    name_font: Cell<HFONT>,
    fonts: Cell<Fonts>,
    banner_color: Cell<u32>,
    page: Cell<Page>,
    /// Device open on the Devices page.
    picked: RefCell<String>,
    hits: RefCell<Vec<(draw::Rect, Act)>>,
    hot: RefCell<Option<Act>>,
    focus: RefCell<Option<Act>>,
    /// The focus ring shows only once the keyboard has been used.
    by_keyboard: Cell<bool>,
    sliding: Cell<bool>,
    recording: Cell<bool>,
    /// Ids of devices that were stuck at the last refresh.
    stuck: RefCell<Vec<String>>,
    /// The Devices page shows the options of the picked device, not its look.
    options: Cell<bool>,
    /// False if another program has the next-device shortcut.
    next_works: Cell<bool>,
    problem: RefCell<String>,
    address: RefCell<Option<String>>,
    copied: Cell<bool>,
    preview: Cell<(bool, Option<Instant>)>,
    /// Set while the name box is being filled in by us.
    loading: Cell<bool>,
    icon: HICON,
    ble: OnceCell<Arc<Ble>>,
    audio: OnceCell<Audio>,
    bubble: OnceCell<Bubble>,
    server: RefCell<Option<clip::Server>>,
    settings: RefCell<Settings>,
    capture: RefCell<Capture>,
    side_button: RefCell<SideButton>,
    /// The host being controlled.
    active: RefCell<Option<Arc<Host>>>,
    /// Waiting for keys to be let go before taking over. True if the pointer was pushed past the screen edge.
    entering: RefCell<Option<(Arc<Host>, Instant, bool)>>,
    /// Window and pointer position to go back to.
    before: Cell<(HWND, POINT)>,
    parked: Cell<POINT>,
    listed: RefCell<Vec<Arc<Host>>>,
    /// When the picture's pointer last began to move across.
    slide: Cell<Option<Instant>>,
    /// While the pointer is at the switching edge: when the current push began, and how far it has gone.
    push: Cell<Option<(Instant, i32)>>,
    edge_armed: Cell<bool>,
}

thread_local!(static APP: OnceCell<&'static App> = const { OnceCell::new() });
fn app() -> Option<&'static App> { APP.with(|a| a.get().copied()) }

fn main() {
    unsafe {
        let background = std::env::args().any(|a| a == "--background");
        let _mutex = CreateMutexW(None, false, w!("Telehand.SingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = FindWindowW(CLASS, None) {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let _ = PostMessageW(Some(h), WM_SHOW, WPARAM(0), LPARAM(0));
            }
            return;
        }
        log(concat!("Telehand ", env!("CARGO_PKG_VERSION"), " started"));
        let app = match build_ui() { Ok(a) => a, Err(e) => { log(&format!("Couldn't create the window: {e}")); return; } };
        APP.with(|a| { let _ = a.set(app); });
        let target = app.main.0 as isize;
        let post = move |m: u32| { let _ = PostMessageW(Some(HWND(target as _)), m, WPARAM(0), LPARAM(0)); };
        let _ = app.audio.set(Audio::start(move || post(WM_PAUSE), move || post(WM_AUDIO_CHANGED)));
        let _ = app.bubble.set(Bubble::start(app.main, WM_TOGGLE, WM_MENU));
        let _ = app.ble.set(Ble::start(move || post(WM_BLE_CHANGED), move || post(WM_BLE_FAILED)));
        app.layout();
        app.tray(NIM_ADD, None);
        app.refresh();
        let wanted = app.settings.borrow().hotkey;
        if !app.register(wanted) { app.tell(&format!("{} is already used by another program. Open Telehand to choose a different shortcut.", hotkey_name(wanted))); }
        app.register_next();
        app.apply_switches();
        app.apply_receive();
        // Ctrl+Alt+Del, UAC and locking switch desktops without telling the hooks; losing focus means keys may bypass them.
        let _ = SetWinEventHook(EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_DESKTOPSWITCH, None, Some(on_win_event), 0, 0, WINEVENT_OUTOFCONTEXT);
        let _ = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_win_event), 0, 0, WINEVENT_OUTOFCONTEXT);
        if !background { let _ = ShowWindow(app.main, SW_SHOW); }

        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            if m.hwnd == app.name_box && m.message == WM_KEYDOWN && [VK_RETURN, VK_ESCAPE, VK_TAB].contains(&VIRTUAL_KEY(m.wParam.0 as u16)) {
                let _ = SetFocus(Some(app.main));
                continue;
            }
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        app.tray(NIM_DELETE, None);
    }
}

unsafe fn build_ui() -> windows::core::Result<&'static App> {
    let module: HINSTANCE = GetModuleHandleW(None)?.into();
    let icon = LoadIconW(Some(module), PCWSTR(1 as _))?;
    let mut class = WNDCLASSW { lpfnWndProc: Some(main_proc), hInstance: module, hIcon: icon, hCursor: LoadCursorW(None, IDC_ARROW)?,
        lpszClassName: CLASS, ..Default::default() };
    RegisterClassW(&class);
    class.lpfnWndProc = Some(banner_proc);
    class.hCursor = HCURSOR::default();
    class.lpszClassName = w!("Telehand.Banner");
    RegisterClassW(&class);
    let main = CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, w!("Telehand"), WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
        CW_USEDEFAULT, CW_USEDEFAULT, 100, 100, None, None, Some(module), None)?;
    let banner = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("Telehand.Banner"), w!("Telehand is controlling a device"), WS_POPUP, 0, 0, 10, 10, None, None, Some(module), None)?;
    for (what, value) in [(DWMWA_USE_IMMERSIVE_DARK_MODE, 1), (DWMWA_CAPTION_COLOR, view::NAV.swap_bytes() >> 8)] {
        let _ = DwmSetWindowAttribute(main, what, &value as *const u32 as _, 4);
    }
    let name_box = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL as u32), 0, 0, 10, 10, Some(main), Some(HMENU(ID_NAME as _)), Some(module), None)?;
    send(name_box, EM_SETLIMITTEXT, store::MAX_NAME, 0);
    let app: &'static App = Box::leak(Box::new(App {
        main, banner, name_box, name_font: Default::default(), fonts: Default::default(), banner_color: Default::default(), page: Cell::new(Page::Home), picked: RefCell::new(PC.into()),
        hits: Default::default(), hot: Default::default(), focus: Default::default(), by_keyboard: Default::default(), sliding: Default::default(), recording: Default::default(), stuck: Default::default(), options: Default::default(), next_works: Default::default(),
        problem: Default::default(), address: Default::default(), copied: Default::default(), preview: Default::default(), loading: Default::default(),
        icon, ble: OnceCell::new(), audio: OnceCell::new(), bubble: OnceCell::new(), server: Default::default(),
        settings: RefCell::new(Settings::load()), capture: Default::default(), side_button: Default::default(), active: Default::default(), entering: Default::default(),
        before: Default::default(), parked: Default::default(), listed: Default::default(), slide: Default::default(), push: Default::default(), edge_armed: Cell::new(false),
    }));
    Ok(app)
}

fn send(h: HWND, msg: u32, w: usize, l: isize) -> isize { unsafe { SendMessageW(h, msg, Some(WPARAM(w)), Some(LPARAM(l))).0 } }
fn set_text(h: HWND, text: &str) { unsafe { let _ = SetWindowTextW(h, &HSTRING::from(text)); } }
/// How far an animation that began at `start` has come, from 0 to 1.
fn progress(start: Option<Instant>) -> f32 { start.map_or(1.0, |i| draw::ease(i.elapsed().as_secs_f32() / SLIDE.as_secs_f32())) }

fn hotkey_name((mods, vk): (u8, u32)) -> String {
    let mut t = String::new();
    for (bit, name) in [(CTRL, "Ctrl+"), (ALT, "Alt+"), (SHIFT, "Shift+")] { if mods & bit != 0 { t += name; } }
    t + &match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => unsafe {
            let extended = if (0x21..=0x2E).contains(&vk) { 1 << 24 } else { 0 };
            let mut name = [0u16; 40];
            let n = GetKeyNameTextW((MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) << 16 | extended) as i32, &mut name);
            if n > 0 { String::from_utf16_lossy(&name[..n as usize]) } else { format!("key {vk}") }
        },
    }
}

impl App {
    // ---- window ----

    fn scale(&self) -> f32 { unsafe { GetDpiForWindow(self.main) as f32 / 96.0 } }

    fn layout(&self) {
        unsafe {
            let s = self.scale();
            self.fonts.replace(Fonts::new(s)).delete();
            let font = draw::plain_font(draw::face(), (14.0 * s) as i32, 400, FONT_QUALITY(CLEARTYPE_NATURAL_QUALITY as u8));
            send(self.name_box, WM_SETFONT, font.0 as usize, 1);
            let old = self.name_font.replace(font);
            if !old.is_invalid() { let _ = DeleteObject(old.into()); }
            let b = view::NAME_BOX;
            let _ = SetWindowPos(self.name_box, None, (b.x * s) as i32, (b.y * s) as i32, (b.w * s) as i32, (b.h * s) as i32, SWP_NOZORDER | SWP_NOACTIVATE);
            let mut r = RECT { left: 0, top: 0, right: (view::WIDTH as f32 * s) as i32, bottom: (view::HEIGHT as f32 * s) as i32 };
            let _ = AdjustWindowRectExForDpi(&mut r, WINDOW_STYLE(GetWindowLongW(self.main, GWL_STYLE) as u32), false, WINDOW_EX_STYLE(0), GetDpiForWindow(self.main));
            let _ = SetWindowPos(self.main, None, 0, 0, r.right - r.left, r.bottom - r.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        self.redraw();
    }

    fn redraw(&self) { unsafe { let _ = InvalidateRect(Some(self.main), None, false); } }

    fn model(&self) -> Model {
        let settings = self.settings.borrow().clone();
        let target = self.target();
        let remote = self.active.borrow().is_some();
        let t = progress(self.slide.get());
        let (there, since) = self.preview.get();
        let p = progress(since);
        let hosts = self.listed.borrow();
        let mut ids: BTreeSet<&str> = settings.looks.keys().map(|k| k.as_str()).chain(hosts.iter().map(|h| h.id.as_str())).collect();
        ids.remove(PC);
        let chosen = target.as_ref().map_or(settings.device.clone(), |t| t.id.clone());
        let mut devices: Vec<Device> = ids.into_iter().map(|id| {
            let host = hosts.iter().find(|h| h.id == id);
            Device { id: id.into(), side: host.map_or_else(|| settings.side(id), |h| self.side(h)), connected: host.is_some(), chosen: id == chosen,
                seen: host.map(|h| h.name.clone()).or(settings.looks.get(id).map(|l| l.seen.clone())).unwrap_or_default() }
        }).collect();
        devices.sort_by_key(|d| !d.connected); // not by which is in use, or they would change places on switching
        devices.insert(0, Device { id: PC.into(), side: settings.side(PC), seen: String::new(), connected: true, chosen: false });
        let mut sound = self.audio.get().map(|a| a.status()).unwrap_or_default();
        if let Some(t) = &target { sound = sound.replacen(&t.name, &self.side(t).name, 1); }
        let mut name = [0u16; 64];
        let mut n = name.len() as u32;
        let named = unsafe { windows::Win32::System::WindowsProgramming::GetComputerNameW(Some(windows::core::PWSTR(name.as_mut_ptr())), &mut n) }.is_ok();
        Model {
            page: self.page.get(), pc: settings.side(PC), target: target.map(|t| self.side(&t)), remote, shown: if remote { t } else { 1.0 - t }, devices,
            picked: self.picked.borrow().clone(), options: self.options.get(), stuck: self.ble().stuck().first().map(|id| settings.side(id).name), reconnecting: self.ble().reconnecting(), hotkeys: HOTKEYS.iter().map(|&h| hotkey_name(h)).collect(), preset: HOTKEYS.iter().position(|&h| h == settings.hotkey),
            hotkey: hotkey_name(settings.hotkey), recording: self.recording.get(), problem: self.problem.borrow().clone(),
            computer: if named { String::from_utf16_lossy(&name[..n as usize]) } else { "this PC".into() },
            next: hotkey_name(NEXT), next_works: self.next_works.get(), status: self.ble().status(), sound, address: self.address.borrow().clone(), copied: self.copied.get(),
            startup: starts_with_windows(), preview: if there { p } else { 1.0 - p }, hot: self.hot.borrow().clone(),
            focus: self.focus.borrow().clone().filter(|_| self.by_keyboard.get()), settings,
        }
    }

    fn paint(&self, dc: HDC) {
        let (model, fonts) = (self.model(), self.fonts.get());
        let view = view::draw(&model, &fonts, self.scale());
        view.canvas.paint(dc, 0, 0);
        *self.hits.borrow_mut() = view.hits;
    }

    fn at(&self, l: LPARAM) -> (f32, f32) { let s = self.scale(); ((l.0 as i16) as f32 / s, ((l.0 >> 16) as i16) as f32 / s) }
    fn act_at(&self, (x, y): (f32, f32)) -> Option<Act> { self.hits.borrow().iter().find(|h| h.0.has(x, y)).map(|h| h.1.clone()) }

    fn hover(&self, new: Option<Act>) {
        if *self.hot.borrow() == new { return; }
        *self.hot.borrow_mut() = new;
        self.redraw();
    }

    fn open(&self, page: Page) {
        self.page.set(page);
        self.stop_recording();
        self.problem.borrow_mut().clear();
        self.copied.set(false);
        if page == Page::Copying { let token = self.settings.borrow().token.clone(); *self.address.borrow_mut() = clip::address(PORT, &token); }
        unsafe { if GetFocus() == self.name_box { let _ = SetFocus(Some(self.main)); } }
        self.redraw();
    }

    /// The text box shows only while a name is being typed; `view` draws the name otherwise.
    fn edit_name(&self) {
        let name = self.settings.borrow().side(&self.picked.borrow()).name;
        self.loading.set(true);
        set_text(self.name_box, &name);
        self.loading.set(false);
        unsafe {
            let _ = ShowWindow(self.name_box, SW_SHOWNA);
            let _ = SetFocus(Some(self.name_box));
        }
        send(self.name_box, EM_SETSEL, 0, -1);
    }

    fn name_typed(&self) {
        if self.loading.get() { return; }
        let mut t = [0u16; 64];
        let n = unsafe { GetWindowTextW(self.name_box, &mut t) } as usize;
        let id = self.picked.borrow().clone();
        self.settings.borrow_mut().rename(&id, &String::from_utf16_lossy(&t[..n]));
        unsafe { SetTimer(Some(self.main), TIMER_SAVE, 800, None); } // once typing pauses
        self.refresh();
    }

    fn save_names(&self) {
        unsafe { let _ = KillTimer(Some(self.main), TIMER_SAVE); }
        self.settings.borrow().save();
    }

    fn slide_speed(&self, x: f32) {
        let Some(r) = self.hits.borrow().iter().find(|h| h.1 == Act::Speed).map(|h| h.0) else { return };
        let v = 25.0 + ((x - r.x) / r.w).clamp(0.0, 1.0) * 275.0;
        let id = self.picked.borrow().clone();
        self.settings.borrow_mut().set_option(&id, SPEED, (v / 5.0).round() as i32 * 5);
        self.redraw();
    }

    fn stop_recording(&self) {
        if !self.recording.replace(false) { return; }
        let h = self.settings.borrow().hotkey;
        self.register(h);
        self.register_next();
        self.redraw();
    }

    /// True if the key was used.
    fn key(&self, vk: VIRTUAL_KEY) -> bool {
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
        if self.recording.get() {
            if [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].contains(&vk) { return true; }
            let mods = (if down(VK_CONTROL) { CTRL } else { 0 }) | (if down(VK_MENU) { ALT } else { 0 }) | (if down(VK_SHIFT) { SHIFT } else { 0 });
            self.stop_recording();
            if vk != VK_ESCAPE || mods != 0 { self.set_hotkey((mods, vk.0 as u32)); }
            return true;
        }
        if down(VK_MENU) { return false; }
        let acts: Vec<Act> = self.hits.borrow().iter().map(|h| h.1.clone()).collect();
        let now = self.focus.borrow().clone();
        let at = acts.iter().position(|a| Some(a) == now.as_ref());
        let step = |by: isize| at.map_or(if by > 0 { 0 } else { acts.len() - 1 }, |i| (i as isize + by).rem_euclid(acts.len() as isize) as usize);
        let next = match vk {
            _ if acts.is_empty() => return false,
            VK_TAB => step(if down(VK_SHIFT) { -1 } else { 1 }),
            VK_LEFT | VK_RIGHT if now == Some(Act::Speed) => {
                let by = if vk == VK_LEFT { -5 } else { 5 };
                let id = self.picked.borrow().clone();
                self.change(|s| { let v = s.option(&id, SPEED) + by; s.set_option(&id, SPEED, v.clamp(25, 300)); });
                return true;
            }
            VK_DOWN | VK_RIGHT => step(1),
            VK_UP | VK_LEFT => step(-1),
            VK_SPACE | VK_RETURN => { if let Some(a) = now.filter(|_| at.is_some()) { self.act(a); } return true; }
            _ => return false,
        };
        self.by_keyboard.set(true);
        *self.focus.borrow_mut() = Some(acts[next].clone());
        self.redraw();
        true
    }

    fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.main, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(self.main);
        }
    }

    fn ble(&self) -> &Arc<Ble> { self.ble.get().expect("set before any message is handled") }

    /// The device that switching controls: the remembered one, or the only one on first use.
    /// Another device that connects is listed but never picked for you.
    fn target(&self) -> Option<Arc<Host>> {
        let mut hosts = self.ble().hosts();
        hosts.retain(|h| self.settings.borrow().on(&h.id, CONNECT));
        let wanted = self.settings.borrow().device.clone();
        if wanted.is_empty() { return if hosts.len() == 1 { hosts.into_iter().next() } else { None }; }
        hosts.into_iter().find(|h| h.id == wanted)
    }

    /// Bring the window, bubble, tray and sound in line with the devices and settings.
    fn refresh(&self) {
        let hosts = self.ble().hosts();
        let active = self.active.borrow().clone();
        if active.is_some_and(|a| !hosts.contains(&a)) { self.leave("The device disconnected", true, true); }
        let target = self.target();
        for h in &hosts {
            // Only devices that have been used or changed are remembered.
            let mut s = self.settings.borrow_mut();
            let used = s.looks.contains_key(&h.id) || s.device == h.id;
            if used && s.look(&h.id).seen != h.name { s.look(&h.id).seen = h.name.clone(); s.save(); }
        }
        *self.listed.borrow_mut() = hosts;
        let s = self.settings.borrow().clone();
        self.ble().watch(s.looks.keys().filter(|id| *id != PC && s.on(id, CONNECT)).cloned().collect());
        self.ble().control(self.active.borrow().as_ref().map_or("", |a| &a.id));
        self.ble().keep_keyboard_fast(s.fast_keyboard);
        let stuck = self.ble().stuck();
        let before = self.stuck.replace(stuck.clone());
        if let Some(id) = stuck.iter().find(|id| !before.contains(id)) {
            if self.active.borrow().as_ref().is_some_and(|a| a.id == *id) { self.leave("The device stopped taking input", true, false); }
            self.tell(&format!("{}'s Bluetooth is stuck, so it ignores the mouse and keyboard. Open Telehand and press Reconnect.", s.side(id).name));
        }
        if let Some(b) = self.bubble.get() {
            let mut sides = [s.side(PC), target.as_ref().map_or(Side { icon: "tablet", color: 0x2563EB, ..Default::default() }, |t| self.side(t))];
            if !s.bubble_name { for x in &mut sides { x.name.clear(); } }
            b.set(bubble::State { show: s.bubble, remote: self.active.borrow().is_some(), sides });
        }
        if let Some(a) = self.audio.get() { a.set(Want { on: s.audio && target.as_ref().is_none_or(|t| s.on(&t.id, SOUND)), device: target.map(|t| t.name.clone()), auto_pause: s.auto_pause }); }
        self.tray(NIM_MODIFY, None);
        self.redraw();
    }

    fn side(&self, h: &Host) -> Side {
        let s = self.settings.borrow();
        if s.looks.contains_key(&h.id) { return s.side(&h.id); }
        Side { name: h.name.clone(), icon: icons::guess(&h.name), color: 0x2563EB }
    }

    /// The mouse and keyboard just changed sides.
    fn switched(&self) {
        self.slide.set(Some(Instant::now()));
        self.animate();
        self.refresh();
    }

    fn change(&self, f: impl FnOnce(&mut Settings)) {
        f(&mut self.settings.borrow_mut());
        self.settings.borrow().save();
        self.refresh();
    }

    fn tray(&self, action: NOTIFY_ICON_MESSAGE, message: Option<&str>) {
        fn put(to: &mut [u16], text: &str) {
            let max = to.len() - 1;
            for (d, s) in to[..max].iter_mut().zip(text.encode_utf16()) { *d = s; }
        }
        let mut d = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.main, uID: 1, uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
            uCallbackMessage: WM_TRAY, hIcon: self.icon, ..Default::default() };
        put(&mut d.szTip, &format!("Telehand: {}", self.ble().status()));
        if let Some(m) = message {
            d.uFlags |= NIF_INFO;
            put(&mut d.szInfoTitle, "Telehand");
            put(&mut d.szInfo, m);
        }
        unsafe { let _ = Shell_NotifyIconW(action, &d); }
    }

    fn tell(&self, message: &str) { self.tray(NIM_MODIFY, Some(message)) }

    fn menu(&self) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, ID_OPEN, w!("Open Telehand"));
            let (hosts, target) = (self.usable(), self.target());
            for (i, h) in hosts.iter().enumerate() {
                let key = if target.as_ref() == Some(h) { format!("\t{}", hotkey_name(self.settings.borrow().hotkey)) } else { String::new() };
                let _ = AppendMenuW(menu, MF_STRING, ID_CONTROL + i, &HSTRING::from(format!("Control {}{key}", self.side(h).name)));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, ID_RECONNECT, w!("Restart this PC's Bluetooth"));
            let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, w!("Quit (devices may need pairing again)"));
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = SetForegroundWindow(self.main); // otherwise the menu won't close when you click elsewhere
            let picked = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD, p.x, p.y, None, self.main, None).0 as usize;
            let _ = DestroyMenu(menu);
            // By device, not by position: the list may have changed while the menu was open.
            match picked.checked_sub(ID_CONTROL).and_then(|i| hosts.get(i)) { Some(h) => self.go(&h.id), None => self.command(picked, 0) }
        }
    }

    // ---- ways to switch ----

    fn register(&self, (mods, vk): (u8, u32)) -> bool {
        let mut m = MOD_NOREPEAT;
        for (bit, flag) in [(CTRL, MOD_CONTROL), (ALT, MOD_ALT), (SHIFT, MOD_SHIFT)] { if mods & bit != 0 { m |= flag; } }
        unsafe {
            let _ = UnregisterHotKey(Some(self.main), 1);
            RegisterHotKey(Some(self.main), 1, m, vk).is_ok()
        }
    }

    fn register_next(&self) {
        let ok = unsafe { RegisterHotKey(Some(self.main), 2, MOD_NOREPEAT | MOD_CONTROL | MOD_ALT, NEXT.1) };
        self.next_works.set(ok.is_ok());
        if let Err(e) = ok { log(&format!("Couldn't register {}: {e}", hotkey_name(NEXT))); }
    }

    fn set_hotkey(&self, new: (u8, u32)) {
        let old = self.settings.borrow().hotkey;
        let function_key = (0x70..=0x87).contains(&new.1);
        let problem = if new.0 & (CTRL | ALT) == 0 && !function_key { "Use Ctrl or Alt in it, or a function key.".to_string() }
            else if new == NEXT { format!("{} already goes to the next device.", hotkey_name(new)) }
            else if new == (CTRL | ALT, 0x56) || new == (CTRL | ALT, 0x43) { format!("{} is already used for copying and pasting.", hotkey_name(new)) }
            else if !self.register(new) { self.register(old); format!("{} is already used by another program.", hotkey_name(new)) }
            else { String::new() };
        if problem.is_empty() { self.change(|s| s.hotkey = new); }
        *self.problem.borrow_mut() = problem;
        self.redraw();
    }

    /// Side button and screen edge.
    fn apply_switches(&self) {
        let (button, edge) = { let s = self.settings.borrow(); (s.side_button, s.edge) };
        let target = self.main.0 as isize;
        self.side_button.borrow_mut().set(button, move || unsafe { let _ = PostMessageW(Some(HWND(target as _)), WM_TOGGLE, WPARAM(0), LPARAM(0)); });
        self.edge_armed.set(false);
        self.stop_pushing();
        unsafe { if edge != 0 { SetTimer(Some(self.main), TIMER_EDGE, 30, None); } else { let _ = KillTimer(Some(self.main), TIMER_EDGE); } }
    }

    /// Once the pointer reaches the chosen edge it stops moving, so listen to the mouse itself to notice a push.
    fn check_edge(&self) {
        if self.active.borrow().is_some() || self.entering.borrow().is_some() { return self.stop_pushing(); }
        let away = self.distance_from_edge();
        if away > 0 {
            self.stop_pushing();
            if away > 20 { self.edge_armed.set(true); }
        } else if self.edge_armed.get() && self.push.get().is_none() {
            self.push.set(Some((Instant::now(), 0)));
            self.listen_to_mouse(true);
        }
    }

    fn distance_from_edge(&self) -> i32 {
        unsafe {
            let mut p = POINT::default();
            if GetCursorPos(&mut p).is_err() { return i32::MAX; }
            let (left, width) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN));
            if self.settings.borrow().edge > 0 { left + width - 1 - p.x } else { p.x - left }
        }
    }

    fn listen_to_mouse(&self, on: bool) {
        let d = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE }, hwndTarget: if on { self.main } else { HWND::default() } };
        if let Err(e) = unsafe { RegisterRawInputDevices(&[d], std::mem::size_of::<RAWINPUTDEVICE>() as u32) } { log(&format!("Couldn't watch the screen edge: {e}")); }
    }

    fn stop_pushing(&self) { if self.push.take().is_some() { self.listen_to_mouse(false); } }

    fn raw_mouse(&self, l: LPARAM) {
        let Some((since, sum)) = self.push.get() else { return };
        let mut r = RAWINPUT::default();
        let mut size = std::mem::size_of::<RAWINPUT>() as u32;
        let n = unsafe { GetRawInputData(HRAWINPUT(l.0 as _), RID_INPUT, Some(&mut r as *mut _ as _), &mut size, std::mem::size_of::<RAWINPUTHEADER>() as u32) };
        if n == u32::MAX || r.header.dwType != RIM_TYPEMOUSE.0 { return; }
        let m = unsafe { r.data.mouse };
        if m.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 != 0 { return; }
        let sum = (if since.elapsed() > PUSH_TIME { 0 } else { sum }) + m.lLastX * self.settings.borrow().edge;
        self.push.set(Some((if sum <= m.lLastX.abs() { Instant::now() } else { since }, sum.max(0))));
        if sum < PUSH_TO_ENTER || self.distance_from_edge() > 0 { return; }
        self.stop_pushing();
        self.edge_armed.set(false);
        // Not in the middle of typing, a drag, a game or a presentation.
        let (keys, buttons) = capture::pressed();
        let busy = matches!(unsafe { SHQueryUserNotificationState() }, Ok(QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE));
        if busy || buttons != 0 || !keys.is_empty() { return; }
        if let Some(host) = self.target() { self.begin(host, true); }
    }

    // ---- taking and giving back control ----

    fn reconnect(&self) {
        self.leave("Reconnecting", true, false);
        self.ble().reconnect();
        self.redraw();
    }

    /// The connected devices that switching may go to, in the order Home shows them.
    fn usable(&self) -> Vec<Arc<Host>> {
        let mut hosts = self.listed.borrow().clone();
        hosts.retain(|h| self.settings.borrow().usable(&h.id));
        hosts.sort_by(|a, b| a.id.cmp(&b.id));
        hosts
    }

    fn toggle(&self) {
        if self.active.borrow().is_some() { return self.leave("Shortcut", true, false); }
        match self.target() {
            Some(host) => self.begin(host, false),
            None => self.tell("No chosen device is connected. Open Telehand to pair or choose one."),
        }
    }

    /// Control this device, or come back if it is the one being controlled.
    fn go(&self, id: &str) {
        let active = self.active.borrow().as_ref().map(|a| a.id.clone());
        if active.is_some() { self.leave("Switching", true, false); }
        if active.as_deref() == Some(id) { return; }
        let host = self.listed.borrow().iter().find(|h| h.id == id).cloned();
        if let Some(h) = host { self.begin(h, false); }
    }

    /// The PC, each connected device in the order Home shows them, then the PC again.
    fn next(&self) {
        let hosts = self.usable();
        let active = self.active.borrow().clone();
        if active.is_some() { self.leave("Next device", true, false); }
        let i = active.as_ref().and_then(|a| hosts.iter().position(|h| h == a)).map_or(0, |i| i + 1);
        match hosts.get(i) {
            Some(h) => self.begin(h.clone(), false),
            None if active.is_none() => self.tell("No device is connected. Open Telehand to pair one."),
            None => {}
        }
    }

    /// Take over only once everything is let go, so the app in front sees its keys released.
    fn begin(&self, host: Arc<Host>, by_edge: bool) {
        if !self.settings.borrow().usable(&host.id) {
            if !by_edge { self.tell(&format!("The mouse and keyboard are both off for {}. Turn one on in Telehand, under Devices.", self.side(&host).name)); }
            return;
        }
        *self.entering.borrow_mut() = Some((host, Instant::now(), by_edge));
        unsafe { SetTimer(Some(self.main), TIMER_ENTER, 15, None); }
    }

    fn try_enter(&self) {
        let Some((host, since, by_edge)) = self.entering.borrow().clone() else { return };
        let (keys, buttons) = capture::pressed();
        // Keys held since the last device don't show in `pressed`, as Windows never saw them go down.
        if !keys.is_empty() || buttons != 0 || self.capture.borrow().draining() {
            if since.elapsed() > Duration::from_secs(2) {
                log(&format!("Gave up taking control; still held: {keys:x?} buttons {buttons}"));
                self.cancel_enter();
                if !by_edge { self.tell("A key or mouse button is still held down. Let go and try again."); }
            }
            return;
        }
        self.cancel_enter();
        let s = self.settings.borrow().clone();
        unsafe {
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            // Come back a little inside the edge, or the pointer would be pushing against it again.
            if by_edge { at.x -= 40 * s.edge; }
            self.before.set((GetForegroundWindow(), at));
            let side = self.side(&host);
            self.banner_color.set(side.color);
            let parked = self.show_banner(&side.name);
            // Our own window must be in front: keys typed into an administrator's window never reach the hooks.
            keybd_event(0xE8, 0, KEYBD_EVENT_FLAGS(0), 0); // an unassigned key; having sent the last input lets us come forward
            keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
            let _ = SetForegroundWindow(self.banner);
            if GetForegroundWindow() != self.banner {
                let _ = ShowWindow(self.banner, SW_HIDE);
                log("Couldn't come to the front");
                return self.tell("Windows kept another window in front. Open Telehand and use its Control button.");
            }
            let _ = SetCursorPos(parked.x, parked.y);
            self.parked.set(parked);
        }
        let (ble, to, target) = (self.ble().clone(), host.clone(), self.main.0 as isize);
        ble.release_all(&host);
        let (mouse, keyboard, reverse) = (s.on(&host.id, MOUSE), s.on(&host.id, KEYBOARD), s.on(&host.id, REVERSE));
        let edge = if mouse { s.edge } else { 0 }; // its pointer never moves, so it can't be pushed back out
        if edge != 0 {
            // Start at the device's near edge, so that pushing back against it means "return".
            for _ in 0..4 {
                ble.send(&host, Report::Motion { buttons: 0, dx: -1500 * s.edge, dy: 0, wheel: 0, pan: 0 });
                ble.send(&host, Report::Button(0));
            }
        }
        let ok = self.capture.borrow_mut().start(
            Options { swap_ctrl_cmd: s.on(&host.id, CTRL_AS_CMD), speed: s.option(&host.id, SPEED) as f64 / 100.0, hotkey: s.hotkey, switch_button: s.side_button, edge, injected_only: false },
            move |r| match r {
                Report::Keyboard(_) | Report::Media(_) if !keyboard => {}
                Report::Motion { .. } | Report::Button(_) if !mouse => {}
                Report::Motion { buttons, dx, dy, wheel, pan } if reverse => ble.send(&to, Report::Motion { buttons, dx, dy, wheel: -wheel, pan: -pan }),
                r => ble.send(&to, r),
            },
            move |e| unsafe { let _ = PostMessageW(Some(HWND(target as _)), WM_EVENT, WPARAM(e as usize), LPARAM(0)); });
        if !ok {
            unsafe { let _ = ShowWindow(self.banner, SW_HIDE); }
            log("Windows refused the input hooks");
            return self.tell("Windows didn't allow Telehand to take the mouse and keyboard.");
        }
        unsafe {
            // Again, now that the hooks hold it still: the mouse may have moved while they were being set up.
            let mut at = self.parked.get();
            let _ = SetCursorPos(at.x, at.y);
            let _ = GetCursorPos(&mut at);
            self.parked.set(at);
            SetTimer(Some(self.main), TIMER_WATCH, 200, None);
        }
        log(&format!("Controlling {}", host.name));
        if s.device != host.id {
            let mut s = self.settings.borrow_mut();
            s.device = host.id.clone();
            s.look(&host.id).seen = host.name.clone();
            s.save();
        }
        *self.active.borrow_mut() = Some(host);
        self.switched();
    }

    fn cancel_enter(&self) {
        *self.entering.borrow_mut() = None;
        unsafe { let _ = KillTimer(Some(self.main), TIMER_ENTER); }
    }

    /// `drain`: keep swallowing keys still held. Off when their release can't be seen, as after a desktop switch.
    fn leave(&self, why: &str, drain: bool, tell: bool) {
        self.cancel_enter();
        // Before the check below: after Ctrl+Alt+Del control has already ended, but the hooks are still waiting for
        // key releases that only the secure screen saw. Left alone they would keep swallowing the PC's keyboard.
        if !drain { self.capture.borrow_mut().stop(); }
        let Some(host) = self.active.borrow_mut().take() else { return };
        if drain { self.capture.borrow_mut().finish(); }
        self.ble().release_all(&host);
        self.edge_armed.set(false);
        log(&format!("Control returned to the PC: {why}"));
        unsafe {
            let _ = KillTimer(Some(self.main), TIMER_WATCH);
            let in_front = GetForegroundWindow() == self.banner;
            let (window, at) = self.before.get();
            if in_front {
                let _ = SetCursorPos(at.x, at.y);
                if IsWindow(Some(window)).as_bool() { let _ = SetForegroundWindow(window); }
            }
            let _ = ShowWindow(self.banner, SW_HIDE);
        }
        if tell { self.tell(&format!("{why}. Your mouse and keyboard are back on this PC.")); }
        self.switched();
    }

    /// Anything here means input may be reaching the PC, so give it all back.
    fn watch(&self) {
        if self.active.borrow().is_none() { return; }
        unsafe {
            if GetForegroundWindow() != self.banner { return self.leave("Another window came to the front", true, true); }
            let (mut at, p) = (POINT::default(), self.parked.get());
            if GetCursorPos(&mut at).is_ok() && (at.x - p.x).abs().max((at.y - p.y).abs()) > 3 { self.leave("The PC's pointer moved", true, true); }
        }
    }

    /// Returns where to park the PC's pointer: the middle of the banner.
    unsafe fn show_banner(&self, name: &str) -> POINT {
        set_text(self.banner, &format!("Controlling {}\n{} to return{}", name, hotkey_name(self.settings.borrow().hotkey),
            if self.usable().len() > 1 { format!(" · {} for the next", hotkey_name(NEXT)) } else { String::new() }));
        let dpi = GetDpiForWindow(self.banner) as i32;
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let (w, h) = (340 * dpi / 96, 72 * dpi / 96);
        let (x, y) = ((sw - w) / 2, sh * 3 / 4 - h / 2);
        let _ = SetWindowPos(self.banner, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW);
        let _ = InvalidateRect(Some(self.banner), None, true);
        POINT { x: x + w / 2, y: y + h / 2 }
    }

    // ---- copy and paste ----

    /// The device in control, if its keyboard is on.
    fn typing_to(&self) -> Option<Arc<Host>> {
        let host = self.active.borrow().clone()?;
        if self.settings.borrow().on(&host.id, KEYBOARD) { return Some(host); }
        self.tell(&format!("The keyboard is off for {}, so nothing can be typed there.", self.side(&host).name));
        None
    }

    fn paste(&self) {
        let Some(host) = self.typing_to() else { return };
        let Some(text) = clip::get_text().filter(|t| !t.is_empty()) else { return self.tell("There's no copied text to paste.") };
        if text.chars().count() > MAX_PASTE { return self.tell(&format!("That text is too long to type out. The limit is {MAX_PASTE} characters.")); }
        let (steps, skipped) = clip::typing(&text);
        self.ble().type_out(&host, steps);
        if skipped > 0 { self.tell(&format!("{skipped} characters such as emoji couldn't be typed and were left out.")); }
    }

    /// Press Cmd+C on the device, then run its shortcut from Spotlight. The text comes back over the network.
    fn fetch(&self) {
        let Some(host) = self.typing_to() else { return };
        if self.server.borrow().is_none() { return self.tell("To copy from the device, open Telehand, go to Copy and paste, and turn on \"Receive copied text\"."); }
        const CMD: u8 = 8;
        let key = |m: u8, k: u8| [Step::Report(Report::Keyboard([m, 0, 0, 0, 0, 0, 0, 0])), Step::Report(Report::Keyboard([m, 0, k, 0, 0, 0, 0, 0])), Step::Report(Report::Keyboard([0; 8]))];
        let mut steps: Vec<Step> = key(CMD, 0x06).into();
        steps.push(Step::Wait(400));
        steps.extend(key(CMD, 0x2C));
        steps.push(Step::Wait(800));
        steps.extend(clip::typing(SHORTCUT).0);
        steps.push(Step::Wait(1000));
        steps.extend(key(0, 0x28));
        self.ble().type_out(&host, steps);
    }

    fn apply_receive(&self) {
        self.server.replace(None);
        if !self.settings.borrow().receive { return; }
        if self.settings.borrow().token.is_empty() {
            let Some(t) = clip::new_token() else { return log("Couldn't make a key for receiving text") };
            self.change(|s| s.token = t);
        }
        let (token, target) = (self.settings.borrow().token.clone(), self.main.0 as isize);
        let started = clip::Server::start(PORT, token, move |text| {
            let ok = clip::set_text(&text);
            unsafe { let _ = PostMessageW(Some(HWND(target as _)), WM_RECEIVED, WPARAM(ok as usize), LPARAM(0)); }
        });
        match started {
            Ok(s) => { self.server.replace(Some(s)); }
            Err(e) => { log(&format!("Couldn't listen for copied text: {e}")); self.tell("Telehand couldn't start receiving copied text. Another program may be using its network port."); }
        }
    }

    fn act(&self, a: Act) {
        match a {
            Act::Page(p) => self.open(p),
            Act::Control(id) => self.go(&id),
            Act::Pick(id) => {
                // Remember its name, so that it is shown even before it has been used.
                if let Some(h) = self.listed.borrow().iter().find(|h| h.id == id) { self.settings.borrow_mut().look(&id).seen = h.name.clone(); }
                *self.picked.borrow_mut() = id;
                self.redraw();
            }
            Act::Use(id) => {
                self.leave("Another device was chosen", true, false);
                self.change(|s| s.device = id);
            }
            Act::Remove(id) => {
                *self.picked.borrow_mut() = PC.into();
                self.change(|s| { s.looks.remove(&id); if s.device == id { s.device.clear(); } });
            }
            Act::Name => self.edit_name(),
            Act::Icon(key) => { let id = self.picked.borrow().clone(); self.change(|s| s.look(&id).icon = key.into()); }
            Act::Color(c) => { let id = self.picked.borrow().clone(); self.change(|s| s.look(&id).color = Some(c)); }
            Act::Hotkey(i) => { self.stop_recording(); self.set_hotkey(HOTKEYS[i]); }
            Act::Record => {
                if self.recording.get() { return self.stop_recording(); }
                // Otherwise the current shortcut would switch instead of being typed here.
                unsafe { for id in [1, 2] { let _ = UnregisterHotKey(Some(self.main), id); } }
                self.recording.set(true);
                self.problem.borrow_mut().clear();
                self.redraw();
            }
            Act::Side(b) => { self.change(|s| s.side_button = b); self.apply_switches(); }
            Act::Edge(e) => { self.change(|s| s.edge = e); self.apply_switches(); }
            Act::Speed => {}
            Act::Options(on) => { self.options.set(on); self.redraw(); }
            Act::Option(key) => {
                let id = self.picked.borrow().clone();
                self.change(|s| { let on = s.on(&id, key); s.set_option(&id, key, !on as i32); });
            }
            Act::Bubble => self.change(|s| s.bubble ^= true),
            Act::BubbleName => self.change(|s| s.bubble_name ^= true),
            Act::Preview => { self.preview.set((!self.preview.get().0, Some(Instant::now()))); self.animate(); }
            Act::Audio => self.change(|s| s.audio ^= true),
            Act::Reconnect => self.reconnect(),
            Act::SoundAgain => if let Some(a) = self.audio.get() { a.again(); },
            Act::FastKeyboard => self.change(|s| s.fast_keyboard ^= true),
            Act::AutoPause => self.change(|s| s.auto_pause ^= true),
            Act::Receive => { self.change(|s| s.receive ^= true); self.apply_receive(); self.open(Page::Copying); }
            Act::CopyAddress => { let a = self.address.borrow().clone(); self.copied.set(a.is_some_and(|a| clip::set_text(&a))); self.redraw(); }
            Act::Startup => { set_starts_with_windows(!starts_with_windows()); self.redraw(); }
        }
    }

    fn animate(&self) { unsafe { SetTimer(Some(self.main), TIMER_SLIDE, 15, None); } }

    fn command(&self, id: usize, code: u32) {
        match id {
            ID_NAME if code == EN_CHANGE => self.name_typed(),
            ID_NAME if code == EN_KILLFOCUS => { unsafe { let _ = ShowWindow(self.name_box, SW_HIDE); } self.save_names(); self.redraw(); }
            ID_OPEN => self.show(),
            ID_RECONNECT => self.reconnect(),
            ID_QUIT => {
                self.leave("Quitting", true, false);
                self.save_names();
                self.ble().stop();
                self.capture.borrow_mut().stop();
                log("Telehand quit");
                unsafe { PostQuitMessage(0); }
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn on_win_event(_: HWINEVENTHOOK, event: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    let Some(app) = app() else { return };
    if event == EVENT_SYSTEM_DESKTOPSWITCH { app.leave("Windows switched to a secure screen", false, false); } else { app.watch(); }
}

unsafe extern "system" fn main_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let Some(app) = app().filter(|a| a.ble.get().is_some()) else { return DefWindowProcW(h, msg, w, l) };
    match msg {
        WM_HOTKEY if w.0 == 2 => app.next(),
        WM_HOTKEY | WM_TOGGLE => app.toggle(),
        WM_BLE_CHANGED | WM_AUDIO_CHANGED => app.refresh(),
        WM_BLE_FAILED => app.leave("The Bluetooth link failed", true, true),
        WM_EVENT if w.0 == Event::Leave as usize => app.leave("Shortcut", true, false),
        WM_EVENT if w.0 == Event::Next as usize => app.next(),
        WM_EVENT if w.0 == Event::Paste as usize => app.paste(),
        WM_EVENT => app.fetch(),
        WM_PAUSE => if let Some(t) = app.target() {
            app.ble().send(&t, Report::Media(0xB1)); // Pause, not play/pause: harmless if it's already quiet
            app.ble().send(&t, Report::Media(0));
        },
        WM_RECEIVED => app.tell(if w.0 == 1 { "Text from the device is copied. Press Ctrl+V to paste it." } else { "Text arrived from the device, but the clipboard was busy. Send it again." }),
        WM_SHOW => app.show(),
        WM_INPUT => { app.raw_mouse(l); return DefWindowProcW(h, msg, w, l); }
        WM_MENU => app.menu(),
        WM_POWERBROADCAST => { app.leave("Power change", false, false); return LRESULT(1); }
        WM_TIMER => match w.0 {
            TIMER_ENTER => app.try_enter(),
            TIMER_WATCH => app.watch(),
            TIMER_EDGE => app.check_edge(),
            TIMER_SAVE => app.save_names(),
            TIMER_SLIDE => {
                let done = |t: Option<Instant>| t.is_none_or(|t| t.elapsed() >= SLIDE);
                if done(app.slide.get()) && done(app.preview.get().1) { let _ = KillTimer(Some(h), TIMER_SLIDE); }
                app.redraw();
            }
            _ => {}
        },
        WM_TRAY => match l.0 as u32 { WM_LBUTTONUP => app.show(), WM_RBUTTONUP => app.menu(), _ => {} },
        WM_COMMAND => app.command(w.0 & 0xFFFF, (w.0 >> 16) as u32),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            app.paint(dc);
            let _ = EndPaint(h, &ps);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => {
            if app.sliding.get() { app.slide_speed(app.at(l).0); return LRESULT(0); }
            app.hover(app.act_at(app.at(l)));
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut t);
        }
        WM_MOUSELEAVE => app.hover(None),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let _ = SetFocus(Some(h));
            app.by_keyboard.set(false);
            let at = app.at(l);
            let a = app.act_at(at);
            *app.focus.borrow_mut() = a.clone();
            if a != Some(Act::Record) { app.stop_recording(); }
            match a {
                Some(Act::Speed) => { app.sliding.set(true); SetCapture(h); app.slide_speed(at.0); }
                Some(a) => app.act(a),
                None => app.redraw(),
            }
        }
        WM_LBUTTONUP if app.sliding.get() => { let _ = ReleaseCapture(); }
        WM_CAPTURECHANGED if app.sliding.replace(false) => app.settings.borrow().save(),
        WM_SETCURSOR if l.0 & 0xFFFF == HTCLIENT as isize && w.0 == h.0 as usize => {
            SetCursor(LoadCursorW(None, if app.hot.borrow().is_some() { IDC_HAND } else { IDC_ARROW }).ok());
            return LRESULT(1);
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if app.key(VIRTUAL_KEY(w.0 as u16)) => {}
        WM_SYSCHAR if app.recording.get() => {}
        WM_ACTIVATE if w.0 & 0xFFFF == 0 => app.stop_recording(),
        WM_DPICHANGED => app.layout(),
        WM_CTLCOLOREDIT => {
            let dc = HDC(w.0 as _);
            SetTextColor(dc, COLORREF(view::TEXT.swap_bytes() >> 8));
            SetBkColor(dc, COLORREF(view::INPUT.swap_bytes() >> 8));
            SetDCBrushColor(dc, COLORREF(view::INPUT.swap_bytes() >> 8));
            return LRESULT(GetStockObject(DC_BRUSH).0 as isize);
        }
        WM_CLOSE => { let _ = ShowWindow(h, SW_HIDE); } // stays in the tray so devices keep their connection
        WM_ENDSESSION if w.0 != 0 => app.leave("Windows is shutting down", false, false),
        _ => {
            if msg == RegisterWindowMessageW(w!("TaskbarCreated")) { app.tray(NIM_ADD, None); }
            return DefWindowProcW(h, msg, w, l);
        }
    }
    LRESULT(0)
}

unsafe extern "system" fn banner_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let mut r = RECT::default();
            let _ = GetClientRect(h, &mut r);
            let color = app().map_or(0, |a| a.banner_color.get());
            let mut c = Canvas::new(r.right, r.bottom, Some(color));
            let mut text = [0u16; 200];
            let n = GetWindowTextW(h, &mut text) as usize;
            if let Some(a) = app() {
                let fonts = a.fonts.get();
                let text = String::from_utf16_lossy(&text[..n]);
                let lines: Vec<_> = text.lines().zip([fonts.name, fonts.small]).map(|(t, f)| (t, f, draw::measure(f, t))).collect();
                let mut y = (r.bottom - lines.iter().map(|l| l.2.1).sum::<i32>()) / 2;
                for (t, f, size) in lines { c.text(f, t, (r.right - size.0) / 2, y, draw::ink(color), 1.0); y += size.1; }
            }
            c.paint(dc, 0, 0);
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR => { SetCursor(None); LRESULT(1) }
        WM_CLOSE => LRESULT(0),
        // A key press arriving here means the keyboard hook is gone.
        WM_KEYDOWN | WM_SYSKEYDOWN if w.0 != 0xE8 => {
            if let Some(a) = app() { a.leave("The keyboard hook stopped", true, true); }
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");

fn starts_with_windows() -> bool { unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, w!("Telehand"), RRF_RT_REG_SZ, None, None, None).is_ok() } }

fn set_starts_with_windows(on: bool) {
    let result = unsafe {
        if on {
            let Ok(exe) = std::env::current_exe() else { return };
            let value = HSTRING::from(format!("\"{}\" --background", exe.display()));
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN, w!("Telehand"), REG_SZ.0, Some(value.as_ptr() as _), (value.len() as u32 + 1) * 2)
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("Telehand"))
        }
    };
    if result.is_err() { log(&format!("Couldn't change the startup setting: {result:?}")); }
}
