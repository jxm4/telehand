//! Publishes this PC as a Bluetooth LE keyboard and mouse, and sends the reports.
//! The service lives as long as the process: restarting it can make paired devices need pairing again.
use crate::clip::Step;
use crate::hid::{self, Queue, Report};
use crate::store::log;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows::core::{Error, Ref, Result, RuntimeType, GUID, HRESULT};
use windows::Devices::Bluetooth::GenericAttributeProfile::*;
use windows::Devices::Bluetooth::*;
use windows::Devices::Enumeration::DeviceInformation;
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioState};
use windows::Foundation::TypedEventHandler;
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Storage::Streams::IBuffer;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows_future::IAsyncOperation;

fn uuid(n: u32) -> GUID { GUID::from_values(n, 0, 0x1000, [0x80, 0, 0, 0x80, 0x5f, 0x9b, 0x34, 0xfb]) }
fn buffer(b: &[u8]) -> Result<IBuffer> { CryptographicBuffer::CreateFromByteArray(b) }
fn fail(text: impl AsRef<str>) -> Error { Error::new(HRESULT(0x80004005u32 as i32), text.as_ref()) }

/// Wait for a Windows Bluetooth call, but never forever.
fn wait<T: RuntimeType + Send + 'static>(op: IAsyncOperation<T>, limit: Duration) -> Result<T> {
    let (tx, rx) = mpsc::channel();
    op.when(move |r| { let _ = tx.send(r); })?;
    rx.recv_timeout(limit).unwrap_or_else(|_| Err(fail("timed out")))
}
const SLOW: Duration = Duration::from_secs(10);

/// A device that is connected and listening for our reports.
pub struct Host {
    pub id: String,
    pub name: String,
    interval_us: AtomicU32,
    /// Time between reports, in percent of the usual: more while the link is falling behind.
    pace: AtomicU32,
    /// Windows keeps one subscription per report type.
    subscribers: Mutex<HashMap<u8, GattSubscribedClient>>,
}
impl PartialEq for Host { fn eq(&self, o: &Self) -> bool { self.id == o.id } }

/// Kept per device for the whole run, so Windows keeps raising its events and honouring the fast-link request.
struct Link { host: Arc<Host>, device: Option<BluetoothLEDevice>, fast: Option<BluetoothLEPreferredConnectionParametersRequest> }

#[derive(Default)]
struct Service { providers: Vec<GattServiceProvider>, reports: HashMap<u8, GattLocalCharacteristic>, keep: Vec<GattLocalCharacteristic> }

/// What is waiting to be sent. Typed text has its own line, so the pointer keeps moving while a long paste runs.
struct Outbox {
    live: Queue<Arc<Host>>,
    typing: VecDeque<(Arc<Host>, Step)>,
    typing_from: Instant,
    typing_next: bool,
}

pub struct Ble {
    status: Mutex<String>,
    hosts: Mutex<Vec<Arc<Host>>>,
    reports: Mutex<HashMap<u8, GattLocalCharacteristic>>,
    outbox: Mutex<Outbox>,
    queued: Condvar,
    poke: mpsc::SyncSender<()>,
    /// Devices to check on, and those that answer but no longer do anything.
    watched: Mutex<Vec<String>>,
    stuck: Mutex<Vec<String>>,
    /// Id of the device being controlled. Only it gets a fast link, which takes radio time from everything else on
    /// Bluetooth, such as the PC's own keyboard.
    controlled: Mutex<String>,
    /// Keep the PC's own Bluetooth keyboards on a fast link.
    fast_keyboard: AtomicBool,
    /// When a report last went out.
    sent: Mutex<Option<Instant>>,
    reconnecting: AtomicBool,
    stopping: AtomicBool,
    changed: Box<dyn Fn() + Send + Sync>,
    failed: Box<dyn Fn() + Send + Sync>,
}

