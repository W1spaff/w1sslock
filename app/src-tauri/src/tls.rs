//! Own HTTPS certificate for access from the home network. An own root CA (10 years, install
//! it on the phone once) signs a server certificate (397 days) renewed when the Mac's address changes or < 30 days
//! remain. Kept in <data>/tls/, private keys chmod 600. No outside service.
use crate::importer::b64decode;
use crate::tr;
use crate::util::*;
use rcgen::{BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose, SanType};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub struct Tls {
    dir: PathBuf,
}

fn private(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
    }
}

pub fn local_ips() -> Vec<String> {
    // `ifconfig` lists every interface; keep private (and CGNAT/Tailscale 100.x) IPv4 addresses
    let out = std::process::Command::new("/sbin/ifconfig").output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let mut ips: Vec<String> = vec![];
    for l in out.lines() {
        let l = l.trim();
        let Some(rest) = l.strip_prefix("inet ") else { continue };
        let ip = rest.split_whitespace().next().unwrap_or("");
        let Ok(a) = ip.parse::<std::net::Ipv4Addr>() else { continue };
        if !a.is_loopback() && (a.is_private() || ip.starts_with("100.")) && !ips.contains(&ip.to_string()) {
            ips.push(ip.to_string());
        }
    }
    ips
}

