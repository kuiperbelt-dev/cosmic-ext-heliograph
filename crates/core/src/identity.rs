//! This device's identity: a device id and a self-signed certificate, stored per user.

use rcgen::{CertificateParams, DistinguishedName, DnType, IsCa, KeyPair};
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::Path;

#[derive(Clone)]
pub struct Identity {
    pub device_id: String,
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Identity({})", self.device_id)
    }
}

/// SHA-256 of a certificate in DER form, lowercase hex.
pub fn fingerprint(cert_der: &[u8]) -> String {
    hex::encode(Sha256::digest(cert_der))
}

impl Identity {
    /// Loads `device_id`, `cert.pem` and `key.pem` from `dir`, creating them on first use. The key
    /// file and `dir`, the state folder, are open to the owner only.
    pub fn load_or_create(dir: &Path) -> io::Result<Identity> {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir_all(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        let id_path = dir.join("device_id");
        let cert_path = dir.join("cert.pem");
        let key_path = dir.join("key.pem");
        if id_path.exists() && cert_path.exists() && key_path.exists() {
            let device_id = fs::read_to_string(&id_path)?.trim().to_string();
            let cert_der = pem_to_der(&fs::read_to_string(&cert_path)?)?;
            let key_der = pem_to_der(&fs::read_to_string(&key_path)?)?;
            return Ok(Identity {
                device_id,
                cert_der,
                key_der,
            });
        }
        let device_id = uuid::Uuid::new_v4().simple().to_string();
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::ExplicitNoCa;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, device_id.clone());
        dn.push(DnType::OrganizationName, "KDE");
        dn.push(DnType::OrganizationalUnitName, "KDE Connect");
        params.distinguished_name = dn;
        let key = KeyPair::generate().map_err(io::Error::other)?;
        let cert = params.self_signed(&key).map_err(io::Error::other)?;
        write_private(&key_path, key.serialize_pem().as_bytes())?;
        fs::write(&cert_path, cert.pem())?;
        fs::write(&id_path, &device_id)?;
        Ok(Identity {
            device_id,
            cert_der: cert.der().to_vec(),
            key_der: key.serialize_der(),
        })
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.cert_der)
    }
}

fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(data)
}

fn pem_to_der(pem: &str) -> io::Result<Vec<u8>> {
    use rustls::pki_types::pem::PemObject;
    rustls::pki_types::CertificateDer::from_pem_slice(pem.as_bytes())
        .map(|c| c.to_vec())
        .or_else(|_| {
            rustls::pki_types::PrivatePkcs8KeyDer::from_pem_slice(pem.as_bytes())
                .map(|k| k.secret_pkcs8_der().to_vec())
        })
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_created_once_and_reloaded_unchanged() {
        let d = tempfile::tempdir().unwrap();
        let a = Identity::load_or_create(d.path()).unwrap();
        let b = Identity::load_or_create(d.path()).unwrap();
        assert_eq!(a.device_id, b.device_id);
        assert_eq!(a.cert_der, b.cert_der);
        assert_eq!(a.key_der, b.key_der);
        assert_eq!(a.device_id.len(), 32);
    }

    #[test]
    fn the_key_file_is_private_and_the_cert_names_the_device() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let a = Identity::load_or_create(d.path()).unwrap();
        let mode = fs::metadata(d.path().join("key.pem"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let mode = fs::metadata(d.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert_eq!(
            crate::tls::cert_common_name(&a.cert_der).as_deref(),
            Some(a.device_id.as_str())
        );
    }

    #[test]
    fn fingerprint_of_known_bytes() {
        // printf abc | sha256sum
        assert_eq!(
            fingerprint(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
