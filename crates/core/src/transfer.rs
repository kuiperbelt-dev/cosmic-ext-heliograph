//! Share requests: files over a second TLS connection, text and links as events.

use crate::core::{Core, Event};
use crate::packet::{self, Packet};
use crate::tls::{self, Pin, PinVerifier};
use crate::{pictures, share};
use serde_json::json;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};

const CONNECT_WAIT: Duration = Duration::from_secs(10);
const IDLE_WAIT: Duration = Duration::from_secs(30);
const UPLOAD_WAIT: Duration = Duration::from_secs(60);

impl Core {
    pub(crate) fn on_share(&self, id: &str, p: &Packet) {
        if let Some(name) = p.str_field("filename") {
            let port = p
                .payload_transfer_info
                .as_ref()
                .and_then(|i| i.get("port")?.as_u64())
                .and_then(|n| u16::try_from(n).ok());
            let size = p.payload_size.and_then(|n| u64::try_from(n).ok());
            let Some(name) = share::plain_file_name(name) else {
                cosmic_ext_log::warning!("file-refused", "Refused a file whose name was a path");
                self.emit(Event::FileFailed {
                    name: None,
                    id: id.to_string(),
                    reason: "bad file name".into(),
                });
                return;
            };
            let (Some(port), Some(size)) = (port, size) else {
                self.emit(Event::FileFailed {
                    id: id.to_string(),
                    name: None,
                    reason: "no payload".into(),
                });
                return;
            };
            let Some((remote, cert)) = self.link_remote(id) else {
                return;
            };
            let shared = p
                .body
                .get("numberOfFiles")
                .and_then(|n| n.as_u64())
                .unwrap_or(1)
                .max(1);
            let (core, id, name) = (self.clone(), id.to_string(), name.to_string());
            tokio::spawn(async move {
                match core.download(&id, remote, port, size, &name, cert).await {
                    Ok(path) => {
                        core.add_history(&id, false, "file", &path.to_string_lossy());
                        core.emit(Event::FileReceived { id, path, shared });
                    }
                    Err(e) => {
                        cosmic_ext_log::error!(
                            "receive-failed",
                            "Receiving a file failed: {}",
                            e.kind()
                        );
                        core.emit(Event::FileFailed {
                            id,
                            name: None,
                            reason: e.to_string(),
                        });
                    }
                }
            });
        } else if let Some(t) = p.str_field("text") {
            self.add_history(id, false, "text", t);
            self.emit(Event::TextShared {
                id: id.to_string(),
                text: t.to_string(),
            });
        } else if let Some(u) = p.str_field("url") {
            // Anything but a web address is only text to whoever shows the list.
            let kind = if share::is_link(u) { "link" } else { "text" };
            self.add_history(id, false, kind, u);
            self.emit(Event::UrlShared {
                id: id.to_string(),
                url: u.to_string(),
            });
        }
    }

    pub(crate) fn link_remote(&self, id: &str) -> Option<(IpAddr, Vec<u8>)> {
        let st = self.lock();
        let l = st.devices.get(id)?.link.as_ref()?;
        Some((l.remote, l.peer_cert.clone()))
    }

    /// The connection a phone's payload is read from.
    pub(crate) async fn payload_from(
        &self,
        id: &str,
        remote: IpAddr,
        port: u16,
        cert: Vec<u8>,
    ) -> io::Result<tokio_rustls::client::TlsStream<TcpStream>> {
        let v = PinVerifier::new(Pin::Cert(cert), Some(id.to_string()));
        let cfg = tls::client_config(&self.inner.identity, v).map_err(io::Error::other)?;
        let tcp = tokio::time::timeout(
            CONNECT_WAIT,
            TcpStream::connect(SocketAddr::new(remote, port)),
        )
        .await
        .map_err(|_| io::ErrorKind::TimedOut)??;
        crate::net::tune(&tcp);
        let tls = tokio::time::timeout(
            CONNECT_WAIT,
            TlsConnector::from(cfg).connect(tls::server_name(), tcp),
        )
        .await
        .map_err(|_| io::ErrorKind::TimedOut)??;
        Ok(tls)
    }

