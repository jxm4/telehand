//! Settings and the log file, in %LOCALAPPDATA%\Telehand (or TELEHAND_DIR).
use crate::capture::{ALT, CTRL};
use crate::icons::{self, Side};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

fn local() -> PathBuf { PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()) }

pub fn dir() -> PathBuf {
    let d = std::env::var_os("TELEHAND_DIR").map(PathBuf::from).unwrap_or_else(|| local().join("Telehand"));
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn log(text: &str) {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock();
    let path = dir().join("telehand.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 500_000) { let _ = std::fs::rename(&path, path.with_extension("old.log")); }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let _ = writeln!(f, "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}  {text}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds);
    }
}

pub const PC: &str = "pc";
pub const PALETTE: [(&str, u32); 12] = [("Blue", 0x2563EB), ("Indigo", 0x4F46E5), ("Violet", 0x7C3AED), ("Pink", 0xDB2777), ("Red", 0xDC2626), ("Orange", 0xC2410C),
    ("Amber", 0xB45309), ("Olive", 0x4D7C0F), ("Green", 0x15803D), ("Teal", 0x0F766E), ("Cyan", 0x0E7490), ("Graphite", 0x475569)];
pub const MAX_NAME: usize = 24;

/// What the user chose for one device, or for the PC. Empty means the default.
#[derive(Clone, Default)]
pub struct Look {
    pub name: String,
    /// The name it last gave over Bluetooth, to list it while it is away.
    pub seen: String,
    pub color: Option<u32>,
    pub icon: String,
    /// Switches and numbers that differ from the default, by key.
    pub options: BTreeMap<String, i32>,
}

/// Per-device options. Each is 0 or 1 except the speed, in percent.
pub const CONNECT: &str = "connect";
pub const MOUSE: &str = "mouse";
pub const KEYBOARD: &str = "keyboard";
pub const SOUND: &str = "sound";
pub const CTRL_AS_CMD: &str = "ctrl_as_cmd";
pub const REVERSE: &str = "reverse";
pub const SPEED: &str = "speed";

#[derive(Clone)]
pub struct Settings {
    /// Bluetooth id of the device last chosen. Other devices are never picked automatically.
    pub device: String,
    pub swap_ctrl_cmd: bool,
    /// Pointer speed in percent.
    pub speed: i32,
    /// Modifier bits and virtual key.
    pub hotkey: (u8, u32),
    /// Mouse button bit that switches, or 0.
    pub side_button: u8,
    /// 1: the device is past the right screen edge, -1: past the left, 0: off.
    pub edge: i32,
    pub bubble: bool,
    /// Show the name in the bubble, not just the icon.
    pub bubble_name: bool,
    pub audio: bool,
    pub auto_pause: bool,
    pub fast_keyboard: bool,
    /// Accept text sent by the device over the local network.
    pub receive: bool,
    pub token: String,
    /// By device id, or `PC`.
    pub looks: BTreeMap<String, Look>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { device: String::new(), swap_ctrl_cmd: true, speed: 100, hotkey: (CTRL | ALT, 0x42), side_button: 0, edge: 0, bubble: true, bubble_name: true,
            audio: true, auto_pause: true, fast_keyboard: true, receive: false, token: String::new(), looks: BTreeMap::new() }
    }
}

impl Settings {
    pub fn load() -> Self {
        // Version 1 was called InputHop.
        let text = std::fs::read_to_string(dir().join("settings.ini"))
            .or_else(|_| std::fs::read_to_string(local().join(r"InputHop\settings.ini"))).unwrap_or_default();
        Self::parse(&text)
    }

