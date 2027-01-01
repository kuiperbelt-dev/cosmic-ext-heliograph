//! One authenticated connection: identity exchange, packet loop, and what each packet does.

use crate::core::{Core, Dev, Event, LinkHandle, now_secs};
use crate::find;
use crate::packet::{self, IdentityInfo, Packet, read_packet_within};
use crate::pairing::{Input, MAX_CLOCK_SKEW_SECS, PairState};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{OwnedSemaphorePermit, mpsc, oneshot};

const IDENTITY_WAIT: Duration = Duration::from_secs(10);
/// Devices that are not paired and may be connected at a time: in all, and from one address.
const STRANGERS: (usize, usize) = (32, 8);
/// Pair requests taken from one address in `ASKED_IN`. A person who tries again stays below it.
const ASKED: u32 = 6;
const ASKED_IN: Duration = Duration::from_secs(60);

impl Core {
    /// Runs a link until it ends. `info` came in the clear; the identity inside TLS must agree.
    /// `handshake` is given back once the link is known.
    pub(crate) async fn run_link<S>(
        &self,
        io: S,
        peer_cert: Vec<u8>,
        info: IdentityInfo,
        remote: IpAddr,
        incoming: bool,
        handshake: Option<OwnedSemaphorePermit>,
    ) -> io::Result<()>
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let (rd, mut wr) = tokio::io::split(io);
        let mut rd = BufReader::new(rd);
        wr.write_all(&self.identity_packet().to_line()).await?;
        wr.flush().await?;
        let first = read_packet_within(&mut rd, || packet::MAX_STRANGER_BYTES);
        let inner_pkt = tokio::time::timeout(IDENTITY_WAIT, first)
            .await
            .map_err(|_| io::ErrorKind::TimedOut)??
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        let inner = IdentityInfo::from_packet(&inner_pkt)
            .filter(|i| {
                i.device_id == info.device_id && i.protocol_version >= packet::PROTOCOL_VERSION
            })
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "identity changed inside TLS")
            })?;

        let skew_ms = inner_pkt.id.saturating_sub(packet::now_ms());

        let (tx, mut out_rx) = mpsc::unbounded_channel::<Packet>();
        let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
        let link = LinkHandle {
            conn: 0,
            tx,
            remote,
            // For a connection we opened, `info` holds the port that answered.
            port: info.tcp_port.or(inner.tcp_port),
            skew_ms,
            peer_cert,
            _cancel: cancel_tx,
            network: find::router_of(&self.networks().await, remote),
            incoming,
            serves_files: inner.incoming.iter().any(|t| t == packet::T_SFTP_REQUEST),
        };
        let conn = self.register_link(&inner, link).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "not the paired certificate, or one connection too many",
            )
        })?;
        drop(handshake);
        let writer = tokio::spawn(async move {
            while let Some(p) = out_rx.recv().await {
                if wr.write_all(&p.to_line()).await.is_err() || wr.flush().await.is_err() {
                    break;
                }
            }
            let _ = wr.shutdown().await;
        });

        let id = inner.device_id.clone();
        let mut stop = self.inner.stop.subscribe();
        let most = || match self.lock().devices.get(&id).map(|d| d.state) {
            Some(PairState::Paired) => packet::MAX_PACKET_BYTES,
            _ => packet::MAX_STRANGER_BYTES,
        };
        let result = loop {
            tokio::select! {
                r = read_packet_within(&mut rd, most) => match r {
                    Ok(Some(p)) => self.handle_packet(&id, p),
                    Ok(None) => break Ok(()),
                    Err(e) => break Err(e),
                },
                _ = &mut cancel_rx => break Ok(()),
                _ = stop.changed() => break Ok(()),
            }
        };
        writer.abort();
        self.unregister_link(&id, conn);
        result
    }

    /// `None` when the device is paired and the link has another certificate, when it would take the
    /// place of the connection whose code is being compared, and when too many strangers are here.
    fn register_link(&self, info: &IdentityInfo, mut link: LinkHandle) -> Option<u64> {
        // Held from reading the trust to writing it, so an unpair in between is not undone.
        let mut st = self.lock();
        let trusted = self.inner.trust.get(&info.device_id);
        // The TLS handshake of a connection that began before the pairing pinned nothing.
        if trusted
            .as_ref()
            .is_some_and(|t| t.cert_der() != Some(link.peer_cert.clone()))
        {
            return None;
        }
        if trusted.is_none() {
            let open = st.devices.get(&info.device_id);
            let comparing = open.is_some_and(|d| {
                matches!(d.state, PairState::Requested | PairState::Incoming)
                    && d.link
                        .as_ref()
                        .is_some_and(|l| l.peer_cert != link.peer_cert)
            });
            let others = st
                .devices
                .iter()
                .filter(|(id, d)| **id != info.device_id && d.state != PairState::Paired);
            let from: Vec<IpAddr> = others
                .filter_map(|(_, d)| d.link.as_ref().map(|l| l.remote))
                .collect();
            let here = from.iter().filter(|r| **r == link.remote).count();
            if comparing || from.len() >= STRANGERS.0 || here >= STRANGERS.1 {
                return None;
            }
        }
        if let Some(mut t) = trusted.clone() {
            let port = link.port.or(t.address.map(|a| a.port())).unwrap_or(1716);
            t.address = Some(SocketAddr::new(link.remote, port));
            t.name = info.name.clone();
            t.add_network(link.network.as_deref());
            if Some(&t) != trusted.as_ref()
                && let Err(e) = self.inner.trust.put(&info.device_id, &t)
            {
                cosmic_ext_log::error!(
                    "unsaved",
                    "A phone's address could not be saved: {}",
                    e.kind()
                );
            }
        }
        let trusted = trusted.is_some();
        st.next_conn += 1;
        let conn = st.next_conn;
        let dev = st
            .devices
            .entry(info.device_id.clone())
            .or_insert_with(|| Dev {
                name: info.name.clone(),
                device_type: info.device_type.clone(),
                state: PairState::Unpaired,
                link: None,
                battery: None,
                charging: false,
                code: None,
                pair_ts: 0,
                pair_gen: 0,
            });
        dev.name = info.name.clone();
        dev.device_type = info.device_type.clone();
        // A pair request belongs to the connection it was made on.
        dev.state = if trusted {
            PairState::Paired
        } else {
            PairState::Unpaired
        };
        dev.code = None;
        dev.pair_gen += 1;
        link.conn = conn;
        dev.link = Some(link);
        if trusted && let Some(l) = &dev.link {
            let _ = l.tx.send(Packet::new(
                packet::T_BATTERY_REQUEST,
                serde_json::json!({"request": true}),
            ));
        }
        drop(st);
        cosmic_ext_log::info!("connected", "Connection {conn} to a phone is up");
        self.emit(Event::DevicesChanged);
        if trusted {
            self.watch_pictures(&info.device_id);
            self.ask_notifications(&info.device_id);
        }
        Some(conn)
    }

    pub(crate) fn unregister_link(&self, id: &str, conn: u64) {
        let mut st = self.lock();
        let mut changed = false;
        if let Some(dev) = st.devices.get_mut(id)
            && dev.link.as_ref().is_some_and(|l| l.conn == conn)
        {
            dev.link = None;
            dev.battery = None;
            dev.code = None;
            if matches!(dev.state, PairState::Requested | PairState::Incoming) {
                dev.state = PairState::Unpaired;
            }
            changed = true;
            if dev.state == PairState::Unpaired {
                st.devices.remove(id);
            }
        }
        drop(st);
        if changed {
            cosmic_ext_log::info!("disconnected", "Connection {conn} to a phone has ended");
            self.emit(Event::DevicesChanged);
        }
    }

    /// Counts a pair request of a device that is not paired and asks by itself.
    fn asks_too_often(&self, id: &str) -> bool {
        let mut st = self.lock();
        let Some(dev) = st.devices.get(id) else {
            return false;
        };
        let (PairState::Unpaired, Some(link)) = (dev.state, &dev.link) else {
            return false;
        };
        let from = link.remote;
        st.asked.retain(|_, (since, _)| since.elapsed() < ASKED_IN);
        let (_, count) = st.asked.entry(from).or_insert((Instant::now(), 0));
        *count += 1;
        *count > ASKED
    }

    pub(crate) fn handle_packet(&self, id: &str, p: Packet) {
        if p.kind == packet::T_PAIR {
            let pair = p.bool_field("pair").unwrap_or(false);
            let ts = p.i64_field("timestamp");
            let fresh = !pair || ts.is_some_and(|t| now_secs().abs_diff(t) <= MAX_CLOCK_SKEW_SECS);
            if pair && self.asks_too_often(id) {
                return;
            }
            self.apply_pair(id, Input::Peer { pair, fresh }, ts);
            return;
        }
        let state = self.lock().devices.get(id).map(|d| d.state);
        if state != Some(PairState::Paired) {
            return;
        }
        match p.kind.as_str() {
            packet::T_PING => self.emit(Event::Pinged {
                id: id.to_string(),
                message: p
                    .str_field("message")
                    .unwrap_or("")
                    .chars()
                    .take(1000)
                    .collect(),
            }),
            packet::T_BATTERY => {
                let charge = p
                    .i64_field("currentCharge")
                    .and_then(|c| i32::try_from(c).ok());
                let charging = p.bool_field("isCharging").unwrap_or(false);
                if let Some(c) = charge.filter(|c| (0..=100).contains(c)) {
                    if let Some(d) = self.lock().devices.get_mut(id) {
                        d.battery = Some(c);
                        d.charging = charging;
                    }
                    self.emit(Event::DevicesChanged);
                }
            }
            packet::T_CLIPBOARD => {
                if let Some(t) = p.str_field("content") {
                    self.clipboard_from_phone(id, t, None);
                }
            }
            packet::T_CLIPBOARD_CONNECT => {
                if let (Some(t), Some(ts)) = (p.str_field("content"), p.i64_field("timestamp"))
                    && ts > 0
                {
                    self.clipboard_from_phone(id, t, Some(ts));
                }
            }
            packet::T_SHARE => self.on_share(id, &p),
            packet::T_SFTP => self.on_sftp(id, p),
            packet::T_NOTIFICATION => self.on_notification(id, &p),
            _ => {}
        }
    }
}
