//! TLS with self-signed device certificates.
//!
//! Trust is decided by a pin: the peer must present exactly the certificate (or a certificate
//! with the fingerprint) we expect, and must prove it holds the private key by a real signature
//! check. A device that is not paired yet is accepted with `Pin::Open`; its certificate is kept
//! only after the user accepts the pairing.

use crate::identity::{Identity, fingerprint};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    ClientConfig, DigitallySignedStruct, DistinguishedName, Error, ServerConfig, SignatureScheme,
};
use std::sync::Arc;
use x509_parser::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pin {
    /// Any certificate: a device that is not paired. Signatures are still verified.
    Open,
    /// Exactly this certificate (DER).
    Cert(Vec<u8>),
    /// A certificate whose SHA-256 is this lowercase hex string.
    Fingerprint(String),
}

#[derive(Debug)]
pub struct PinVerifier {
    pin: Pin,
    /// The certificate's common name must be this device id.
    expect_id: Option<String>,
    algs: WebPkiSupportedAlgorithms,
}

#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

impl PinVerifier {
    pub fn new(pin: Pin, expect_id: Option<String>) -> Arc<PinVerifier> {
        Arc::new(PinVerifier {
            pin,
            expect_id,
            algs: provider().signature_verification_algorithms,
        })
    }

    fn check(&self, cert: &CertificateDer<'_>) -> Result<(), Error> {
        let bad = |m: &str| Error::General(m.to_string());
        match &self.pin {
            Pin::Open => {}
            Pin::Cert(der) => {
                if der.as_slice() != cert.as_ref() {
                    return Err(Error::InvalidCertificate(
                        rustls::CertificateError::ApplicationVerificationFailure,
                    ));
                }
            }
            Pin::Fingerprint(fp) => {
                if !fp.eq_ignore_ascii_case(&fingerprint(cert.as_ref())) {
                    return Err(Error::InvalidCertificate(
                        rustls::CertificateError::ApplicationVerificationFailure,
                    ));
                }
            }
        }
        if let Some(id) = &self.expect_id
            && cert_common_name(cert.as_ref()).as_deref() != Some(id.as_str())
        {
            return Err(bad("certificate does not name the device"));
        }
        if cert_common_name(cert.as_ref()).is_none() {
            return Err(bad("certificate has no device id"));
        }
        Ok(())
    }
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        self.check(end_entity)
            .map(|()| ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

impl ClientCertVerifier for PinVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        self.check(end_entity)
            .map(|()| ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

fn key_der(id: &Identity) -> PrivateKeyDer<'static> {
    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(id.key_der.clone()))
}

/// The config for the side that accepts the TLS handshake. It asks the peer for a certificate.
pub fn server_config(id: &Identity, v: Arc<PinVerifier>) -> Result<Arc<ServerConfig>, Error> {
    let cfg = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])?
        .with_client_cert_verifier(v)
        .with_single_cert(vec![CertificateDer::from(id.cert_der.clone())], key_der(id))?;
    Ok(Arc::new(cfg))
}

/// The config for the side that starts the TLS handshake.
pub fn client_config(id: &Identity, v: Arc<PinVerifier>) -> Result<Arc<ClientConfig>, Error> {
    let cfg = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])?
        .dangerous()
        .with_custom_certificate_verifier(v)
        .with_client_auth_cert(vec![CertificateDer::from(id.cert_der.clone())], key_der(id))?;
    Ok(Arc::new(cfg))
}

/// The server name given to the TLS client. The verifier ignores it.
pub fn server_name() -> ServerName<'static> {
    ServerName::try_from("kdeconnect").expect("a fixed valid name")
}

pub fn cert_common_name(der: &[u8]) -> Option<String> {
    let (_, c) = X509Certificate::from_der(der).ok()?;
    let cn = c.subject().iter_common_name().next()?;
    cn.as_str().ok().map(str::to_string)
}

