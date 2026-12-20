//! Takes the mouse and keyboard away from Windows while a device is being controlled.
//! The hooks exist only during control, so normal PC use and games are untouched otherwise.
use crate::hid::{self, Keys, Report};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
use std::sync::mpsc;
use std::thread::JoinHandle;
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Key { Nothing, Usage(u8), Media(u16) }

/// What to do with one input event.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Verdict { Pass, Swallow }
use Verdict::*;

pub const CTRL: u8 = 1;
pub const ALT: u8 = 2;
pub const SHIFT: u8 = 4;
/// Goes to the next device, from the PC or from another device.
pub const NEXT: (u8, u32) = (CTRL | ALT, 0x4E);

/// Something the user asked for with a shortcut during control.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Event {
    Leave,
    /// Ctrl+Alt+N: on to the next device.
    Next,
    /// Ctrl+Alt+V: type the PC's copied text on the device.
    Paste,
    /// Ctrl+Alt+C: copy on the device and send it to the PC.
    Fetch,
}

#[derive(Clone, Copy)]
pub struct Options {
    pub swap_ctrl_cmd: bool,
    pub speed: f64,
    /// Modifier bits and virtual key.
    pub hotkey: (u8, u32),
    /// Mouse button bit that returns to the PC, or 0.
    pub switch_button: u8,
    /// Where the device sits: 1 right of the PC, -1 left, 0 = no switching at the screen edge.
    pub edge: i32,
    /// Tests only: act on injected input and leave the real mouse and keyboard alone.
    pub injected_only: bool,
}

/// Decides, event by event, what the PC sees and what the remote device gets.
///
/// Two rules keep keys from sticking: a key whose press the PC saw gets its release too, and a key
/// whose press we swallowed stays swallowed until it is let go, even after control has ended.
pub struct Machine {
    opt: Options,
    draining: bool,
    keys: Keys,
    held: HashMap<u32, Key>,
    held_buttons: u8,
    pc_keys: HashSet<u32>,
    pc_buttons: u8,
    rest: (f64, f64),
    wheel: (i32, i32),
    /// Estimated distance from the device edge next to the PC, and how hard the pointer has been pushed past it.
    depth: i32,
    push: i32,
    pub out: Vec<Report>,
    pub events: Vec<Event>,
}

/// Mouse travel past the device's edge that counts as wanting to go back.
const PUSH_TO_LEAVE: i32 = 450;
/// The device never tells us where its pointer is, so don't trust the estimate further out than this.
const MAX_DEPTH: i32 = 2500;

const LCTRL: u32 = 0x1D;
const LALT: u32 = 0x38;
const LSHIFT: u32 = 0x2A;
const RSHIFT: u32 = 0x36;
const EXT: u32 = 0x10000;

impl Machine {
    pub fn new(opt: Options, pc_keys: HashSet<u32>, pc_buttons: u8) -> Self {
        Machine { opt, draining: false, keys: Keys::default(), held: HashMap::new(), held_buttons: 0, pc_keys, pc_buttons,
            rest: (0.0, 0.0), wheel: (0, 0), depth: 0, push: 0, out: Vec::new(), events: Vec::new() }
    }

    pub fn drain(&mut self) { self.draining = true }
    pub fn drained(&self) -> bool { self.held.is_empty() && self.held_buttons == 0 }

    fn holds(&self, scan: u32) -> bool { self.held.contains_key(&scan) || self.held.contains_key(&(scan | EXT)) }

    fn mods(&self) -> u8 {
        (if self.holds(LCTRL) { CTRL } else { 0 }) | (if self.holds(LALT) { ALT } else { 0 })
            | (if self.holds(LSHIFT) || self.holds(RSHIFT) { SHIFT } else { 0 })
    }

    fn leave(&mut self) { self.end(Event::Leave) }

    fn end(&mut self, why: Event) {
        self.draining = true;
        self.events.push(why);
    }

