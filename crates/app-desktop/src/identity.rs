//! Identité du PC : une clé gardée d'un lancement à l'autre.
//!
//! Le QR code donne l'empreinte de cette clé à l'app, qui reconnaît ensuite le PC même si
//! son adresse a changé. Le certificat est gardé aussi : le navigateur ne redemande pas
//! d'accepter l'avertissement à chaque lancement.

use rcgen::{CertificateParams, DnType, KeyPair};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

const KEY_FILE: &str = "identity.pem";
const CERT_FILE: &str = "certificate.json";

pub struct Identity {
    key: KeyPair,
    /// SHA-256 de la clé publique, en base64 pour URL.
    pub fingerprint: String,
}

#[derive(Serialize, Deserialize)]
struct SavedCertificate {
    fingerprint: String,
    names: Vec<String>,
    der: Vec<u8>,
}

impl Identity {
    pub fn load_or_create(dir: Option<&Path>) -> Result<Self, rcgen::Error> {
        let path = dir.map(|d| d.join(KEY_FILE));
        if let Some(path) = &path {
            match std::fs::read_to_string(path).map(|pem| KeyPair::from_pem(&pem)) {
                Ok(Ok(key)) => return Ok(Self::new(key)),
                Ok(Err(e)) => tracing::warn!("Clé du PC illisible, les téléphones seront à réassocier : {e}"),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => tracing::warn!("Clé du PC inaccessible : {e}"),
            }
        }
        let key = KeyPair::generate()?;
        if let Some(path) = &path {
            if let Err(e) = write_private(path, key.serialize_pem().as_bytes()) {
                tracing::error!("Clé du PC non enregistrée : {e}");
            }
        }
        Ok(Self::new(key))
    }

    fn new(key: KeyPair) -> Self {
        let digest = ring::digest::digest(&ring::digest::SHA256, &key.public_key_der());
        Self { fingerprint: base64_url(digest.as_ref()), key }
    }

    /// Identifiant court annoncé sur le réseau local.
    pub fn short_id(&self) -> &str {
        &self.fingerprint[..16]
    }

    pub fn key_der(&self) -> Vec<u8> {
        self.key.serialize_der()
    }

    /// Certificat couvrant `names`, repris du disque s'il convient toujours.
    pub fn certificate(&self, dir: Option<&Path>, names: Vec<String>) -> Result<Vec<u8>, rcgen::Error> {
        let path = dir.map(|d| d.join(CERT_FILE));
        let saved = path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice::<SavedCertificate>(&bytes).ok())
            .filter(|c| c.fingerprint == self.fingerprint && c.names == names);
        if let Some(saved) = saved {
            return Ok(saved.der);
        }
        let mut params = CertificateParams::new(names.clone())?;
        params.distinguished_name.push(DnType::CommonName, "OpenCam");
        let der = params.self_signed(&self.key)?.der().to_vec();
        if let Some(path) = &path {
            let saved = SavedCertificate { fingerprint: self.fingerprint.clone(), names, der: der.clone() };
            let bytes = serde_json::to_vec(&saved).unwrap_or_default();
            if let Err(e) = write_private(path, &bytes) {
                tracing::warn!("Certificat non enregistré : {e}");
            }
        }
        Ok(der)
    }
}

/// Écrit un fichier lisible par le seul utilisateur.
fn write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    use io::Write;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = path.with_extension("tmp");
    let _ = std::fs::remove_file(&temporary);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&temporary)?.write_all(content)?;
    std::fs::rename(&temporary, path)
}

pub fn base64_url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        for (input, expected) in [("", ""), ("f", "Zg"), ("fo", "Zm8"), ("foo", "Zm9v"), ("foob", "Zm9vYg")] {
            assert_eq!(base64_url(input.as_bytes()), expected);
        }
        assert_eq!(base64_url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn the_identity_survives_a_restart_and_a_new_address() {
        let dir = std::env::temp_dir().join(format!("opencam-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = Identity::load_or_create(Some(&dir)).unwrap();
        let cert = first.certificate(Some(&dir), vec!["10.0.0.1".into()]).unwrap();

        let second = Identity::load_or_create(Some(&dir)).unwrap();
        assert_eq!(first.fingerprint, second.fingerprint);
        assert_eq!(second.fingerprint.len(), 43);
        assert_eq!(second.certificate(Some(&dir), vec!["10.0.0.1".into()]).unwrap(), cert);
        assert_ne!(second.certificate(Some(&dir), vec!["10.0.0.2".into()]).unwrap(), cert);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join(KEY_FILE)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        std::fs::write(dir.join(KEY_FILE), "abîmé").unwrap();
        assert_ne!(Identity::load_or_create(Some(&dir)).unwrap().fingerprint, first.fingerprint);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
