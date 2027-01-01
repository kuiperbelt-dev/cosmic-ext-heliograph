//! Network packets: one JSON object per line, as the KDE Connect protocol defines them.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

/// Longest packet line of a paired device. A 1 MB clipboard fits; a peer that never sends a newline
/// cannot make the reader grow without bound.
pub const MAX_PACKET_BYTES: usize = 8 * 1024 * 1024;
/// Longest packet line of a device that is not paired: an identity or a pair request.
pub const MAX_STRANGER_BYTES: usize = 64 * 1024;

pub const PROTOCOL_VERSION: i64 = 8;

pub const T_IDENTITY: &str = "kdeconnect.identity";
pub const T_PAIR: &str = "kdeconnect.pair";
pub const T_PING: &str = "kdeconnect.ping";
pub const T_BATTERY: &str = "kdeconnect.battery";
pub const T_BATTERY_REQUEST: &str = "kdeconnect.battery.request";
pub const T_CLIPBOARD: &str = "kdeconnect.clipboard";
pub const T_CLIPBOARD_CONNECT: &str = "kdeconnect.clipboard.connect";
pub const T_SHARE: &str = "kdeconnect.share.request";
pub const T_SFTP: &str = "kdeconnect.sftp";
pub const T_SFTP_REQUEST: &str = "kdeconnect.sftp.request";
pub const T_FIND_PHONE: &str = "kdeconnect.findmyphone.request";
pub const T_NOTIFICATION: &str = "kdeconnect.notification";
pub const T_NOTIFICATION_REQUEST: &str = "kdeconnect.notification.request";
pub const T_NOTIFICATION_REPLY: &str = "kdeconnect.notification.reply";