    pub fn key(&mut self, vk: u32, scan: u32, extended: bool, down: bool) -> Verdict {
        let id = if scan == 0 { vk | 0x100_0000 } else if extended { scan | EXT } else { scan };

        if self.pc_keys.contains(&vk) {
            if down { return if self.draining { Pass } else { Swallow }; }
            self.pc_keys.remove(&vk);
            return Pass;
        }
        if self.draining {
            if self.held.contains_key(&id) {
                if !down { self.held.remove(&id); }
                return Swallow;
            }
            // Ctrl or Alt is still held but the PC doesn't know, so this would arrive as a plain letter.
            if down && (self.holds(LCTRL) || self.holds(LALT)) {
                self.held.insert(id, Key::Nothing);
                return Swallow;
            }
            return Pass;
        }
        if scan > 0xFF { return Swallow; } // Ctrl/Shift that Windows makes up around AltGr and the number pad

        if !down {
            match self.held.remove(&id) {
                Some(Key::Media(_)) => self.out.push(Report::Media(0)),
                Some(k @ Key::Usage(u)) if !self.held.values().any(|&o| o == k)
                    && self.keys.set(u, false) => { self.out.push(self.keys.report()); }
                _ => {}
            }
            return Swallow;
        }
        if self.held.contains_key(&id) { return Swallow; } // the remote device repeats held keys itself

        let mods = self.mods();
        if (mods, vk) == self.opt.hotkey {
            self.leave();
            self.held.insert(id, Key::Nothing);
            return Swallow;
        }
        if mods & (CTRL | ALT) == CTRL | ALT && (vk == 0x2E || vk == 0x6E) {
            self.leave();
            return Pass; // Ctrl+Alt+Del belongs to Windows
        }
        if (mods, vk) == NEXT {
            self.end(Event::Next);
            self.held.insert(id, Key::Nothing);
            return Swallow;
        }
        if mods == CTRL | ALT && (vk == 0x56 || vk == 0x43) {
            // The device must not see Ctrl and Alt while text is typed, though the fingers are still on them.
            if self.held.values().any(|k| matches!(k, Key::Media(_))) { self.out.push(Report::Media(0)); }
            for k in self.held.values_mut() { *k = Key::Nothing; }
            self.keys = Keys::default();
            self.out.push(self.keys.report());
            self.held.insert(id, Key::Nothing);
            self.events.push(if vk == 0x56 { Event::Paste } else { Event::Fetch });
            return Swallow;
        }
        // Modifiers still held since a paste count again, or Ctrl+A would arrive as a plain "a".
        for scan in [LCTRL, LALT, LSHIFT, RSHIFT, LCTRL | EXT, LALT | EXT] {
            if self.held.get(&scan) != Some(&Key::Nothing) { continue; }
            if let Some(u) = hid::key_usage(0, scan & 0xFF, scan & EXT != 0) {
                let u = if self.opt.swap_ctrl_cmd { hid::swap_ctrl_cmd(u) } else { u };
                self.keys.set(u, true);
                self.held.insert(scan, Key::Usage(u));
            }
        }
        let key = if let Some(m) = hid::media_usage(vk) {
            self.out.push(Report::Media(m));
            Key::Media(m)
        } else if let Some(mut u) = hid::key_usage(vk, scan, extended) {
            if self.opt.swap_ctrl_cmd { u = hid::swap_ctrl_cmd(u); }
            if self.keys.set(u, true) { self.out.push(self.keys.report()); }
            Key::Usage(u)
        } else {
            Key::Nothing
        };
        self.held.insert(id, key);
        Swallow
    }

    pub fn motion(&mut self, dx: i32, dy: i32) -> Verdict {
        if self.draining { return Pass; }
        self.rest.0 += dx as f64 * self.opt.speed;
        self.rest.1 += dy as f64 * self.opt.speed;
        let (x, y) = (self.rest.0.trunc(), self.rest.1.trunc());
        self.rest.0 -= x;
        self.rest.1 -= y;
        if x != 0.0 || y != 0.0 {
            self.out.push(Report::Motion { buttons: self.held_buttons, dx: x as i32, dy: y as i32, wheel: 0, pan: 0 });
        }
        if self.opt.edge != 0 {
            self.depth += x as i32 * self.opt.edge;
            if self.depth < 0 {
                if self.held_buttons == 0 { self.push -= self.depth; } // a drag may press against the edge without leaving
                self.depth = 0;
                if self.push > PUSH_TO_LEAVE { self.leave(); }
            } else if self.depth > 0 {
                self.push = 0;
                self.depth = self.depth.min(MAX_DEPTH);
            }
        }
        Swallow
    }