    async fn download(
        &self,
        id: &str,
        remote: IpAddr,
        port: u16,
        size: u64,
        name: &str,
        cert: Vec<u8>,
    ) -> io::Result<std::path::PathBuf> {
        let mut tls = self.payload_from(id, remote, port, cert).await?;
        let folder = self.download_dir();
        let (dir, name) = (folder.clone(), name.to_string());
        tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&dir)?;
            pictures::room_for(&dir, size).map_err(|_| io::ErrorKind::StorageFull.into())
        })
        .await
        .map_err(io::Error::other)?
        .map_err(|e: io::Error| e)?;
        let part = folder.join(share::part_name());
        let result = async {
            let mut out = tokio::fs::File::create_new(&part).await?;
            let mut left = size;
            let mut buf = vec![0u8; 64 * 1024];
            while left > 0 {
                let want = usize::try_from(left.min(buf.len() as u64)).unwrap_or(buf.len());
                let n = tokio::time::timeout(IDLE_WAIT, tls.read(&mut buf[..want]))
                    .await
                    .map_err(|_| io::ErrorKind::TimedOut)??;
                if n == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "transfer ended early",
                    ));
                }
                out.write_all(&buf[..n]).await?;
                left -= n as u64;
            }
            out.flush().await?;
            out.sync_all().await
        }
        .await;
        let placed = match result {
            Ok(()) => {
                let part = part.clone();
                tokio::task::spawn_blocking(move || pictures::place(&part, &folder, &name, false))
                    .await
                    .map_err(io::Error::other)
                    .flatten()
            }
            Err(e) => Err(e),
        };
        if placed.is_err() {
            let _ = tokio::fs::remove_file(&part).await;
        }
        placed
    }

    /// Offers a file over a port here and returns when the device has fetched it.
    pub(crate) async fn offer_on_port(
        &self,
        id: &str,
        path: &Path,
        name: &str,
        size: u64,
    ) -> io::Result<()> {
        let (_, cert) = self.link_remote(id).ok_or(io::ErrorKind::NotConnected)?;
        let mut file = tokio::fs::File::open(path).await?;
        let (listener, port) =
            crate::net::bind_tcp(self.inner.cfg.net.bind, &self.inner.cfg.net.payload_ports)
                .await?;
        let mut pkt = Packet::new(packet::T_SHARE, json!({"filename": name}));
        pkt.payload_size = Some(i64::try_from(size).unwrap_or(i64::MAX));
        pkt.payload_transfer_info = Some(json!({"port": port}));
        self.send_paired(id, pkt).map_err(io::Error::other)?;
        self.upload(id, listener, cert, &mut file).await
    }

    async fn upload(
        &self,
        id: &str,
        listener: TcpListener,
        cert: Vec<u8>,
        file: &mut tokio::fs::File,
    ) -> io::Result<()> {
        let v = PinVerifier::new(Pin::Cert(cert), Some(id.to_string()));
        let cfg = tls::server_config(&self.inner.identity, v).map_err(io::Error::other)?;
        let acceptor = TlsAcceptor::from(cfg);
        let deadline = tokio::time::Instant::now() + UPLOAD_WAIT;
        // A connection that fails the pin is dropped and the offer stays open until the deadline.
        loop {
            let (tcp, _) = tokio::time::timeout_at(deadline, listener.accept())
                .await
                .map_err(|_| io::ErrorKind::TimedOut)??;
            crate::net::tune(&tcp);
            let Ok(Ok(mut tls)) = tokio::time::timeout(CONNECT_WAIT, acceptor.accept(tcp)).await
            else {
                continue;
            };
            tokio::io::copy(file, &mut tls).await?;
            tls.flush().await?;
            tls.shutdown().await?;
            return Ok(());
        }
    }
}