/// Packet types this program understands, in each direction.
pub const INCOMING: &[&str] = &[
    T_PING,
    T_BATTERY,
    T_CLIPBOARD,
    T_CLIPBOARD_CONNECT,
    T_SHARE,
    T_SFTP,
    T_NOTIFICATION,
];
pub const OUTGOING: &[&str] = &[
    T_PING,
    T_BATTERY_REQUEST,
    T_CLIPBOARD,
    T_CLIPBOARD_CONNECT,
    T_SHARE,
    T_SFTP_REQUEST,
    T_FIND_PHONE,
    T_NOTIFICATION_REQUEST,
    T_NOTIFICATION_REPLY,
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Packet {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub body: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload_size: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload_transfer_info: Option<Value>,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl Packet {
    pub fn new(kind: &str, body: Value) -> Self {
        Packet {
            id: now_ms(),
            kind: kind.to_string(),
            body,
            payload_size: None,
            payload_transfer_info: None,
        }
    }

    pub fn identity(
        device_id: &str,
        name: &str,
        device_type: &str,
        tcp_port: u16,
        incoming: &[&str],
        outgoing: &[&str],
    ) -> Self {
        Packet::new(
            T_IDENTITY,
            json!({
                "deviceId": device_id,
                "deviceName": name,
                "deviceType": device_type,
                "protocolVersion": PROTOCOL_VERSION,
                "incomingCapabilities": incoming,
                "outgoingCapabilities": outgoing,
                "tcpPort": tcp_port,
            }),
        )
    }

    pub fn pair(pair: bool, timestamp_secs: i64) -> Self {
        if pair {
            Packet::new(T_PAIR, json!({"pair": true, "timestamp": timestamp_secs}))
        } else {
            Packet::new(T_PAIR, json!({"pair": false}))
        }
    }

    /// The packet as one line, newline included.
    pub fn to_line(&self) -> Vec<u8> {
        let mut v = serde_json::to_vec(self).expect("a packet serializes");
        v.push(b'\n');
        v
    }

    pub fn from_line(line: &[u8]) -> Result<Packet, serde_json::Error> {
        serde_json::from_slice(line)
    }

    pub fn str_field(&self, name: &str) -> Option<&str> {
        self.body.get(name)?.as_str()
    }

    pub fn i64_field(&self, name: &str) -> Option<i64> {
        self.body.get(name)?.as_i64()
    }

    pub fn bool_field(&self, name: &str) -> Option<bool> {
        self.body.get(name)?.as_bool()
    }
}

/// What an identity packet says about its sender.
#[derive(Debug, Clone, PartialEq)]
pub struct IdentityInfo {
    pub device_id: String,
    pub name: String,
    pub device_type: String,
    pub protocol_version: i64,
    pub tcp_port: Option<u16>,
    pub incoming: Vec<String>,
    pub outgoing: Vec<String>,
}

impl IdentityInfo {
    pub fn from_packet(p: &Packet) -> Option<IdentityInfo> {
        if p.kind != T_IDENTITY {
            return None;
        }
        let device_id = p.str_field("deviceId")?.to_string();
        if !valid_device_id(&device_id) {
            return None;
        }
        let list = |k: &str| -> Vec<String> {
            p.body
                .get(k)
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        Some(IdentityInfo {
            device_id,
            name: clean_name(p.str_field("deviceName").unwrap_or("")),
            device_type: p.str_field("deviceType").unwrap_or("phone").to_string(),
            protocol_version: p.i64_field("protocolVersion").unwrap_or(0),
            tcp_port: p
                .i64_field("tcpPort")
                .and_then(|n| u16::try_from(n).ok())
                .filter(|n| *n != 0),
            incoming: list("incomingCapabilities"),
            outgoing: list("outgoingCapabilities"),
        })
    }
}

/// Device ids name files in the trust folder and appear in D-Bus calls: only letters, digits,
/// underscore and dash, 8 to 64 characters.
pub fn valid_device_id(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// A character that shows nothing itself, or turns the direction of the text around it.
pub(crate) fn invisible(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

/// A device name safe to show: invisible characters removed, at most 64 characters, never empty.
pub fn clean_name(name: &str) -> String {
    let s: String = name.chars().filter(|c| !invisible(*c)).take(64).collect();
    let s = s.trim().to_string();
    if s.is_empty() {
        "Unnamed device".into()
    } else {
        s
    }
}

/// Reads one packet line of a paired device, see `read_packet_within`.
pub async fn read_packet<R: AsyncBufRead + Unpin>(r: &mut R) -> std::io::Result<Option<Packet>> {
    read_packet_within(r, || MAX_PACKET_BYTES).await
}

/// Reads one packet line. `Ok(None)` is a clean end of stream. A line longer than `most` says when it
/// is asked is an error. A packet may arrive in any number of pieces; blank lines are skipped. An
/// error never holds what the peer sent.
pub(crate) async fn read_packet_within<R: AsyncBufRead + Unpin>(
    r: &mut R,
    most: impl Fn() -> usize,
) -> std::io::Result<Option<Packet>> {
    use std::io::{Error, ErrorKind};
    loop {
        let mut line: Vec<u8> = Vec::new();
        loop {
            let buf = r.fill_buf().await?;
            if buf.is_empty() {
                return if line.is_empty() {
                    Ok(None)
                } else {
                    Err(ErrorKind::UnexpectedEof.into())
                };
            }
            match buf.iter().position(|b| *b == b'\n') {
                Some(i) => {
                    line.extend_from_slice(&buf[..i]);
                    r.consume(i + 1);
                    break;
                }
                None => {
                    let n = buf.len();
                    line.extend_from_slice(buf);
                    r.consume(n);
                }
            }
            if line.len() > MAX_STRANGER_BYTES && line.len() > most() {
                return Err(Error::new(ErrorKind::InvalidData, "packet line too long"));
            }
        }
        if line.len() > MAX_STRANGER_BYTES && line.len() > most() {
            return Err(Error::new(ErrorKind::InvalidData, "packet line too long"));
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        return Packet::from_line(&line)
            .map(Some)
            .map_err(|_| Error::new(ErrorKind::InvalidData, "not a packet"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, BufReader};

    #[test]
    fn wire_format_matches_the_protocol_text() {
        let p = Packet {
            id: 1700000000000,
            kind: "kdeconnect.ping".into(),
            body: json!({}),
            payload_size: None,
            payload_transfer_info: None,
        };
        assert_eq!(
            String::from_utf8(p.to_line()).unwrap(),
            "{\"id\":1700000000000,\"type\":\"kdeconnect.ping\",\"body\":{}}\n"
        );
    }

    #[test]
    fn payload_fields_use_camel_case() {
        let line = br#"{"id":5,"type":"kdeconnect.share.request","body":{"filename":"a.txt"},"payloadSize":12,"payloadTransferInfo":{"port":1739}}"#;
        let p = Packet::from_line(line).unwrap();
        assert_eq!(p.payload_size, Some(12));
        assert_eq!(p.payload_transfer_info.unwrap()["port"], 1739);
    }

    #[test]
    fn identity_is_parsed_and_bad_ids_are_refused() {
        let p = Packet::identity("abcd1234efgh", "Pixel", "phone", 1716, &["x"], &["y"]);
        let i = IdentityInfo::from_packet(&p).unwrap();
        assert_eq!(i.device_id, "abcd1234efgh");
        assert_eq!(i.tcp_port, Some(1716));
        assert_eq!(i.incoming, vec!["x"]);
        let bad = Packet::identity("../../etc", "x", "phone", 1, &[], &[]);
        assert!(IdentityInfo::from_packet(&bad).is_none());
    }

    #[test]
    fn names_lose_control_characters_and_are_never_empty() {
        assert_eq!(clean_name("a\u{7}b\n"), "ab");
        assert_eq!(clean_name("\u{1}"), "Unnamed device");
        assert_eq!(clean_name(&"x".repeat(100)).len(), 64);
    }

    #[tokio::test]
    async fn a_packet_split_into_many_pieces_arrives_whole() {
        let (mut a, b) = tokio::io::duplex(64);
        let big = "x".repeat(1_000_000);
        let p = Packet::new(T_CLIPBOARD, json!({"content": big}));
        let line = p.to_line();
        let w = tokio::spawn(async move {
            for chunk in line.chunks(777) {
                a.write_all(chunk).await.unwrap();
            }
        });
        let mut r = BufReader::new(b);
        let got = read_packet(&mut r).await.unwrap().unwrap();
        w.await.unwrap();
        assert_eq!(got.str_field("content").unwrap().len(), 1_000_000);
    }

    #[tokio::test]
    async fn two_packets_in_one_read_come_out_in_order() {
        let data =
            b"{\"id\":1,\"type\":\"a\",\"body\":{}}\n\n{\"id\":2,\"type\":\"b\",\"body\":{}}\n";
        let mut r = BufReader::new(&data[..]);
        assert_eq!(read_packet(&mut r).await.unwrap().unwrap().kind, "a");
        assert_eq!(read_packet(&mut r).await.unwrap().unwrap().kind, "b");
        assert!(read_packet(&mut r).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn an_endless_line_is_refused() {
        let (mut a, b) = tokio::io::duplex(1 << 16);
        let w = tokio::spawn(async move {
            let chunk = vec![b'x'; 1 << 15];
            while a.write_all(&chunk).await.is_ok() {}
        });
        let mut r = BufReader::new(b);
        assert!(read_packet(&mut r).await.is_err());
        drop(r);
        let _ = w.await;
    }
}