    pub fn scroll(&mut self, delta: i32, horizontal: bool) -> Verdict {
        if self.draining { return Pass; }
        let rest = if horizontal { &mut self.wheel.1 } else { &mut self.wheel.0 };
        *rest += delta;
        let n = *rest / 120;
        *rest -= n * 120;
        if n != 0 {
            let (wheel, pan) = if horizontal { (0, n) } else { (n, 0) };
            self.out.push(Report::Motion { buttons: self.held_buttons, dx: 0, dy: 0, wheel, pan });
        }
        Swallow
    }

    pub fn button(&mut self, bit: u8, down: bool) -> Verdict {
        if !down && self.pc_buttons & bit != 0 {
            self.pc_buttons &= !bit;
            return Pass;
        }
        if self.draining {
            let held = self.held_buttons & bit != 0;
            self.held_buttons &= !bit;
            // A new press means the old release went unseen, so this press and its release both belong to the PC.
            return if held && !down { Swallow } else { Pass };
        }
        if down { self.held_buttons |= bit } else { self.held_buttons &= !bit }
        if bit == self.opt.switch_button {
            if down { self.leave(); }
            return Swallow;
        }
        self.out.push(Report::Button(self.held_buttons));
        Swallow
    }
}

// ---- live hooks ----

const OFF: u8 = 0;
const ON: u8 = 1;
static MODE: AtomicU8 = AtomicU8::new(OFF);
const MSG_FINISH: u32 = WM_APP + 1;
/// Keys still held from the remote session are forgotten after this long, in case their release was never seen.
const DRAIN_LIMIT_MS: u32 = 5_000;

struct Live {
    machine: Machine,
    send: Box<dyn Fn(Report)>,
    on_event: Box<dyn Fn(Event)>,
}

// Hook callbacks run on the thread that installed them, so plain thread-local state is enough.
thread_local!(static LIVE: RefCell<Option<Live>> = const { RefCell::new(None) });

#[derive(Default)]
pub struct Capture { thread: Option<(JoinHandle<()>, u32)> }

impl Capture {
    /// `send` and `on_event` run inside the hook callback and must return quickly.
    pub fn start(&mut self, opt: Options, send: impl Fn(Report) + Send + 'static, on_event: impl Fn(Event) + Send + 'static) -> bool {
        self.stop();
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || unsafe { run(opt, Box::new(send), Box::new(on_event), tx) });
        match rx.recv() {
            Ok(Some(id)) => { self.thread = Some((handle, id)); true }
            _ => { let _ = handle.join(); false }
        }
    }

    /// Give input back now, and forget anything still held.
    pub fn stop(&mut self) {
        MODE.store(OFF, SeqCst);
        if let Some((handle, id)) = self.thread.take() {
            unsafe { let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)); }
            let _ = handle.join();
        }
    }

    /// Still swallowing keys held from the last remote session.
    pub fn draining(&self) -> bool { self.thread.as_ref().is_some_and(|t| !t.0.is_finished()) }

    /// Give input back, but keep swallowing keys that are still physically held from the remote session.
    pub fn finish(&mut self) {
        if let Some((_, id)) = &self.thread {
            unsafe { let _ = PostThreadMessageW(*id, MSG_FINISH, WPARAM(0), LPARAM(0)); }
        }
    }
}

impl Drop for Capture { fn drop(&mut self) { self.stop() } }

pub fn button_bit(vk: i32) -> u8 { match vk { 1 => 1, 2 => 2, 4 => 4, 5 => 8, 6 => 16, _ => 0 } }

/// Every key and mouse button Windows currently sees as down.
pub fn pressed() -> (HashSet<u32>, u8) {
    let mut keys = HashSet::new();
    let mut buttons = 0;
    for vk in 1..255 {
        if unsafe { GetAsyncKeyState(vk) } >= 0 { continue; }
        match button_bit(vk) { 0 => { keys.insert(vk as u32); } b => buttons |= b }
    }
    (keys, buttons)
}

