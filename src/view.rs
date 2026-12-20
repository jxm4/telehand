//! Draws the Telehand window from a plain description of its state, and says what each spot does when clicked.
use crate::bubble;
use crate::draw::{self, ink, mix, rect, Canvas, Font, Rect};
use crate::icons::{Side, ICONS};
use crate::store::*;

pub const WIDTH: i32 = 960;
pub const HEIGHT: i32 = 640;
pub const BACK: u32 = 0x1C1C1F;
pub const NAV: u32 = 0x151518;
const CARD: u32 = 0x252529;
const HOVER: u32 = 0x2E2E33;
const LINE: u32 = 0x3A3A40;
pub const TEXT: u32 = 0xECEAE4;
const MUTED: u32 = 0x9E9C96;
pub const INPUT: u32 = 0x1B1B1E;
const ACCENT: u32 = 0x2563EB;
const BRIGHT: u32 = 0x7AA5FF;
const GOOD: u32 = 0x46BE78;
const WARN: u32 = 0xF2B04A;

const NAV_W: f32 = 216.0;
const X: f32 = 248.0;
const W: f32 = 680.0;
const TOP: f32 = 104.0;
/// Where the name's text box goes on the Devices page.
pub const NAME_BOX: Rect = Rect { x: X + W - 18.0 - 288.0, y: 302.0, w: 276.0, h: 20.0 };

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page { Home, Devices, Switching, Taskbar, Sound, Copying }

/// Name, symbol, subtitle.
const PAGES: [(Page, &str, &str, &str); 6] = [
    (Page::Home, "Home", "\u{E80F}", "Where your mouse and keyboard are right now."),
    (Page::Devices, "Devices", "\u{E772}", "How each device looks on this PC, and what it may use."),
    (Page::Switching, "Switching", "\u{E8AB}", "Ways to move between this PC and your devices."),
    (Page::Taskbar, "Taskbar bubble", "\u{E90E}", "A small bubble on the taskbar that shows who has the mouse and keyboard."),
    (Page::Sound, "Sound", "\u{E767}", "Hear the device through this PC's speakers."),
    (Page::Copying, "Copy and paste", "\u{E8C8}", "Move text between this PC and the device."),
];