impl Ble {
    /// `changed`: devices or status changed. `failed`: a report couldn't be delivered. Both may run on any thread.
    pub fn start(changed: impl Fn() + Send + Sync + 'static, failed: impl Fn() + Send + Sync + 'static) -> Arc<Ble> {
        let (poke, poked) = mpsc::sync_channel(1);
        let ble = Arc::new(Ble {
            status: Mutex::new("Starting Bluetooth…".into()), hosts: Default::default(), reports: Default::default(),
            outbox: Mutex::new(Outbox { live: Queue::new(), typing: VecDeque::new(), typing_from: Instant::now(), typing_next: false }), queued: Condvar::new(), poke, watched: Default::default(), stuck: Default::default(), controlled: Default::default(), fast_keyboard: AtomicBool::new(false), sent: Default::default(), reconnecting: AtomicBool::new(false), stopping: AtomicBool::new(false),
            changed: Box::new(changed), failed: Box::new(failed),
        });
        let (a, b, c, d) = (ble.clone(), ble.clone(), ble.clone(), ble.clone());
        std::thread::spawn(move || a.service_loop(poked));
        std::thread::spawn(move || b.send_loop());
        std::thread::spawn(move || c.watch_loop());
        std::thread::spawn(move || d.keyboard_loop());
        ble
    }

    pub fn status(&self) -> String { self.status.lock().unwrap().clone() }
    pub fn hosts(&self) -> Vec<Arc<Host>> { self.hosts.lock().unwrap().clone() }

    pub fn watch(&self, ids: Vec<String>) { *self.watched.lock().unwrap() = ids; }
    /// The device being controlled, or "".
    pub fn control(&self, id: &str) {
        let was = std::mem::replace(&mut *self.controlled.lock().unwrap(), id.into());
        if was != id { let _ = self.poke.try_send(()); }
    }
    pub fn keep_keyboard_fast(&self, on: bool) { self.fast_keyboard.store(on, SeqCst); }

    /// Windows checks a Bluetooth keyboard every 30 ms and lets it skip over ten checks in a row. Sharing the radio with
    /// other devices, that makes typing lag and keys repeat. It stays fast only while someone asks for it.
    fn keyboard_loop(&self) {
        unsafe { let _ = RoInitialize(RO_INIT_MULTITHREADED); }
        let mut held: HashMap<String, (BluetoothLEDevice, BluetoothLEPreferredConnectionParametersRequest, u16)> = HashMap::new();
        let mut round = 0u32;
        while !self.stopping.load(SeqCst) {
            std::thread::sleep(Duration::from_secs(1));
            round = round.wrapping_add(1);
            let on = self.fast_keyboard.load(SeqCst) && !self.reconnecting();
            held.retain(|_, (d, request, _)| {
                let keep = on && d.ConnectionStatus() == Ok(BluetoothConnectionStatus::Connected);
                if !keep { let _ = request.Close(); }
                keep
            });
            for (d, _, was) in held.values_mut() {
                let now = d.GetConnectionParameters().and_then(|p| p.ConnectionInterval()).unwrap_or(0);
                if now != 0 && std::mem::replace(was, now) != now { log(&format!("{}: the PC now checks it every {} ms", d.Name().unwrap_or_default(), now as f32 * 1.25)); }
            }
            if !on || round % 5 != 1 { continue; }
            if let Ok(found) = connected_keyboards() {
                for d in found {
                    let Ok(id) = d.DeviceId().map(|i| i.to_string()) else { continue };
                    if held.contains_key(&id) { continue; }
                    if let Ok(r) = BluetoothLEPreferredConnectionParameters::ThroughputOptimized().and_then(|p| d.RequestPreferredConnectionParameters(&p)) { held.insert(id, (d, r, 0)); }
                }
            }
        }
        for (_, request, _) in held.values() { let _ = request.Close(); }
    }

    pub fn stuck(&self) -> Vec<String> { self.stuck.lock().unwrap().clone() }
    pub fn reconnecting(&self) -> bool { self.reconnecting.load(SeqCst) }

    /// Turn the PC's Bluetooth off and on: the only way to end a link from this side. Everything else on Bluetooth drops too.
    pub fn reconnect(self: &Arc<Self>) {
        if self.reconnecting.swap(true, SeqCst) { return; }
        let me = self.clone();
        std::thread::spawn(move || {
            unsafe { let _ = RoInitialize(RO_INIT_MULTITHREADED); }
            log("Turning Bluetooth off and on");
            if let Err(e) = restart_radio() { log(&format!("Couldn't restart Bluetooth: {}", e.message())); }
            me.stuck.lock().unwrap().clear();
            me.reconnecting.store(false, SeqCst);
            let _ = me.poke.try_send(());
            (me.changed)();
        });
    }

