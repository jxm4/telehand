//! Plays the device's sound on this PC, and pauses the device when something starts playing here.
use crate::store::log;
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::Result;
use windows::Devices::Enumeration::DeviceInformation;
use windows::Media::Audio::{AudioPlaybackConnection, AudioPlaybackConnectionOpenResultStatus as Opened, AudioPlaybackConnectionState};
use windows::Media::Control::{GlobalSystemMediaTransportControlsSessionManager as Sessions, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

#[derive(Clone, PartialEq, Default)]
pub struct Want {
    /// The setting. Off closes the sound at once.
    pub on: bool,
    /// Name of the device to hear, while it is connected.
    pub device: Option<String>,
    pub auto_pause: bool,
}

pub struct Audio { tx: mpsc::Sender<Want>, last: Mutex<Want>, status: Arc<Mutex<String>> }

impl Audio {
    /// `pause` should pause the device; `changed` says the status text is new. Both run on the audio thread.
    pub fn start(pause: impl Fn() + Send + 'static, changed: impl Fn() + Send + 'static) -> Audio {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new(String::new()));
        let s = status.clone();
        std::thread::spawn(move || run(rx, pause, move |t: String| {
            let mut now = s.lock().unwrap();
            if *now == t { return; }
            if !t.is_empty() { log(&t); }
            *now = t;
            drop(now);
            changed();
        }));
        Audio { tx, last: Default::default(), status }
    }

    pub fn set(&self, want: Want) {
        let mut last = self.last.lock().unwrap();
        if *last == want { return; }
        *last = want.clone();
        let _ = self.tx.send(want);
    }

    /// Ask for the sound again after it has gone elsewhere.
    pub fn again(&self) {
        let want = self.last.lock().unwrap().clone();
        for w in [Want { on: false, ..want.clone() }, want] { let _ = self.tx.send(w); }
    }

    pub fn status(&self) -> String { self.status.lock().unwrap().clone() }
}

const TRIES: u32 = 4;
/// Players may stop for a moment between tracks. Only an app quiet for longer than this counts as starting.
const QUIET: Duration = Duration::from_secs(6);

/// The sound link to one device. It stays started after closing, so the device can choose this PC again by itself.
struct Link { name: String, connection: Option<AudioPlaybackConnection>, open: bool, tries: u32, retry: Instant, closed: Option<Instant> }

impl Link {
    fn new(name: &str) -> Self { Link { name: name.into(), connection: None, open: false, tries: 0, retry: Instant::now(), closed: None } }

    fn step(&mut self, here: bool, say: &impl Fn(String)) {
        let name = &self.name;
        if let Some(c) = &self.connection {
            let open = c.State() == Ok(AudioPlaybackConnectionState::Opened);
            if open && !self.open {
                (self.closed, self.tries) = (None, TRIES);
                say(format!("{name}'s sound plays on this PC"));
            } else if !open && self.open {
                // Perhaps moved to headphones, so don't take it back.
                self.closed = Some(Instant::now());
                say(format!("{name}'s sound isn't on this PC now"));
            }
            self.open = open;
        }
        // Unless it closed because the device went away: then pick it up again when it returns.
        if !here && self.closed.is_some_and(|t| t.elapsed() < Duration::from_secs(15)) { (self.closed, self.tries) = (None, 0); }
        if self.open || !here || self.tries >= TRIES || Instant::now() < self.retry { return; }
        self.tries += 1;
        self.retry = Instant::now() + Duration::from_secs(4);
        if let Err(e) = self.connect() {
            if self.tries == TRIES { say(format!("Couldn't play {}'s sound here: {}", self.name, e.message())); }
        }
    }

    fn connect(&mut self) -> Result<()> {
        if self.connection.is_none() { self.connection = Some(find(&self.name)?); }
        let Some(c) = &self.connection else { return Ok(()) };
        match c.Open()?.Status()? {
            Opened::Success => Ok(()),
            Opened::RequestTimedOut => Err(fail("it didn't answer")),
            Opened::DeniedBySystem => Err(fail("Windows refused")),
            _ => Err(fail("unknown reason")),
        }
    }
}

impl Drop for Link { fn drop(&mut self) { if let Some(c) = &self.connection { let _ = c.Close(); } } }

fn run(rx: mpsc::Receiver<Want>, pause: impl Fn(), say: impl Fn(String)) {
    unsafe { let _ = RoInitialize(RO_INIT_MULTITHREADED); }
    let mut want = Want::default();
    let mut link: Option<Link> = None;
    let mut sessions: Option<Sessions> = None;
    // When each app was last seen playing. None until the first look, which only takes stock.
    let mut heard: Option<HashMap<String, Instant>> = None;
    loop {
        // Nothing to do without a device, so sleep until told otherwise.
        let news = if link.is_some() { rx.recv_timeout(Duration::from_millis(400)) } else { rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected) };
        match news {
            Ok(w) => {
                // A short Bluetooth drop leaves the sound alone; turning it off or choosing another device doesn't.
                if !w.on || w.device.as_ref().is_some_and(|d| link.as_ref().is_some_and(|l| l.name != *d)) {
                    link = None;
                    say(String::new());
                }
                if let (true, None, Some(d)) = (w.on, &link, &w.device) { link = Some(Link::new(d)); }
                want = w;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(_) => {}
        }
        let Some(l) = &mut link else { heard = None; continue };
        l.step(want.device.is_some(), &say);

        if !l.open || !want.auto_pause { heard = None; continue; }
        if sessions.is_none() { sessions = Sessions::RequestAsync().and_then(|op| op.join()).ok(); }
        let Some(playing) = sessions.as_ref().and_then(|s| playing_here(s).ok()) else { continue };
        let now = Instant::now();
        let first = heard.is_none();
        let heard = heard.get_or_insert_default();
        let started: Vec<_> = playing.iter().filter(|p| heard.get(*p).is_none_or(|t| now - *t > QUIET)).cloned().collect();
        if !first && !started.is_empty() {
            log(&format!("{} started playing on the PC; pausing {}", started.join(", "), l.name));
            pause();
        }
        for p in playing { heard.insert(p, now); }
    }
}

fn fail(t: &str) -> windows::core::Error { windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), t) }

/// Start accepting the device's sound.
fn find(name: &str) -> Result<AudioPlaybackConnection> {
    for d in DeviceInformation::FindAllAsyncAqsFilter(&AudioPlaybackConnection::GetDeviceSelector()?)?.join()? {
        if d.Name()? != name { continue; }
        let c = AudioPlaybackConnection::TryCreateFromId(&d.Id()?)?;
        c.Start()?;
        return Ok(c);
    }
    Err(fail("it isn't paired for sound"))
}

fn playing_here(sessions: &Sessions) -> Result<Vec<String>> {
    let mut on = Vec::new();
    for s in sessions.GetSessions()? {
        if s.GetPlaybackInfo()?.PlaybackStatus()? == Playback::Playing { on.push(s.SourceAppUserModelId()?.to_string()); }
    }
    Ok(on)
}