/// Everything that can be clicked.
#[derive(Clone, PartialEq, Debug)]
pub enum Act {
    Page(Page), Control(String), Pick(String), Use(String), Remove(String), Name, Icon(&'static str), Color(u32), Hotkey(usize), Record,
    Side(u8), Edge(i32), Speed, Bubble, Options(bool), Option(&'static str), BubbleName, Preview, Audio, AutoPause, SoundAgain, Reconnect, FastKeyboard, Receive, CopyAddress, Startup,
}

#[derive(Clone)]
pub struct Device { pub id: String, pub side: Side, pub seen: String, pub connected: bool, pub chosen: bool }

pub struct Model {
    pub page: Page,
    pub settings: Settings,
    pub pc: Side,
    /// The device that switching goes to, if it is connected.
    pub target: Option<Side>,
    pub remote: bool,
    /// 0 = the pointer is on the PC, 1 = on the device.
    pub shown: f32,
    pub devices: Vec<Device>,
    /// Device open for editing; `PC` for the PC.
    pub picked: String,
    /// Its options are open rather than its name, icon and colour.
    pub options: bool,
    /// Name of a device that has stopped taking input.
    pub stuck: Option<String>,
    pub reconnecting: bool,
    pub hotkeys: Vec<String>,
    /// Which of `hotkeys` is in use; None for one of the user's own.
    pub preset: Option<usize>,
    pub hotkey: String,
    pub recording: bool,
    pub problem: String,
    pub computer: String,
    /// The next-device shortcut, and whether it could be registered.
    pub next: String,
    pub next_works: bool,
    pub status: String,
    pub sound: String,
    pub address: Option<String>,
    pub copied: bool,
    pub startup: bool,
    pub preview: f32,
    pub hot: Option<Act>,
    /// Set only while the keyboard is being used to get around.
    pub focus: Option<Act>,
}

#[derive(Default, Clone, Copy)]
pub struct Fonts { pub title: Font, pub name: Font, pub strong: Font, pub body: Font, pub small: Font, pub symbol: Font, pub bubble: Font }

impl Fonts {
    pub fn new(s: f32) -> Self {
        let f = |size: f32, weight| draw::font((size * s).round() as i32, weight);
        Fonts { title: f(25.0, 600), name: f(17.0, 600), strong: f(14.0, 600), body: f(14.0, 400), small: f(12.5, 400), symbol: draw::symbol_font((16.0 * s) as i32), bubble: f(13.0, 600) }
    }
    pub fn delete(self) { for f in [self.title, self.name, self.strong, self.body, self.small, self.symbol, self.bubble] { f.delete(); } }
}

/// The picture and what is clickable, in order, in units of 1/96 inch.
pub struct View<'a> { pub canvas: Canvas, pub hits: Vec<(Rect, Act)>, s: f32, f: &'a Fonts, m: &'a Model }

pub fn draw<'a>(m: &'a Model, f: &'a Fonts, s: f32) -> View<'a> {
    let canvas = Canvas::new((WIDTH as f32 * s) as i32, (HEIGHT as f32 * s) as i32, Some(BACK));
    let mut v = View { canvas, hits: Vec::new(), s, f, m };
    v.nav();
    let (_, title, _, about) = PAGES[m.page as usize];
    v.text(f.title, title, X, 32.0, TEXT);
    v.text(f.small, about, X, 68.0, MUTED);
    match m.page {
        Page::Home => v.home(),
        Page::Devices => v.devices(),
        Page::Switching => v.switching(),
        Page::Taskbar => v.taskbar(),
        Page::Sound => v.sound(),
        Page::Copying => v.copying(),
    }
    if let Some((r, _)) = m.focus.as_ref().and_then(|f| v.hits.iter().find(|h| h.1 == *f)).cloned() {
        v.outline(rect(r.x - 3.0, r.y - 3.0, r.w + 6.0, r.h + 6.0), 9.0, 2.0, BRIGHT);
    }
    v
}

impl View<'_> {
    // ---- pieces ----

    fn scale(&self, r: Rect) -> Rect { rect(r.x * self.s, r.y * self.s, r.w * self.s, r.h * self.s) }
    fn fill(&mut self, r: Rect, radius: f32, color: u32) { let r = self.scale(r); self.canvas.fill(r, radius * self.s, color, 1.0); }
    fn outline(&mut self, r: Rect, radius: f32, width: f32, color: u32) { let r = self.scale(r); self.canvas.outline(r, radius * self.s, width * self.s, color, 1.0); }
    fn icon(&mut self, key: &str, x: f32, y: f32, size: f32, line: f32, color: u32, body: Option<u32>) {
        let s = self.s;
        self.canvas.icon(key, x * s, y * s, size * s, line * s, color, body, 1.0);
    }

    fn width(&self, font: Font, t: &str) -> f32 { draw::measure(font, t).0 as f32 / self.s }
    fn height(&self, font: Font) -> f32 { draw::measure(font, "A").1 as f32 / self.s }
    fn text(&mut self, font: Font, t: &str, x: f32, y: f32, color: u32) { self.canvas.text(font, t, (x * self.s).round() as i32, (y * self.s).round() as i32, color, 1.0); }
    fn centred(&mut self, font: Font, t: &str, r: Rect, color: u32) {
        let (w, h) = (self.width(font, t), self.height(font));
        self.text(font, t, r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, color);
    }

    /// Cut to fit, with an ellipsis.
    fn fit(&self, font: Font, t: &str, w: f32) -> String {
        if self.width(font, t) <= w { return t.into(); }
        let mut c: Vec<char> = t.chars().collect();
        while !c.is_empty() {
            c.pop();
            let short = c.iter().collect::<String>().trim_end().to_string() + "…";
            if self.width(font, &short) <= w { return short; }
        }
        String::new()
    }

    /// Lines of at most `w`. Returns the y below the last one.
    fn wrapped(&mut self, font: Font, t: &str, x: f32, mut y: f32, w: f32, color: u32) -> f32 {
        let mut line = String::new();
        for word in t.split(' ') {
            let longer = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if !line.is_empty() && self.width(font, &longer) > w {
                self.text(font, &line, x, y, color);
                y += self.height(font) + 2.0;
                line = word.into();
            } else {
                line = longer;
            }
        }
        self.text(font, &line, x, y, color);
        y + self.height(font) + 2.0
    }

    fn hot(&self, a: &Act) -> bool { self.m.hot.as_ref() == Some(a) }
    fn hit(&mut self, r: Rect, a: Act) { self.hits.push((r, a)); }

    fn card(&mut self, y: f32, h: f32) {
        let r = rect(X, y, W, h);
        self.fill(r, 10.0, CARD);
    }

    /// Label and explanation at the left of a row; the control goes at the right.
    fn row(&mut self, y: f32, h: f32, title: &str, about: &str, first: bool) {
        if !first { self.fill(rect(X + 18.0, y, W - 36.0, 1.0), 0.0, LINE); }
        let (a, b) = (self.height(self.f.body), self.height(self.f.small));
        if about.is_empty() { return self.text(self.f.body, title, X + 18.0, y + (h - a) / 2.0, TEXT); }
        let top = y + (h - a - b - 2.0) / 2.0;
        self.text(self.f.body, title, X + 18.0, top, TEXT);
        self.text(self.f.small, about, X + 18.0, top + a + 2.0, MUTED);
    }

    fn toggle(&mut self, y: f32, h: f32, on: bool, a: Act) {
        let r = rect(X + W - 18.0 - 42.0, y + (h - 22.0) / 2.0, 42.0, 22.0);
        let hot = self.hot(&a);
        self.fill(r, 11.0, match (on, hot) { (true, false) => ACCENT, (true, true) => mix(ACCENT, 0xFFFFFF, 0.12), (false, false) => 0x55555C, (false, true) => 0x63636B });
        self.fill(rect(if on { r.x + 23.0 } else { r.x + 3.0 }, r.y + 3.0, 16.0, 16.0), 8.0, 0xFFFFFF);
        self.hit(r, a);
    }

    fn choices(&mut self, y: f32, h: f32, items: &[(String, bool, Act)]) {
        let font = self.f.small;
        let widths: Vec<f32> = items.iter().map(|i| self.width(font, &i.0) + 22.0).collect();
        let w = widths.iter().sum::<f32>() + 6.0;
        let mut x = X + W - 18.0 - w;
        let top = y + (h - 34.0) / 2.0;
        self.fill(rect(x, top, w, 34.0), 8.0, INPUT);
        x += 3.0;
        for ((t, on, a), w) in items.iter().zip(widths) {
            let r = rect(x, top + 3.0, w, 28.0);
            if *on { self.fill(r, 6.0, ACCENT); } else if self.hot(a) { self.fill(r, 6.0, HOVER); }
            self.centred(font, t, r, if *on { 0xFFFFFF } else { TEXT });
            self.hit(r, a.clone());
            x += w;
        }
    }

    fn button(&mut self, r: Rect, t: &str, main: bool, a: Option<Act>) {
        let hot = a.as_ref().is_some_and(|a| self.hot(a));
        let (back, color) = match (&a, main) {
            (None, _) => (0x303035, 0x85838A),
            (_, true) => (if hot { mix(ACCENT, 0xFFFFFF, 0.12) } else { ACCENT }, 0xFFFFFF),
            _ => (if hot { 0x45454C } else { 0x38383E }, TEXT),
        };
        self.fill(r, 8.0, back);
        self.centred(if main { self.f.strong } else { self.f.body }, t, r, color);
        if let Some(a) = a { self.hit(r, a); }
    }

    fn key(&mut self, right: f32, y: f32, h: f32, t: &str) {
        let w = self.width(self.f.small, t) + 20.0;
        let r = rect(right - w, y + (h - 28.0) / 2.0, w, 28.0);
        self.fill(r, 6.0, INPUT);
        self.outline(r, 6.0, 1.0, LINE);
        self.centred(self.f.small, t, r, TEXT);
    }

    // ---- sidebar ----

    fn nav(&mut self) {
        let (m, f) = (self.m, self.f);
        self.fill(rect(0.0, 0.0, NAV_W, HEIGHT as f32), 0.0, NAV);
        self.fill(rect(20.0, 24.0, 36.0, 36.0), 9.0, ACCENT);
        // The app's logo: a monitor with a tablet in front of it.
        self.outline(rect(26.0, 32.6, 22.0, 17.4), 3.4, 2.4, 0xFFFFFF);
        self.fill(rect(37.4, 37.0, 14.4, 17.6), 4.0, ACCENT);
        self.fill(rect(39.0, 38.6, 11.2, 14.6), 2.6, 0xFFFFFF);
        self.text(f.name, "Telehand", 68.0, 23.0, TEXT);
        self.text(f.small, "One desk, any device", 68.0, 45.0, MUTED);
        for (i, (page, title, symbol, _)) in PAGES.iter().enumerate() {
            let r = rect(10.0, 92.0 + i as f32 * 44.0, NAV_W - 20.0, 40.0);
            let (on, a) = (m.page == *page, Act::Page(*page));
            if on { self.fill(r, 7.0, CARD); } else if self.hot(&a) { self.fill(r, 7.0, 0x1F1F23); }
            if on { self.fill(rect(r.x, r.y + 11.0, 3.0, 18.0), 1.5, BRIGHT); }
            let h = self.height(f.symbol);
            self.text(f.symbol, symbol, r.x + 14.0, r.y + (40.0 - h) / 2.0, if on { BRIGHT } else { MUTED });
            let font = if on { f.strong } else { f.body };
            let h = self.height(font);
            self.text(font, title, r.x + 44.0, r.y + (40.0 - h) / 2.0, if on { TEXT } else { 0xC9C7C1 });
            self.hit(r, a);
        }
        let y = HEIGHT as f32 - 64.0;
        self.fill(rect(20.0, y, NAV_W - 40.0, 1.0), 0.0, LINE);
        let (dot, title, about) = match &m.target {
            Some(t) => (GOOD, match m.devices.iter().filter(|d| d.connected && d.id != PC && m.settings.on(&d.id, CONNECT)).count() { 0 | 1 => format!("{} connected", t.name), n => format!("{n} devices connected") }, if m.remote { format!("Controlling {}", t.name) } else { "Controlling this PC".into() }),
            None if m.devices.iter().any(|d| d.connected && d.id != PC && m.settings.on(&d.id, CONNECT)) => (WARN, "No device chosen".into(), "Choose one on Home".into()),
            None => (WARN, "No device connected".into(), if m.status.ends_with(" connected") { "Others are switched off".into() } else { m.status.clone() }),
        };
        self.fill(rect(20.0, y + 20.0, 8.0, 8.0), 4.0, dot);
        let (title, about) = (self.fit(f.strong, &title, NAV_W - 56.0), self.fit(f.small, &about, NAV_W - 56.0));
        self.text(f.strong, &title, 38.0, y + 14.0, TEXT);
        self.text(f.small, &about, 38.0, y + 34.0, MUTED);
    }

    // ---- pages ----

    fn home(&mut self) {
        let (m, f) = (self.m, self.f);
        self.card(TOP, 296.0);
        // The PC, then every connected device.
        let near: Vec<&Device> = m.devices.iter().filter(|d| d.connected && d.id != PC && m.settings.on(&d.id, CONNECT)).take(4).collect();
        let many = near.len() > 1;
        let slot = if many { W / (near.len() + 1) as f32 } else { 364.0 };
        let at = |i: usize| if many { X + slot * (i as f32 + 0.5) } else { X + 158.0 + slot * i as f32 };
        let size = if near.len() > 2 { 84.0 } else { 108.0 };
        let y = TOP + 80.0; // the middle of the icons
        let target = near.iter().position(|d| d.chosen).map(|i| i + 1);
        let there = if target.is_some() { m.shown } else { 0.0 };

        for i in 0..near.len().max(1) {
            let (from, to) = (at(i) + size / 2.0 + 14.0, at(i + 1) - size / 2.0 - 14.0);
            if near.is_empty() {
                let n = ((to - from) / 14.5) as usize;
                for k in 0..n { self.fill(rect(from + k as f32 * 14.5, y - 5.0, 7.0, 3.0), 1.5, LINE); }
            } else {
                // Lit as far as the device in control.
                let lit = if target.is_some_and(|t| i < t) { there } else { 0.0 };
                self.fill(rect(from, y - 5.0, to - from, 3.0), 1.5, mix(0x46464D, near[i].side.color, lit));
            }
        }
        let mut nodes = vec![(&m.pc, 1.0 - there, true)];
        nodes.extend(near.iter().enumerate().map(|(i, d)| (&d.side, if target == Some(i + 1) { there } else { 0.0 }, true)));
        let away = m.devices.iter().find(|d| d.chosen && m.settings.on(&d.id, CONNECT));
        let nobody = away.map_or(Side { name: "No device yet".into(), color: LINE, icon: "tablet" }, |d| d.side.clone());
        if near.is_empty() { nodes.push((&nobody, 0.0, false)); }
        for (i, &(side, on, real)) in nodes.iter().enumerate() {
            let edge = if real { mix(0x8B8A90, mix(side.color, 0xFFFFFF, 0.35), on) } else { 0x55555C };
            self.icon(side.icon, at(i) - size / 2.0, y - size / 2.0, size, 3.2, edge, Some(mix(0x2E2E33, side.color, on)));
            let here = on > 0.5;
            let w = slot.min(280.0);
            let name = self.fit(f.name, &side.name, w - 14.0);
            self.centred(f.name, &name, rect(at(i) - w / 2.0, TOP + 142.0, w, 24.0), TEXT);
            let state = match (here, real, i) { (true, ..) if slot > 200.0 => "Mouse and keyboard are here", (true, ..) => "In control", (_, false, _) => "Not connected", (_, _, 0) => "Waiting", _ => "Connected" };
            self.centred(f.small, state, rect(at(i) - w / 2.0, TOP + 167.0, w, 20.0), if here { BRIGHT } else { MUTED });
        }
        // In the colour that stands out on each screen, and white while crossing between them.
        let color = target.map_or(LINE, |t| near[t - 1].side.color);
        let crossing = (there * (1.0 - there) * 4.0).clamp(0.0, 1.0);
        let pointer = mix(ink(if there > 0.5 { color } else { m.pc.color }), 0xFFFFFF, crossing);
        let (s, x) = (self.s, at(0) + (at(target.unwrap_or(0)) - at(0)) * there);
        self.canvas.pointer((x - size * 0.074) * s, (y - size * 0.22) * s, size * 0.28 * s, pointer, 1.0);

        let y = TOP + 206.0;
        if let (true, Some(d)) = (near.is_empty(), away) {
            let t = self.fit(f.body, &format!("Waiting for {} to reconnect.", d.side.name), W - 36.0);
            self.centred(f.body, &t, rect(X, y, W, 22.0), TEXT);
            self.centred(f.small, "If it doesn't, turn its Bluetooth off and on in its Settings.", rect(X, y + 26.0, W, 20.0), MUTED);
        } else if near.is_empty() {
            self.centred(f.body, &format!("On your iPad or phone, open Bluetooth settings and choose {}.", m.computer), rect(X, y, W, 22.0), TEXT);
            self.centred(f.small, "You only need to do this once.", rect(X, y + 26.0, W, 20.0), MUTED);
        } else {
            for (i, d) in near.iter().enumerate() {
                let active = m.remote && d.chosen;
                let label = if active { format!("Return to {}", m.pc.name) } else if many { "Control".into() } else { format!("Control {}", d.side.name) };
                let font = if many { f.body } else { f.strong };
                let label = self.fit(font, &label, slot - 40.0);
                let w = if many { (slot - 24.0).min(150.0) } else { (self.width(font, &label) + 56.0).max(200.0) };
                let x = if many { at(i + 1) } else { X + W / 2.0 };
                self.button(rect(x - w / 2.0, y, w, 42.0), &label, d.chosen || !many, m.settings.usable(&d.id).then(|| Act::Control(d.id.clone())));
            }
            let hint = match near.iter().find(|d| d.chosen) {
                Some(_) if m.remote => format!("{} returns to {}", m.hotkey, m.pc.name),
                Some(d) if many => format!("{} goes to {}", m.hotkey, d.side.name),
                Some(_) => format!("or press {}", m.hotkey),
                None => format!("Choose one. After that, {} goes to it.", m.hotkey),
            };
            let hint = if many && target.is_some() { format!("{hint} · {} goes to the next one", m.next) } else { hint };
            let hint = self.fit(f.small, &hint, W - 36.0);
            self.centred(f.small, &hint, rect(X, y + 52.0, W, 20.0), MUTED);
        }

        let y = TOP + 312.0;
        let w = (W - 24.0) / 3.0;
        let sound = if !m.settings.audio || m.devices.iter().any(|d| d.chosen && !m.settings.on(&d.id, SOUND)) { "Off" } else if m.sound.is_empty() { "Ready" } else if m.sound.ends_with("plays on this PC") { "Playing on this PC" } else { "Not playing here" };
        let copy = if m.settings.receive { "Both ways" } else { "To the device" };
        for (i, (page, title, about)) in [(Page::Switching, "Switch", m.hotkey.as_str()), (Page::Sound, "Sound", sound), (Page::Copying, "Copy and paste", copy)].into_iter().enumerate() {
            let r = rect(X + i as f32 * (w + 12.0), y, w, 72.0);
            let a = Act::Page(page);
            let back = if self.hot(&a) { HOVER } else { CARD };
            self.fill(r, 10.0, back);
            let h = self.height(f.symbol);
            self.text(f.symbol, PAGES[page as usize].2, r.x + 18.0, r.y + (72.0 - h) / 2.0, BRIGHT);
            self.text(f.body, title, r.x + 50.0, r.y + 16.0, TEXT);
            self.text(f.small, about, r.x + 50.0, r.y + 37.0, MUTED);
            self.hit(r, a);
        }
        let y = y + 84.0;
        self.card(y, 60.0);
        self.row(y, 60.0, "Start with Windows", "Keeps the bubble and your devices ready after you sign in.", true);
        self.toggle(y, 60.0, m.startup, Act::Startup);
        if m.stuck.is_none() && !m.reconnecting { return; }
        let y = y + 68.0;
        self.card(y, 60.0);
        self.fill(rect(X, y + 14.0, 3.0, 32.0), 1.5, WARN);
        let title = m.stuck.as_ref().map_or("Reconnecting".into(), |n| format!("{n}'s Bluetooth is stuck and ignores input"));
        let title = self.fit(f.body, &title, W - 190.0);
        self.row(y, 60.0, &title, "Turns this PC's Bluetooth off and on. All Bluetooth devices drop briefly.", true);
        self.button(rect(X + W - 18.0 - 130.0, y + 13.0, 130.0, 34.0), if m.reconnecting { "Reconnecting…" } else { "Reconnect" }, true, (!m.reconnecting).then_some(Act::Reconnect));
    }

    fn devices(&mut self) {
        let (m, f) = (self.m, self.f);
        let n = m.devices.len().clamp(1, 6);
        let w = ((W - 12.0 * (n as f32 - 1.0)) / n as f32).min(161.0);
        for (i, d) in m.devices.iter().take(6).enumerate() {
            let r = rect(X + i as f32 * (w + 12.0), TOP, w, 118.0);
            let (on, a) = (d.id == m.picked, Act::Pick(d.id.clone()));
            let back = if on || self.hot(&a) { HOVER } else { CARD };
            self.fill(r, 10.0, back);
            if on { self.outline(r, 10.0, 2.0, mix(d.side.color, 0xFFFFFF, 0.3)); }
            let tile = rect(r.x + (w - 48.0) / 2.0, r.y + 14.0, 48.0, 48.0);
            self.fill(tile, 12.0, d.side.color);
            self.icon(d.side.icon, tile.x + 10.0, tile.y + 10.0, 28.0, 2.0, ink(d.side.color), None);
            let name = self.fit(f.strong, &d.side.name, w - 16.0);
            self.centred(f.strong, &name, rect(r.x, r.y + 68.0, w, 20.0), TEXT);
            let state = if d.id == PC { "You're here" } else if !m.settings.on(&d.id, CONNECT) { "Switched off" } else if d.connected { "Connected" } else { "Away" };
            self.centred(f.small, state, rect(r.x, r.y + 89.0, w, 18.0), if d.connected && m.settings.on(&d.id, CONNECT) { GOOD } else { MUTED });
            self.hit(r, a);
        }
        let Some(d) = m.devices.iter().find(|d| d.id == m.picked).cloned() else { return };
        let y = TOP + 130.0;
        let pc = d.id == PC;
        let options = m.options && !pc;
        self.card(y, if options { 390.0 } else { 308.0 });
        let right = X + W - 18.0;
        if pc {
            self.text(f.strong, "How this PC looks", X + 18.0, y + 15.0, TEXT);
            self.card(y + 320.0, 60.0);
            self.row(y + 320.0, 60.0, "Keep this PC's Bluetooth keyboard fast", "Less typing lag while devices are connected. Uses more of its battery.", true);
            self.toggle(y + 320.0, 60.0, m.settings.fast_keyboard, Act::FastKeyboard);
        } else {
            let mut x = X + 18.0;
            for (t, o) in [("Look", false), ("Options", true)] {
                let (r, on, a) = (rect(x, y + 8.0, 84.0, 32.0), options == o, Act::Options(o));
                if on { self.fill(r, 7.0, 0x3A3A41); } else if self.hot(&a) { self.fill(r, 7.0, HOVER); }
                self.centred(if on { f.strong } else { f.body }, t, r, if on { TEXT } else { MUTED });
                self.hit(r, a);
                x += 90.0;
            }
            let (w, label, act) = if !d.connected { (90.0, "Remove", Some(Act::Remove(d.id.clone()))) } else if !d.chosen { (140.0, "Use this device", m.settings.usable(&d.id).then(|| Act::Use(d.id.clone()))) } else { (0.0, "", None) };
            if w > 0.0 { self.button(rect(right - w, y + 8.0, w, 32.0), label, false, act); }
            else { let t = format!("{} goes here", m.hotkey); let w = self.width(f.small, &t); self.text(f.small, &t, right - w, y + 16.0, MUTED); }
        }
        let y = y + 48.0;
        if options { return self.options(&d, y); }
        self.row(y, 60.0, "Name", &if pc { "Clear it to go back to \"This PC\".".into() } else { format!("Bluetooth name: {}", self.fit(f.small, &d.seen, 180.0)) }, false);
        let r = rect(NAME_BOX.x - 12.0, NAME_BOX.y - 9.0, NAME_BOX.w + 24.0, NAME_BOX.h + 18.0);
        self.fill(r, 8.0, INPUT);
        self.outline(r, 8.0, 1.0, LINE);
        let name = self.fit(f.body, &d.side.name, NAME_BOX.w);
        let h = self.height(f.body);
        self.text(f.body, &name, NAME_BOX.x, r.y + (r.h - h) / 2.0, TEXT); // under the text box while that is in use
        self.hit(r, Act::Name);

        let y = y + 60.0;
        let label = ICONS.iter().find(|i| m.hot == Some(Act::Icon(i.0))).or(ICONS.iter().find(|i| i.0 == d.side.icon)).map_or("", |i| i.1);
        self.row(y, 116.0, "Icon", label, false);
        for (i, (key, ..)) in ICONS.iter().enumerate() {
            let r = rect(X + W - 18.0 - 9.0 * 48.0 + 4.0 + (i % 9) as f32 * 48.0, y + 12.0 + (i / 9) as f32 * 48.0, 44.0, 44.0);
            let (on, a) = (d.side.icon == *key, Act::Icon(key));
            let back = if on { d.side.color } else if self.hot(&a) { 0x3A3A40 } else { INPUT };
            self.fill(r, 9.0, back);
            self.icon(key, r.x + 10.0, r.y + 10.0, 24.0, 1.7, if on { ink(d.side.color) } else { 0xC9C7C1 }, None);
            self.hit(r, a);
        }

        let y = y + 116.0;
        let label = PALETTE.iter().find(|c| m.hot == Some(Act::Color(c.1))).or(PALETTE.iter().find(|c| c.1 == d.side.color)).map_or("", |c| c.0);
        self.row(y, 84.0, "Colour", label, false);
        for (i, (_, color)) in PALETTE.iter().enumerate() {
            let r = rect(X + W - 18.0 - 12.0 * 36.0 + 4.0 + i as f32 * 36.0, y + 26.0, 32.0, 32.0);
            if d.side.color == *color { self.outline(r, 10.0, 2.0, TEXT); } else if self.hot(&Act::Color(*color)) { self.outline(r, 10.0, 2.0, 0x77757C); }
            self.fill(rect(r.x + 5.0, r.y + 5.0, 22.0, 22.0), 6.0, *color);
            self.hit(r, Act::Color(*color));
        }
    }

    fn options(&mut self, d: &Device, mut y: f32) {
        let m = self.m;
        const H: f32 = 48.0;
        let connect = m.settings.on(&d.id, CONNECT);
        let mouse = if d.seen.to_lowercase().contains("iphone") { "Needs AssistiveTouch: iPhone Settings > Accessibility > Touch." } else { "Pointer, clicks and scrolling." };
        for (key, title, about) in [
            (CONNECT, "Connect", "Off: it stays paired, but Telehand leaves it alone."),
            (MOUSE, "Mouse", mouse),
            (KEYBOARD, "Keyboard", "Typing, shortcuts, media keys and pasting."),
            (SOUND, "Sound", "Play its sound on this PC. Turn off if the pointer lags."),
            (CTRL_AS_CMD, "Use Ctrl as Cmd", "For iPad, iPhone and Mac: Ctrl+C works like Cmd+C."),
            (REVERSE, "Reverse scrolling", "Scroll the other way on this device."),
        ] {
            self.row(y, H, title, about, false);
            if connect || key == CONNECT { self.toggle(y, H, m.settings.on(&d.id, key), Act::Option(key)); }
            y += H;
        }
        self.row(y, H, "Pointer speed", "", false);
        if connect { self.slider(y, H, m.settings.option(&d.id, SPEED)); }
    }

    fn slider(&mut self, y: f32, h: f32, speed: i32) {
        let f = self.f;
        let r = rect(X + W - 18.0 - 270.0, y + h / 2.0 - 10.0, 210.0, 20.0);
        let at = r.x + r.w * (speed - 25) as f32 / 275.0;
        self.fill(rect(r.x, r.y + 8.0, r.w, 4.0), 2.0, 0x55555C);
        self.fill(rect(r.x, r.y + 8.0, at - r.x, 4.0), 2.0, ACCENT);
        self.fill(rect(at - 8.0, r.y + 2.0, 16.0, 16.0), 8.0, 0xFFFFFF);
        self.fill(rect(at - 4.0, r.y + 6.0, 8.0, 8.0), 4.0, ACCENT);
        let t = format!("{speed}%");
        let (w, th) = (self.width(f.body, &t), self.height(f.body));
        self.text(f.body, &t, X + W - 18.0 - w, y + (h - th) / 2.0, TEXT);
        self.hit(r, Act::Speed);
    }

    fn switching(&mut self) {
        let (m, f) = (self.m, self.f);
        const H: f32 = 60.0;
        self.card(TOP, 98.0 + H * 3.0);
        self.row(TOP, 50.0, "Keyboard shortcut", "", true);
        let mut items: Vec<_> = m.hotkeys.iter().enumerate().map(|(i, h)| (h.clone(), m.preset == Some(i) && !m.recording, Act::Hotkey(i))).collect();
        let own = if m.recording { "Press the keys…".into() } else if m.preset.is_none() { m.hotkey.clone() } else { "Your own…".into() };
        items.push((own, m.recording || m.preset.is_none(), Act::Record));
        self.choices(TOP + 42.0, 40.0, &items);
        let hint = if !m.problem.is_empty() { (m.problem.as_str(), WARN) } else if m.recording { ("Esc cancels.", MUTED) } else { ("", MUTED) };
        self.text(f.small, hint.0, X + 18.0 + self.width(f.body, "Keyboard shortcut") + 14.0, TOP + 17.0, hint.1);

        let mut y = TOP + 98.0;
        let s = &m.settings;
        self.row(y, H, "Next device", if m.next_works { "Goes to each connected device in turn, then back to this PC." } else { "Another program uses it, so it only works while controlling a device." }, false);
        self.key(X + W - 18.0, y, H, &m.next);
        y += H;
        self.row(y, H, "Mouse side button", "Press it to go either way.", false);
        self.choices(y, H, &[("Off".into(), s.side_button == 0, Act::Side(0)), ("Back button".into(), s.side_button == 8, Act::Side(8)), ("Forward button".into(), s.side_button == 16, Act::Side(16))]);
        y += H;
        self.row(y, H, "Screen edge", "Push the pointer against the edge, as if the device sat there.", false);
        self.choices(y, H, &[("Off".into(), s.edge == 0, Act::Edge(0)), ("Left".into(), s.edge == -1, Act::Edge(-1)), ("Right".into(), s.edge == 1, Act::Edge(1))]);
        self.text(f.small, "Pointer speed and Ctrl as Cmd are set for each device, on the Devices page.", X + 18.0, TOP + 98.0 + H * 3.0 + 14.0, MUTED);
    }

    fn taskbar(&mut self) {
        let (m, f) = (self.m, self.f);
        let r = rect(X, TOP, W, 150.0);
        self.fill(r, 10.0, 0x2B3350);
        self.text(f.small, "Preview", X + 18.0, TOP + 14.0, 0xB9C2DC);
        self.button(rect(X + W - 18.0 - 136.0, TOP + 14.0, 136.0, 32.0), "Show the swipe", false, Some(Act::Preview));
        // A taskbar along the bottom, with its lower corners following the card.
        self.fill(rect(X, TOP + 102.0, W, 48.0), 10.0, 0x17181D);
        self.fill(rect(X, TOP + 102.0, W, 20.0), 0.0, 0x17181D);
        self.centred(f.small, "18:08", rect(X + W - 70.0, TOP + 102.0, 60.0, 48.0), TEXT);
        if m.settings.bubble {
            let mut sides = [m.pc.clone(), m.target.clone().unwrap_or(Side { name: "iPad".into(), color: ACCENT, icon: "tablet" })];
            if !m.settings.bubble_name { for s in &mut sides { s.name.clear(); } }
            let s = self.s;
            let w = bubble::width(&sides, f.bubble, s);
            let b = bubble::render(&sides, m.preview, w, (30.0 * s) as i32, s, f.bubble);
            self.canvas.put(&b, ((X + W - 84.0) * s) as i32 - w, ((TOP + 111.0) * s) as i32);
        }
        let y = TOP + 166.0;
        self.card(y, 128.0);
        self.row(y, 64.0, "Show the bubble", "Click it to switch. Right-click it for the menu.", true);
        self.toggle(y, 64.0, m.settings.bubble, Act::Bubble);
        self.row(y + 64.0, 64.0, "Show the device name", "Turn off for a smaller bubble with just the icon.", false);
        self.toggle(y + 64.0, 64.0, m.settings.bubble_name, Act::BubbleName);
        self.text(f.small, "Colours, icons and names come from the Devices page.", X + 18.0, y + 142.0, MUTED);
    }

    fn sound(&mut self) {
        let (m, f) = (self.m, self.f);
        self.card(TOP, 128.0);
        self.row(TOP, 64.0, "Play the device's sound on this PC", "Pair the device with this PC for audio first.", true);
        self.toggle(TOP, 64.0, m.settings.audio, Act::Audio);
        self.row(TOP + 64.0, 64.0, "Pause the device when this PC plays something", "Starting a video or song here pauses the one on the device.", false);
        self.toggle(TOP + 64.0, 64.0, m.settings.auto_pause, Act::AutoPause);
        let chosen = m.devices.iter().find(|d| d.chosen);
        let off = chosen.is_some_and(|d| !m.settings.on(&d.id, SOUND));
        let t = if !m.settings.audio { "Sound is off." } else if off { "Sound is off for this device, on the Devices page." } else if m.sound.is_empty() { "Waiting for the device." } else { &m.sound };
        let t = self.fit(f.small, t, W - 200.0);
        self.text(f.small, &t, X + 18.0, TOP + 151.0, MUTED);
        if m.settings.audio && !off && m.target.is_some() && !m.sound.is_empty() && !m.sound.ends_with("plays on this PC") {
            self.button(rect(X + W - 18.0 - 130.0, TOP + 142.0, 130.0, 34.0), "Play it here", false, Some(Act::SoundAgain));
        }
    }

    fn copying(&mut self) {
        let (m, f) = (self.m, self.f);
        let right = X + W - 18.0;
        self.card(TOP, 192.0);
        self.row(TOP, 64.0, "Paste to the device", "Types this PC's copied text there. Any key stops it.", true);
        self.key(right, TOP, 64.0, "Ctrl+Alt+V");
        self.row(TOP + 64.0, 64.0, "Copy from the device", "Copies what is selected there to this PC. iPad and iPhone only.", false);
        self.key(right, TOP + 64.0, 64.0, "Ctrl+Alt+C");
        self.row(TOP + 128.0, 64.0, "Receive copied text", "Needed for copying from the device. Set it up once, below.", false);
        self.toggle(TOP + 128.0, 64.0, m.settings.receive, Act::Receive);
        if !m.settings.receive { return; }
        let y = TOP + 204.0;
        self.card(y, 300.0);
        self.text(f.strong, "Set up on the iPad or iPhone", X + 18.0, y + 16.0, TEXT);
        match &m.address {
            None => { self.wrapped(f.small, "This PC isn't on a local network, so the device can't send text to it.", X + 18.0, y + 44.0, W - 36.0, WARN); }
            Some(address) => {
                self.button(rect(right - 130.0, y + 12.0, 130.0, 32.0), if m.copied { "Copied" } else { "Copy address" }, false, Some(Act::CopyAddress));
                let steps = [
                    "In the Shortcuts app, make a new shortcut named exactly: Send to PC".to_string(),
                    "Add the action Get Clipboard, then the action Get Contents of URL.".into(),
                    format!("Give it this address. Copy it here, then press Ctrl+Alt+V on the device: {address}"),
                    "Set Method to POST and Request Body to JSON. Add a Text field with the key \"text\" and choose Clipboard as its value.".into(),
                    "Run it once and choose Allow. If Windows asks about network access, allow it too.".into(),
                ];
                let mut y = y + 54.0;
                for (i, t) in steps.iter().enumerate() {
                    self.fill(rect(X + 18.0, y, 20.0, 20.0), 10.0, 0x38383E);
                    self.centred(f.small, &(i + 1).to_string(), rect(X + 18.0, y, 20.0, 20.0), TEXT);
                    y = self.wrapped(f.small, t, X + 50.0, y + 2.0, W - 68.0, TEXT) + 8.0;
                }
                self.wrapped(f.small, "Keep the address private: anyone on your network who has it could put text on your clipboard.", X + 18.0, y + 2.0, W - 36.0, MUTED);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(page: Page) -> Model {
        let mut settings = Settings { receive: true, ..Default::default() };
        settings.look("a").seen = "iPad".into();
        settings.look("a").name = "Studio iPad".into();
        settings.look("b").seen = "iPhone 15 pro".into();
        settings.look("b").color = Some(0x7C3AED);
        let dev = |id: &str, connected, chosen| Device { id: id.into(), side: settings.side(id), seen: settings.looks.get(id).map(|l| l.seen.clone()).unwrap_or_default(), connected, chosen };
        let devices = vec![dev(PC, true, false), dev("a", true, true), dev("b", false, false)];
        Model { page, pc: settings.side(PC), target: Some(settings.side("a")), remote: false, shown: 0.0, devices, picked: "a".into(), options: false, stuck: None, reconnecting: false,
            hotkeys: ["Ctrl+Alt+B", "Ctrl+Alt+I", "Ctrl+Alt+Space", "Ctrl+Alt+F12"].map(String::from).into(), preset: Some(0), hotkey: "Ctrl+Alt+B".into(), recording: false,
            problem: String::new(), computer: "MY-PC".into(), next: "Ctrl+Alt+N".into(), next_works: true, status: "Ready to pair".into(), sound: "Studio iPad's sound plays on this PC".into(),
            address: Some("http://192.168.1.20:47821/clip/0123456789abcdef0123456789abcdef".into()), copied: false, startup: true, preview: 0.0, hot: None, focus: None, settings }
    }

    /// `n` connected devices, the second one in use.
    fn several(n: usize, page: Page) -> Model {
        let mut m = model(page);
        let names = [("Studio iPad", "tabletwide", 0x2563EB), ("iPhone 15 pro", "phone", 0x7C3AED), ("Living room television", "tv", 0x0F766E), ("MacBook", "laptop", 0xC2410C)];
        m.devices.truncate(1);
        for (i, (name, icon, color)) in names.into_iter().take(n).enumerate() {
            m.devices.push(Device { id: i.to_string(), side: Side { name: name.into(), color, icon }, seen: name.into(), connected: true, chosen: i == 1 });
        }
        m.target = Some(m.devices[2].side.clone());
        m
    }

    const ALL: [Page; 6] = [Page::Home, Page::Devices, Page::Switching, Page::Taskbar, Page::Sound, Page::Copying];

    #[test]
    fn everything_clickable_is_inside_and_apart() {
        for s in [1.0, 1.5] {
            let f = Fonts::new(s);
            for page in ALL {
                let mut all: Vec<Model> = [PC, "a", "b"].map(|p| Model { picked: p.into(), ..model(page) }).into();
                all.extend(["a", "b"].map(|p| Model { picked: p.into(), options: true, ..model(page) }));
                all.push(Model { stuck: Some("Studio iPad".into()), ..model(page) });
                all.extend((2..=4).map(|n| several(n, page)));
                for m in all {
                    let v = draw(&m, &f, s);
                    for (i, (r, a)) in v.hits.iter().enumerate() {
                        assert!(r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= WIDTH as f32 && r.y + r.h <= HEIGHT as f32, "{a:?} {r:?}");
                        assert!(r.x < NAV_W || r.x >= X, "{a:?} {r:?}");
                        for (q, b) in &v.hits[i + 1..] {
                            assert!(r.x + r.w <= q.x || q.x + q.w <= r.x || r.y + r.h <= q.y || q.y + q.h <= r.y, "{a:?} overlaps {b:?}");
                        }
                    }
                }
            }
            f.delete();
        }
    }

    /// Saves every page as a picture in the folder named by TELEHAND_PICTURES.
    #[test]
    #[ignore = "writes pictures"]
    fn pictures() {
        let dir = std::env::var("TELEHAND_PICTURES").unwrap();
        for s in [1.0, 1.5] {
            let f = Fonts::new(s);
            let save = |name: &str, m: Model| {
                let start = std::time::Instant::now();
                let v = draw(&m, &f, s);
                println!("{name} {s} {:?}", start.elapsed());
                v.canvas.save(&format!("{dir}/{name}-{s}.bmp"));
            };
            for page in ALL { save(&format!("{page:?}"), model(page)); }
            save("Home-remote", Model { remote: true, shown: 1.0, ..model(Page::Home) });
            save("Home-mid", Model { remote: true, shown: 0.5, focus: Some(Act::Control("a".into())), ..model(Page::Home) });
            let mut m = Model { target: None, ..model(Page::Home) };
            m.devices.truncate(1);
            save("Home-none", m);
            save("Devices-pc", Model { picked: PC.into(), ..model(Page::Devices) });
            save("Devices-away", Model { picked: "b".into(), ..model(Page::Devices) });
            let mut m = Model { target: None, ..model(Page::Home) };
            m.devices[1].connected = false;
            save("Home-away", m);
            save("Stuck", Model { stuck: Some("Studio iPad".into()), ..several(2, Page::Home) });
            save("Options", Model { picked: "a".into(), options: true, ..model(Page::Devices) });
            let mut m = Model { picked: "b".into(), options: true, ..model(Page::Devices) };
            m.settings.set_option("b", CONNECT, 0);
            save("Options-off", m);
            save("Switching-own", Model { preset: None, hotkey: "Ctrl+Alt+Shift+F11".into(), problem: "Ctrl+Alt+Shift+F11 is already used by another program.".into(), ..model(Page::Switching) });
            for n in 2..=4 {
                for (remote, shown) in [(false, 0.0), (true, 1.0)] { save(&format!("Home-{n}-{remote}"), Model { remote, shown, ..several(n, Page::Home) }); }
            }
            save("Sound-gone", Model { sound: "Studio iPad's sound isn't on this PC now".into(), ..model(Page::Sound) });
            let mut m = Model { preview: 0.5, ..model(Page::Taskbar) };
            m.settings.bubble_name = false;
            save("Taskbar-icon", m);
        }
    }
}