    /// Reading a device's name shows what Windows doesn't tell us. The reply waits behind queued reports, so a late one
    /// means the link is behind. And a device whose Bluetooth is stuck answers "unlikely error" to everything.
    fn watch_loop(&self) {
        unsafe { let _ = RoInitialize(RO_INIT_MULTITHREADED); }
        let mut open: HashMap<String, (BluetoothLEDevice, GattCharacteristic)> = HashMap::new();
        let mut refusals: HashMap<String, u32> = HashMap::new();
        let mut round = 0u32;
        while !self.stopping.load(SeqCst) {
            std::thread::sleep(Duration::from_secs(1));
            round = round.wrapping_add(1);
            let busy = self.sent.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(2));
            if self.reconnecting() { open.clear(); refusals.clear(); continue; }
            if !busy && !round.is_multiple_of(5) { continue; }
            let ids = self.watched.lock().unwrap().clone();
            let hosts = self.hosts();
            open.retain(|id, _| ids.contains(id));
            for id in ids {
                let host = hosts.iter().find(|h| h.id == id);
                let Some((refused, took)) = ask_name(&id, &mut open) else { open.remove(&id); refusals.remove(&id); self.set_stuck(&id, false); continue };
                let n = refusals.entry(id.clone()).or_default();
                *n = if refused { *n + 1 } else { 0 };
                self.set_stuck(&id, *n >= 3);
                if let Some(h) = host.filter(|_| !refused) { adjust(h, took); }
            }
        }
    }

    fn set_stuck(&self, id: &str, on: bool) {
        let mut s = self.stuck.lock().unwrap();
        if s.iter().any(|i| i == id) == on { return; }
        if on { s.push(id.into()) } else { s.retain(|i| i != id) }
        drop(s);
        log(if on { "A device answers but has stopped taking input" } else { "The device takes input again" });
        (self.changed)();
    }

    /// Let the last "keys released" reports go out, then end.
    pub fn stop(&self) {
        let t = Instant::now();
        while !self.outbox.lock().unwrap().live.is_empty() && t.elapsed() < Duration::from_millis(500) { std::thread::sleep(Duration::from_millis(10)); }
        std::thread::sleep(Duration::from_millis(60));
        self.stopping.store(true, SeqCst);
        self.queued.notify_all();
        let _ = self.poke.try_send(());
    }

    pub fn send(&self, host: &Arc<Host>, report: Report) {
        let mut o = self.outbox.lock().unwrap();
        // Pressing a key stops a paste; otherwise the two would mix, Shift and all.
        if matches!(report, Report::Keyboard(r) if r != [0; 8]) { o.typing.clear(); }
        o.live.push(host.clone(), report);
        drop(o);
        self.queued.notify_one();
    }

    pub fn type_out(&self, host: &Arc<Host>, steps: Vec<Step>) {
        self.outbox.lock().unwrap().typing.extend(steps.into_iter().map(|s| (host.clone(), s)));
        self.queued.notify_one();
    }

    /// Drop whatever is still waiting, then let go of every key and button.
    pub fn release_all(&self, host: &Arc<Host>) {
        let mut o = self.outbox.lock().unwrap();
        o.live.clear();
        o.typing.clear();
        for r in hid::RELEASE_ALL { o.live.push(host.clone(), r); }
        drop(o);
        self.queued.notify_one();
    }

    /// Wait for the next report to send. None when stopping.
    fn next_report(&self) -> Option<(Arc<Host>, Report)> {
        let mut o = self.outbox.lock().unwrap();
        loop {
            if self.stopping.load(SeqCst) { return None; }
            let now = Instant::now();
            let due = !o.typing.is_empty() && now >= o.typing_from;
            if !o.live.is_empty() && !(due && o.typing_next) {
                o.typing_next = true;
                return o.live.pop();
            }
            if due {
                o.typing_next = false;
                match o.typing.pop_front() {
                    Some((host, Step::Report(r))) => return Some((host, r)),
                    Some((_, Step::Wait(ms))) => o.typing_from = now + Duration::from_millis(ms as u64),
                    None => {}
                }
                continue;
            }
            o = if o.typing.is_empty() { self.queued.wait(o).unwrap() } else { let t = o.typing_from - now; self.queued.wait_timeout(o, t).unwrap().0 };
        }
    }

    fn send_loop(&self) {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST); // a busy PC shouldn't make the pointer stutter
        }
        let mut next = Instant::now();
        let mut failing = false;
        while !self.stopping.load(SeqCst) {
            // One report per connection interval. Movement keeps merging while we wait, so the pointer never lags behind.
            let now = Instant::now();
            if next > now { std::thread::sleep(next - now); }
            let Some((host, report)) = self.next_report() else { break };
            // Windows takes any number of reports at once and never says when they go out, so sending faster than the
            // link can carry builds up a delay. Devices share the radio: with several, leave room to catch up.
            let interval = host.interval_us.load(SeqCst).clamp(7_500, 50_000) as u64;
            let interval = interval * host.pace.load(SeqCst) as u64 / 100;
            next = Instant::now() + Duration::from_micros(if self.hosts.lock().unwrap().len() > 1 { interval * 4 / 3 } else { interval });
            *self.sent.lock().unwrap() = Some(Instant::now());
            match self.notify(&host, report) {
                Ok(()) => failing = false,
                Err(e) => {
                    log(&format!("Couldn't send to {}: {}", host.name, e.message()));
                    // Try once more to let go of everything, so no key stays down if the link recovers.
                    if failing { let mut o = self.outbox.lock().unwrap(); o.live.clear(); o.typing.clear() } else { self.release_all(&host) }
                    failing = true;
                    (self.failed)();
                }
            }
        }
    }

    fn notify(&self, host: &Host, report: Report) -> Result<()> {
        let id = report.id();
        let Some(client) = host.subscribers.lock().unwrap().get(&id).cloned() else { return Ok(()) }; // it didn't ask for this type
        let Some(characteristic) = self.reports.lock().unwrap().get(&id).cloned() else { return Err(fail("the service isn't running")) };
        let r = wait(characteristic.NotifyValueForSubscribedClientAsync(&buffer(&report.bytes())?, &client)?, Duration::from_secs(2))?;
        match r.Status()? {
            GattCommunicationStatus::Success => Ok(()),
            s => Err(fail(format!("status {}", s.0))),
        }
    }

    // ---- service ----

    fn set_status(&self, text: &str) {
        let mut s = self.status.lock().unwrap();
        if *s == text { return; }
        *s = text.into();
        drop(s);
        log(text);
        (self.changed)();
    }

    fn set_hosts(&self, hosts: Vec<Arc<Host>>) {
        let mut now = self.hosts.lock().unwrap();
        if now.len() == hosts.len() && now.iter().all(|h| hosts.contains(h)) { return; }
        for h in now.iter().filter(|h| !hosts.contains(h)) { log(&format!("Disconnected: {}", h.name)); }
        *now = hosts;
        drop(now);
        (self.changed)();
    }

    fn service_loop(self: Arc<Self>, poked: mpsc::Receiver<()>) {
        unsafe { let _ = RoInitialize(RO_INIT_MULTITHREADED); }
        let mut service: Option<Service> = None;
        let mut links: HashMap<String, Link> = HashMap::new();
        let mut silent = 0; // checks in a row without advertising
        while !self.stopping.load(SeqCst) {
            let result = match &service {
                None => self.publish().map(|s| { service = Some(s); silent = 0; }),
                Some(s) => self.check(s, &mut links, &mut silent),
            };
            if let Err(e) = result { self.set_status(&e.message()); }
            if silent > 12 {
                log("Advertising would not resume; publishing again");
                if let Some(s) = service.take() { stop_service(&s); }
                self.reports.lock().unwrap().clear();
                self.set_hosts(Vec::new());
                silent = 0;
            }
            let _ = poked.recv_timeout(Duration::from_millis(if service.is_some() { 1000 } else { 4000 }));
        }
        if let Some(s) = service { stop_service(&s); }
    }

    fn publish(self: &Arc<Self>) -> Result<Service> {
        radio_ok()?;
        let mut s = Service::default();
        let r = self.build(&mut s);
        if r.is_err() { stop_service(&s); }
        r?;
        *self.reports.lock().unwrap() = s.reports.clone();
        self.set_status("Ready to pair");
        Ok(s)
    }

    fn build(self: &Arc<Self>, s: &mut Service) -> Result<()> {
        let hid_service = add_service(s, 0x1812)?;
        let read = GattCharacteristicProperties::Read;
        let notify = read | GattCharacteristicProperties::Notify;
        let write = GattCharacteristicProperties::WriteWithoutResponse;
        add(&hid_service, 0x2A4A, read, Some(&hid::INFORMATION), true)?;
        add(&hid_service, 0x2A4B, read, Some(hid::REPORT_MAP), true)?;
        let control = add(&hid_service, 0x2A4C, write, None, true)?; // control point: suspend/resume notices
        accept_writes(&control)?;
        let mode = add(&hid_service, 0x2A4E, read | write, None, true)?; // protocol mode: always "report"
        accept_writes(&mode)?;
        mode.ReadRequested(&TypedEventHandler::new(|_, e: Ref<GattReadRequestedEventArgs>| {
            let e = e.ok()?;
            let deferral = e.GetDeferral()?;
            let done = e.GetRequestAsync().and_then(|op| wait(op, SLOW)).and_then(|r| r.RespondWithValue(&buffer(&[1])?));
            deferral.Complete()?;
            done
        }))?;
        s.keep = vec![control, mode];
        for id in hid::REPORT_IDS {
            let c = add(&hid_service, 0x2A4D, notify, Some(&hid::empty_report(id)), true)?;
            let p = GattLocalDescriptorParameters::new()?;
            p.SetStaticValue(&buffer(&[id, 1])?)?; // report id, input report
            p.SetReadProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
            accepted(wait(c.CreateDescriptorAsync(uuid(0x2908), &p)?, SLOW)?.Error()?, "a report descriptor")?;
            let me = Arc::downgrade(self);
            c.SubscribedClientsChanged(&TypedEventHandler::new(move |_, _| {
                if let Some(b) = me.upgrade() { let _ = b.poke.try_send(()); }
                Ok(())
            }))?;
            s.reports.insert(id, c);
        }
        let battery = add_service(s, 0x180F)?;
        s.keep.push(add(&battery, 0x2A19, notify, Some(&[100]), false)?);

        for p in &s.providers { advertise(p)?; }
        // Windows often says "aborted" for a moment before it starts, so give it time.
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(200));
            if advertising(&s.providers[0]) { return Ok(()); }
        }
        Err(fail("Windows didn't start advertising. Retrying…"))
    }

    fn check(&self, s: &Service, links: &mut HashMap<String, Link>, silent: &mut u32) -> Result<()> {
        self.refresh_hosts(s, links)?;
        let n = self.hosts.lock().unwrap().len();
        if advertising(&s.providers[0]) {
            *silent = 0;
        } else {
            radio_ok()?;
            // Other devices can't come back while this is off, so keep trying. Publishing again would cut off the connected
            // ones, and some adapters pause advertising while one is connected, so that is only for when there are none.
            *silent = if n == 0 { *silent + 1 } else { (*silent + 1) % 12 };
            if *silent % 4 == 1 {
                log(&format!("Not visible to other devices (status {:?}); starting again", s.providers[0].AdvertisementStatus().map(|a| a.0)));
                for p in &s.providers { let _ = advertise(p); }
            }
            if n == 0 { return Ok(()); }
        }
        self.set_status(&match n { 0 => "Ready to pair".into(), 1 => "1 device connected".into(), n => format!("{n} devices connected") });
        Ok(())
    }

    /// Windows doesn't always raise an event when a device comes back, so this also runs every second.
    fn refresh_hosts(&self, s: &Service, links: &mut HashMap<String, Link>) -> Result<()> {
        let mut seen: HashMap<String, HashMap<u8, GattSubscribedClient>> = HashMap::new();
        for (&id, c) in &s.reports {
            for client in c.SubscribedClients()? {
                let Ok(session) = client.Session() else { continue };
                if session.SessionStatus() != Ok(GattSessionStatus::Active) { continue; }
                let Ok(device) = session.DeviceId().and_then(|d| d.Id()) else { continue };
                seen.entry(device.to_string()).or_default().insert(id, client);
            }
        }
        let before = self.hosts();
        let mut now = Vec::new();
        for (id, subscribers) in seen {
            let usable = subscribers.contains_key(&hid::KEYBOARD) && subscribers.contains_key(&hid::MOUSE);
            let link = links.entry(id.clone()).or_insert_with(|| self.look_up(id));
            *link.host.subscribers.lock().unwrap() = subscribers;
            if !usable { continue; } // still setting up
            let wanted = *self.controlled.lock().unwrap() == link.host.id;
            if !wanted { if let Some(old) = link.fast.take() { let _ = old.Close(); } } else if link.fast.is_none() || !before.contains(&link.host) { ask_fast(link); }
            if !before.contains(&link.host) {
                log(&format!("Connected: {}", link.host.name));
            }
            read_interval(link);
            now.push(link.host.clone());
        }
        now.sort_by(|a, b| a.name.cmp(&b.name));
        self.set_hosts(now);
        Ok(())
    }

    fn look_up(&self, id: String) -> Link {
        let device = BluetoothLEDevice::FromIdAsync(&id.as_str().into()).and_then(|op| wait(op, SLOW)).ok();
        let name = device.as_ref().and_then(|d| d.Name().ok()).map(|n| n.to_string()).filter(|n| !n.is_empty()).unwrap_or("Bluetooth device".into());
        if let Some(d) = &device {
            let poke = self.poke.clone();
            let _ = d.ConnectionStatusChanged(&TypedEventHandler::new(move |_, _| { let _ = poke.try_send(()); Ok(()) }));
        }
        Link { host: Arc::new(Host { id, name, interval_us: AtomicU32::new(15_000), pace: AtomicU32::new(100), subscribers: Default::default() }), device, fast: None }
    }
}

