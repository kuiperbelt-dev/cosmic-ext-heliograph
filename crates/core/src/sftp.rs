//! The phone's files over SFTP, and this is the only module that holds the session. Besides
//! listing, stat and reading, it writes: a new file or folder (never an existing one), a rename that
//! does not replace, and the removal of a partly sent file or of what the user chose to delete.
//!
//! The phone's SFTP server uses the key pair of its KDE Connect certificate as host key, so the
//! server is accepted only when its host key is the key of the paired certificate. The password
//! is sent after that check.

use crate::core::Core;
use crate::packet::{self, Packet};
use russh::client;
use russh::keys::ssh_key::public::KeyData;
use russh_sftp::client::RawSftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags, SftpHandle, StatusCode};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::oneshot;
use x509_parser::prelude::*;
use x509_parser::public_key::PublicKey as CertKey;

const TIMEOUT: Duration = Duration::from_secs(30);
/// More than any folder a person has. A server may never say that its list has ended.
const MOST_ENTRIES: usize = 200_000;
const ANSWER_WAIT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Offer {
    /// The app makes a new password at each request, so one request and login runs at a time.
    asking: tokio::sync::Mutex<()>,
    /// Where the phone's next answer about its files goes.
    answer: Mutex<Option<oneshot::Sender<Packet>>>,
}

#[derive(Default)]
pub(crate) struct Offers(Mutex<HashMap<String, Arc<Offer>>>);

impl Offers {
    fn of(&self, id: &str) -> Arc<Offer> {
        let mut m = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        m.entry(id.to_string()).or_default().clone()
    }
}

impl Core {
    pub(crate) fn on_sftp(&self, id: &str, p: Packet) {
        // The app also sends this type to say its server is off; that answers nothing.
        if p.i64_field("port").is_none() && p.str_field("errorMessage").is_none() {
            return;
        }
        // The answer says what the phone's clock reads now.
        if let Some(link) = self
            .lock()
            .devices
            .get_mut(id)
            .and_then(|d| d.link.as_mut())
        {
            link.skew_ms = p.id.saturating_sub(packet::now_ms());
        }
        let offer = self.inner.offers.of(id);
        let tx = offer
            .answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(tx) = tx {
            let _ = tx.send(p);
        }
    }

    /// Asks the connected phone for its file server and logs in. Also returns the phone's storage
    /// roots, the built-in one first.
    pub(crate) async fn open_phone_files(
        &self,
        id: &str,
    ) -> Result<(PhoneFiles, Vec<String>), Cause> {
        let slot = self.inner.offers.of(id);
        let _one = slot.asking.lock().await;
        match self.ask_for_files(id, &slot).await {
            // The answer to an earlier request, or another computer asked meanwhile: the
            // password it names has been replaced.
            Err("ssh-auth") => self.ask_for_files(id, &slot).await,
            other => other,
        }
    }

    async fn ask_for_files(
        &self,
        id: &str,
        slot: &Offer,
    ) -> Result<(PhoneFiles, Vec<String>), Cause> {
        let remote = {
            let st = self.lock();
            let link = st.devices.get(id).and_then(|d| d.link.as_ref());
            link.ok_or("connection")?.remote
        };
        let cert = self
            .inner
            .trust
            .get(id)
            .and_then(|t| t.cert_der())
            .ok_or("connection")?;
        let (tx, rx) = oneshot::channel();
        *slot.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
        let ask = Packet::new(
            packet::T_SFTP_REQUEST,
            serde_json::json!({"startBrowsing": true}),
        );
        self.send_paired(id, ask).map_err(|_| "connection")?;
        // The app is silent when it has the plugin turned off, so the link stays.
        let Ok(Ok(offer)) = tokio::time::timeout(ANSWER_WAIT, rx).await else {
            return Err("no-answer");
        };
        if offer.str_field("errorMessage").is_some() {
            return Err("phone-refused");
        }
        let port = offer
            .i64_field("port")
            .and_then(|p| u16::try_from(p).ok())
            .ok_or("bad-offer")?;
        let (Some(user), Some(password)) = (offer.str_field("user"), offer.str_field("password"))
        else {
            return Err("bad-offer");
        };
        // The address the link runs on, not the one the offer names.
        let addr = SocketAddr::new(remote, port);
        let files = PhoneFiles::connect(addr, user, password, &cert).await?;
        let mut roots: Vec<String> = offer
            .body
            .get("multiPaths")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if roots.is_empty() {
            roots.extend(offer.str_field("path").map(str::to_string));
        }
        Ok((files, roots))
    }
}

/// A cause as the log and the status name it. Server messages are dropped, they can hold paths.
pub(crate) type Cause = &'static str;

fn cause(e: SftpError) -> Cause {
    match e {
        SftpError::Status(s) if s.status_code == StatusCode::NoSuchFile => "no-such-file",
        SftpError::Status(s) if s.status_code == StatusCode::PermissionDenied => "denied",
        SftpError::Status(_) => "server-error",
        SftpError::Timeout => "timeout",
        _ => "connection",
    }
}

