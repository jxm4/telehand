//! Report layouts, key tables and the outgoing queue. Pure logic: no Windows or Bluetooth calls.
use std::collections::VecDeque;

pub const KEYBOARD: u8 = 1;
pub const MOUSE: u8 = 2;
pub const MEDIA: u8 = 3;
pub const REPORT_IDS: [u8; 3] = [KEYBOARD, MOUSE, MEDIA];

/// HID 1.11, no country, remote wake + normally connectable.
pub const INFORMATION: [u8; 4] = [0x11, 0x01, 0x00, 0x03];

/// Changing this after a device has paired can mean pairing it again.
#[rustfmt::skip]
pub const REPORT_MAP: &[u8] = &[
    // Keyboard: modifier byte, reserved byte, six keys
    0x05,0x01, 0x09,0x06, 0xA1,0x01, 0x85,KEYBOARD,
    0x05,0x07, 0x19,0xE0, 0x29,0xE7, 0x15,0x00, 0x25,0x01, 0x75,0x01, 0x95,0x08, 0x81,0x02,
    0x95,0x01, 0x75,0x08, 0x81,0x01,
    0x95,0x06, 0x75,0x08, 0x15,0x00, 0x25,0x65, 0x05,0x07, 0x19,0x00, 0x29,0x65, 0x81,0x00,
    0xC0,
    // Mouse: five buttons, 16-bit X/Y, wheel, horizontal wheel
    0x05,0x01, 0x09,0x02, 0xA1,0x01, 0x85,MOUSE,
    0x09,0x01, 0xA1,0x00,
    0x05,0x09, 0x19,0x01, 0x29,0x05, 0x15,0x00, 0x25,0x01, 0x95,0x05, 0x75,0x01, 0x81,0x02,
    0x95,0x01, 0x75,0x03, 0x81,0x01,
    0x05,0x01, 0x09,0x30, 0x09,0x31, 0x16,0x01,0x80, 0x26,0xFF,0x7F, 0x75,0x10, 0x95,0x02, 0x81,0x06,
    0x09,0x38, 0x15,0x81, 0x25,0x7F, 0x75,0x08, 0x95,0x01, 0x81,0x06,
    0x05,0x0C, 0x0A,0x38,0x02, 0x15,0x81, 0x25,0x7F, 0x75,0x08, 0x95,0x01, 0x81,0x06,
    0xC0, 0xC0,
    // Media keys: one 16-bit usage
    0x05,0x0C, 0x09,0x01, 0xA1,0x01, 0x85,MEDIA,
    0x15,0x00, 0x26,0xFF,0x03, 0x19,0x00, 0x2A,0xFF,0x03, 0x75,0x10, 0x95,0x01, 0x81,0x00,
    0xC0,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Report {
    Keyboard([u8; 8]),
    Media(u16),
    /// A press or release. Never merged with movement, so a click lands where it was made.
    Button(u8),
    Motion { buttons: u8, dx: i32, dy: i32, wheel: i32, pan: i32 },
}

impl Report {
    pub fn id(&self) -> u8 {
        match self {
            Report::Keyboard(_) => KEYBOARD,
            Report::Media(_) => MEDIA,
            _ => MOUSE,
        }
    }

    pub fn bytes(&self) -> Vec<u8> {
        match *self {
            Report::Keyboard(k) => k.to_vec(),
            Report::Media(u) => u.to_le_bytes().to_vec(),
            Report::Button(b) => vec![b, 0, 0, 0, 0, 0, 0],
            Report::Motion { buttons, dx, dy, wheel, pan } => {
                let x = (dx.clamp(-32767, 32767) as i16).to_le_bytes();
                let y = (dy.clamp(-32767, 32767) as i16).to_le_bytes();
                vec![buttons, x[0], x[1], y[0], y[1], wheel.clamp(-127, 127) as i8 as u8, pan.clamp(-127, 127) as i8 as u8]
            }
        }
    }
}

pub fn empty_report(id: u8) -> Vec<u8> {
    vec![0; match id { KEYBOARD => 8, MOUSE => 7, _ => 2 }]
}

/// "Everything is released", sent whenever control starts or ends.
pub const RELEASE_ALL: [Report; 3] = [Report::Keyboard([0; 8]), Report::Button(0), Report::Media(0)];

/// Ordered reports for one target type `T`. Movement piles up into one report; nothing else is merged or reordered.
pub struct Queue<T> {
    items: VecDeque<(T, Report)>,
}

impl<T: PartialEq> Queue<T> {
    pub const fn new() -> Self { Queue { items: VecDeque::new() } }
    pub fn is_empty(&self) -> bool { self.items.is_empty() }
    pub fn clear(&mut self) { self.items.clear() }
    pub fn pop(&mut self) -> Option<(T, Report)> { self.items.pop_front() }

    pub fn push(&mut self, target: T, report: Report) {
        if let (Some((t, Report::Motion { buttons, dx, dy, wheel, pan })),
                Report::Motion { buttons: b, dx: x, dy: y, wheel: w, pan: p }) = (self.items.back_mut(), report) {
            if *t == target && *buttons == b && (*wheel + w).abs() <= 127 && (*pan + p).abs() <= 127 {
                *dx += x; *dy += y; *wheel += w; *pan += p;
                return;
            }
        }
        self.items.push_back((target, report));
    }
}

/// Keys the remote device believes are down.
#[derive(Default)]
pub struct Keys { modifiers: u8, keys: Vec<u8> }

impl Keys {
    /// False if nothing changed (a seventh key, for instance).
    pub fn set(&mut self, usage: u8, down: bool) -> bool {
        if usage >= 0xE0 {
            let bit = 1 << (usage - 0xE0);
            let now = if down { self.modifiers | bit } else { self.modifiers & !bit };
            let changed = now != self.modifiers;
            self.modifiers = now;
            return changed;
        }
        match (self.keys.iter().position(|&k| k == usage), down) {
            (Some(i), false) => { self.keys.remove(i); true }
            (None, true) if self.keys.len() < 6 => { self.keys.push(usage); true }
            _ => false,
        }
    }

    pub fn report(&self) -> Report {
        let mut r = [0; 8];
        r[0] = self.modifiers;
        r[2..2 + self.keys.len()].copy_from_slice(&self.keys);
        Report::Keyboard(r)
    }
}

/// PC scan code (set 1) to HID usage. None = a key we don't forward.
#[rustfmt::skip]
pub fn key_usage(vk: u32, scan: u32, extended: bool) -> Option<u8> {
    const PLAIN: [u8; 0x59] = [
        0,    0x29, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E, 0x2A, 0x2B, // 00 Esc 1..0 - = Bksp Tab
        0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30, 0x28, 0xE0, 0x04, 0x16, // 10 Q..P [ ] Enter Ctrl A S
        0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x35, 0xE1, 0x31, 0x1D, 0x1B, 0x06, 0x19, // 20 D..L ; ' ` Shift \ Z X C V
        0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0xE5, 0x55, 0xE2, 0x2C, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, // 30 B N M , . / RShift * Alt Space Caps F1..F5
        0x3F, 0x40, 0x41, 0x42, 0x43, 0x53, 0x47, 0x5F, 0x60, 0x61, 0x56, 0x5C, 0x5D, 0x5E, 0x57, 0x59, // 40 F6..F10 Num Scroll keypad
        0x5A, 0x5B, 0x62, 0x63, 0x46, 0,    0x64, 0x44, 0x45,                                           // 50 keypad, PrtSc, <>, F11 F12
    ];
    if vk == 0x13 || vk == 0x03 { return Some(0x48); } // Pause shares Num Lock's scan code
    let usage = if extended {
        match scan {
            0x1C => 0x58, 0x1D => 0xE4, 0x35 => 0x54, 0x36 => 0xE5, 0x37 => 0x46, 0x38 => 0xE6, 0x45 => 0x53,
            0x47 => 0x4A, 0x48 => 0x52, 0x49 => 0x4B, 0x4B => 0x50, 0x4D => 0x4F, 0x4F => 0x4D, 0x50 => 0x51,
            0x51 => 0x4E, 0x52 => 0x49, 0x53 => 0x4C, 0x5B => 0xE3, 0x5C => 0xE7, 0x5D => 0x65,
            _ => 0,
        }
    } else {
        *PLAIN.get(scan as usize)?
    };
    if usage == 0 { None } else { Some(usage) }
}

pub fn media_usage(vk: u32) -> Option<u16> {
    Some(match vk {
        0xAD => 0xE2, // mute
        0xAE => 0xEA, // volume down
        0xAF => 0xE9, // volume up
        0xB0 => 0xB5, // next
        0xB1 => 0xB6, // previous
        0xB2 => 0xB7, // stop
        0xB3 => 0xCD, // play/pause
        0x91 => 0xB8, // Scroll Lock -> Eject, which shows or hides the iPad's on-screen keyboard
        _ => return None,
    })
}

/// Ctrl <-> Cmd, so Ctrl+C copies on an iPad. The Windows key becomes Control.
pub fn swap_ctrl_cmd(usage: u8) -> u8 {
    match usage { 0xE0 => 0xE3, 0xE3 => 0xE0, 0xE4 => 0xE7, 0xE7 => 0xE4, u => u }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Walk the descriptor and add up the input bits per report id.
    #[test]
    fn report_map_matches_report_sizes() {
        let (mut i, mut id, mut size, mut count, mut depth) = (0, 0usize, 0, 0, 0);
        let mut bits = [0usize; 4];
        while i < REPORT_MAP.len() {
            let head = REPORT_MAP[i];
            let len = [0, 1, 2, 4][(head & 3) as usize];
            let v = if len > 0 { REPORT_MAP[i + 1] as usize } else { 0 };
            match head & 0xFC {
                0x84 => id = v, 0x74 => size = v, 0x94 => count = v,
                0x80 => bits[id] += size * count,
                0xA0 => depth += 1, 0xC0 => depth -= 1, _ => {}
            }
            i += 1 + len;
        }
        assert_eq!((i, depth), (REPORT_MAP.len(), 0));
        for id in REPORT_IDS { assert_eq!(bits[id as usize], empty_report(id).len() * 8, "report {id}"); }
        for r in RELEASE_ALL { assert_eq!(r.bytes().len(), empty_report(r.id()).len()); }
    }

    #[test]
    fn known_keys() {
        // (vk, scan, extended, usage)
        for (vk, s, e, u) in [(0x41, 0x1E, false, 0x04), (0x5A, 0x2C, false, 0x1D), (0x4D, 0x32, false, 0x10), (0x50, 0x19, false, 0x13),
            (0x4C, 0x26, false, 0x0F), (0x31, 0x02, false, 0x1E), (0x30, 0x0B, false, 0x27), (0x0D, 0x1C, false, 0x28), (0x20, 0x39, false, 0x2C),
            (0xBF, 0x35, false, 0x38), (0xDC, 0x2B, false, 0x31), (0xC0, 0x29, false, 0x35), (0x70, 0x3B, false, 0x3A), (0x79, 0x44, false, 0x43),
            (0x7A, 0x57, false, 0x44), (0x7B, 0x58, false, 0x45), (0x60, 0x52, false, 0x62), (0x6E, 0x53, false, 0x63), (0x67, 0x47, false, 0x5F),
            (0x6A, 0x37, false, 0x55), (0x6D, 0x4A, false, 0x56), (0x6B, 0x4E, false, 0x57), (0x61, 0x4F, false, 0x59),
            (0xA0, 0x2A, false, 0xE1), (0xA1, 0x36, true, 0xE5), (0x5B, 0x5B, true, 0xE3), (0x25, 0x4B, true, 0x50), (0x27, 0x4D, true, 0x4F),
            (0x26, 0x48, true, 0x52), (0x28, 0x50, true, 0x51), (0x2E, 0x53, true, 0x4C), (0x90, 0x45, true, 0x53), (0x13, 0x45, false, 0x48)] {
            assert_eq!(key_usage(vk, s, e), Some(u), "vk {vk:#x}");
        }
        assert_eq!(key_usage(0xA2, 0x21D, false), None);
    }

    #[test]
    fn motion_merges_but_never_across_clicks() {
        let m = |b, dx| Report::Motion { buttons: b, dx, dy: 1, wheel: 0, pan: 0 };
        let mut q = Queue::new();
        for r in [m(0, 5), m(0, 6), Report::Button(1), m(1, 2), m(1, 3), Report::Button(0)] { q.push(1, r); }
        q.push(2, m(0, 9));
        let out: Vec<_> = std::iter::from_fn(|| q.pop()).collect();
        assert_eq!(out, vec![(1, Report::Motion { buttons: 0, dx: 11, dy: 2, wheel: 0, pan: 0 }), (1, Report::Button(1)),
            (1, Report::Motion { buttons: 1, dx: 5, dy: 2, wheel: 0, pan: 0 }), (1, Report::Button(0)), (2, m(0, 9))]);
        assert_eq!(m(1, -2).bytes(), vec![1, 0xFE, 0xFF, 1, 0, 0, 0]);
    }
}
