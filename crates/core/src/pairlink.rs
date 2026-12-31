//! The link inside the pairing QR code: `kdeconnect://pair?h=<host>&p=<port>&id=<device id>&fp=<sha256 hex>`.

use crate::packet::valid_device_id;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairLink {
    pub host: String,
    pub port: u16,
    pub id: String,
    /// SHA-256 of the certificate, lowercase hex.
    pub fingerprint: String,
}

impl PairLink {
    pub fn parse(link: &str) -> Option<PairLink> {
        let query = link.strip_prefix("kdeconnect://pair?")?;
        let (mut h, mut p, mut id, mut fp) = (None, None, None, None);
        for kv in query.split('&') {
            let (k, v) = kv.split_once('=')?;
            let slot = match k {
                "h" => &mut h,
                "p" => &mut p,
                "id" => &mut id,
                "fp" => &mut fp,
                _ => continue,
            };
            if slot.replace(v).is_some() {
                return None;
            }
        }
        let host = h?;
        let ok_host = !host.is_empty()
            && host.len() <= 45
            && host
                .chars()
                .all(|c| c.is_ascii_hexdigit() || c == '.' || c == ':');
        let port: u16 = p?.parse().ok().filter(|p| *p != 0)?;
        let id = id?.to_string();
        let fp = fp?.to_ascii_lowercase();
        (ok_host
            && valid_device_id(&id)
            && fp.len() == 64
            && fp.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| PairLink {
            host: host.to_string(),
            port,
            id,
            fingerprint: fp,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn a_good_link_parses() {
        let l = PairLink::parse(&format!(
            "kdeconnect://pair?h=192.168.1.20&p=1716&id=abcd1234efgh&fp={FP}"
        ))
        .unwrap();
        assert_eq!(
            l,
            PairLink {
                host: "192.168.1.20".into(),
                port: 1716,
                id: "abcd1234efgh".into(),
                fingerprint: FP.into()
            }
        );
    }

    #[test]
    fn bad_links_are_refused() {
        let good = format!("h=10.0.0.1&p=1716&id=abcd1234efgh&fp={FP}");
        assert!(PairLink::parse(&format!("kdeconnect://pair?{good}")).is_some());
        for bad in [
            format!("http://pair?{good}"),
            format!("kdeconnect://pair?{good}&h=10.0.0.2"),
            "kdeconnect://pair?h=10.0.0.1&p=1716&id=abcd1234efgh".to_string(),
            format!("kdeconnect://pair?h=10.0.0.1&p=0&id=abcd1234efgh&fp={FP}"),
            format!("kdeconnect://pair?h=10.0.0.1&p=70000&id=abcd1234efgh&fp={FP}"),
            format!("kdeconnect://pair?h=10.0.0.1&p=1716&id=../x&fp={FP}"),
            "kdeconnect://pair?h=10.0.0.1&p=1716&id=abcd1234efgh&fp=abc".to_string(),
            format!("kdeconnect://pair?h=evil.example&p=1716&id=abcd1234efgh&fp={FP}"),
        ] {
            assert!(PairLink::parse(&bad).is_none(), "{bad}");
        }
    }
}
