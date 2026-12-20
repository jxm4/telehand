//! A small anti-aliased canvas. Shapes are distance functions; text comes from GDI.
use crate::icons::Part;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use windows::core::HSTRING;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

pub struct Canvas {
    pub w: i32,
    pub h: i32,
    /// Premultiplied 0xAARRGGBB.
    px: Vec<u32>,
}

/// Black or white, whichever reads better on `color`.
pub fn ink(color: u32) -> u32 {
    let c = |s: u32| { let v = (color >> s & 255) as f32 / 255.0; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
    let l = 0.2126 * c(16) + 0.7152 * c(8) + 0.0722 * c(0);
    if 1.05 / (l + 0.05) >= (l + 0.05) / 0.05 { 0xFFFFFF } else { 0x111111 }
}

pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let f = |s: u32| { let (x, y) = ((a >> s & 255) as f32, (b >> s & 255) as f32); ((x + (y - x) * t) as u32) << s };
    f(16) | f(8) | f(0)
}

pub fn ease(t: f32) -> f32 { 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3) }

#[derive(Clone, Copy, Debug)]
pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
impl Rect { pub fn has(&self, x: f32, y: f32) -> bool { x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h } }
pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect { Rect { x, y, w, h } }

fn rounded(r: Rect, radius: f32) -> impl Fn(f32, f32) -> f32 {
    move |x, y| {
        let qx = (x - r.x - r.w / 2.0).abs() - r.w / 2.0 + radius;
        let qy = (y - r.y - r.h / 2.0).abs() - r.h / 2.0 + radius;
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
    }
}

fn segment(a: (f32, f32), b: (f32, f32), x: f32, y: f32) -> f32 {
    let (ex, ey, wx, wy) = (b.0 - a.0, b.1 - a.1, x - a.0, y - a.1);
    let t = ((wx * ex + wy * ey) / (ex * ex + ey * ey)).clamp(0.0, 1.0);
    (wx - ex * t).hypot(wy - ey * t)
}

fn polygon(points: &[(f32, f32)], x: f32, y: f32) -> f32 {
    let (mut d, mut inside) = (f32::MAX, false);
    for (i, &a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        d = d.min(segment(a, b, x, y));
        if (a.1 > y) != (b.1 > y) && x < (b.0 - a.0) * (y - a.1) / (b.1 - a.1) + a.0 { inside = !inside; }
    }
    if inside { -d } else { d }
}

impl Canvas {
    pub fn new(w: i32, h: i32, background: Option<u32>) -> Self {
        let (w, h) = (w.max(1), h.max(1));
        Canvas { w, h, px: vec![background.map_or(0, |c| 0xFF00_0000 | c); (w * h) as usize] }
    }

    fn blend(&mut self, x: i32, y: i32, color: u32, a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x >= self.w || y >= self.h { return; }
        let p = &mut self.px[(y * self.w + x) as usize];
        let f = |s: u32, v: f32| ((v * a + (*p >> s & 255) as f32 * (1.0 - a) + 0.5) as u32).min(255) << s;
        *p = f(24, 255.0) | f(16, (color >> 16 & 255) as f32) | f(8, (color >> 8 & 255) as f32) | f(0, (color & 255) as f32);
    }

    /// Fill where `distance` is negative. `b` bounds the work.
    fn shape(&mut self, b: Rect, color: u32, opacity: f32, distance: impl Fn(f32, f32) -> f32) {
        for y in (b.y as i32 - 2).max(0)..((b.y + b.h) as i32 + 3).min(self.h) {
            for x in (b.x as i32 - 2).max(0)..((b.x + b.w) as i32 + 3).min(self.w) {
                let d = distance(x as f32 + 0.5, y as f32 + 0.5);
                self.blend(x, y, color, (0.5 - d).clamp(0.0, 1.0) * opacity);
            }
        }
    }

    pub fn fill(&mut self, r: Rect, radius: f32, color: u32, opacity: f32) { self.shape(r, color, opacity, rounded(r, radius)) }

    pub fn outline(&mut self, r: Rect, radius: f32, width: f32, color: u32, opacity: f32) {
        let d = rounded(r, radius);
        self.shape(r, color, opacity, move |x, y| (d(x, y) + width / 2.0).abs() - width / 2.0)
    }

    /// The pointer arrow with its tip at (x, y), `size` tall.
    pub fn pointer(&mut self, x: f32, y: f32, size: f32, color: u32, opacity: f32) {
        const P: [(f32, f32); 7] = [(0.0, 0.0), (0.0, 30.0), (7.4, 23.2), (12.4, 34.0), (18.0, 31.4), (13.0, 20.8), (22.4, 20.0)];
        let s = size / 34.0;
        self.shape(rect(x - s, y - s, 24.0 * s, 36.0 * s), color, opacity, move |px, py| (polygon(&P, (px - x) / s, (py - y) / s) - 1.2) * s)
    }

