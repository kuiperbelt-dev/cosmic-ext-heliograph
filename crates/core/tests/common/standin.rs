//! A made-up phone: the Android app's side of the protocol, with its TCP server and its SFTP
//! server over a real folder. It records every request that would change a file.

use heliograph_core::identity::Identity;
use heliograph_core::packet::{self, Packet, read_packet};
use heliograph_core::tls::{self, Pin, PinVerifier};
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_ECDSA_P384_SHA384};
use russh::server::{Auth, ChannelOpenHandle, Msg, Session};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status,
    StatusCode,
};
use serde_json::json;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_rustls::{TlsAcceptor, TlsConnector};

pub const CAMERA: &str = "/storage/emulated/0/DCIM/Camera";
pub const DOWNLOAD: &str = "/storage/emulated/0/Download";

#[derive(Default)]
pub struct Shared {
    /// The folder shown as the camera folder.
    pub camera: PathBuf,
    /// Added to the phone's clock: packet ids and file times.
    pub skew_s: i64,
    /// Drop every connection once, after this many file bytes.
    pub cut_after: Option<u64>,
    /// Answer file requests with the app's permission error.
    pub refuse: bool,
    /// Waited before each read of a file, for a slow connection; zero for none.
    pub read_delay: std::time::Duration,
    /// Waited before each write, removal and new folder; zero for none.
    pub change_delay: std::time::Duration,
    pub served: AtomicU64,
    /// Requests that would have changed something.
    pub writes: AtomicU64,
    /// The folder shown as the Download folder. It takes files.
    pub download: PathBuf,
    /// Names listed in every folder below Download as files, whatever no real phone would allow.
    pub hostile: Vec<String>,
    /// The name the app gives itself; empty for "Stand-in phone".
    pub name: String,
    /// The folder shown as the storage's root; empty for none.
    pub storage: PathBuf,
    /// The camera folder takes files too.
    pub camera_takes: bool,
    /// Connections the app accepted or dropped.
    pub connections: u64,
    /// Every packet the computer sent over the link.
    pub received: Vec<Packet>,
    /// What the phone shows, as the bodies of its notification packets, each with its icon. Sent
    /// when the computer asks.
    pub notifications: Vec<(serde_json::Value, Option<Vec<u8>>)>,
    /// Sends a packet to the computer over the current link.
    pub link: Option<mpsc::UnboundedSender<Vec<u8>>>,
    /// Password attempts that reached the SFTP server.
    pub logins: AtomicU64,
    listeners: Vec<JoinHandle<()>>,
    sessions: Vec<JoinHandle<()>>,
    /// A second handle on every accepted socket, to cut it.
    sockets: Vec<std::net::TcpStream>,
}

pub type Ctl = Arc<Mutex<Shared>>;

#[derive(Clone)]
pub struct Standin {
    pub identity: Identity,
    /// Host key of the SFTP server; the identity's key, as on a real phone, unless changed.
    pub sftp_key_pem: String,
    pub ctl: Ctl,
}

pub fn new_identity() -> (Identity, String) {
    let device_id = format!("{:032x}", rand_u128());
    let mut params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, device_id.clone());
    params.distinguished_name = dn;
    let key = KeyPair::generate_for(&PKCS_ECDSA_P384_SHA384).unwrap();
    let cert = params.self_signed(&key).unwrap();
    let id = Identity {
        device_id,
        cert_der: cert.der().to_vec(),
        key_der: key.serialize_der(),
    };
    (id, key.serialize_pem())
}

fn rand_u128() -> u128 {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let one = || u128::from(RandomState::new().build_hasher().finish());
    one() << 64 | one()
}

impl Standin {
    pub fn new(camera: PathBuf) -> Standin {
        let (identity, key_pem) = new_identity();
        let ctl = Ctl::default();
        ctl.lock().unwrap().camera = camera;
        Standin {
            identity,
            sftp_key_pem: key_pem,
            ctl,
        }
    }