unsafe fn run(opt: Options, send: Box<dyn Fn(Report)>, on_event: Box<dyn Fn(Event)>, ready: mpsc::Sender<Option<u32>>) {
    let mut msg = MSG::default();
    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE); // creates this thread's message queue
    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST); // Windows drops hooks that answer slowly
    // Hooks first, then the snapshot of held keys: events wait until this thread reads messages, so none slip between.
    let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0);
    let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), None, 0);
    let (keys, buttons) = pressed();
    LIVE.with(|l| *l.borrow_mut() = Some(Live { machine: Machine::new(opt, keys, buttons), send, on_event }));
    MODE.store(ON, SeqCst);
    let ok = kb.is_ok() && ms.is_ok();
    let _ = ready.send(ok.then(|| GetCurrentThreadId()));
    let mut timer = 0;
    while ok && GetMessageW(&mut msg, None, 0, 0).0 > 0 {
        if msg.message == WM_TIMER { break; }
        if msg.message == MSG_FINISH {
            let done = LIVE.with(|l| l.borrow_mut().as_mut().is_none_or(|l| {
                l.machine.drain();
                // Sent from here so that it follows any event handled just before control ended.
                if timer == 0 { for r in hid::RELEASE_ALL { (l.send)(r); } }
                l.machine.drained()
            }));
            if done { break; }
            if timer == 0 { timer = SetTimer(None, 0, DRAIN_LIMIT_MS, None); }
        }
    }
    if let Ok(h) = kb { let _ = UnhookWindowsHookEx(h); }
    if let Ok(h) = ms { let _ = UnhookWindowsHookEx(h); }
    LIVE.with(|l| *l.borrow_mut() = None);
}

/// Run one event through the machine and pass on whatever it produced.
fn step(injected: bool, f: impl FnOnce(&mut Machine) -> Verdict) -> Verdict {
    if MODE.load(SeqCst) == OFF { return Pass; }
    LIVE.with(|l| {
        let mut l = l.borrow_mut();
        let Some(live) = l.as_mut() else { return Pass };
        if injected != live.machine.opt.injected_only { return Pass; }
        let verdict = f(&mut live.machine);
        for r in live.machine.out.drain(..) { (live.send)(r); }
        for e in live.machine.events.drain(..) { (live.on_event)(e); }
        if live.machine.draining && verdict == Swallow {
            unsafe { let _ = PostThreadMessageW(GetCurrentThreadId(), MSG_FINISH, WPARAM(0), LPARAM(0)); }
        }
        verdict
    })
}

unsafe extern "system" fn on_key(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = *(l.0 as *const KBDLLHOOKSTRUCT);
        let has = |f: KBDLLHOOKSTRUCT_FLAGS| k.flags.0 & f.0 != 0;
        if step(has(LLKHF_INJECTED), |m| m.key(k.vkCode, k.scanCode, has(LLKHF_EXTENDED), !has(LLKHF_UP))) == Swallow { return LRESULT(1); }
    }
    CallNextHookEx(None, code, w, l)
}

unsafe extern "system" fn on_mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let e = *(l.0 as *const MSLLHOOKSTRUCT);
        let high = (e.mouseData >> 16) as u16;
        let x = if high == 1 { 8 } else { 16 };
        let verdict = step(e.flags & LLMHF_INJECTED != 0, |m| match w.0 as u32 {
            WM_MOUSEMOVE => {
                // The swallowed cursor never moves, so the distance from it is the movement.
                let mut at = POINT::default();
                if GetCursorPos(&mut at).is_ok() { m.motion(e.pt.x - at.x, e.pt.y - at.y) } else { Pass }
            }
            WM_LBUTTONDOWN => m.button(1, true),
            WM_LBUTTONUP => m.button(1, false),
            WM_RBUTTONDOWN => m.button(2, true),
            WM_RBUTTONUP => m.button(2, false),
            WM_MBUTTONDOWN => m.button(4, true),
            WM_MBUTTONUP => m.button(4, false),
            WM_XBUTTONDOWN => m.button(x, true),
            WM_XBUTTONUP => m.button(x, false),
            WM_MOUSEWHEEL => m.scroll(high as i16 as i32, false),
            WM_MOUSEHWHEEL => m.scroll(high as i16 as i32, true),
            _ => Pass,
        });
        if verdict == Swallow { return LRESULT(1); }
    }
    CallNextHookEx(None, code, w, l)
}

