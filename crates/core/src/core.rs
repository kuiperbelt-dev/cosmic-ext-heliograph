//! The daemon's state and the calls the interfaces make on it.

use crate::browse::Browsing;
use crate::clipboard::{ClipState, Clipboard};
use crate::find::Network;
use crate::history::History;
use crate::identity::Identity;
use crate::look::Looks;
use crate::notifications::Notes;
use crate::packet::{self, Packet};
use crate::pairing::{self, Effect, Input, PairState};
use crate::phonefs::{self, Folders};
use crate::photos::{Photos, PictureTimes};
use crate::preview::Previews;
use crate::send::Sends;
use crate::sftp::Offers;
use crate::tls::{self, Pin};
use crate::trust::{TrustStore, Trusted};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::{Semaphore, broadcast, mpsc, oneshot, watch};

/// Where the daemon listens and announces itself.
#[derive(Debug, Clone)]
pub struct NetConfig {
    pub bind: IpAddr,
    /// UDP discovery port; 0 picks a free one.
    pub udp_port: u16,
    /// The first free port of this range is used for the TCP listener; `0..=0` picks any.
    pub tcp_ports: RangeInclusive<u16>,
    pub payload_ports: RangeInclusive<u16>,
    /// Where the identity packet is sent at start and every `announce_every`. Empty: never.
    pub announce_to: Vec<SocketAddr>,
    pub announce_every: Duration,
    /// Connect to paired devices that are not connected. `None`: only answer and be called.
    pub reconnect: Option<Reconnect>,
    /// The subnets this computer is on. `None`: ask the system.
    pub networks: Option<Vec<Network>>,
}

#[derive(Debug, Clone, Copy)]
pub struct Reconnect {
    /// Time between attempts.
    pub every: Duration,
    /// Look for a device elsewhere than its last address (mDNS and a sweep of the subnets).
    pub search: bool,
}

impl NetConfig {
    /// The protocol's ports on all interfaces, announcing by broadcast.
    pub fn lan() -> NetConfig {
        NetConfig {
            bind: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            udp_port: 1716,
            tcp_ports: 1716..=1764,
            payload_ports: 1739..=1764,
            announce_to: vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), 1716)],
            announce_every: Duration::from_secs(60),
            reconnect: Some(Reconnect {
                every: Duration::from_secs(20),
                search: true,
            }),
            networks: None,
        }
    }

    /// Only 127.0.0.1, free ports, no announcements: for tests and demos.
    pub fn loopback() -> NetConfig {
        NetConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            udp_port: 0,
            tcp_ports: 0..=0,
            payload_ports: 0..=0,
            announce_to: vec![],
            announce_every: Duration::from_secs(60),
            reconnect: None,
            networks: Some(vec![]),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    /// Identity and trusted devices live here.
    pub state_dir: PathBuf,
    pub download_dir: PathBuf,
    /// Where a phone's pictures go by default, in a folder named after the phone.
    pub pictures_dir: PathBuf,
    pub pictures: PictureTimes,
    /// Where the copies of a phone's files to look at are kept. Only ours.
    pub look_dir: PathBuf,
    pub device_name: String,
    pub device_type: String,
    pub net: NetConfig,
    /// How long a pair request waits for an answer.
    pub pair_timeout: Duration,
    /// Where the folders that show a phone's storage are mounted.
    pub mount_dir: PathBuf,
    /// The desktop's clipboard; `None` leaves copied text alone.
    pub clipboard: Option<Arc<dyn Clipboard>>,
}