    /// Starts the app: listens on `addr` (port 0 picks one) and returns the port.
    pub async fn start(&self, addr: SocketAddr) -> u16 {
        let l = loop {
            match TcpListener::bind(addr).await {
                Ok(l) => break l,
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
            }
        };
        let port = l.local_addr().unwrap().port();
        let me = self.clone();
        let task = tokio::spawn(async move {
            let mut last: HashMap<IpAddr, Instant> = HashMap::new();
            while let Ok((s, from)) = l.accept().await {
                me.ctl.lock().unwrap().connections += 1;
                // The app drops a second connection from an address within a second.
                let before = last.insert(from.ip(), Instant::now());
                if before.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
                    continue;
                }
                let s = keep(&me.ctl, s);
                let me2 = me.clone();
                let t = tokio::spawn(async move { me2.serve(s).await });
                me.ctl.lock().unwrap().sessions.push(t);
            }
        });
        self.ctl.lock().unwrap().listeners.push(task);
        port
    }

    /// The phone goes away: every socket closes.
    pub fn stop(&self) {
        stop(&self.ctl);
    }

    /// Sends a packet to the computer, as the app would.
    #[allow(dead_code)]
    pub fn send(&self, p: Packet) {
        let line = self.packet(p);
        let link = self.ctl.lock().unwrap().link.clone();
        link.expect("a link").send(line).unwrap();
    }

    fn packet(&self, p: Packet) -> Vec<u8> {
        let mut p = p;
        p.id += self.ctl.lock().unwrap().skew_s * 1000;
        p.to_line()
    }

    fn identity_line(&self) -> Vec<u8> {
        let name = self.ctl.lock().unwrap().name.clone();
        let name = if name.is_empty() {
            "Stand-in phone"
        } else {
            &name
        };
        self.packet(Packet::identity(
            &self.identity.device_id,
            name,
            "phone",
            1716,
            &["kdeconnect.sftp.request"],
            &["kdeconnect.sftp", "kdeconnect.battery"],
        ))
    }

    async fn serve(self, mut s: TcpStream) {
        let ip = s.local_addr().unwrap().ip();
        let mut line = vec![];
        while let Ok(b) = s.read_u8().await {
            if b == b'\n' {
                break;
            }
            line.push(b);
        }
        if Packet::from_line(&line).is_err() {
            return;
        }
        let v = PinVerifier::new(Pin::Open, None);
        let cfg = tls::client_config(&self.identity, v).unwrap();
        let Ok(tls) = TlsConnector::from(cfg).connect(tls::server_name(), s).await else {
            return;
        };
        let (rd, mut wr) = tokio::io::split(tls);
        let mut rd = BufReader::new(rd);
        let (tx, mut lines) = mpsc::unbounded_channel::<Vec<u8>>();
        self.ctl.lock().unwrap().link = Some(tx.clone());
        let writer = tokio::spawn(async move {
            while let Some(line) = lines.recv().await {
                if wr.write_all(&line).await.is_err() || wr.flush().await.is_err() {
                    return;
                }
            }
        });
        let _ = tx.send(self.identity_line());
        while let Ok(Some(p)) = read_packet(&mut rd).await {
            self.ctl.lock().unwrap().received.push(p.clone());
            let mut out = vec![];
            match p.kind.as_str() {
                packet::T_IDENTITY => out.push(Packet::new(
                    packet::T_BATTERY,
                    json!({"currentCharge": 81, "isCharging": false, "thresholdEvent": 0}),
                )),
                packet::T_PAIR if p.bool_field("pair") == Some(true) => {
                    out.push(Packet::new(packet::T_PAIR, json!({"pair": true})));
                }
                "kdeconnect.sftp.request" => out.push(self.offer(ip).await),
                "kdeconnect.notification.request" => out.extend(self.notified(ip, &p).await),
                _ => {}
            }
            for p in out {
                let _ = tx.send(self.packet(p));
            }
        }
        writer.abort();
    }

    /// The answer to a request: everything shown, or the word that a cleared one is gone.
    async fn notified(&self, ip: IpAddr, request: &Packet) -> Vec<Packet> {
        if let Some(key) = request.str_field("cancel") {
            let mut ctl = self.ctl.lock().unwrap();
            ctl.notifications.retain(|(body, _)| body["id"] != key);
            return vec![Packet::new(
                "kdeconnect.notification",
                json!({"id": key, "isCancel": true}),
            )];
        }
        let shown = self.ctl.lock().unwrap().notifications.clone();
        let mut out = vec![];
        for (body, icon) in shown {
            let mut p = Packet::new("kdeconnect.notification", body);
            if let Some(icon) = icon {
                p.payload_size = Some(icon.len() as i64);
                p.payload_transfer_info = Some(json!({"port": self.serve_once(ip, icon).await}));
            }
            out.push(p);
        }
        out
    }

    /// Hands `bytes` to the first connection on a port of its own.
    async fn serve_once(&self, ip: IpAddr, bytes: Vec<u8>) -> u16 {
        let l = TcpListener::bind(SocketAddr::new(ip, 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        let v = PinVerifier::new(Pin::Open, None);
        let acceptor = TlsAcceptor::from(tls::server_config(&self.identity, v).unwrap());
        let task = tokio::spawn(async move {
            let Ok((s, _)) = l.accept().await else {
                return;
            };
            if let Ok(mut tls) = acceptor.accept(s).await {
                let _ = tls.write_all(&bytes).await;
                let _ = tls.shutdown().await;
            }
        });
        self.ctl.lock().unwrap().sessions.push(task);
        port
    }

    async fn offer(&self, ip: IpAddr) -> Packet {
        if self.ctl.lock().unwrap().refuse {
            return Packet::new(
                "kdeconnect.sftp",
                json!({"errorMessage": "No permission to access storage"}),
            );
        }
        let password = format!("{:032x}", rand_u128());
        let l = TcpListener::bind(SocketAddr::new(ip, 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        let key = russh::keys::decode_secret_key(&self.sftp_key_pem, None).unwrap();
        let mut config = russh::server::Config::default();
        config.keys = vec![key];
        config.auth_rejection_time = std::time::Duration::from_millis(10);
        let config = Arc::new(config);
        let (ctl, pw) = (self.ctl.clone(), password.clone());
        let task = tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let h = Ssh {
                    password: pw.clone(),
                    ctl: ctl.clone(),
                    channels: HashMap::new(),
                };
                let s = keep(&ctl, s);
                let config = config.clone();
                let t = tokio::spawn(async move {
                    if let Ok(session) = russh::server::run_stream(config, s, h).await {
                        let _ = session.await;
                    }
                });
                ctl.lock().unwrap().sessions.push(t);
            }
        });
        self.ctl.lock().unwrap().listeners.push(task);
        Packet::new(
            "kdeconnect.sftp",
            json!({
                // Not the address to use: the client takes the link's.
                "ip": "203.0.113.1",
                "port": port,
                "user": "kdeconnect",
                "password": password,
                "path": "/storage/emulated/0",
                "multiPaths": ["/storage/emulated/0"],
                "pathNames": ["Internal storage"],
            }),
        )
    }
}

