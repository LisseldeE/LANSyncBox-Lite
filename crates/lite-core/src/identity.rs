// LANSyncBox Lite 设备身份与自签证书
// Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
// Licensed under the GNU General Public License v3.0.

use std::fs;
use std::path::Path;

use base64::Engine;
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

const CERT_FILE: &str = "cert.pem";
const KEY_FILE: &str = "key.pem";

/// 本机设备身份：自签证书、私钥与证书 DER 的 SHA-256 指纹。
#[derive(Debug, Clone)]
pub struct DeviceIdentity {
    cert_pem: String,
    key_pem: String,
    cert_der: Vec<u8>,
    fingerprint: String,
}

impl DeviceIdentity {
    /// 从配置目录加载身份；不存在或不完整时生成新的自签证书。
    pub fn load_or_create(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir)?;
        let cert_path = dir.join(CERT_FILE);
        let key_path = dir.join(KEY_FILE);
        if cert_path.is_file() && key_path.is_file() {
            let cert_pem = fs::read_to_string(&cert_path)?;
            let key_pem = fs::read_to_string(&key_path)?;
            return Self::from_pem(cert_pem, key_pem);
        }

        let identity = Self::generate()?;
        identity.save(dir)?;
        Ok(identity)
    }

    pub fn generate() -> Result<Self> {
        let key_pair = KeyPair::generate()?;
        let mut params =
            CertificateParams::new(vec!["lansyncbox-lite".to_string(), "localhost".to_string()])?;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, "LANSyncBox Lite");
        params.distinguished_name = dn;
        let cert = params.self_signed(&key_pair)?;
        let cert_pem = cert.pem();
        let key_pem = key_pair.serialize_pem();
        Self::from_pem(cert_pem, key_pem)
    }

    pub fn from_pem(cert_pem: String, key_pem: String) -> Result<Self> {
        let cert_der = decode_cert_pem(&cert_pem)?;
        let fingerprint = fingerprint_hex(&cert_der);
        Ok(Self {
            cert_pem,
            key_pem,
            cert_der,
            fingerprint,
        })
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        fs::create_dir_all(dir)?;
        let cert_path = dir.join(CERT_FILE);
        let key_path = dir.join(KEY_FILE);
        fs::write(&cert_path, &self.cert_pem)?;
        fs::write(&key_path, &self.key_pem)?;
        restrict_private_key(&key_path)?;
        Ok(())
    }

    pub fn cert_pem(&self) -> &str {
        &self.cert_pem
    }

    pub fn key_pem(&self) -> &str {
        &self.key_pem
    }

    pub fn cert_der(&self) -> &[u8] {
        &self.cert_der
    }

    /// 证书 DER 的 SHA-256，十六进制小写。
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn fingerprint_matches(&self, expected: &str) -> bool {
        constant_time_eq(self.fingerprint.as_bytes(), expected.trim().as_bytes())
    }
}

pub fn fingerprint_hex(der: &[u8]) -> String {
    let digest = Sha256::digest(der);
    hex::encode(digest)
}

/// 解析 PEM 中的第一个 CERTIFICATE 块并返回 DER 字节。
pub fn decode_cert_pem(cert_pem: &str) -> Result<Vec<u8>> {
    let mut base64_text = String::new();
    let mut inside = false;
    for line in cert_pem.lines() {
        let line = line.trim();
        if line == "-----BEGIN CERTIFICATE-----" {
            inside = true;
            continue;
        }
        if line == "-----END CERTIFICATE-----" {
            break;
        }
        if inside {
            base64_text.push_str(line);
        }
    }
    if base64_text.is_empty() {
        return Err(Error::Identity("证书 PEM 无效".into()));
    }
    base64::engine::general_purpose::STANDARD
        .decode(base64_text)
        .map_err(|err| Error::Identity(format!("证书 PEM 解码失败: {err}")))
}

fn restrict_private_key(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn generates_and_reloads_identity() {
        let dir = tempdir().unwrap();
        let first = DeviceIdentity::load_or_create(dir.path()).unwrap();
        let second = DeviceIdentity::load_or_create(dir.path()).unwrap();
        assert_eq!(first.fingerprint(), second.fingerprint());
        assert_eq!(first.cert_pem(), second.cert_pem());
        assert_eq!(first.fingerprint().len(), 64);
        assert!(first.fingerprint_matches(second.fingerprint()));
        assert!(!first.fingerprint_matches("00"));
    }

    #[test]
    fn fingerprints_differ_between_devices() {
        let a = DeviceIdentity::generate().unwrap();
        let b = DeviceIdentity::generate().unwrap();
        assert_ne!(a.fingerprint(), b.fingerprint());
    }
}