    /// A device icon in a square of `size`. `body` fills its first part.
    pub fn icon(&mut self, key: &str, x: f32, y: f32, size: f32, line: f32, color: u32, body: Option<u32>, opacity: f32) {
        let parts = crate::icons::get(key).2;
        let s = size / 24.0;
        let area = rect(x, y, size, size);
        // Negative inside closed parts; lines are infinitely thin.
        let distance = move |p: &Part, px: f32, py: f32| {
            let (qx, qy) = ((px - x) / s, (py - y) / s);
            s * match *p {
                Part::Box(bx, by, w, h, r) => rounded(rect(bx, by, w, h), r)(qx, qy),
                Part::Line(x1, y1, x2, y2) => segment((x1, y1), (x2, y2), qx, qy),
                Part::Ring(cx, cy, r) | Part::Dot(cx, cy, r) => (qx - cx).hypot(qy - cy) - r,
                Part::Shape(points) => polygon(points, qx, qy),
            }
        };
        if let Some(c) = body { self.shape(area, c, opacity, |px, py| distance(&parts[0], px, py)); }
        self.shape(area, color, opacity, |px, py| parts.iter().map(|p| {
            let d = distance(p, px, py);
            if matches!(p, Part::Dot(..)) { d } else { d.abs() - line / 2.0 }
        }).fold(f32::MAX, f32::min));
    }

    /// Lay another picture on top.
    pub fn put(&mut self, other: &Canvas, x: i32, y: i32) {
        for (i, &p) in other.px.iter().enumerate() {
            let (tx, ty) = (x + i as i32 % other.w, y + i as i32 / other.w);
            if tx < 0 || ty < 0 || tx >= self.w || ty >= self.h { continue; }
            let under = &mut self.px[(ty * self.w + tx) as usize];
            let keep = 255 - (p >> 24);
            *under = [24, 16, 8, 0].iter().fold(0, |v, &s| v | (((p >> s & 255) + (*under >> s & 255) * keep / 255).min(255) << s));
        }
    }

    /// Text with its top left at (x, y).
    pub fn text(&mut self, font: Font, text: &str, x: i32, y: i32, color: u32, opacity: f32) {
        with_mask(font, text, |m| for (i, &a) in m.cover.iter().enumerate() {
            if a > 0 { self.blend(x + i as i32 % m.w, y + i as i32 / m.w, color, a as f32 / 255.0 * opacity); }
        });
    }

    /// Cut the whole picture down to a rounded rectangle.
    pub fn clip(&mut self, r: Rect, radius: f32) {
        let d = rounded(r, radius);
        for (i, p) in self.px.iter_mut().enumerate() {
            let a = (0.5 - d((i as i32 % self.w) as f32 + 0.5, (i as i32 / self.w) as f32 + 0.5)).clamp(0.0, 1.0);
            if a < 1.0 { *p = [24, 16, 8, 0].iter().fold(0, |v, &s| v | (((*p >> s & 255) as f32 * a) as u32) << s); }
        }
    }

    /// Show as the content of a layered window.
    pub fn show(&self, window: HWND) {
        let Some(dib) = Dib::new(self.w, self.h) else { return };
        dib.pixels().copy_from_slice(&self.px);
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
        unsafe { let _ = UpdateLayeredWindow(window, None, None, Some(&SIZE { cx: self.w, cy: self.h }), Some(dib.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA); }
    }

    pub fn paint(&self, dc: HDC, x: i32, y: i32) {
        let Some(dib) = Dib::new(self.w, self.h) else { return };
        dib.pixels().copy_from_slice(&self.px);
        unsafe { let _ = BitBlt(dc, x, y, self.w, self.h, Some(dib.dc), 0, 0, SRCCOPY); }
    }

    #[cfg(test)]
    pub fn save(&self, path: &str) {
        let mut f = b"BM".to_vec();
        for v in [54 + self.px.len() as u32 * 4, 0, 54, 40, self.w as u32, -self.h as u32, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] { f.extend(v.to_le_bytes()); }
        for p in &self.px { f.extend(p.to_le_bytes()); }
        std::fs::write(path, f).unwrap();
    }

    #[cfg(test)]
    pub fn pixel(&self, x: i32, y: i32) -> u32 { self.px[(y * self.w + x) as usize] }
}

struct Dib { dc: HDC, bitmap: HBITMAP, old: HGDIOBJ, bits: *mut u32, w: i32, h: i32 }

impl Dib {
    fn new(w: i32, h: i32) -> Option<Dib> {
        let (w, h) = (w.max(1), h.max(1));
        let info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        unsafe {
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, bitmap.into());
            Some(Dib { dc, bitmap, old, bits: bits as _, w, h })
        }
    }
    #[allow(clippy::mut_from_ref)]
    fn pixels(&self) -> &mut [u32] { unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) } }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Text is drawn by GDI at four times its size and scaled down, which gives smooth shapes and even spacing.
const FINE: i32 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Font { handle: isize, smear: i32, space: i32 }

struct Mask { w: i32, h: i32, cover: Vec<u8> }

thread_local!(static MASKS: RefCell<HashMap<(Font, String), Mask>> = Default::default());