// ---- mouse side button while using the PC ----

thread_local!(static SIDE: RefCell<Option<(u8, bool, Box<dyn Fn()>)>> = const { RefCell::new(None) });

/// Watches one mouse side button and keeps it from other programs. Exists only while that option is on.
/// During control the main hook is ahead of this one and deals with the button itself.
#[derive(Default)]
pub struct SideButton { thread: Option<(JoinHandle<()>, u32)> }

impl SideButton {
    pub fn set(&mut self, bit: u8, pressed: impl Fn() + Send + 'static) {
        if let Some((handle, id)) = self.thread.take() {
            unsafe { let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)); }
            let _ = handle.join();
        }
        if bit == 0 { return; }
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || unsafe {
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            SIDE.with(|s| *s.borrow_mut() = Some((bit, false, Box::new(pressed))));
            let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(on_side), None, 0);
            let _ = tx.send(GetCurrentThreadId());
            if let Ok(h) = hook {
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
                let _ = UnhookWindowsHookEx(h);
            }
        });
        if let Ok(id) = rx.recv() { self.thread = Some((handle, id)); }
    }
}

unsafe extern "system" fn on_side(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let msg = w.0 as u32;
    if code == HC_ACTION as i32 && (msg == WM_XBUTTONDOWN || msg == WM_XBUTTONUP) {
        let e = *(l.0 as *const MSLLHOOKSTRUCT);
        let bit = if (e.mouseData >> 16) == 1 { 8 } else { 16 };
        let mine = SIDE.with(|s| match s.borrow_mut().as_mut() {
            Some((b, held, pressed)) if *b == bit && e.flags & LLMHF_INJECTED == 0 => {
                if msg == WM_XBUTTONDOWN { *held = true; pressed(); true } else { std::mem::take(held) }
            }
            _ => false,
        });
        if mine { return LRESULT(1); }
    }
    CallNextHookEx(None, code, w, l)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hid::Report::*;

    fn opt() -> Options { Options { swap_ctrl_cmd: false, speed: 1.0, hotkey: (super::CTRL | super::ALT, 0x42), switch_button: 0, edge: 0, injected_only: false } }
    fn machine() -> Machine { Machine::new(opt(), HashSet::new(), 0) }
    fn kb(m: u8, k: &[u8]) -> Report { let mut r = [0; 8]; r[0] = m; r[2..2 + k.len()].copy_from_slice(k); Keyboard(r) }
    const CTRL: (u32, u32, bool) = (0xA2, 0x1D, false);
    const ALT: (u32, u32, bool) = (0xA4, 0x38, false);
    const A: (u32, u32, bool) = (0x41, 0x1E, false);
    const B: (u32, u32, bool) = (0x42, 0x30, false);
    const DEL: (u32, u32, bool) = (0x2E, 0x53, true);
    fn press(m: &mut Machine, k: (u32, u32, bool), down: bool) -> Verdict { m.key(k.0, k.1, k.2, down) }

    #[test]
    fn typing_is_swallowed_and_forwarded_without_repeats() {
        let mut m = machine();
        for d in [true, true, true, false] { assert_eq!(press(&mut m, A, d), Swallow); }
        assert_eq!(m.out, vec![kb(0, &[4]), kb(0, &[])]);
    }

    #[test]
    fn ctrl_can_act_as_cmd() {
        let mut m = Machine::new(Options { swap_ctrl_cmd: true, ..opt() }, HashSet::new(), 0);
        press(&mut m, CTRL, true);
        press(&mut m, A, true);
        assert_eq!(m.out, vec![kb(8, &[]), kb(8, &[4])]);
    }

    #[test]
    fn keys_down_before_control_are_released_on_the_pc_only() {
        let mut m = Machine::new(opt(), HashSet::from([0xA2]), 1);
        assert_eq!(press(&mut m, CTRL, true), Swallow);
        assert_eq!(press(&mut m, CTRL, false), Pass);
        assert_eq!(m.button(1, false), Pass);
        assert!(m.out.is_empty());
        assert_eq!(press(&mut m, CTRL, true), Swallow);
        assert_eq!(m.out, vec![kb(1, &[])]);
    }

    #[test]
    fn hotkey_leaves_and_swallows_until_everything_is_let_go() {
        let mut m = machine();
        press(&mut m, CTRL, true);
        press(&mut m, ALT, true);
        assert_eq!(press(&mut m, B, true), Swallow);
        assert!(m.events == [Event::Leave] && !m.drained());
        m.out.clear();
        assert_eq!(press(&mut m, B, true), Swallow);   // repeat
        assert_eq!(press(&mut m, B, false), Swallow);
        assert_eq!(press(&mut m, A, true), Swallow);   // Ctrl+Alt still down, PC can't know
        assert_eq!(press(&mut m, A, false), Swallow);
        assert_eq!(press(&mut m, CTRL, false), Swallow);
        assert_eq!(press(&mut m, ALT, false), Swallow);
        assert!(m.drained() && m.out.is_empty());
        assert_eq!(press(&mut m, A, true), Pass);
        assert_eq!(m.motion(5, 5), Pass);
        assert_eq!(m.button(1, true), Pass);
    }

    #[test]
    fn next_device_swallows_its_keys_until_let_go() {
        let mut m = machine();
        press(&mut m, CTRL, true);
        press(&mut m, ALT, true);
        m.out.clear();
        for _ in 0..3 { assert_eq!(m.key(0x4E, 0x31, false, true), Swallow); } // held, so it repeats
        assert_eq!(m.events, [Event::Next]);
        assert!(m.out.is_empty() && !m.drained());
        m.key(0x4E, 0x31, false, false);
        press(&mut m, ALT, false);
        press(&mut m, CTRL, false);
        assert!(m.out.is_empty() && m.drained());
    }

    #[test]
    fn ctrl_alt_del_reaches_windows() {
        let mut m = machine();
        press(&mut m, CTRL, true);
        press(&mut m, ALT, true);
        assert_eq!(press(&mut m, DEL, true), Pass);
        assert_eq!(m.events, [Event::Leave]);
    }

    #[test]
    fn a_held_mouse_button_drains() {
        let mut m = machine();
        m.button(1, true);
        m.drain();
        assert!(!m.drained());
        assert_eq!(m.button(1, false), Swallow);
        assert!(m.drained());
    }

    #[test]
    fn a_button_whose_release_was_missed_does_not_stick_on_the_pc() {
        let mut m = machine();
        m.button(1, true);
        m.drain();
        assert_eq!(m.button(1, true), Pass);
        assert_eq!(m.button(1, false), Pass);
        assert!(m.drained());
    }

    #[test]
    fn speed_and_wheel_keep_their_remainders() {
        let mut m = Machine::new(Options { speed: 0.5, ..opt() }, HashSet::new(), 0);
        for _ in 0..4 { m.motion(1, 0); }
        for _ in 0..4 { m.scroll(60, false); }
        let (x, w) = m.out.iter().fold((0, 0), |a, r| match r { Motion { dx, wheel, .. } => (a.0 + dx, a.1 + wheel), _ => a });
        assert_eq!((x, w), (2, 2));
    }

    #[test]
    fn custom_hotkey_needs_exactly_its_modifiers() {
        let mut m = Machine::new(Options { hotkey: (super::CTRL, 0x41), ..opt() }, HashSet::new(), 0);
        press(&mut m, CTRL, true);
        press(&mut m, ALT, true);
        press(&mut m, A, true);
        press(&mut m, A, false);
        assert!(m.events.is_empty());
        press(&mut m, ALT, false);
        press(&mut m, A, true);
        assert_eq!(m.events, [Event::Leave]);
    }

    #[test]
    fn paste_lets_go_of_the_modifiers_first() {
        let mut m = machine();
        press(&mut m, CTRL, true);
        press(&mut m, ALT, true);
        m.out.clear();
        assert_eq!(m.key(0x56, 0x2F, false, true), Swallow);
        assert_eq!((m.out.as_slice(), m.events.as_slice()), ([kb(0, &[])].as_slice(), [Event::Paste].as_slice()));
        m.key(0x56, 0x2F, false, false);
        press(&mut m, ALT, false);
        press(&mut m, CTRL, false);
        assert_eq!(m.out.len(), 1, "letting go must not send anything more");
        assert!(m.drained());
    }

    #[test]
    fn modifiers_still_held_after_a_paste_work_again() {
        let mut m = machine();
        press(&mut m, CTRL, true);
        press(&mut m, ALT, true);
        m.key(0x56, 0x2F, false, true);
        m.key(0x56, 0x2F, false, false);
        press(&mut m, ALT, false);
        m.out.clear();
        press(&mut m, A, true);
        press(&mut m, A, false);
        press(&mut m, CTRL, false);
        assert_eq!(m.out, vec![kb(1, &[4]), kb(1, &[]), kb(0, &[])]);
    }

    #[test]
    fn dragging_counts_as_moving_but_not_as_pushing() {
        let mut m = Machine::new(Options { edge: 1, ..opt() }, HashSet::new(), 0);
        m.button(1, true);
        m.motion(800, 0);
        m.button(1, false);
        m.motion(-700, 0);
        m.button(1, true);
        m.motion(-900, 0);
        assert!(m.events.is_empty());
    }

    #[test]
    fn pushing_past_the_near_edge_leaves() {
        let mut m = Machine::new(Options { edge: 1, ..opt() }, HashSet::new(), 0);
        m.motion(600, 0);
        m.motion(-600, 0);
        m.motion(-400, 0);
        assert!(m.events.is_empty());
        m.motion(5, 0); // moving back in starts over
        m.motion(-405, 0);
        assert!(m.events.is_empty());
        m.motion(-100, 0);
        assert_eq!(m.events, [Event::Leave]);
        assert_eq!(m.motion(-5, 0), Pass);
    }

    #[test]
    fn side_button_leaves_and_never_reaches_the_device() {
        let mut m = Machine::new(Options { switch_button: 8, ..opt() }, HashSet::new(), 0);
        assert_eq!(m.button(8, true), Swallow);
        assert_eq!(m.events, [Event::Leave]);
        assert_eq!(m.button(8, false), Swallow);
        assert!(m.out.is_empty() && m.drained());
    }

    /// Real hooks, fed with made-up input only. Run with: cargo test live -- --ignored
    #[test]
    #[ignore]
    fn live_hooks_swallow_injected_input() {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let (tx, rx) = mpsc::channel();
        let (ltx, lrx) = mpsc::channel();
        let mut c = Capture::default();
        assert!(c.start(Options { injected_only: true, ..opt() }, move |r| { let _ = tx.send(r); }, move |e| { let _ = ltx.send(e); }));
        let key = |vk: u16, scan: u16, up: bool| unsafe {
            keybd_event(vk as u8, scan as u8, if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, 0);
            std::thread::sleep(std::time::Duration::from_millis(15));
        };
        key(0xA0, 0x2A, false);
        key(0xA0, 0x2A, true);
        unsafe { mouse_event(MOUSEEVENTF_MOVE, 3, 0, 0, 0); }
        std::thread::sleep(std::time::Duration::from_millis(50));
        let got: Vec<_> = rx.try_iter().collect();
        assert_eq!(got[..2], [kb(2, &[]), kb(0, &[])]);
        assert!(matches!(got[2], Motion { dx, .. } if dx > 0), "{got:?}");
        key(0xA2, 0x1D, false); key(0xA4, 0x38, false); key(0x42, 0x30, false);
        assert_eq!(lrx.recv_timeout(std::time::Duration::from_secs(1)), Ok(Event::Leave));
        key(0x42, 0x30, true); key(0xA4, 0x38, true); key(0xA2, 0x1D, true);
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(c.thread.as_ref().unwrap().0.is_finished(), "hooks should remove themselves once keys are up");
        let (keys, _) = pressed();
        assert!(!keys.contains(&0xA2) && !keys.contains(&0xA4) && !keys.contains(&0x42));
    }
}