/// Whether the SSH host key is the public key of the certificate.
fn same_key(cert_der: &[u8], key: &KeyData) -> bool {
    let Ok((_, cert)) = X509Certificate::from_der(cert_der) else {
        return false;
    };
    let spki = &cert.tbs_certificate.subject_pki;
    match (spki.parsed(), key) {
        (Ok(CertKey::EC(_)), KeyData::Ecdsa(k)) => {
            k.as_sec1_bytes() == spki.subject_public_key.data.as_ref()
        }
        (Ok(CertKey::RSA(c)), KeyData::Rsa(k)) => {
            let trim =
                |b: &[u8]| -> Vec<u8> { b.iter().skip_while(|b| **b == 0).copied().collect() };
            trim(c.modulus) == trim(k.n().as_bytes()) && trim(c.exponent) == trim(k.e().as_bytes())
        }
        _ => false,
    }
}

struct HostKey {
    cert_der: Vec<u8>,
    refused: Arc<AtomicBool>,
}

impl client::Handler for HostKey {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let ok = match key {
            russh::keys::PublicKeyOrCertificate::PublicKey { key, .. } => {
                same_key(&self.cert_der, key.key_data())
            }
            russh::keys::PublicKeyOrCertificate::Certificate(_) => false,
        };
        self.refused.store(!ok, Ordering::SeqCst);
        Ok(ok)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub(crate) name: String,
    pub(crate) size: u64,
    /// The phone's clock, seconds.
    pub(crate) mtime: u32,
}

/// A file or folder on the phone.
#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub(crate) name: String,
    pub(crate) folder: bool,
    pub(crate) size: u64,
    /// The phone's clock, seconds.
    pub(crate) mtime: u32,
}

/// `None` for what is neither a file nor a folder, such as a link.
fn item(name: String, attrs: &FileAttributes) -> Option<Item> {
    let kind = attrs.file_type();
    (kind.is_file() || kind.is_dir()).then(|| Item {
        name,
        folder: kind.is_dir(),
        size: attrs.size.unwrap_or(0),
        mtime: attrs.mtime.unwrap_or(0),
    })
}

pub(crate) struct PhoneFiles {
    sftp: RawSftpSession,
    _ssh: client::Handle<HostKey>,
}

impl PhoneFiles {
    pub(crate) async fn connect(
        addr: SocketAddr,
        user: &str,
        password: &str,
        cert_der: &[u8],
    ) -> Result<PhoneFiles, Cause> {
        tokio::time::timeout(TIMEOUT, Self::open_session(addr, user, password, cert_der))
            .await
            .map_err(|_| "timeout")?
    }