fn connected_keyboards() -> Result<Vec<BluetoothLEDevice>> {
    let query = BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected)?;
    let mut found = Vec::new();
    for i in wait(DeviceInformation::FindAllAsyncAqsFilter(&query)?, SLOW)? {
        let Ok(d) = BluetoothLEDevice::FromIdAsync(&i.Id()?).and_then(|op| wait(op, SLOW)) else { continue };
        // Input device, keyboard.
        if d.Appearance().and_then(|a| Ok((a.Category()?, a.SubCategory()?))) == Ok((15, 1)) { found.push(d); }
    }
    Ok(found)
}

/// Read the device's name. None if it isn't connected or doesn't answer; otherwise whether it refused, and how long it took.
fn ask_name(id: &str, open: &mut HashMap<String, (BluetoothLEDevice, GattCharacteristic)>) -> Option<(bool, Duration)> {
    if !open.contains_key(id) {
        let d = wait(BluetoothLEDevice::FromIdAsync(&id.into()).ok()?, SLOW).ok()?;
        if d.ConnectionStatus() != Ok(BluetoothConnectionStatus::Connected) { return None; }
        let s = wait(d.GetGattServicesForUuidAsync(uuid(0x1800)).ok()?, SLOW).ok()?.Services().ok()?.GetAt(0).ok()?;
        let c = wait(s.GetCharacteristicsForUuidAsync(uuid(0x2A00)).ok()?, SLOW).ok()?.Characteristics().ok()?.GetAt(0).ok()?;
        open.insert(id.into(), (d, c));
    }
    let (d, c) = &open[id];
    if d.ConnectionStatus() != Ok(BluetoothConnectionStatus::Connected) { return None; }
    let t = Instant::now();
    let r = wait(c.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached).ok()?, SLOW).ok()?;
    match r.Status().ok()? {
        GattCommunicationStatus::Success => Some((false, t.elapsed())),
        GattCommunicationStatus::ProtocolError if r.ProtocolError().and_then(|p| p.Value()) == Ok(0x0E) => Some((true, t.elapsed())),
        _ => None,
    }
}