    fn parse(text: &str) -> Self {
        let mut s = Settings::default();
        for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
            let on = v == "1";
            match k {
                "device" => s.device = v.into(),
                "ctrl_as_cmd" => s.swap_ctrl_cmd = on,
                "speed" => s.speed = v.parse().unwrap_or(100).clamp(25, 300),
                "hotkey" => if let Some((m, k)) = v.split_once(',').and_then(|(m, k)| Some((m.parse().ok()?, k.parse().ok()?))) { s.hotkey = (m, k) },
                "side_button" => s.side_button = match v { "8" => 8, "16" => 16, _ => 0 },
                "edge" => s.edge = match v { "1" => 1, "-1" => -1, _ => 0 },
                "bubble" => s.bubble = on,
                "bubble_name" => s.bubble_name = on,
                "audio" => s.audio = on,
                "fast_keyboard" => s.fast_keyboard = on,
                "auto_pause" => s.auto_pause = on,
                "receive" => s.receive = on,
                "token" => s.token = v.into(),
                // The colour comes first because device ids may hold any character.
                "color" => if let Some((c, id)) = v.split_once(' ') { if let Ok(c) = u32::from_str_radix(c, 16) { s.look(id).color = Some(c & 0xFFFFFF); } },
                "icon" => if let Some((i, id)) = v.split_once(' ') { s.look(id).icon = i.into(); },
                "option" => if let [key, value, id] = v.splitn(3, ' ').collect::<Vec<_>>()[..] { if let Ok(n) = value.parse() { s.set_option(id, key, n); } },
                "name" => if let Some((id, n)) = v.split_once('\t') { s.look(id).name = n.into(); },
                "seen" => if let Some((id, n)) = v.split_once('\t') { s.look(id).seen = n.into(); },
                _ => {}
            }
        }
        s
    }

    fn text(&self) -> String {
        let b = |v: bool| v as u8;
        let mut t = format!("device={}\nctrl_as_cmd={}\nspeed={}\nhotkey={},{}\nside_button={}\nedge={}\nbubble={}\nbubble_name={}\naudio={}\nauto_pause={}\nfast_keyboard={}\nreceive={}\ntoken={}\n",
            self.device, b(self.swap_ctrl_cmd), self.speed, self.hotkey.0, self.hotkey.1, self.side_button, self.edge, b(self.bubble), b(self.bubble_name), b(self.audio),
            b(self.auto_pause), b(self.fast_keyboard), b(self.receive), self.token);
        for (id, l) in &self.looks {
            if let Some(c) = l.color { t += &format!("color={c:06X} {id}\n"); }
            for (key, value) in &l.options { t += &format!("option={key} {value} {id}\n"); }
            if !l.icon.is_empty() { t += &format!("icon={} {id}\n", l.icon); }
            if !l.name.is_empty() { t += &format!("name={id}\t{}\n", l.name); }
            if !l.seen.is_empty() { t += &format!("seen={id}\t{}\n", l.seen); }
        }
        t
    }

    pub fn save(&self) {
        if let Err(e) = std::fs::write(dir().join("settings.ini"), self.text()) { log(&format!("Couldn't save settings: {e}")); }
    }

    pub fn option(&self, id: &str, key: &str) -> i32 {
        // Earlier versions had one speed and one Ctrl setting for all devices.
        let default = match key { CTRL_AS_CMD => self.swap_ctrl_cmd as i32, SPEED => self.speed, REVERSE => 0, _ => 1 };
        let v = self.looks.get(id).and_then(|l| l.options.get(key)).copied().unwrap_or(default);
        if key == SPEED { v.clamp(25, 300) } else { v }
    }
    pub fn on(&self, id: &str, key: &str) -> bool { self.option(id, key) != 0 }
    /// Whether switching can go to it.
    pub fn usable(&self, id: &str) -> bool { self.on(id, CONNECT) && (self.on(id, MOUSE) || self.on(id, KEYBOARD)) }
    pub fn set_option(&mut self, id: &str, key: &str, value: i32) { self.look(id).options.insert(key.into(), value); }

    pub fn look(&mut self, id: &str) -> &mut Look { self.looks.entry(id.into()).or_default() }

    pub fn side(&self, id: &str) -> Side {
        let l = self.looks.get(id).cloned().unwrap_or_default();
        let own = if id == PC { "This PC".into() } else if l.seen.is_empty() { "Device".into() } else { l.seen };
        let icon = if l.icon.is_empty() { if id == PC { "monitor" } else { icons::guess(&own) } } else { icons::get(&l.icon).0 };
        Side { color: l.color.unwrap_or(if id == PC { 0x475569 } else { 0x2563EB }), icon, name: if l.name.is_empty() { own } else { l.name } }
    }

    pub fn rename(&mut self, id: &str, name: &str) {
        let name: String = name.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
        self.look(id).name = name.trim().into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_saving_and_version_1_files_load() {
        let mut s = Settings { device: "BluetoothLE#x=1-2".into(), hotkey: (5, 0x7B), side_button: 16, edge: -1, audio: false, receive: true, token: "ab".into(), ..Default::default() };
        s.look("BluetoothLE#x=1 2").color = Some(0xDC2626);
        s.look("BluetoothLE#x=1 2").seen = "Ann's iPhone".into();
        s.set_option("BluetoothLE#x=1 2", MOUSE, 0);
        s.set_option("BluetoothLE#x=1 2", SPEED, 900);
        s.rename(PC, " Desk = \t1\n ");
        let r = Settings::parse(&s.text());
        assert_eq!(r.text(), s.text());
        assert_eq!(r.side("BluetoothLE#x=1 2"), Side { name: "Ann's iPhone".into(), color: 0xDC2626, icon: "phone" });
        assert_eq!(r.side(PC), Side { name: "Desk = 1".into(), color: 0x475569, icon: "monitor" });
        let id = "BluetoothLE#x=1 2";
        assert_eq!((r.on(id, MOUSE), r.on(id, KEYBOARD), r.option(id, SPEED), r.usable(id)), (false, true, 300, true));
        let old = Settings::parse("device=abc\nctrl_as_cmd=0\nspeed=150\n");
        assert_eq!((old.device.as_str(), old.swap_ctrl_cmd, old.speed, old.hotkey), ("abc", false, 150, (3, 0x42)));
        assert_eq!((old.option("abc", SPEED), old.on("abc", CTRL_AS_CMD), old.on("abc", SOUND)), (150, false, true));
    }
}
