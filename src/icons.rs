//! The device icons: line drawings on a 24 by 24 grid. The first part of each is its body, which can be filled.
pub enum Part {
    /// x, y, width, height, corner radius
    Box(f32, f32, f32, f32, f32),
    Line(f32, f32, f32, f32),
    Ring(f32, f32, f32),
    Dot(f32, f32, f32),
    Shape(&'static [(f32, f32)]),
}
use Part::*;

/// Key (saved in the settings), label, drawing.
pub const ICONS: [(&str, &str, &[Part]); 18] = [
    ("monitor", "Monitor", &[Box(2.0, 3.5, 20.0, 13.0, 2.6), Line(8.0, 20.4, 16.0, 20.4)]),
    ("monitors", "Two monitors", &[Box(1.2, 5.5, 9.8, 9.0, 1.8), Box(13.0, 5.5, 9.8, 9.0, 1.8), Line(4.2, 18.5, 8.0, 18.5), Line(16.0, 18.5, 19.8, 18.5)]),
    ("laptop", "Laptop", &[Box(4.0, 4.5, 16.0, 11.5, 2.2), Line(1.8, 19.6, 22.2, 19.6)]),
    ("allinone", "Desktop Mac", &[Box(2.5, 3.0, 19.0, 13.6, 2.2), Line(2.5, 12.7, 21.5, 12.7), Line(12.0, 16.6, 12.0, 20.6), Line(8.0, 20.6, 16.0, 20.6)]),
    ("tower", "Tower PC", &[Box(6.5, 2.5, 11.0, 19.0, 2.2), Line(9.8, 6.4, 14.2, 6.4), Line(9.8, 9.6, 14.2, 9.6), Dot(12.0, 17.0, 1.3)]),
    ("tablet", "Tablet", &[Box(4.5, 2.5, 15.0, 19.0, 2.8), Line(10.6, 18.4, 13.4, 18.4)]),
    ("tabletwide", "Tablet, sideways", &[Box(2.5, 4.5, 19.0, 15.0, 2.8), Line(18.4, 10.6, 18.4, 13.4)]),
    ("tabletkeys", "Tablet with keyboard", &[Box(4.0, 2.5, 16.0, 11.2, 2.2), Box(2.0, 17.0, 20.0, 4.5, 1.6)]),
    ("phone", "Phone", &[Box(6.8, 2.0, 10.4, 20.0, 2.8), Line(10.9, 18.9, 13.1, 18.9)]),
    ("watch", "Watch", &[Box(6.0, 6.0, 12.0, 12.0, 3.2), Line(9.2, 2.6, 14.8, 2.6), Line(9.2, 21.4, 14.8, 21.4), Line(12.0, 9.4, 12.0, 12.2), Line(12.0, 12.2, 14.0, 13.4)]),
    ("tv", "TV", &[Box(2.0, 4.0, 20.0, 13.4, 2.2), Line(7.6, 17.6, 6.0, 20.8), Line(16.4, 17.6, 18.0, 20.8)]),
    ("handheld", "Handheld console", &[Box(1.5, 6.0, 21.0, 12.0, 3.6), Box(7.2, 8.8, 9.6, 6.4, 0.8), Dot(4.4, 10.4, 1.1), Dot(19.6, 13.6, 1.1)]),
    ("controller", "Controller", &[Box(2.0, 6.0, 20.0, 12.0, 5.6), Line(5.8, 12.0, 9.8, 12.0), Line(7.8, 10.0, 7.8, 14.0), Dot(15.2, 13.5, 1.2), Dot(17.8, 10.6, 1.2)]),
    ("headset", "VR headset", &[Box(2.0, 6.5, 20.0, 11.0, 4.0), Ring(7.8, 12.0, 2.2), Ring(16.2, 12.0, 2.2)]),
    ("server", "Server", &[Box(3.0, 3.2, 18.0, 7.4, 1.8), Box(3.0, 13.4, 18.0, 7.4, 1.8), Dot(6.9, 6.9, 1.2), Dot(6.9, 17.1, 1.2)]),
    ("home", "Home", &[Shape(&[(3.0, 10.8), (12.0, 3.2), (21.0, 10.8), (21.0, 20.6), (3.0, 20.6)]), Line(9.6, 20.6, 9.6, 14.2), Line(9.6, 14.2, 14.4, 14.2), Line(14.4, 14.2, 14.4, 20.6)]),
    ("work", "Work", &[Box(2.5, 7.4, 19.0, 12.8, 2.4), Line(8.6, 7.4, 8.6, 3.8), Line(8.6, 3.8, 15.4, 3.8), Line(15.4, 3.8, 15.4, 7.4), Line(2.5, 13.0, 21.5, 13.0)]),
    ("star", "Star", &[Shape(&[(12.0, 2.6), (14.9, 8.7), (21.5, 9.5), (16.6, 14.1), (17.9, 20.7), (12.0, 17.4), (6.1, 20.7), (7.4, 14.1), (2.5, 9.5), (9.1, 8.7)])]),
];

pub fn get(key: &str) -> &'static (&'static str, &'static str, &'static [Part]) { ICONS.iter().find(|i| i.0 == key).unwrap_or(&ICONS[0]) }

/// A sensible icon for a device nobody has chosen one for.
pub fn guess(name: &str) -> &'static str {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["ipad", "tab"]) { "tablet" }
        else if has(&["phone", "pixel", "galaxy", "oneplus", "redmi"]) { "phone" }
        else if has(&["macbook", "laptop", "book"]) { "laptop" }
        else if has(&["mac"]) { "allinone" }
        else if has(&["watch"]) { "watch" }
        else if has(&["tv"]) { "tv" }
        else if has(&["pc", "desktop"]) { "monitor" }
        else { "tablet" }
}

/// How a device appears everywhere in Telehand.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Side { pub name: String, pub color: u32, pub icon: &'static str }