/// Send less often while replies are late, and go back to normal as they recover.
fn adjust(h: &Host, took: Duration) {
    let late = took > Duration::from_micros(100_000 + 2 * h.interval_us.load(SeqCst) as u64);
    let was = h.pace.load(SeqCst);
    let now = next_pace(was, late);
    h.pace.store(now, SeqCst);
    if was == 100 && now > 100 { log(&format!("{} answers late ({} ms), so sending less often", h.name, took.as_millis())); }
    if was > 100 && now == 100 { log(&format!("{} keeps up again", h.name)); }
}

fn next_pace(pace: u32, late: bool) -> u32 { if late { (pace * 3 / 2).min(300) } else { (pace * 4 / 5).max(100) } }

fn restart_radio() -> Result<()> {
    if wait(Radio::RequestAccessAsync()?, SLOW)? != RadioAccessStatus::Allowed { return Err(fail("Windows didn't allow it")); }
    let radio = wait(BluetoothAdapter::GetDefaultAsync()?, SLOW).and_then(|a| wait(a.GetRadioAsync()?, SLOW))?;
    wait(radio.SetStateAsync(RadioState::Off)?, SLOW)?;
    std::thread::sleep(Duration::from_secs(2));
    // Never leave it off: a Bluetooth keyboard or mouse would stay dead.
    for _ in 0..10 {
        if wait(radio.SetStateAsync(RadioState::On)?, SLOW) == Ok(RadioAccessStatus::Allowed) && radio.State() == Ok(RadioState::On) { return Ok(()); }
        std::thread::sleep(Duration::from_secs(1));
    }
    Err(fail("it didn't turn back on"))
}