fn with_mask<R>(font: Font, text: &str, f: impl FnOnce(&Mask) -> R) -> R {
    MASKS.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() > 600 { m.clear(); }
        f(m.entry((font, text.to_string())).or_insert_with(|| mask(font, text)))
    })
}

fn mask(font: Font, text: &str) -> Mask {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut size = SIZE::default();
    let f = HFONT(font.handle as _);
    let spaces = units.iter().filter(|&&u| u == 32).count() as i32;
    unsafe {
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, f.into());
        let _ = SetTextJustification(dc, spaces * font.space, spaces);
        let _ = GetTextExtentPoint32W(dc, &units, &mut size);
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
    }
    let (w, h) = ((size.cx + font.smear + FINE - 1) / FINE, (size.cy + FINE - 1) / FINE);
    let mut cover = vec![0; (w * h) as usize];
    // White on black, which makes the picture a coverage mask.
    if let Some(d) = Dib::new(w * FINE, h * FINE) {
        unsafe {
            let old = SelectObject(d.dc, f.into());
            let _ = SetTextJustification(d.dc, spaces * font.space, spaces);
            SetBkMode(d.dc, TRANSPARENT);
            SetTextColor(d.dc, COLORREF(0xFFFFFF));
            // Drawn again a little further right for a bolder weight than the font has.
            for x in 0..=font.smear { let _ = TextOutW(d.dc, x, 0, &units); }
            let _ = GdiFlush();
            SelectObject(d.dc, old);
        }
        let px = d.pixels();
        for (i, c) in cover.iter_mut().enumerate() {
            let (x, y) = (i as i32 % w * FINE, i as i32 / w * FINE);
            let sum: u32 = (0..FINE * FINE).map(|k| px[((y + k / FINE) * d.w + x + k % FINE) as usize] >> 8 & 255).sum();
            *c = (sum / (FINE * FINE) as u32) as u8;
        }
    }
    Mask { w, h, cover }
}

/// Width and height.
pub fn measure(font: Font, text: &str) -> (i32, i32) { with_mask(font, text, |m| (m.w, m.h)) }

/// Anthropic Sans if this PC has it, otherwise Segoe UI.
pub fn face() -> &'static str {
    static FACE: OnceLock<&str> = OnceLock::new();
    FACE.get_or_init(|| ["Anthropic Sans", "Anthropic Sans Text", "Anthropic Sans Display"].into_iter().find(|f| installed(f)).unwrap_or("Segoe UI"))
}

/// The font for small symbols.
pub fn symbols() -> &'static str { if installed("Segoe Fluent Icons") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" } }

/// Windows answers with a different font when it doesn't have the one asked for.
fn installed(face: &str) -> bool {
    let mut got = [0u16; 64];
    unsafe {
        let f = plain_font(face, 16, 400, DEFAULT_QUALITY);
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, f.into());
        let n = GetTextFaceW(dc, Some(&mut got)).max(1) as usize;
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(f.into());
        String::from_utf16_lossy(&got[..n - 1]).eq_ignore_ascii_case(face)
    }
}

/// For Windows' own controls.
pub fn plain_font(face: &str, size: i32, weight: i32, quality: FONT_QUALITY) -> HFONT {
    unsafe { CreateFontW(-size, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, quality, 0, &HSTRING::from(face)) }
}

pub fn font(size: i32, weight: i32) -> Font {
    // Anthropic Sans comes in one weight only.
    let single = face() != "Segoe UI";
    let smear = if single && weight >= 600 { (size * FINE + 14) / 28 } else { 0 };
    Font { handle: plain_font(face(), size * FINE, if single { 400 } else { weight }, ANTIALIASED_QUALITY).0 as isize, smear, space: if single { size * FINE / 16 } else { 0 } } // its spaces are narrow at small sizes
}

pub fn symbol_font(size: i32) -> Font { Font { handle: plain_font(symbols(), size * FINE, 400, ANTIALIASED_QUALITY).0 as isize, smear: 0, space: 0 } }

impl Font {
    pub fn delete(self) {
        MASKS.with(|m| m.borrow_mut().clear()); // Windows may hand out the same handle again
        if self.handle != 0 { unsafe { let _ = DeleteObject(HFONT(self.handle as _).into()); } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_and_contrast() {
        let mut c = Canvas::new(40, 20, None);
        c.fill(rect(0.0, 0.0, 40.0, 20.0), 6.0, 0x2563EB, 1.0);
        assert_eq!((c.pixel(0, 0) >> 24, c.pixel(20, 10)), (0, 0xFF2563EB));
        c.clip(rect(0.0, 0.0, 20.0, 20.0), 0.0);
        assert_eq!((c.pixel(30, 10), c.pixel(10, 10)), (0, 0xFF2563EB));
        assert_eq!((ink(0xFFF000), ink(0x2563EB)), (0x111111, 0xFFFFFF));
        for (name, color) in crate::store::PALETTE { assert_eq!(ink(color), 0xFFFFFF, "{name}"); }
    }
}