fn keep(ctl: &Ctl, s: TcpStream) -> TcpStream {
    let s = s.into_std().unwrap();
    ctl.lock().unwrap().sockets.push(s.try_clone().unwrap());
    TcpStream::from_std(s).unwrap()
}

/// Closes every connection; the app keeps listening.
fn cut(ctl: &Ctl) {
    let mut c = ctl.lock().unwrap();
    for s in c.sockets.drain(..) {
        let _ = s.shutdown(std::net::Shutdown::Both);
    }
    for t in c.sessions.drain(..) {
        t.abort();
    }
}

fn stop(ctl: &Ctl) {
    for t in ctl.lock().unwrap().listeners.drain(..) {
        t.abort();
    }
    cut(ctl);
}

struct Ssh {
    password: String,
    ctl: Ctl,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

impl russh::server::Handler for Ssh {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.ctl
            .lock()
            .unwrap()
            .logins
            .fetch_add(1, Ordering::SeqCst);
        Ok(if user == "kdeconnect" && password == self.password {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        match self.channels.remove(&id) {
            Some(channel) if name == "sftp" => {
                session.channel_success(id)?;
                let files = Files {
                    ctl: self.ctl.clone(),
                    listed: false,
                };
                russh_sftp::server::run(channel.into_stream(), files).await;
            }
            _ => session.channel_failure(id)?,
        }
        Ok(())
    }
}

struct Files {
    ctl: Ctl,
    listed: bool,
}

impl Files {
    async fn slowly(&self) {
        let delay = self.ctl.lock().unwrap().change_delay;
        tokio::time::sleep(delay).await;
    }