fn radio_ok() -> Result<()> {
    let adapter = BluetoothAdapter::GetDefaultAsync().and_then(|op| wait(op, SLOW)).map_err(|_| fail("No Bluetooth adapter found"))?;
    if !adapter.IsPeripheralRoleSupported()? { return Err(fail("This Bluetooth adapter can't act as a mouse or keyboard")); }
    if let Ok(radio) = adapter.GetRadioAsync().and_then(|op| wait(op, SLOW)) {
        if radio.State()? != RadioState::On { return Err(fail("Bluetooth is off. Turn it on in Windows")); }
    }
    Ok(())
}

fn accepted(e: BluetoothError, what: &str) -> Result<()> {
    if e == BluetoothError::Success { Ok(()) } else { Err(fail(format!("Windows refused {what} (error {})", e.0))) }
}

fn add_service(s: &mut Service, id: u32) -> Result<GattLocalService> {
    let r = wait(GattServiceProvider::CreateAsync(uuid(id))?, SLOW)?;
    accepted(r.Error()?, "the Bluetooth service")?;
    let p = r.ServiceProvider()?;
    let service = p.Service()?;
    s.providers.push(p);
    Ok(service)
}

fn add(service: &GattLocalService, id: u32, props: GattCharacteristicProperties, value: Option<&[u8]>, encrypted: bool) -> Result<GattLocalCharacteristic> {
    let p = GattLocalCharacteristicParameters::new()?;
    p.SetCharacteristicProperties(props)?;
    if encrypted { // needing encryption is what makes the iPad pair properly
        p.SetReadProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
        p.SetWriteProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
    }
    if let Some(v) = value { p.SetStaticValue(&buffer(v)?)?; }
    let r = wait(service.CreateCharacteristicAsync(uuid(id), &p)?, SLOW)?;
    accepted(r.Error()?, "a Bluetooth characteristic")?;
    r.Characteristic()
}