/// The DER of a certificate's SubjectPublicKeyInfo, the input of the verification code.
pub fn cert_public_key(der: &[u8]) -> Option<Vec<u8>> {
    let (_, c) = X509Certificate::from_der(der).ok()?;
    Some(c.tbs_certificate.subject_pki.raw.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::client::ResolvesClientCert;
    use rustls::sign::CertifiedKey;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::{TlsAcceptor, TlsConnector};

    fn ident() -> Identity {
        let d = tempfile::tempdir().unwrap();
        Identity::load_or_create(d.path()).unwrap()
    }

    /// Runs a handshake over memory; the server side asks for a client certificate. Returns
    /// (server result, client result).
    async fn handshake(
        server: (&Identity, Arc<PinVerifier>),
        client: (Arc<ClientConfig>, ()),
    ) -> (Result<(), String>, Result<(), String>) {
        let (a, b) = tokio::io::duplex(1 << 16);
        let acceptor = TlsAcceptor::from(server_config(server.0, server.1).unwrap());
        let connector = TlsConnector::from(client.0);
        let s = tokio::spawn(async move {
            let mut s = acceptor.accept(a).await.map_err(|e| e.to_string())?;
            let mut buf = [0u8; 2];
            s.read_exact(&mut buf).await.map_err(|e| e.to_string())?;
            s.write_all(b"ok").await.map_err(|e| e.to_string())?;
            s.flush().await.map_err(|e| e.to_string())?;
            Ok(())
        });
        let c = tokio::spawn(async move {
            let mut c = connector
                .connect(server_name(), b)
                .await
                .map_err(|e| e.to_string())?;
            c.write_all(b"hi").await.map_err(|e| e.to_string())?;
            c.flush().await.map_err(|e| e.to_string())?;
            let mut buf = [0u8; 2];
            c.read_exact(&mut buf).await.map_err(|e| e.to_string())?;
            Ok(())
        });
        (s.await.unwrap(), c.await.unwrap())
    }

    #[tokio::test]
    async fn pinned_peers_with_their_keys_connect() {
        let (srv, cli) = (ident(), ident());
        let sv = PinVerifier::new(Pin::Cert(cli.cert_der.clone()), Some(cli.device_id.clone()));
        let cv = PinVerifier::new(Pin::Cert(srv.cert_der.clone()), Some(srv.device_id.clone()));
        let (s, c) = handshake((&srv, sv), (client_config(&cli, cv).unwrap(), ())).await;
        assert_eq!(s, Ok(()));
        assert_eq!(c, Ok(()));
    }

    #[tokio::test]
    async fn an_unpaired_peer_is_accepted_with_an_open_pin() {
        let (srv, cli) = (ident(), ident());
        let sv = PinVerifier::new(Pin::Open, None);
        let cv = PinVerifier::new(Pin::Open, None);
        let (s, c) = handshake((&srv, sv), (client_config(&cli, cv).unwrap(), ())).await;
        assert_eq!((s, c), (Ok(()), Ok(())));
    }

    #[tokio::test]
    async fn another_certificate_than_the_pinned_one_is_refused() {
        let (srv, cli, stranger) = (ident(), ident(), ident());
        let sv = PinVerifier::new(Pin::Cert(cli.cert_der.clone()), None);
        let cv = PinVerifier::new(Pin::Open, None);
        let (s, _c) = handshake((&srv, sv), (client_config(&stranger, cv).unwrap(), ())).await;
        assert!(s.is_err(), "the server accepted an unpinned certificate");
    }

    #[tokio::test]
    async fn a_server_with_a_wrong_fingerprint_is_refused_by_the_client() {
        let (srv, cli) = (ident(), ident());
        let sv = PinVerifier::new(Pin::Open, None);
        let cv = PinVerifier::new(Pin::Fingerprint("00".repeat(32)), None);
        let (_s, c) = handshake((&srv, sv), (client_config(&cli, cv).unwrap(), ())).await;
        assert!(c.is_err(), "the client accepted a wrong fingerprint");
    }

    #[tokio::test]
    async fn the_right_fingerprint_is_accepted() {
        let (srv, cli) = (ident(), ident());
        let sv = PinVerifier::new(Pin::Open, None);
        let cv = PinVerifier::new(Pin::Fingerprint(srv.fingerprint().to_uppercase()), None);
        let (s, c) = handshake((&srv, sv), (client_config(&cli, cv).unwrap(), ())).await;
        assert_eq!((s, c), (Ok(()), Ok(())));
    }

    #[derive(Debug)]
    struct Forger(Arc<CertifiedKey>);
    impl ResolvesClientCert for Forger {
        fn resolve(
            &self,
            _hints: &[&[u8]],
            _schemes: &[SignatureScheme],
        ) -> Option<Arc<CertifiedKey>> {
            Some(self.0.clone())
        }
        fn has_certs(&self) -> bool {
            true
        }
    }

    /// The paired phone's certificate, presented with somebody else's private key.
    #[tokio::test]
    async fn a_paired_certificate_without_its_private_key_is_refused() {
        let (srv, phone, attacker) = (ident(), ident(), ident());
        let sv = PinVerifier::new(
            Pin::Cert(phone.cert_der.clone()),
            Some(phone.device_id.clone()),
        );
        let key = rustls::crypto::ring::sign::any_supported_type(&key_der(&attacker)).unwrap();
        let forged = Arc::new(CertifiedKey::new(
            vec![CertificateDer::from(phone.cert_der.clone())],
            key,
        ));
        let cv = PinVerifier::new(Pin::Open, None);
        let cfg = ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(cv)
            .with_client_cert_resolver(Arc::new(Forger(forged)));
        let (s, _c) = handshake((&srv, sv), (Arc::new(cfg), ())).await;
        assert!(s.is_err(), "a certificate without its key was accepted");
    }

    #[tokio::test]
    async fn a_certificate_naming_another_device_is_refused() {
        let (srv, cli) = (ident(), ident());
        let sv = PinVerifier::new(Pin::Open, Some("someoneelse1234".into()));
        let cv = PinVerifier::new(Pin::Open, None);
        let (s, _c) = handshake((&srv, sv), (client_config(&cli, cv).unwrap(), ())).await;
        assert!(s.is_err());
    }
}
