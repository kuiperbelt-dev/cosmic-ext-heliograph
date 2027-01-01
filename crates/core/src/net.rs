//! Sockets: the TCP listener, UDP discovery and the connection handshakes.

use crate::core::Core;
use crate::find::APP_PAUSE;
use crate::packet::{self, IdentityInfo, Packet};
use crate::tls::{self, PinVerifier};
use socket2::{Domain, Protocol, Socket, TcpKeepalive, Type};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::OwnedSemaphorePermit;
use tokio_rustls::server::TlsStream;
use tokio_rustls::{TlsAcceptor, TlsConnector};

const HANDSHAKE_STEP: Duration = Duration::from_secs(10);
/// An identity packet is a few hundred bytes; anything near this is not one.
const MAX_IDENTITY_BYTES: usize = 64 * 1024;

/// The first free port of `ports` on `bind`.
pub(crate) async fn bind_tcp(
    bind: IpAddr,
    ports: &RangeInclusive<u16>,
) -> io::Result<(TcpListener, u16)> {
    let mut last = io::Error::new(io::ErrorKind::AddrInUse, "no free TCP port");
    for port in ports.clone() {
        match TcpListener::bind(SocketAddr::new(bind, port)).await {
            Ok(l) => {
                let p = l.local_addr()?.port();
                return Ok((l, p));
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The discovery socket. It can fail (another program may hold the port): then the daemon only
/// connects to devices that connect to it, and to addresses it is told.
pub(crate) fn bind_udp(bind: IpAddr, port: u16) -> Option<Arc<UdpSocket>> {
    let try_bind = || -> io::Result<UdpSocket> {
        let sock = Socket::new(
            Domain::for_address(SocketAddr::new(bind, 0)),
            Type::DGRAM,
            Some(Protocol::UDP),
        )?;
        sock.set_reuse_address(true)?;
        sock.set_broadcast(true)?;
        sock.set_nonblocking(true)?;
        sock.bind(&SocketAddr::new(bind, port).into())?;
        UdpSocket::from_std(sock.into())
    };
    match try_bind() {
        Ok(s) => Some(Arc::new(s)),
        Err(e) => {
            cosmic_ext_log::error!(
                "port-taken",
                "Phones cannot be found, the port is not available: {}",
                e.kind()
            );
            None
        }
    }
}

/// The address of the interface that routes to the internet; no packet is sent.
pub(crate) fn primary_address() -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then_some(ip)
}

/// Whether discovery and connections are accepted from this address: the local network only.
pub(crate) fn local_network(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_loopback() || a.is_private() || a.is_link_local(),
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return local_network(IpAddr::V4(v4));
            }
            a.is_loopback()
                || (a.segments()[0] & 0xfe00) == 0xfc00
                || (a.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

pub(crate) fn tune(stream: &TcpStream) {
    let _ = stream.set_nodelay(true);
    let ka = TcpKeepalive::new()
        .with_time(Duration::from_secs(10))
        .with_interval(Duration::from_secs(5));
    let socket = socket2::SockRef::from(stream);
    let _ = socket.set_tcp_keepalive(&ka);
    // What is sent and never acknowledged ends the connection; keepalives only watch an idle one.
    let _ = socket.set_tcp_user_timeout(Some(Duration::from_secs(60)));
}

/// Reads bytes up to a newline without reading past it, so the TLS bytes that follow stay in the
/// socket.
pub(crate) async fn read_plain_line(s: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    loop {
        let b = s.read_u8().await?;
        if b == b'\n' {
            return Ok(line);
        }
        line.push(b);
        if line.len() > MAX_IDENTITY_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "identity too long",
            ));
        }
    }
}

pub(crate) fn parse_identity(line: &[u8]) -> Option<IdentityInfo> {
    let info = IdentityInfo::from_packet(&Packet::from_line(line).ok()?)?;
    (info.protocol_version >= packet::PROTOCOL_VERSION).then_some(info)
}

pub(crate) fn spawn_loops(core: &Core, listener: TcpListener) {
    let c = core.clone();
    tokio::spawn(async move { c.accept_loop(listener).await });
    if let Some(udp) = core.inner.udp.clone() {
        let c = core.clone();
        let u = udp.clone();
        tokio::spawn(async move { c.udp_loop(u).await });
    }
    let c = core.clone();
    tokio::spawn(async move { c.announce_loop().await });
    if let Some(reconnect) = core.inner.cfg.net.reconnect {
        let c = core.clone();
        tokio::spawn(async move { c.dial_loop(reconnect).await });
    }
}

impl Core {
    pub(crate) async fn stopped(&self) {
        let mut rx = self.inner.stop.subscribe();
        while !*rx.borrow() {
            if rx.changed().await.is_err() {
                return;
            }
        }
    }

    async fn accept_loop(self, listener: TcpListener) {
        loop {
            let (stream, addr) = tokio::select! {
                r = listener.accept() => match r { Ok(x) => x, Err(_) => continue },
                () = self.stopped() => return,
            };
            if !local_network(addr.ip()) {
                continue;
            }
            let Ok(permit) = self.inner.handshakes.clone().try_acquire_owned() else {
                continue;
            };
            let core = self.clone();
            tokio::spawn(async move {
                if let Err(e) = core.handle_incoming(stream, addr.ip(), permit).await {
                    cosmic_ext_log::debug!("dropped", "An incoming connection was dropped: {e}");
                }
            });
        }
    }

    /// A device connected to us: it sent its identity in the clear; we start the TLS handshake.
    async fn handle_incoming(
        &self,
        mut stream: TcpStream,
        remote: IpAddr,
        permit: OwnedSemaphorePermit,
    ) -> io::Result<()> {
        tune(&stream);
        let line = tokio::time::timeout(HANDSHAKE_STEP, read_plain_line(&mut stream))
            .await
            .map_err(|_| io::ErrorKind::TimedOut)??;
        let info = parse_identity(&line)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad identity"))?;
        if info.device_id == self.device_id() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "own identity"));
        }
        let v = PinVerifier::new(self.pin_for(&info.device_id), Some(info.device_id.clone()));
        let cfg = tls::client_config(&self.inner.identity, v).map_err(io::Error::other)?;
        let tls = tokio::time::timeout(
            HANDSHAKE_STEP,
            TlsConnector::from(cfg).connect(tls::server_name(), stream),
        )
        .await
        .map_err(|_| io::ErrorKind::TimedOut)??;
        let cert = tls
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|c| c.first())
            .map(|c| c.to_vec());
        let cert = cert.ok_or_else(|| io::Error::other("no certificate"))?;
        self.run_link(tls, cert, info, remote, true, Some(permit))
            .await
    }

    /// We heard a device's identity and connect to it; it becomes the TLS server.
    pub(crate) async fn connect_out(
        &self,
        info: IdentityInfo,
        ip: IpAddr,
        pin: Option<crate::tls::Pin>,
    ) -> io::Result<()> {
        let (tls, cert) = self.open_out(&info, ip, pin).await?;
        self.run_link(tls, cert, info, ip, false, None).await
    }

    /// The connection and handshake of `connect_out`, without running the link.
    pub(crate) async fn open_out(
        &self,
        info: &IdentityInfo,
        ip: IpAddr,
        pin: Option<crate::tls::Pin>,
    ) -> io::Result<(TlsStream<TcpStream>, Vec<u8>)> {
        let port = info.tcp_port.ok_or_else(|| io::Error::other("no port"))?;
        self.space_dials(ip).await;
        let mut stream = tokio::time::timeout(
            HANDSHAKE_STEP,
            TcpStream::connect(SocketAddr::new(ip, port)),
        )
        .await
        .map_err(|_| io::ErrorKind::TimedOut)??;
        tune(&stream);
        stream.write_all(&self.identity_packet().to_line()).await?;
        let pin = pin.unwrap_or_else(|| self.pin_for(&info.device_id));
        let v = PinVerifier::new(pin, Some(info.device_id.clone()));
        let cfg = tls::server_config(&self.inner.identity, v).map_err(io::Error::other)?;
        let tls = tokio::time::timeout(HANDSHAKE_STEP, TlsAcceptor::from(cfg).accept(stream))
            .await
            .map_err(|_| io::ErrorKind::TimedOut)??;
        let cert = tls
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|c| c.first())
            .map(|c| c.to_vec());
        let cert = cert.ok_or_else(|| io::Error::other("no certificate"))?;
        Ok((tls, cert))
    }

    /// Waits until a connection to `ip` can follow the last one: the Android app drops a
    /// connection that comes within a second of another from the same address.
    async fn space_dials(&self, ip: IpAddr) {
        loop {
            let wait = {
                let mut st = self.lock();
                match st.dialed.get(&ip).map(std::time::Instant::elapsed) {
                    Some(since) if since < APP_PAUSE => APP_PAUSE - since,
                    _ => {
                        st.dialed.retain(|_, t| t.elapsed() < APP_PAUSE);
                        st.dialed.insert(ip, std::time::Instant::now());
                        return;
                    }
                }
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// Connects to the device a pairing link names, trusting only the certificate whose
    /// fingerprint the link carries. The pairing itself still needs the user's accept.
    pub async fn connect_link(&self, link: &str) -> io::Result<()> {
        let l = crate::pairlink::PairLink::parse(link)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a pairing link"))?;
        let ip: IpAddr = l
            .host
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad address"))?;
        if !local_network(ip) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "address is not on the local network",
            ));
        }
        let info = IdentityInfo {
            device_id: l.id.clone(),
            name: String::new(),
            device_type: "desktop".into(),
            protocol_version: packet::PROTOCOL_VERSION,
            tcp_port: Some(l.port),
            incoming: vec![],
            outgoing: vec![],
        };
        self.connect_out(info, ip, Some(crate::tls::Pin::Fingerprint(l.fingerprint)))
            .await
    }

    async fn udp_loop(self, udp: Arc<UdpSocket>) {
        let mut buf = vec![0u8; 65536];
        loop {
            let (n, from) = tokio::select! {
                r = udp.recv_from(&mut buf) => match r { Ok(x) => x, Err(_) => continue },
                () = self.stopped() => return,
            };
            if !local_network(from.ip()) {
                continue;
            }
            let Some(info) = parse_identity(buf[..n].trim_ascii()) else {
                continue;
            };
            self.on_identity_heard(info, from.ip());
        }
    }

    /// An identity arrived by UDP: connect unless we are already linked to that address.
    fn on_identity_heard(&self, info: IdentityInfo, ip: IpAddr) {
        let Some(port) = info.tcp_port else {
            return;
        };
        if info.device_id == self.device_id() {
            return;
        }
        // Every attempt holds a permit, which bounds the open connections and `connecting`.
        let Ok(permit) = self.inner.handshakes.clone().try_acquire_owned() else {
            return;
        };
        // Anyone can announce any id: an attempt stands for its address only.
        let at = (info.device_id.clone(), SocketAddr::new(ip, port));
        {
            let mut st = self.lock();
            let linked_here = st
                .devices
                .get(&info.device_id)
                .and_then(|d| d.link.as_ref())
                .is_some_and(|l| l.remote == ip);
            if linked_here || !st.connecting.insert(at.clone()) {
                return;
            }
        }
        let core = self.clone();
        tokio::spawn(async move {
            let opened = core.open_out(&info, ip, None).await;
            core.lock().connecting.remove(&at);
            let result = match opened {
                Ok((tls, cert)) => {
                    core.run_link(tls, cert, info, ip, false, Some(permit))
                        .await
                }
                Err(e) => Err(e),
            };
            if let Err(e) = result {
                cosmic_ext_log::debug!(
                    "connect-failed",
                    "A connection to a device nearby failed: {e}"
                );
            }
        });
    }

    /// Sends our identity to `addr` (UDP, default port 1716): "add a device by address".
    pub async fn announce_to(&self, addr: SocketAddr) -> io::Result<()> {
        let udp = self
            .inner
            .udp
            .as_ref()
            .ok_or_else(|| io::Error::other("discovery is off"))?;
        udp.send_to(&self.identity_packet().to_line(), addr)
            .await
            .map(|_| ())
    }

    /// Sends our identity to the configured announce addresses now.
    pub async fn announce(&self) {
        for a in &self.inner.cfg.net.announce_to {
            if let Err(e) = self.announce_to(*a).await {
                cosmic_ext_log::debug!("announce-failed", "Announcing this computer failed: {e}");
            }
        }
    }

    async fn on_known_network(&self) -> bool {
        let known: Vec<String> = self
            .inner
            .trust
            .all()
            .into_iter()
            .flat_map(|(_, t)| t.networks)
            .collect();
        self.networks()
            .await
            .iter()
            .any(|n| n.router.as_ref().is_some_and(|r| known.contains(r)))
    }

    async fn announce_loop(self) {
        if self.inner.cfg.net.announce_to.is_empty() {
            return;
        }
        loop {
            // The computer's name goes out unasked only where a paired device has been.
            if self.on_known_network().await {
                self.announce().await;
            }
            tokio::select! {
                () = tokio::time::sleep(self.inner.cfg.net.announce_every) => {}
                () = self.stopped() => return,
            }
        }
    }
}