fn accept_writes(c: &GattLocalCharacteristic) -> Result<()> {
    c.WriteRequested(&TypedEventHandler::new(|_, e: Ref<GattWriteRequestedEventArgs>| {
        let e = e.ok()?;
        let deferral = e.GetDeferral()?;
        if let Ok(r) = e.GetRequestAsync().and_then(|op| wait(op, SLOW)) {
            if r.Option() == Ok(GattWriteOption::WriteWithResponse) { let _ = r.Respond(); }
        }
        deferral.Complete()
    }))?;
    Ok(())
}

fn advertise(p: &GattServiceProvider) -> Result<()> {
    let a = GattServiceProviderAdvertisingParameters::new()?;
    a.SetIsConnectable(true)?;
    a.SetIsDiscoverable(true)?; // Windows won't publish a connectable service that isn't discoverable
    p.StartAdvertisingWithParameters(&a)
}

fn advertising(p: &GattServiceProvider) -> bool {
    matches!(p.AdvertisementStatus(), Ok(GattServiceProviderAdvertisementStatus::Started | GattServiceProviderAdvertisementStatus::StartedWithoutAllAdvertisementData))
}

fn stop_service(s: &Service) { for p in &s.providers { let _ = p.StopAdvertising(); } }

/// Ask for the shortest connection interval. Without this, iOS often stays at 30 ms.
fn ask_fast(l: &mut Link) {
    let Some(d) = &l.device else { return };
    if let Some(old) = l.fast.take() { let _ = old.Close(); }
    l.fast = BluetoothLEPreferredConnectionParameters::ThroughputOptimized().and_then(|p| d.RequestPreferredConnectionParameters(&p)).ok();
}