    fn local(&self, path: &str) -> Result<PathBuf, StatusCode> {
        let c = self.ctl.lock().unwrap();
        [
            (CAMERA, &c.camera),
            (DOWNLOAD, &c.download),
            ("/storage/emulated/0", &c.storage),
        ]
        .into_iter()
        .filter(|(_, real)| !real.as_os_str().is_empty())
        .find_map(|(shown, real)| {
            if path == shown {
                return Some(real.clone());
            }
            path.strip_prefix(shown)
                .and_then(|p| p.strip_prefix('/'))
                .map(|p| real.join(p))
        })
        .ok_or(StatusCode::NoSuchFile)
    }

    /// The path of something in a folder that takes files; anywhere else is a change that must not be.
    fn writable(&self, path: &str) -> Result<PathBuf, StatusCode> {
        let camera = self.ctl.lock().unwrap().camera_takes && path.starts_with(CAMERA);
        if camera || path.starts_with(DOWNLOAD) {
            self.local(path)
        } else {
            self.changed()
        }
    }

    fn attrs(&self, m: &std::fs::Metadata) -> FileAttributes {
        let mut a = FileAttributes::from(m);
        let mtime = m.modified().unwrap().duration_since(UNIX_EPOCH).unwrap();
        a.mtime = Some((mtime.as_secs() as i64 + self.ctl.lock().unwrap().skew_s) as u32);
        a
    }

    fn changed<T>(&self) -> Result<T, StatusCode> {
        self.ctl
            .lock()
            .unwrap()
            .writes
            .fetch_add(1, Ordering::SeqCst);
        Err(StatusCode::PermissionDenied)
    }

