//! Copy and paste between the PC and the iPad.
//! PC to iPad: the clipboard text is typed as key presses. iPad to PC: an Apple Shortcut posts its clipboard to `Server`.
use crate::hid::Report;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
    IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};

// ---- Windows clipboard ----

const CF_UNICODETEXT: u32 = 13;

/// The open clipboard; closes it on drop.
struct Clipboard;

impl Clipboard {
    /// Another program may hold the clipboard for a moment, so try for about 100 ms.
    fn open() -> Option<Clipboard> {
        for attempt in 0..10 {
            if attempt > 0 { thread::sleep(Duration::from_millis(10)); }
            if unsafe { OpenClipboard(None) }.is_ok() { return Some(Clipboard); }
        }
        None
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) { let _ = unsafe { CloseClipboard() }; }
}

pub fn get_text() -> Option<String> {
    let _open = Clipboard::open()?;
    unsafe {
        let memory = HGLOBAL(GetClipboardData(CF_UNICODETEXT).ok()?.0);
        let data = GlobalLock(memory) as *const u16;
        if data.is_null() { return None; }
        // Whoever wrote it may have left out the final NUL, so the block size is the limit.
        let units = std::slice::from_raw_parts(data, GlobalSize(memory) / 2);
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        let text = String::from_utf16_lossy(&units[..end]);
        let _ = GlobalUnlock(memory);
        Some(text)
    }
}

pub fn set_text(text: &str) -> bool {
    // A NUL would cut off everything after it.
    let text = text.replace('\0', "").replace("\r\n", "\n").replace('\n', "\r\n");
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2) else { return false };
        let data = GlobalLock(memory) as *mut u16;
        let mut done = false;
        if !data.is_null() {
            data.copy_from_nonoverlapping(units.as_ptr(), units.len());
            let _ = GlobalUnlock(memory);
            if let Some(_open) = Clipboard::open() {
                done = EmptyClipboard().is_ok() && SetClipboardData(CF_UNICODETEXT, Some(HANDLE(memory.0))).is_ok();
            }
        }
        // Windows owns the memory only once SetClipboardData has succeeded.
        if !done { let _ = GlobalFree(Some(memory)); }
        done
    }
}

// ---- Typing ----

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Report(Report),
    /// Milliseconds.
    Wait(u32),
}

const SHIFT: u8 = 0x02;
const ENTER: u8 = 0x28;

/// (modifiers, usage) on a US keyboard.
fn key_for(c: char) -> Option<(u8, u8)> {
    /// Digits and punctuation, unshifted then shifted, from usage 0x1E and 0x2D up.
    const DIGITS: [&str; 2] = ["1234567890", "!@#$%^&*()"];
    const SYMBOLS: [&str; 2] = ["-=[]\\\0;'`,./", "_+{}|\0:\"~<>?"]; // 0x32 is a non-US key
    match c {
        'a'..='z' => return Some((0, c as u8 - b'a' + 0x04)),
        'A'..='Z' => return Some((SHIFT, c as u8 - b'A' + 0x04)),
        ' ' => return Some((0, 0x2C)),
        '\t' => return Some((0, 0x2B)),
        '\0' => return None,
        _ => {}
    }
    for (first, rows) in [(0x1E, DIGITS), (0x2D, SYMBOLS)] {
        for (row, modifiers) in rows.iter().zip([0, SHIFT]) {
            if let Some(i) = row.find(c) { return Some((modifiers, first + i as u8)); }
        }
    }
    None
}