impl Config {
    pub fn new(state_dir: PathBuf, download_dir: PathBuf, name: &str, net: NetConfig) -> Config {
        Config {
            look_dir: state_dir.join("look"),
            mount_dir: state_dir.join("mounts"),
            state_dir,
            pictures_dir: download_dir.with_file_name("Pictures"),
            pictures: PictureTimes::default(),
            download_dir,
            device_name: packet::clean_name(name),
            device_type: "desktop".into(),
            net,
            pair_timeout: Duration::from_secs(30),
            clipboard: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The device list or a device's state changed.
    DevicesChanged,
    PairRequested {
        id: String,
        code: String,
    },
    Pinged {
        id: String,
        message: String,
    },
    ClipboardReceived {
        id: String,
        text: String,
    },
    TextShared {
        id: String,
        text: String,
    },
    UrlShared {
        id: String,
        url: String,
    },
    FileReceived {
        id: String,
        path: PathBuf,
        /// How many files the phone shares at once with this one, 0 for one that was fetched from here.
        shared: u64,
    },
    FileFailed {
        id: String,
        /// The file that was not sent; `None` for one that did not arrive here.
        name: Option<String>,
        reason: String,
    },
    FileSent {
        id: String,
        name: String,
    },
    /// Entries of a sent folder that did not go: links, pipes, devices and unusable names. Comes
    /// before the folder's `FileSent`.
    LeftOut {
        id: String,
        count: u32,
    },
    FileProgress {
        id: String,
        transfer: u64,
        done: u64,
        total: u64,
        /// The file under way, from 1, and how many there are; 0 where only one is sent or fetched.
        files: (u32, u32),
    },
    ClipboardSettingsChanged {
        id: String,
    },
    HistoryChanged,
    /// A phone's list of notifications changed.
    NotificationsChanged {
        id: String,
    },
    /// A phone's notification switches or apps changed.
    NotificationSettingsChanged {
        id: String,
    },
    /// A notification that has a popup by its app's choice is new or changed. `alert` asks for one
    /// to be raised; without it only a popup that is still open is replaced.
    NotificationPopup {
        id: String,
        number: u64,
        alert: bool,
    },
    /// A notification's popup goes.
    NotificationGone {
        id: String,
        number: u64,
    },
    /// A notification's popup was clicked.
    ShowNotification {
        id: String,
        number: u64,
    },
    /// A phone's picture switch or folder changed.
    PictureSettingsChanged {
        id: String,
    },
    PictureProgress {
        id: String,
        done: u32,
        total: u32,
        bytes_done: u64,
        bytes_total: u64,
    },
    /// A copy of the phone's files ended. `error` is empty when all went well.
    PhoneCopyFinished {
        id: String,
        transfer: u64,
        copied: u32,
        failed: u32,
        error: String,
    },
    /// A check of the phone's camera folder ended. `error` is empty when all went well.
    PicturesChecked {
        id: String,
        copied: u32,
        failed: u32,
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub device_type: String,
    pub state: PairState,
    pub reachable: bool,
    pub battery: Option<i32>,
    pub charging: bool,
    /// The code to compare, while a pair request is open.
    pub code: Option<String>,
    /// The connected device offers its files over SFTP; false while it is away.
    pub serves_files: bool,
}

pub(crate) struct LinkHandle {
    pub conn: u64,
    pub tx: mpsc::UnboundedSender<Packet>,
    pub remote: IpAddr,
    /// The port the device listens on, if it said.
    pub port: Option<u16>,
    /// The device's clock minus this computer's, in milliseconds.
    pub skew_ms: i64,
    pub peer_cert: Vec<u8>,
    /// Dropping this ends the link's reader.
    pub _cancel: oneshot::Sender<()>,
    /// The router of the network the link runs on.
    pub network: Option<String>,
    /// The device opened the connection, so it can reach our ports.
    pub incoming: bool,
    /// The device offers its files over SFTP when asked.
    pub serves_files: bool,
}

pub(crate) struct Dev {
    pub name: String,
    pub device_type: String,
    pub state: PairState,
    pub link: Option<LinkHandle>,
    pub battery: Option<i32>,
    pub charging: bool,
    pub code: Option<String>,
    pub pair_ts: i64,
    pub pair_gen: u64,
}

#[derive(Default)]
pub(crate) struct State {
    pub devices: HashMap<String, Dev>,
    /// The connections being opened: the device id and the address.
    pub connecting: HashSet<(String, SocketAddr)>,
    pub next_conn: u64,
    /// When a connection was last opened to an address.
    pub dialed: HashMap<IpAddr, std::time::Instant>,
    /// How many pair requests an address made, and since when they are counted.
    pub asked: HashMap<IpAddr, (std::time::Instant, u32)>,
}

pub(crate) struct Inner {
    pub cfg: Config,
    pub identity: Identity,
    pub trust: TrustStore,
    pub state: Mutex<State>,
    pub events: broadcast::Sender<Event>,
    pub tcp_port: u16,
    pub udp: Option<Arc<UdpSocket>>,
    pub stop: watch::Sender<bool>,
    pub handshakes: Arc<Semaphore>,
    pub photos: Photos,
    pub offers: Offers,
    pub browsing: Browsing,
    pub previews: Previews,
    pub looks: Looks,
    pub folders: Folders,
    pub sends: Sends,
    pub clip: Mutex<ClipState>,
    pub notes: Notes,
    pub history: History,
    /// The folder chosen for received files, in place of the one the daemon was started with.
    pub received_in: Mutex<Option<PathBuf>>,
}

#[derive(Clone)]
pub struct Core {
    pub(crate) inner: Arc<Inner>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CoreError(pub String);

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for CoreError {}

fn err<T>(m: &str) -> Result<T, CoreError> {
    Err(CoreError(m.to_string()))
}

/// The file in the state folder that names the chosen folder for received files.
const RECEIVED_IN: &str = "received-in.json";
/// The file in a chosen folder that tells it from the empty mount point of its drive.
const RECEIVED_MARKER: &str = ".heliograph.received";

pub(crate) fn now_secs() -> i64 {
    packet::now_ms() / 1000
}

impl Core {
    /// Opens the identity and trust store, binds the sockets and starts discovery.
    pub async fn start(cfg: Config) -> std::io::Result<Core> {
        let identity = Identity::load_or_create(&cfg.state_dir)?;
        let trust = TrustStore::open(&cfg.state_dir)?;
        let (tcp_listener, tcp_port) =
            crate::net::bind_tcp(cfg.net.bind, &cfg.net.tcp_ports).await?;
        let udp = crate::net::bind_udp(cfg.net.bind, cfg.net.udp_port);
        let mut devices = HashMap::new();
        for (id, t) in trust.all() {
            devices.insert(
                id,
                Dev {
                    name: t.name,
                    device_type: t.device_type,
                    state: PairState::Paired,
                    link: None,
                    battery: None,
                    charging: false,
                    code: None,
                    pair_ts: 0,
                    pair_gen: 0,
                },
            );
        }
        let (events, _) = broadcast::channel(256);
        let (stop, _) = watch::channel(false);
        let photos = Photos::new(&cfg.state_dir)?;
        let history = History::open(&cfg.state_dir);
        let received_in = Mutex::new(
            std::fs::read(cfg.state_dir.join(RECEIVED_IN))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok()),
        );
        let clip = Mutex::new(ClipState::open(&cfg.state_dir)?);
        let notes = Notes::open(&cfg.state_dir)?;
        let paired: Vec<String> = devices.keys().cloned().collect();
        let core = Core {
            inner: Arc::new(Inner {
                cfg,
                identity,
                trust,
                state: Mutex::new(State {
                    devices,
                    ..State::default()
                }),
                events,
                tcp_port,
                udp,
                stop,
                handshakes: Arc::new(Semaphore::new(32)),
                photos,
                offers: Offers::default(),
                browsing: Browsing::default(),
                previews: Previews::default(),
                looks: Looks::default(),
                folders: Folders::default(),
                sends: Sends::default(),
                clip,
                notes,
                history,
                received_in,
            }),
        };
        cosmic_ext_log::debug!(
            "listening",
            "Listening, TCP {} UDP {}",
            tcp_port,
            core.udp_addr()
                .map_or("off".to_string(), |a| a.port().to_string())
        );
        core.clean_looks(None);
        phonefs::clear_stale(&core.inner.cfg.mount_dir);
        let received = core.clone();
        tokio::task::spawn_blocking(move || crate::share::clear_parts(&received.download_dir()));
        crate::net::spawn_loops(&core, tcp_listener);
        for id in paired {
            core.watch_pictures(&id);
            core.watch_clipboard(&id);
        }
        Ok(core)
    }

    /// Stops every task of this core and finishes writing what is kept on disk.
    pub fn shutdown(&self) {
        self.inner.stop.send_replace(true);
        self.lock().devices.values_mut().for_each(|d| d.link = None);
        self.end_folders();
        self.inner.history.save();
        self.inner.notes.flush();
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn emit(&self, e: Event) {
        let _ = self.inner.events.send(e);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    pub fn device_id(&self) -> &str {
        &self.inner.identity.device_id
    }

    pub fn name(&self) -> &str {
        &self.inner.cfg.device_name
    }

    pub fn fingerprint(&self) -> String {
        self.inner.identity.fingerprint()
    }

    pub fn tcp_port(&self) -> u16 {
        self.inner.tcp_port
    }

    pub fn udp_addr(&self) -> Option<SocketAddr> {
        self.inner.udp.as_ref().and_then(|u| u.local_addr().ok())
    }

    /// Where received files go: the chosen folder while it is there, else the default one.
    pub fn download_dir(&self) -> PathBuf {
        let chosen = self.inner.received_in.lock();
        // The lock is let go before the folder is looked at: a dead network drive takes long.
        let chosen = chosen.unwrap_or_else(|e| e.into_inner()).clone();
        chosen
            .filter(|f| f.join(RECEIVED_MARKER).is_file())
            .unwrap_or_else(|| self.inner.cfg.download_dir.clone())
    }

    /// Chooses the folder for received files, `None` for the default. It has to be there.
    pub fn set_download_dir(&self, folder: Option<&std::path::Path>) -> Result<(), CoreError> {
        if folder.is_some_and(|f| !f.is_absolute() || !f.is_dir()) {
            return err("folder-missing");
        }
        let folder = folder.map(PathBuf::from);
        if let Some(f) = &folder {
            std::fs::write(f.join(RECEIVED_MARKER), "")
                .map_err(|_| CoreError("cannot write to that folder".into()))?;
        }
        crate::store::write_json(&self.inner.cfg.state_dir.join(RECEIVED_IN), &folder)
            .map_err(|_| CoreError("the folder cannot be saved".into()))?;
        *self
            .inner
            .received_in
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = folder;
        Ok(())
    }

    pub(crate) fn identity_packet(&self) -> Packet {
        Packet::identity(
            &self.inner.identity.device_id,
            &self.inner.cfg.device_name,
            &self.inner.cfg.device_type,
            self.inner.tcp_port,
            packet::INCOMING,
            packet::OUTGOING,
        )
    }

    /// The link a phone scans: where to connect and which certificate to expect.
    pub fn pairing_link(&self, host: &str) -> String {
        format!(
            "kdeconnect://pair?h={host}&p={}&id={}&fp={}",
            self.inner.tcp_port,
            self.inner.identity.device_id,
            self.fingerprint()
        )
    }

    /// The address a phone on the network reaches us at, for the pairing link.
    pub fn advertised_host(&self) -> String {
        let bind = self.inner.cfg.net.bind;
        if !bind.is_unspecified() {
            return bind.to_string();
        }
        crate::net::primary_address()
            .map_or_else(|| Ipv4Addr::LOCALHOST.to_string(), |a| a.to_string())
    }

    pub fn devices(&self) -> Vec<DeviceInfo> {
        let st = self.lock();
        let mut v: Vec<DeviceInfo> = st
            .devices
            .iter()
            .map(|(id, d)| DeviceInfo {
                id: id.clone(),
                name: d.name.clone(),
                device_type: d.device_type.clone(),
                state: d.state,
                reachable: d.link.is_some(),
                battery: d.battery,
                charging: d.charging,
                code: d.code.clone(),
                serves_files: d.link.as_ref().is_some_and(|l| l.serves_files),
            })
            .collect();
        v.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        v
    }

    pub fn device(&self, id: &str) -> Option<DeviceInfo> {
        self.devices().into_iter().find(|d| d.id == id)
    }

    /// The pin a connection with this device must satisfy.
    pub(crate) fn pin_for(&self, id: &str) -> Pin {
        match self.inner.trust.get(id).and_then(|t| t.cert_der()) {
            Some(der) => Pin::Cert(der),
            None => Pin::Open,
        }
    }

    pub(crate) fn send_to(&self, id: &str, p: Packet) -> Result<(), CoreError> {
        let st = self.lock();
        let Some(link) = st.devices.get(id).and_then(|d| d.link.as_ref()) else {
            return err("device is not connected");
        };
        link.tx.send(p).map_err(|_| CoreError("link closed".into()))
    }

    /// Sends a packet to a paired, connected device.
    pub(crate) fn send_paired(&self, id: &str, p: Packet) -> Result<(), CoreError> {
        match self.lock().devices.get(id) {
            Some(d) if d.state == PairState::Paired => {}
            Some(_) => return err("device is not paired"),
            None => return err("unknown device"),
        }
        self.send_to(id, p)
    }

    // ----- pairing -----

    pub fn pair(&self, id: &str) -> Result<(), CoreError> {
        self.user_pair_input(id, Input::UserPair)
    }

    /// `code` is the one the person has compared. Another request than that one is not accepted.
    pub fn accept_pair(&self, id: &str, code: &str) -> Result<(), CoreError> {
        if self.apply_pair_with(id, Input::UserAccept, None, Some(code)) {
            Ok(())
        } else {
            err("pairing changed")
        }
    }

    pub fn reject_pair(&self, id: &str) -> Result<(), CoreError> {
        self.user_pair_input(id, Input::UserReject)
    }

    /// Unpairing works while the phone is away: the stored certificate is deleted either way.
    pub fn unpair(&self, id: &str) -> Result<(), CoreError> {
        self.user_pair_input(id, Input::UserUnpair)
    }

    fn user_pair_input(&self, id: &str, input: Input) -> Result<(), CoreError> {
        let needs_link = !matches!(input, Input::UserUnpair);
        {
            let st = self.lock();
            let Some(d) = st.devices.get(id) else {
                return err("unknown device");
            };
            if needs_link && d.link.is_none() {
                return err("device is not connected");
            }
        }
        self.apply_pair(id, input, None);
        Ok(())
    }

    /// Runs the pairing state machine for one input and carries out its effects.
    pub(crate) fn apply_pair(&self, id: &str, input: Input, packet_ts: Option<i64>) {
        self.apply_pair_with(id, input, packet_ts, None);
    }

    /// With a `code`, only while that is the code of the open request; false when it is not.
    fn apply_pair_with(
        &self,
        id: &str,
        input: Input,
        packet_ts: Option<i64>,
        code: Option<&str>,
    ) -> bool {
        let mut events = vec![];
        let mut unpaired = false;
        let paired;
        let timeout_gen;
        {
            let mut st = self.lock();
            let Some(dev) = st.devices.get_mut(id) else {
                return false;
            };
            if code.is_some() && dev.code.as_deref() != code {
                return false;
            }
            let (mut next, effects) = pairing::step(dev.state, input);
            if next == dev.state && effects.is_empty() {
                return true;
            }
            for e in effects {
                match e {
                    Effect::StartClock => dev.pair_ts = now_secs(),
                    Effect::AskUser => dev.pair_ts = packet_ts.unwrap_or_else(now_secs),
                    Effect::SendPair(b) => {
                        if let Some(l) = &dev.link {
                            let _ = l.tx.send(Packet::pair(b, dev.pair_ts));
                        }
                    }
                    Effect::Trust => {
                        if let Some(l) = &dev.link {
                            let t = Trusted {
                                name: dev.name.clone(),
                                device_type: dev.device_type.clone(),
                                cert_hex: hex::encode(&l.peer_cert),
                                address: Some(SocketAddr::new(l.remote, l.port.unwrap_or(1716))),
                                networks: l.network.clone().into_iter().collect(),
                            };
                            if let Err(e) = self.inner.trust.put(id, &t) {
                                cosmic_ext_log::error!(
                                    "pairing-unsaved",
                                    "A pairing could not be saved: {}",
                                    e.kind()
                                );
                                let _ = l.tx.send(Packet::pair(false, dev.pair_ts));
                                next = PairState::Unpaired;
                                break;
                            }
                        }
                    }
                    Effect::Untrust => {
                        self.inner.trust.remove(id);
                        unpaired = true;
                    }
                }
            }
            let changed = next != dev.state;
            dev.state = next;
            if changed {
                dev.pair_gen += 1;
            }
            timeout_gen = dev.pair_gen;
            dev.code = match (next, &dev.link) {
                (PairState::Requested | PairState::Incoming, Some(l)) => {
                    match (
                        tls::cert_public_key(&self.inner.identity.cert_der),
                        tls::cert_public_key(&l.peer_cert),
                    ) {
                        (Some(a), Some(b)) => Some(pairing::verification_code(&a, &b, dev.pair_ts)),
                        _ => None,
                    }
                }
                _ => None,
            };
            if next == PairState::Incoming
                && let Some(code) = &dev.code
            {
                events.push(Event::PairRequested {
                    id: id.to_string(),
                    code: code.clone(),
                });
            }
            paired = next == PairState::Paired && changed;
            if paired && let Some(l) = &dev.link {
                let _ = l.tx.send(Packet::new(
                    packet::T_BATTERY_REQUEST,
                    serde_json::json!({"request": true}),
                ));
            }
            // An unpaired device that is gone is no longer listed.
            let forget = next == PairState::Unpaired && dev.link.is_none();
            events.push(Event::DevicesChanged);
            let spawn_timeout =
                matches!(next, PairState::Requested | PairState::Incoming) && changed;
            if forget {
                st.devices.remove(id);
            }
            if spawn_timeout {
                let (core, id, wait) = (self.clone(), id.to_string(), self.inner.cfg.pair_timeout);
                tokio::spawn(async move {
                    tokio::time::sleep(wait).await;
                    let current = core.lock().devices.get(&id).map(|d| d.pair_gen);
                    if current == Some(timeout_gen) {
                        core.apply_pair(&id, Input::Timeout, None);
                    }
                });
            }
        }
        // Before the list of devices goes out, so that the window reads the offer with it.
        if paired {
            self.offer_pictures(id);
        }
        for e in events {
            self.emit(e);
        }
        if unpaired {
            self.forget_pictures(id);
            self.forget_clipboard(id);
            self.forget_notifications(id);
            self.cancel_sends_to(id);
            self.forget_looks(id);
            self.forget_folder(id);
        }
        if paired {
            self.watch_pictures(id);
            self.ask_notifications(id);
        }
        true
    }

    // ----- plugins: outgoing -----

    pub fn ping(&self, id: &str, message: &str) -> Result<(), CoreError> {
        let body = if message.is_empty() {
            serde_json::json!({})
        } else {
            serde_json::json!({"message": message})
        };
        self.send_paired(id, Packet::new(packet::T_PING, body))
    }

    /// Sends any packet to a paired, connected device. For test peers and tools.
    #[doc(hidden)]
    pub fn send_packet(&self, id: &str, p: Packet) -> Result<(), CoreError> {
        self.send_paired(id, p)
    }

    /// Like `send_packet` but without the pairing check. For tests of the receiving side.
    #[doc(hidden)]
    pub fn send_unchecked(&self, id: &str, p: Packet) -> Result<(), CoreError> {
        self.send_to(id, p)
    }

    pub fn request_battery(&self, id: &str) -> Result<(), CoreError> {
        self.send_paired(
            id,
            Packet::new(
                packet::T_BATTERY_REQUEST,
                serde_json::json!({"request": true}),
            ),
        )
    }

    /// Makes the phone ring until someone stops it there.
    pub fn ring(&self, id: &str) -> Result<(), CoreError> {
        self.send_paired(id, Packet::new(packet::T_FIND_PHONE, serde_json::json!({})))
    }

    /// Reports our own battery (used by test peers that play a phone).
    pub fn send_battery(&self, id: &str, charge: i32, charging: bool) -> Result<(), CoreError> {
        self.send_paired(
            id,
            Packet::new(
                packet::T_BATTERY,
                serde_json::json!({"currentCharge": charge, "isCharging": charging, "thresholdEvent": 0}),
            ),
        )
    }
}