pub fn host_name() -> String {
    let n = std::process::Command::new("scutil")
        .args(["--get", "LocalHostName"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if n.is_empty() {
        "mac".into()
    } else {
        n
    }
}

/// SHA-256 of the DER, "AB:CD:…"
pub fn fingerprint_pem(pem: &str) -> String {
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    let der = b64decode(&b64);
    hex::encode_upper(Sha256::digest(&der)).as_bytes().chunks(2).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join(":")
}

fn days_from_now(d: i64) -> time::OffsetDateTime {
    let t = chrono::Utc::now() + chrono::Duration::days(d);
    use chrono::Datelike;
    rcgen::date_time_ymd(t.year(), t.month() as u8, t.day() as u8)
}

impl Tls {
    pub fn new(data_dir: &Path) -> Self {
        Tls { dir: data_dir.join("tls") }
    }

    fn ca_params(cn: &str) -> CertificateParams {
        let mut p = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, cn);
        dn.push(DnType::OrganizationName, "W1ssLock (this Mac)");
        p.distinguished_name = dn;
        p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        p.not_before = days_from_now(-1);
        p.not_after = days_from_now(3650);
        p
    }

    /// (ca certificate rebuilt for signing, its key, ca pem)
    fn ensure_ca(&self) -> Result<(rcgen::Certificate, KeyPair, String), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let cert_p = self.dir.join("ca.pem");
        let key_p = self.dir.join("ca-key.pem");
        let meta_p = self.dir.join("ca.json");
        let meta = std::fs::read_to_string(&meta_p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
        if let (Ok(pem), Ok(kpem), Some(m)) = (std::fs::read_to_string(&cert_p), std::fs::read_to_string(&key_p), meta) {
            if m.i("not_after") - chrono::Utc::now().timestamp() > 60 * 86_400 {
                if let Ok(key) = KeyPair::from_pem(&kpem) {
                    // same subject + same key = a certificate that signs leaves the installed root accepts
                    let ca = Self::ca_params(&m.s("cn")).self_signed(&key).map_err(|e| e.to_string())?;
                    return Ok((ca, key, pem));
                }
            }
        }
        let cn = format!("W1ssLock root {}", host_name());
        let key = KeyPair::generate().map_err(|e| e.to_string())?;
        let ca = Self::ca_params(&cn).self_signed(&key).map_err(|e| e.to_string())?;
        std::fs::write(&key_p, key.serialize_pem()).map_err(|e| e.to_string())?;
        private(&key_p);
        std::fs::write(&cert_p, ca.pem()).map_err(|e| e.to_string())?;
        std::fs::write(&meta_p, json!({ "cn": cn, "not_after": (chrono::Utc::now() + chrono::Duration::days(3650)).timestamp() }).to_string()).ok();
        let pem = ca.pem();
        Ok((ca, key, pem))
    }

    pub fn ca_pem(&self) -> Result<String, String> {
        self.ensure_ca().map(|x| x.2)
    }

    /// (cert pem, key pem) for the LAN server
    pub fn ensure_cert(&self) -> Result<(String, String), String> {
        let (ca, ca_key, _) = self.ensure_ca()?;
        let cert_p = self.dir.join("cert.pem");
        let key_p = self.dir.join("key.pem");
        let meta_p = self.dir.join("cert.json");
        let ips = local_ips();
        if let (Ok(c), Ok(k), Some(m)) = (
            std::fs::read_to_string(&cert_p),
            std::fs::read_to_string(&key_p),
            std::fs::read_to_string(&meta_p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()),
        ) {
            let san: Vec<String> = m.arr("ips").iter().filter_map(|v| v.as_str().map(String::from)).collect();
            let fresh = m.i("not_after") - chrono::Utc::now().timestamp() > 30 * 86_400;
            if fresh && ips.iter().all(|ip| san.contains(ip)) && k.contains("PRIVATE KEY") {
                return Ok((c, k));
            }
        }
        let host = host_name();
        let mut p = CertificateParams::new(Vec::<String>::new()).map_err(|e| e.to_string())?;
        p.subject_alt_names = vec![
            SanType::DnsName("localhost".try_into().map_err(|e: rcgen::Error| e.to_string())?),
            SanType::DnsName(format!("{host}.local").try_into().map_err(|e: rcgen::Error| e.to_string())?),
            SanType::IpAddress("127.0.0.1".parse().unwrap()),
        ];
        for ip in &ips {
            p.subject_alt_names.push(SanType::IpAddress(ip.parse().unwrap()));
        }
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, format!("{host}.local"));
        dn.push(DnType::OrganizationName, "W1ssLock (this Mac)");
        p.distinguished_name = dn;
        p.is_ca = IsCa::ExplicitNoCa;
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature, KeyUsagePurpose::KeyEncipherment];
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        p.use_authority_key_identifier_extension = true;
        p.not_before = days_from_now(-1);
        p.not_after = days_from_now(397); // phones refuse longer-lived server certificates
        let key = KeyPair::generate().map_err(|e| e.to_string())?;
        let cert = p.signed_by(&key, &ca, &ca_key).map_err(|e| e.to_string())?;
        std::fs::write(&key_p, key.serialize_pem()).map_err(|e| e.to_string())?;
        private(&key_p);
        std::fs::write(&cert_p, cert.pem()).map_err(|e| e.to_string())?;
        std::fs::write(&meta_p, json!({ "ips": ips, "not_after": (chrono::Utc::now() + chrono::Duration::days(397)).timestamp() }).to_string()).ok();
        log(tr!("Создан сертификат HTTPS для домашней сети"));
        Ok((cert.pem(), key.serialize_pem()))
    }

    pub fn cert_fingerprint(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join("cert.pem")).ok().map(|p| fingerprint_pem(&p))
    }

    pub fn ca_fingerprint(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join("ca.pem")).ok().map(|p| fingerprint_pem(&p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ca_and_leaf() {
        let dir = std::env::temp_dir().join(format!("w1ss-tls-{}", std::process::id()));
        let t = Tls::new(&dir);
        let (c, k) = t.ensure_cert().unwrap();
        assert!(c.contains("BEGIN CERTIFICATE") && k.contains("PRIVATE KEY"));
        let ca1 = t.ca_pem().unwrap();
        let (c2, _) = t.ensure_cert().unwrap();
        assert_eq!(c, c2, "leaf is reused while fresh");
        assert_eq!(ca1, t.ca_pem().unwrap(), "root stays the same");
        assert_eq!(t.cert_fingerprint().unwrap().len(), 32 * 3 - 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