    async fn open_session(
        addr: SocketAddr,
        user: &str,
        password: &str,
        cert_der: &[u8],
    ) -> Result<PhoneFiles, Cause> {
        let mut config = client::Config::default();
        config.keepalive_interval = Some(Duration::from_secs(15));
        config.nodelay = true;
        // Above all that is asked for at once, so that the phone never waits for permission to send.
        config.window_size = 16 * 1024 * 1024;
        let refused = Arc::new(AtomicBool::new(false));
        let handler = HostKey {
            cert_der: cert_der.to_vec(),
            refused: refused.clone(),
        };
        let mut ssh = client::connect(Arc::new(config), addr, handler)
            .await
            .map_err(|_| {
                if refused.load(Ordering::SeqCst) {
                    "wrong-host-key"
                } else {
                    "ssh-connect"
                }
            })?;
        let auth = ssh
            .authenticate_password(user, password)
            .await
            .map_err(|_| "ssh-auth")?;
        if !auth.success() {
            return Err("ssh-auth");
        }
        let channel = ssh
            .channel_open_session()
            .await
            .map_err(|_| "ssh-channel")?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|_| "ssh-channel")?;
        let sftp = RawSftpSession::new(channel.into_stream());
        sftp.set_timeout(TIMEOUT.as_secs());
        sftp.init().await.map_err(cause)?;
        Ok(PhoneFiles { sftp, _ssh: ssh })
    }

    /// Everything in a folder, `.` and `..` too; `None` when there is no such folder.
    pub(crate) async fn entries(
        &self,
        dir: &str,
    ) -> Result<Option<Vec<(String, FileAttributes)>>, Cause> {
        let handle = match self.sftp.opendir(dir.to_string()).await {
            Ok(h) => h.handle,
            Err(e) => {
                let c = cause(e);
                return if c == "no-such-file" {
                    Ok(None)
                } else {
                    Err(c)
                };
            }
        };
        let mut v = vec![];
        loop {
            match self.sftp.readdir(handle.clone()).await {
                Ok(names) => v.extend(names.files.into_iter().map(|f| (f.filename, f.attrs))),
                Err(SftpError::Status(s)) if s.status_code == StatusCode::Eof => break,
                Err(e) => return Err(cause(e)),
            }
            if v.len() > MOST_ENTRIES {
                return Err("too-many");
            }
        }
        self.sftp.close(handle).await.map_err(cause)?;
        Ok(Some(v))
    }

    /// The regular files of a folder; `None` when there is no such folder. A file the server gives
    /// no size or time for has the time 0.
    pub(crate) async fn list(&self, dir: &str) -> Result<Option<Vec<Entry>>, Cause> {
        Ok(self.entries(dir).await?.map(|v| {
            v.into_iter()
                .filter(|(_, attrs)| attrs.file_type().is_file())
                .map(|(name, attrs)| Entry {
                    name,
                    size: attrs.size.unwrap_or(0),
                    mtime: attrs.size.and(attrs.mtime).unwrap_or(0),
                })
                .collect()
        }))
    }

    /// The files and folders in a folder; `None` when there is no such folder.
    pub(crate) async fn items(&self, dir: &str) -> Result<Option<Vec<Item>>, Cause> {
        Ok(self
            .entries(dir)
            .await?
            .map(|v| v.into_iter().filter_map(|(n, a)| item(n, &a)).collect()))
    }

    /// What is at `path`, without following a link there.
    pub(crate) async fn lstat(&self, path: &str) -> Result<FileAttributes, Cause> {
        Ok(self
            .sftp
            .lstat(path.to_string())
            .await
            .map_err(cause)?
            .attrs)
    }

    /// The file or folder at `path`, without following a link there.
    pub(crate) async fn item(&self, path: &str) -> Result<Option<Item>, Cause> {
        let a = self.lstat(path).await?;
        let name = path.rsplit('/').next().unwrap_or_default();
        Ok(item(name.to_string(), &a))
    }

    /// (size, mtime)
    pub(crate) async fn stat(&self, path: &str) -> Result<(u64, u32), Cause> {
        let a = self.sftp.stat(path.to_string()).await.map_err(cause)?.attrs;
        Ok((
            a.size.ok_or("server-error")?,
            a.mtime.ok_or("server-error")?,
        ))
    }

    pub(crate) async fn open(&self, path: &str) -> Result<SftpHandle, Cause> {
        let h = self
            .sftp
            .open(path.to_string(), OpenFlags::READ, FileAttributes::empty())
            .await
            .map_err(cause)?;
        Ok(h.handle)
    }

    /// Up to `len` bytes at `offset`; empty at the end of the file.
    pub(crate) async fn read(
        &self,
        h: &SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Vec<u8>, Cause> {
        match self.sftp.read(h.clone(), offset, len).await {
            Ok(d) => Ok(d.data),
            Err(SftpError::Status(s)) if s.status_code == StatusCode::Eof => Ok(vec![]),
            Err(e) => Err(cause(e)),
        }
    }

    /// Every name in a folder, of files and folders; `None` when there is no such folder.
    pub(crate) async fn names(&self, dir: &str) -> Result<Option<Vec<String>>, Cause> {
        Ok(self
            .entries(dir)
            .await?
            .map(|v| v.into_iter().map(|f| f.0).collect()))
    }

    /// A new file for writing; fails when the name is taken.
    pub(crate) async fn create(&self, path: &str) -> Result<SftpHandle, Cause> {
        let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE;
        let h = self
            .sftp
            .open(path.to_string(), flags, FileAttributes::empty())
            .await
            .map_err(cause)?;
        Ok(h.handle)
    }

    pub(crate) async fn write(&self, h: &SftpHandle, at: u64, data: Vec<u8>) -> Result<(), Cause> {
        self.sftp
            .write(h.clone(), at, data)
            .await
            .map(|_| ())
            .map_err(cause)
    }

    pub(crate) async fn set_mtime(&self, path: &str, secs: u32) -> Result<(), Cause> {
        let mut attrs = FileAttributes::empty();
        attrs.atime = Some(secs);
        attrs.mtime = Some(secs);
        self.sftp
            .setstat(path.to_string(), attrs)
            .await
            .map(|_| ())
            .map_err(cause)
    }

    /// The server refuses a `to` that exists.
    pub(crate) async fn rename(&self, from: &str, to: &str) -> Result<(), Cause> {
        self.sftp
            .rename(from.to_string(), to.to_string())
            .await
            .map(|_| ())
            .map_err(cause)
    }

    /// The server refuses a `path` that exists.
    pub(crate) async fn mkdir(&self, path: &str) -> Result<(), Cause> {
        self.sftp
            .mkdir(path.to_string(), FileAttributes::empty())
            .await
            .map(|_| ())
            .map_err(cause)
    }

    pub(crate) async fn remove(&self, path: &str) -> Result<(), Cause> {
        self.sftp
            .remove(path.to_string())
            .await
            .map(|_| ())
            .map_err(cause)
    }

    /// Removes an empty folder.
    pub(crate) async fn remove_dir(&self, path: &str) -> Result<(), Cause> {
        self.sftp
            .rmdir(path.to_string())
            .await
            .map(|_| ())
            .map_err(cause)
    }

    pub(crate) async fn close(&self, h: SftpHandle) -> Result<(), Cause> {
        self.sftp.close(h).await.map(|_| ()).map_err(cause)
    }
}
