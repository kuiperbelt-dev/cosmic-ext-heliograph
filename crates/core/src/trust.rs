//! Paired devices, stored one file each in `<state dir>/trusted/`.

use crate::packet::valid_device_id;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trusted {
    pub name: String,
    pub device_type: String,
    /// The certificate, DER, as lowercase hex.
    pub cert_hex: String,
    /// Where the device was last connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<SocketAddr>,
    /// The routers of the networks the device was connected on, the latest last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub networks: Vec<String>,
}

impl Trusted {
    pub fn add_network(&mut self, router: Option<&str>) {
        if let Some(r) = router {
            self.networks.retain(|n| n != r);
            self.networks.push(r.to_string());
            if self.networks.len() > 32 {
                self.networks.remove(0);
            }
        }
    }

    pub fn cert_der(&self) -> Option<Vec<u8>> {
        hex::decode(&self.cert_hex).ok()
    }
}

pub struct TrustStore {
    dir: PathBuf,
}

impl TrustStore {
    pub fn open(state_dir: &Path) -> io::Result<TrustStore> {
        let dir = state_dir.join("trusted");
        fs::create_dir_all(&dir)?;
        Ok(TrustStore { dir })
    }

    fn path(&self, id: &str) -> Option<PathBuf> {
        valid_device_id(id).then(|| self.dir.join(format!("{id}.json")))
    }

    pub fn get(&self, id: &str) -> Option<Trusted> {
        let t: Trusted = serde_json::from_slice(&fs::read(self.path(id)?).ok()?).ok()?;
        t.cert_der()?;
        Some(t)
    }

    pub fn put(&self, id: &str, t: &Trusted) -> io::Result<()> {
        let path = self
            .path(id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad device id"))?;
        crate::store::write_json(&path, t)
    }

    pub fn remove(&self, id: &str) {
        if let Some(p) = self.path(id) {
            let _ = fs::remove_file(p);
        }
    }

    pub fn all(&self) -> Vec<(String, Trusted)> {
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return vec![];
        };
        let mut v: Vec<_> = rd
            .filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let id = name.strip_suffix(".json")?.to_string();
                Some((id.clone(), self.get(&id)?))
            })
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(name: &str) -> Trusted {
        Trusted {
            name: name.into(),
            device_type: "phone".into(),
            cert_hex: "0a0b".into(),
            address: None,
            networks: vec![],
        }
    }

    #[test]
    fn put_get_remove() {
        let d = tempfile::tempdir().unwrap();
        let s = TrustStore::open(d.path()).unwrap();
        s.put("abcdefgh12", &t("A")).unwrap();
        assert_eq!(
            s.get("abcdefgh12").unwrap().cert_der().unwrap(),
            vec![10, 11]
        );
        assert_eq!(s.all().len(), 1);
        s.remove("abcdefgh12");
        assert!(s.get("abcdefgh12").is_none());
    }

    #[test]
    fn ids_that_are_paths_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let s = TrustStore::open(d.path()).unwrap();
        assert!(s.put("../escape1234", &t("A")).is_err());
        assert!(s.get("../escape1234").is_none());
    }

    #[test]
    fn a_damaged_file_is_not_trusted() {
        let d = tempfile::tempdir().unwrap();
        let s = TrustStore::open(d.path()).unwrap();
        fs::write(d.path().join("trusted/abcdefgh12.json"), b"{nope").unwrap();
        fs::write(
            d.path().join("trusted/abcdefgh13.json"),
            br#"{"name":"x","device_type":"phone","cert_hex":"zz"}"#,
        )
        .unwrap();
        assert!(s.all().is_empty());
    }
}