/// Steps that type `text`, and how many characters had to be left out.
pub fn typing(text: &str) -> (Vec<Step>, usize) {
    let mut keys = Vec::new();
    let mut skipped = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let plain = match c {
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') { chars.next(); }
                keys.push((SHIFT, ENTER)); // Enter alone would send the message in chat apps
                continue;
            }
            '\u{2026}' => { keys.extend([(0, 0x37); 3]); continue; }
            '\u{2018}'..='\u{201B}' => '\'',
            '\u{201C}'..='\u{201F}' => '"',
            '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
            '\u{A0}' | '\u{202F}' => ' ',
            c => c,
        };
        match key_for(plain) { Some(key) => keys.push(key), None => skipped += 1 }
    }

    let mut steps = Vec::with_capacity(keys.len() * 3 / 2 + 1);
    let mut send = |modifiers, key| steps.push(Step::Report(Report::Keyboard([modifiers, 0, key, 0, 0, 0, 0, 0])));
    let mut held = (0, 0);
    for (modifiers, key) in keys {
        // One report both releases the last key and changes Shift.
        if modifiers != held.0 || key == held.1 { send(modifiers, 0); }
        send(modifiers, key);
        held = (modifiers, key);
    }
    if held != (0, 0) { send(0, 0); }
    (steps, skipped)
}

// ---- Token and address ----