fn read_interval(l: &Link) {
    let Some(units) = l.device.as_ref().and_then(|d| d.GetConnectionParameters().ok()).and_then(|p| p.ConnectionInterval().ok()) else { return };
    let us = units as u32 * 1250;
    if us != 0 && l.host.interval_us.swap(us, SeqCst) != us { log(&format!("{}: link interval now {us} µs", l.host.name)); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pace_slows_quickly_and_recovers() {
        let run = |from, late: &[bool]| late.iter().fold(from, |p, &l| next_pace(p, l));
        assert_eq!((run(100, &[false]), run(100, &[true]), run(100, &[true; 9])), (100, 150, 300));
        assert_eq!(run(300, &[false; 6]), 100);
    }

    /// Reply times of every connected device, to compare with and without Telehand running.
    #[test]
    #[ignore = "needs a paired device"]
    fn reply_times() {
        let ids = windows::Devices::Enumeration::DeviceInformation::FindAllAsyncAqsFilter(&BluetoothLEDevice::GetDeviceSelectorFromPairingState(true).unwrap()).unwrap();
        for i in wait(ids, SLOW).unwrap() {
            let id = i.Id().unwrap().to_string();
            let mut open = HashMap::new();
            let mut t: Vec<u128> = (0..25).filter_map(|_| ask_name(&id, &mut open)).map(|r| r.1.as_millis()).collect();
            let p = open.get(&id).and_then(|o| o.0.GetConnectionParameters().ok()).map(|p| (p.ConnectionInterval().unwrap(), p.ConnectionLatency().unwrap()));
            t.sort();
            println!("{}: {} replies, link {p:?}, middle {:?} ms, slowest {:?} ms", i.Name().unwrap(), t.len(), t.get(t.len() / 2), t.last());
        }
    }

    /// Can the PC's own Bluetooth keyboard get a faster link? Windows drops the request when this ends.
    #[test]
    #[ignore = "needs a paired keyboard"]
    fn keyboard_link() {
        let ids = windows::Devices::Enumeration::DeviceInformation::FindAllAsyncAqsFilter(&BluetoothLEDevice::GetDeviceSelectorFromPairingState(true).unwrap()).unwrap();
        for i in wait(ids, SLOW).unwrap() {
            let d = wait(BluetoothLEDevice::FromIdAsync(&i.Id().unwrap()).unwrap(), SLOW).unwrap();
            let show = || d.GetConnectionParameters().map(|p| (p.ConnectionInterval().unwrap() as f32 * 1.25, p.ConnectionLatency().unwrap(), p.LinkTimeout().unwrap())).ok();
            let kind = d.Appearance().and_then(|a| Ok((a.Category()?, a.SubCategory()?)));
            println!("{} {kind:?} connected {:?} ms, latency, timeout {:?}", d.Name().unwrap(), d.ConnectionStatus(), show());
            if kind.map(|k| k.0) != Ok(15) || d.ConnectionStatus() != Ok(BluetoothConnectionStatus::Connected) { continue; }
            let p = BluetoothLEPreferredConnectionParameters::ThroughputOptimized().unwrap();
            println!("  asking for {}..{} ms, latency {}", p.MinConnectionInterval().unwrap() as f32 * 1.25, p.MaxConnectionInterval().unwrap() as f32 * 1.25, p.ConnectionLatency().unwrap());
            let r = d.RequestPreferredConnectionParameters(&p).unwrap();
            println!("  answer {:?}", r.Status());
            for _ in 0..6 { std::thread::sleep(Duration::from_secs(2)); println!("  now {:?}", show()); }
            let _ = r.Close();
            std::thread::sleep(Duration::from_secs(5));
            println!("  after letting go {:?}", show());
        }
    }

    /// Records reply times for a while, to see whether slow spells hit one device or the whole radio.
    #[test]
    #[ignore = "takes minutes"]
    fn record() {
        let query = BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected).unwrap();
        let list: Vec<(String, String)> = wait(DeviceInformation::FindAllAsyncAqsFilter(&query).unwrap(), SLOW).unwrap().into_iter()
            .map(|i| (i.Id().unwrap().to_string(), i.Name().unwrap().to_string())).collect();
        let threads: Vec<_> = list.into_iter().map(|(id, name)| std::thread::spawn(move || {
            unsafe { let _ = RoInitialize(RO_INIT_MULTITHREADED); }
            let keyboard = name.contains("KW100");
            let mut open = HashMap::new();
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(360) {
                let r = ask_name(&id, &mut open);
                if r.is_none() { open.remove(&id); }
                let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
                println!("REC,{:02}:{:02}:{:02}.{:03},{name},{}", t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, r.map_or(-1, |r| r.1.as_millis() as i64));
                std::thread::sleep(Duration::from_millis(if keyboard { 200 } else { 1000 }));
            }
        })).collect();
        for t in threads { t.join().unwrap(); }
    }
}