    fn ok(id: u32) -> Status {
        Status {
            id,
            status_code: StatusCode::Ok,
            error_message: String::new(),
            language_tag: String::new(),
        }
    }
}

fn text(s: &SftpString) -> String {
    String::from_utf8_lossy(s.as_bytes()).into_owned()
}

fn handle_text(h: &SftpHandle) -> String {
    String::from_utf8_lossy(h.as_bytes()).into_owned()
}

impl russh_sftp::server::Handler for Files {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        let path = text(&path);
        if !self.local(&path)?.is_dir() {
            return Err(StatusCode::NoSuchFile);
        }
        self.listed = false;
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        if self.listed {
            return Err(StatusCode::Eof);
        }
        self.listed = true;
        let dir = self.local(&handle_text(&handle))?;
        let below = handle_text(&handle).starts_with(&format!("{DOWNLOAD}/"));
        let hostile = if below {
            self.ctl.lock().unwrap().hostile.clone()
        } else {
            vec![]
        };
        let mut files: Vec<File> = std::fs::read_dir(dir)
            .map_err(|_| StatusCode::Failure)?
            .filter_map(Result::ok)
            .map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                File::new(name, self.attrs(&e.metadata().unwrap()))
            })
            .collect();
        if let Some(any) = files.first().map(|f| f.attrs.clone()) {
            files.extend(hostile.into_iter().map(|n| File::new(n, any.clone())));
        }
        Ok(Name { id, files })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let m = std::fs::metadata(self.local(&text(&path))?).map_err(|_| StatusCode::NoSuchFile)?;
        Ok(Attrs {
            id,
            attrs: self.attrs(&m),
        })
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let m = std::fs::symlink_metadata(self.local(&text(&path))?)
            .map_err(|_| StatusCode::NoSuchFile)?;
        Ok(Attrs {
            id,
            attrs: self.attrs(&m),
        })
    }

    async fn open(
        &mut self,
        id: u32,
        filename: SftpString,
        pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        let path = text(&filename);
        if pflags.bits() != OpenFlags::READ.bits() {
            // Only a new file, never one that is there.
            if !pflags.contains(OpenFlags::CREATE | OpenFlags::EXCLUDE) {
                return self.changed();
            }
            std::fs::File::create_new(self.writable(&path)?).map_err(|_| StatusCode::Failure)?;
        } else if !self.local(&path)?.is_file() {
            return Err(StatusCode::NoSuchFile);
        }
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, StatusCode> {
        let delay = self.ctl.lock().unwrap().read_delay;
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let path = self.local(&handle_text(&handle))?;
        let mut f = std::fs::File::open(path).map_err(|_| StatusCode::NoSuchFile)?;
        f.seek(SeekFrom::Start(offset))
            .map_err(|_| StatusCode::Failure)?;
        let mut data = vec![];
        f.take(u64::from(len.min(64 * 1024)))
            .read_to_end(&mut data)
            .map_err(|_| StatusCode::Failure)?;
        if data.is_empty() {
            return Err(StatusCode::Eof);
        }
        let now = {
            let mut c = self.ctl.lock().unwrap();
            let total = c.served.fetch_add(data.len() as u64, Ordering::SeqCst) + data.len() as u64;
            let now = c.cut_after.is_some_and(|n| total > n);
            if now {
                c.cut_after = None;
            }
            now
        };
        if now {
            cut(&self.ctl);
            return Err(StatusCode::ConnectionLost);
        }
        Ok(Data { id, data })
    }

    async fn close(&mut self, id: u32, _handle: SftpHandle) -> Result<Status, StatusCode> {
        Ok(Files::ok(id))
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, StatusCode> {
        self.slowly().await;
        let path = self.writable(&handle_text(&handle))?;
        let f = std::fs::File::options()
            .write(true)
            .open(path)
            .map_err(|_| StatusCode::NoSuchFile)?;
        f.write_all_at(&data, offset)
            .map_err(|_| StatusCode::Failure)?;
        let now = {
            let mut c = self.ctl.lock().unwrap();
            let total = c.served.fetch_add(data.len() as u64, Ordering::SeqCst) + data.len() as u64;
            let now = c.cut_after.is_some_and(|n| total > n);
            if now {
                c.cut_after = None;
            }
            now
        };
        if now {
            cut(&self.ctl);
            return Err(StatusCode::ConnectionLost);
        }
        Ok(Files::ok(id))
    }

    async fn remove(&mut self, id: u32, filename: SftpString) -> Result<Status, StatusCode> {
        self.slowly().await;
        std::fs::remove_file(self.writable(&text(&filename))?)
            .map_err(|_| StatusCode::NoSuchFile)?;
        Ok(Files::ok(id))
    }

    async fn rename(
        &mut self,
        id: u32,
        oldpath: SftpString,
        newpath: SftpString,
    ) -> Result<Status, StatusCode> {
        let (from, to) = (
            self.writable(&text(&oldpath))?,
            self.writable(&text(&newpath))?,
        );
        if to.symlink_metadata().is_ok() {
            return Err(StatusCode::Failure);
        }
        std::fs::rename(from, to).map_err(|_| StatusCode::Failure)?;
        Ok(Files::ok(id))
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: SftpString,
        _attrs: FileAttributes,
    ) -> Result<Status, StatusCode> {
        std::fs::create_dir(self.writable(&text(&path))?).map_err(|_| StatusCode::Failure)?;
        Ok(Files::ok(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        std::fs::remove_dir(self.writable(&text(&path))?).map_err(|_| StatusCode::Failure)?;
        Ok(Files::ok(id))
    }

    async fn setstat(
        &mut self,
        id: u32,
        path: SftpString,
        attrs: FileAttributes,
    ) -> Result<Status, StatusCode> {
        let path = self.writable(&text(&path))?;
        let mtime = i64::from(attrs.mtime.ok_or(StatusCode::Failure)?);
        let at = (mtime - self.ctl.lock().unwrap().skew_s) as u64;
        std::fs::File::options()
            .write(true)
            .open(path)
            .and_then(|f| f.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(at)))
            .map_err(|_| StatusCode::Failure)?;
        Ok(Files::ok(id))
    }

    async fn fsetstat(
        &mut self,
        _id: u32,
        _handle: SftpHandle,
        _attrs: FileAttributes,
    ) -> Result<Status, StatusCode> {
        self.changed()
    }
}