pub fn new_token() -> Option<String> {
    let mut random = [0u8; 16];
    unsafe { BCryptGenRandom(None, &mut random, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().ok()?;
    Some(random.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn address(port: u16, token: &str) -> Option<String> {
    Some(format!("http://{}:{port}/clip/{token}", lan_ip()?))
}

/// The private IPv4 address of the Ethernet or Wi-Fi adapter most likely to be on the same network as the iPad.
fn lan_ip() -> Option<Ipv4Addr> {
    const ETHERNET: u32 = 6;
    const WIFI: u32 = 71;
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 16 * 1024u32;
    for _ in 0..3 {
        let mut buffer = vec![0u64; size as usize / 8 + 1]; // u64 for alignment
        let first = buffer.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        match unsafe { GetAdaptersAddresses(AF_INET.0 as u32, flags, None, Some(first), &mut size) } {
            0 => {}
            111 => continue, // ERROR_BUFFER_OVERFLOW: `size` now says how much is needed
            _ => return None,
        }
        let mut found = Vec::new();
        // The list and everything it points to live in `buffer`.
        unsafe {
            let mut next = first as *const IP_ADAPTER_ADDRESSES_LH;
            while let Some(adapter) = next.as_ref() {
                next = adapter.Next;
                if adapter.OperStatus != IfOperStatusUp || ![ETHERNET, WIFI].contains(&adapter.IfType) { continue; }
                // Virtual machine switches have no gateway, so they come last.
                let rank = (adapter.FirstGatewayAddress.is_null(), adapter.Ipv4Metric);
                let mut unicast = adapter.FirstUnicastAddress;
                while let Some(entry) = unicast.as_ref() {
                    unicast = entry.Next;
                    let Some(socket) = (entry.Address.lpSockaddr as *const SOCKADDR_IN).as_ref() else { continue };
                    if socket.sin_family != AF_INET { continue; }
                    let ip = Ipv4Addr::from(socket.sin_addr.S_un.S_addr.to_ne_bytes());
                    if ip.is_private() { found.push((rank, ip)); }
                }
            }
        }
        return found.into_iter().min().map(|(_, ip)| ip);
    }
    None
}

// ---- Receiving from the iPad ----

const MAX_HEAD: usize = 8 * 1024;
const MAX_BODY: usize = 1024 * 1024;
const MAX_CONNECTIONS: usize = 4;
const DEADLINE: Duration = Duration::from_millis(if cfg!(test) { 700 } else { 5000 });

type Reply = (&'static str, &'static str);
const NOT_FOUND: Reply = ("404 Not Found", "");
const BAD_REQUEST: Reply = ("400 Bad Request", "No text received");
const NO_LENGTH: Reply = ("411 Length Required", "");
const TOO_LARGE: Reply = ("413 Content Too Large", "Too much text");
const COPIED: Reply = ("200 OK", "Copied to your PC");

/// Accepts text from the local network until dropped.
pub struct Server {
    shared: Arc<Shared>,
    address: SocketAddr,
}

/// Held by the `Server`, the accept thread and each connection, so the reference count says what is still running.
struct Shared {
    token: String,
    on_text: Box<dyn Fn(String) + Send + Sync>,
    stop: AtomicBool,
}

impl Server {
    /// Refuses a token too short to be a secret.
    pub fn start(port: u16, token: String, on_text: impl Fn(String) + Send + Sync + 'static) -> io::Result<Server> {
        Server::bind(Ipv4Addr::UNSPECIFIED, port, token, on_text)
    }

    fn bind(ip: Ipv4Addr, port: u16, token: String, on_text: impl Fn(String) + Send + Sync + 'static) -> io::Result<Server> {
        if token.len() < 16 { return Err(ErrorKind::InvalidInput.into()); }
        let listener = TcpListener::bind((ip, port))?;
        let mut address = listener.local_addr()?;
        if ip.is_unspecified() { address.set_ip(Ipv4Addr::LOCALHOST.into()); }
        let shared = Arc::new(Shared { token, on_text: Box::new(on_text), stop: AtomicBool::new(false) });
        let accepting = shared.clone();
        thread::Builder::new().name("clip".into()).spawn(move || accept(listener, accepting))?;
        Ok(Server { shared, address })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wakes the accept call.
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_millis(500));
        // Windows keeps the port busy until the accepted sockets are closed too.
        let limit = Instant::now() + Duration::from_secs(1);
        while Arc::strong_count(&self.shared) > 1 && Instant::now() < limit { thread::sleep(Duration::from_millis(2)); }
    }
}

fn accept(listener: TcpListener, shared: Arc<Shared>) {
    loop {
        let accepted = listener.accept();
        if shared.stop.load(Ordering::SeqCst) { break; }
        let Ok((stream, peer)) = accepted else {
            thread::sleep(Duration::from_millis(50)); // don't spin if the error persists
            continue;
        };
        let busy = Arc::strong_count(&shared).saturating_sub(2) >= MAX_CONNECTIONS;
        if busy || !is_local(peer.ip()) { continue; }
        let shared = shared.clone();
        let _ = thread::Builder::new().name("clip peer".into()).spawn(move || serve(stream, &shared));
    }
    drop(listener); // before `shared`, which tells Server::drop that the port is free
}

fn is_local(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(ip) if ip.is_private() || ip.is_link_local() || ip.is_loopback())
}

fn serve(mut stream: TcpStream, shared: &Shared) {
    // Polled instead of SO_RCVTIMEO: Windows may lose data on a socket whose receive has timed out.
    if stream.set_nonblocking(true).is_err() { return; }
    let deadline = Instant::now() + DEADLINE;
    let Some((status, text)) = receive(&mut stream, shared, deadline) else { return };
    let reply = format!("HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
    if stream.write_all(reply.as_bytes()).is_err() || stream.shutdown(Shutdown::Write).is_err() { return; }
    // Closing with unread input would reset the connection, and the sender might never see the reply.
    let linger = deadline.min(Instant::now() + Duration::from_millis(500));
    while matches!(read_some(&mut stream, &mut [0; 16 * 1024], shared, linger), Some(n) if n > 0) {}
}

/// Some(0) at the end of the input; None on an error, at the deadline or when stopping.
fn read_some(stream: &mut TcpStream, buffer: &mut [u8], shared: &Shared, deadline: Instant) -> Option<usize> {
    loop {
        if shared.stop.load(Ordering::SeqCst) || Instant::now() >= deadline { return None; }
        match stream.read(buffer) {
            Ok(n) => return Some(n),
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(5)),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

/// Handles one request. None = hang up without a reply.
fn receive(stream: &mut TcpStream, shared: &Shared, deadline: Instant) -> Option<Reply> {
    let mut chunk = [0; 16 * 1024];
    let mut data = Vec::new();
    let head_end = loop {
        let n = read_some(stream, &mut chunk, shared, deadline)?;
        if n == 0 { return None; }
        let from = data.len().saturating_sub(3);
        data.extend_from_slice(&chunk[..n]);
        if let Some(i) = data[from..].windows(4).position(|w| w == b"\r\n\r\n") { break from + i; }
        if data.len() > MAX_HEAD { return Some(NOT_FOUND); }
    };
    if head_end > MAX_HEAD { return Some(NOT_FOUND); }
    let (length, expects_continue) = match check_head(&data[..head_end], &shared.token) {
        Ok(head) => head,
        Err(reply) => return Some(reply),
    };

    let mut body = data.split_off(head_end + 4);
    if expects_continue && body.len() < length { stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").ok()?; }
    while body.len() < length {
        let n = read_some(stream, &mut chunk, shared, deadline)?;
        if n == 0 { return None; }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(length);

    let json: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    match json.get("text").and_then(|t| t.as_str()) {
        Some(text) if !text.is_empty() => {
            (shared.on_text)(text.to_owned());
            Some(COPIED)
        }
        _ => Some(BAD_REQUEST),
    }
}

/// The body length and whether the sender waits for "100 Continue". Without the token, every fault looks the same.
fn check_head(head: &[u8], token: &str) -> Result<(usize, bool), Reply> {
    let mut lines = std::str::from_utf8(head).map_err(|_| NOT_FOUND)?.split("\r\n");
    let mut request = lines.next().unwrap_or("").split(' ');
    let (method, path, version) = (request.next(), request.next().unwrap_or(""), request.next().unwrap_or(""));
    let sent = path.strip_prefix("/clip/").unwrap_or("");
    let valid = same(sent.as_bytes(), token.as_bytes());
    if !valid || method != Some("POST") || !version.starts_with("HTTP/1.") || request.next().is_some() { return Err(NOT_FOUND); }

    let (mut length, mut chunked, mut expects_continue) = (None, false, false);
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(NOT_FOUND)?;
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "origin" => return Err(NOT_FOUND), // only web pages send it
            "content-length" if length.is_some() => return Err(BAD_REQUEST),
            "content-length" => length = Some(value),
            "transfer-encoding" => chunked = true,
            "expect" => expects_continue = value.eq_ignore_ascii_case("100-continue"),
            n if n.is_empty() || n.contains(char::is_whitespace) => return Err(NOT_FOUND),
            _ => {}
        }
    }
    let length = length.filter(|_| !chunked).ok_or(NO_LENGTH)?;
    if length.is_empty() || !length.bytes().all(|b| b.is_ascii_digit()) { return Err(BAD_REQUEST); }
    match length.parse() {
        Ok(n) if n <= MAX_BODY => Ok((n, expects_continue)),
        _ => Err(TOO_LARGE),
    }
}

/// Takes the same time wherever the difference is.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (x, y)| std::hint::black_box(diff | (x ^ y))) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Receiver};

    /// (modifiers, key) of each report.
    fn typed(text: &str) -> (Vec<(u8, u8)>, usize) {
        let (steps, skipped) = typing(text);
        let keys = steps.iter().map(|s| match s {
            Step::Report(Report::Keyboard([m, 0, k, 0, 0, 0, 0, 0])) => (*m, *k),
            other => panic!("{other:?}"),
        });
        (keys.collect(), skipped)
    }

    #[test]
    fn typing_uses_few_reports() {
        assert_eq!(typed(""), (vec![], 0));
        assert_eq!(typed("abc"), (vec![(0, 4), (0, 5), (0, 6), (0, 0)], 0));
        assert_eq!(typed("aab"), (vec![(0, 4), (0, 0), (0, 4), (0, 5), (0, 0)], 0));
        assert_eq!(typed("aAAb"), (vec![(0, 4), (2, 0), (2, 4), (2, 0), (2, 4), (0, 0), (0, 5), (0, 0)], 0));
        assert_eq!(typed("a!1"), (vec![(0, 4), (2, 0), (2, 0x1E), (0, 0), (0, 0x1E), (0, 0)], 0));
        assert_eq!(typed("\t"), (vec![(0, 0x2B), (0, 0)], 0));
    }

    #[test]
    fn typing_newlines_and_replacements() {
        let line = vec![(0, 4), (2, 0), (2, 0x28), (0, 0), (0, 5), (0, 0)];
        for text in ["a\r\nb", "a\nb", "a\rb"] { assert_eq!(typed(text), (line.clone(), 0)); }
        assert_eq!(typed("\n\r\n").0, vec![(2, 0), (2, 0x28), (2, 0), (2, 0x28), (0, 0)]);
        assert_eq!(typed("\u{201C}it\u{2019}s\u{201D}\u{A0}\u{2013}\u{2014}\u{2026}"), typed("\"it's\" --..."));
        assert_eq!(typed("a\u{E9}\u{1F600}\0\u{7}b"), (vec![(0, 4), (0, 5), (0, 0)], 4));
    }

    #[test]
    fn typing_covers_us_ascii() {
        // Read the reports back with the layout written out from the HID usage table.
        let plain = "abcdefghijklmnopqrstuvwxyz1234567890\n\u{1B}\u{8}\t -=[]\\#;'`,./";
        let shifted = "ABCDEFGHIJKLMNOPQRSTUVWXYZ!@#$%^&*()\n\u{1B}\u{8}\t _+{}|~:\"~<>?";
        let all: String = (' '..='~').collect();
        let (reports, skipped) = typed(&all);
        let back: String = reports.iter().filter(|r| r.1 != 0)
            .map(|&(m, k)| if m == 0 { plain } else { shifted }.chars().nth(k as usize - 4).unwrap()).collect();
        assert_eq!((back, skipped), (all, 0));
        assert!(reports.iter().all(|r| r.1 != 0x32));
    }

    #[test]
    fn token_and_address() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert!(a != b && a.len() == 32 && a.bytes().all(|c| c.is_ascii_hexdigit()));
        if let Some(url) = address(8123, &a) {
            let ip: Ipv4Addr = url.strip_prefix("http://").unwrap().split(':').next().unwrap().parse().unwrap();
            assert!(ip.is_private() && url.ends_with(&format!(":8123/clip/{a}")));
        }
    }

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn server() -> (Server, Receiver<String>) {
        let (tx, rx) = channel();
        let server = Server::bind(Ipv4Addr::LOCALHOST, 0, TOKEN.into(), move |text| { let _ = tx.send(text); }).unwrap();
        (server, rx)
    }

    fn connect(server: &Server) -> TcpStream {
        let stream = TcpStream::connect(server.address).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream
    }

    fn ask(server: &Server, request: &str) -> String {
        let mut stream = connect(server);
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        drop(stream);
        // Back-to-back requests would otherwise run into MAX_CONNECTIONS.
        while Arc::strong_count(&server.shared) > 2 { thread::sleep(Duration::from_millis(1)); }
        reply
    }

    fn post(path: &str, extra: &str, body: &str) -> String {
        format!("POST {path} HTTP/1.1\r\nHost: pc\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len())
    }

    #[test]
    fn server_accepts_text() {
        let (server, rx) = server();
        let path = format!("/clip/{TOKEN}");
        let reply = ask(&server, &post(&path, "", r#"{"text":"h\u00e9llo \"日本\" 😀\nline"}"#));
        assert!(reply.starts_with("HTTP/1.1 200 ") && reply.ends_with("\r\n\r\nCopied to your PC"), "{reply}");
        assert_eq!(rx.try_recv().unwrap(), "héllo \"日本\" 😀\nline");

        let long = "x".repeat(MAX_BODY - 11);
        assert!(ask(&server, &post(&path, "", &format!(r#"{{"text":"{long}"}}"#))).starts_with("HTTP/1.1 200 "));
        assert_eq!(rx.try_recv().unwrap(), long);
    }

    #[test]
    fn server_answers_expect_continue() {
        let (server, rx) = server();
        let body = r#"{"text":"hi"}"#;
        let request = post(&format!("/clip/{TOKEN}"), "Expect: 100-continue\r\n", body);
        let mut stream = connect(&server);
        stream.write_all(request.strip_suffix(body).unwrap().as_bytes()).unwrap();
        let mut interim = [0; 25];
        stream.read_exact(&mut interim).unwrap();
        assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
        stream.write_all(body.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 200 "));
        assert_eq!(rx.try_recv().unwrap(), "hi");
    }

    #[test]
    fn server_rejects_everything_else() {
        let (server, rx) = server();
        let path = format!("/clip/{TOKEN}");
        let body = r#"{"text":"no"}"#;
        let head = |extra: &str| format!("POST {path} HTTP/1.1\r\n{extra}\r\n");
        let wrong = format!("/clip/{}0", &TOKEN[..31]);
        for (status, request) in [
            (404, post(&wrong, "", body)),
            (404, post("/clip/", "", body)),
            (404, post("/", "", body)),
            (404, post(&format!("{path}/"), "", body)),
            (404, post(&format!("{path}?a"), "", body)),
            (404, post(&path, "", body).replacen("POST", "GET", 1)),
            (404, post(&path, "", body).replacen("POST", "OPTIONS", 1)),
            (404, post(&path, "oRiGin: http://example.com\r\n", body)),
            (404, post(&path, "Origin: null\r\n", body)),
            (404, post(&path, "Origin : null\r\n", body)),
            (404, head(&format!("X: {}\r\n", "a".repeat(MAX_HEAD)))),
            (404, "\r\n\r\n".into()),
            (411, head("")),
            (411, head("Transfer-Encoding: chunked\r\nContent-Length: 5\r\n")),
            (413, head(&format!("Content-Length: {}\r\n", MAX_BODY + 1))),
            (413, head("Content-Length: 99999999999999999999999999\r\n")),
            (400, head("Content-Length: +5\r\n")),
            (400, head("Content-Length: 5\r\nContent-Length: 5\r\n")),
            (400, post(&path, "", "not json")),
            (400, post(&path, "", &"[".repeat(100_000))),
            (400, post(&path, "", r#"{"text":5}"#)),
            (400, post(&path, "", r#"{"text":""}"#)),
        ] {
            let reply = ask(&server, &request);
            let start: String = request.chars().take(120).collect();
            assert!(reply.starts_with(&format!("HTTP/1.1 {status} ")), "{start}\n{reply}");
            if status == 404 { assert!(reply.ends_with("\r\n\r\n")); }
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn server_cuts_off_slow_senders() {
        let (server, rx) = server();
        let start = Instant::now();
        let mut stream = connect(&server);
        // Steady progress must not extend the deadline.
        for byte in post(&format!("/clip/{TOKEN}"), "", r#"{"text":"slow"}"#).bytes() {
            if stream.write_all(&[byte]).is_err() { break; }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(start.elapsed() < DEADLINE * 3);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn server_limits_connections() {
        let (server, rx) = server();
        let idle: Vec<_> = (0..MAX_CONNECTIONS).map(|_| connect(&server)).collect();
        let mut extra = connect(&server);
        assert!(matches!(extra.read(&mut [0; 8]), Ok(0) | Err(_)));
        drop(idle);
        thread::sleep(Duration::from_millis(200));
        assert!(ask(&server, &post(&format!("/clip/{TOKEN}"), "", r#"{"text":"ok"}"#)).starts_with("HTTP/1.1 200 "));
        assert_eq!(rx.try_recv().unwrap(), "ok");
    }

    #[test]
    fn dropping_the_server_frees_the_port() {
        let (server, _rx) = server();
        let address = server.address;
        let _idle = connect(&server);
        thread::sleep(Duration::from_millis(50));
        let start = Instant::now();
        drop(server);
        assert!(start.elapsed() < Duration::from_millis(300), "{:?}", start.elapsed());
        drop(TcpListener::bind(address).unwrap());
    }

    #[test]
    fn only_local_peers_and_real_tokens() {
        for ip in ["192.168.1.5", "10.0.0.1", "172.31.0.1", "169.254.3.4", "127.0.0.1"] { assert!(is_local(ip.parse().unwrap())); }
        for ip in ["8.8.8.8", "172.32.0.1", "100.64.0.1", "::1"] { assert!(!is_local(ip.parse().unwrap())); }
        assert!(Server::bind(Ipv4Addr::LOCALHOST, 0, String::new(), |_| {}).is_err());
    }

    #[test]
    #[ignore = "replaces the real clipboard"]
    fn clipboard_round_trip() {
        assert!(set_text("a\nb\r\nc \u{1F600}"));
        assert_eq!(get_text().unwrap(), "a\r\nb\r\nc \u{1F600}");
    }
}
