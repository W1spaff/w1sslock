//! Own HTTPS certificate for access from the home network. An own root CA (10 years, install
//! it on the phone once) signs a server certificate (397 days) renewed when the Mac's address changes or < 30 days
//! remain. Kept in <data>/tls/, private keys chmod 600. No outside service.
use crate::importer::b64decode;
use crate::tr;
use crate::util::*;
use rcgen::{
    BasicConstraints, CertificateParams, CidrSubnet, DistinguishedName, DnType, ExtendedKeyUsagePurpose, GeneralSubtree, IsCa, KeyPair,
    KeyUsagePurpose, NameConstraints, SanType,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub struct Tls {
    dir: PathBuf,
}

/// The names a W1ssLock root may vouch for: this Mac on the home network, never a real website.
/// Covers every name the leaf certificate uses (localhost, <host>.local, private and 100.64/10 addresses).
fn home_network_only() -> NameConstraints {
    let v4 = |a: [u8; 4], prefix: u8| GeneralSubtree::IpAddress(CidrSubnet::from_v4_prefix(a, prefix));
    NameConstraints {
        permitted_subtrees: vec![
            GeneralSubtree::DnsName("localhost".into()),
            GeneralSubtree::DnsName("local".into()),
            v4([127, 0, 0, 0], 8),
            v4([10, 0, 0, 0], 8),
            v4([172, 16, 0, 0], 12),
            v4([192, 168, 0, 0], 16),
            v4([100, 64, 0, 0], 10),
        ],
        excluded_subtrees: vec![],
    }
}

/// 100.64.0.0/10, the shared range used by carrier NAT and Tailscale (not the rest of 100.x, which is public)
fn is_shared(a: std::net::Ipv4Addr) -> bool {
    let o = a.octets();
    o[0] == 100 && (64..128).contains(&o[1])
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
        if !a.is_loopback() && (a.is_private() || is_shared(a)) && !ips.contains(&ip.to_string()) {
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

    /// `constrained`: limited to home-network names. Roots made before this existed are rebuilt without it, so
    /// the certificates they sign still match the root already installed on the phone.
    fn ca_params(cn: &str, constrained: bool) -> CertificateParams {
        let mut p = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, cn);
        dn.push(DnType::OrganizationName, "W1ssLock (this Mac)");
        p.distinguished_name = dn;
        p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        p.not_before = days_from_now(-1);
        p.not_after = days_from_now(3650);
        if constrained {
            p.name_constraints = Some(home_network_only());
        }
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
                    let ca = Self::ca_params(&m.s("cn"), m.b("constrained")).self_signed(&key).map_err(|e| e.to_string())?;
                    return Ok((ca, key, pem));
                }
            }
        }
        let cn = format!("W1ssLock root {}", host_name());
        let key = KeyPair::generate().map_err(|e| e.to_string())?;
        let ca = Self::ca_params(&cn, true).self_signed(&key).map_err(|e| e.to_string())?;
        write_private(&key_p, key.serialize_pem()).map_err(|e| e.to_string())?;
        std::fs::write(&cert_p, ca.pem()).map_err(|e| e.to_string())?;
        std::fs::write(
            &meta_p,
            json!({ "cn": cn, "constrained": true, "not_after": (chrono::Utc::now() + chrono::Duration::days(3650)).timestamp() }).to_string(),
        )
        .ok();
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
        write_private(&key_p, key.serialize_pem()).map_err(|e| e.to_string())?;
        std::fs::write(&cert_p, cert.pem()).map_err(|e| e.to_string())?;
        std::fs::write(&meta_p, json!({ "ips": ips, "not_after": (chrono::Utc::now() + chrono::Duration::days(397)).timestamp() }).to_string()).ok();
        log(tr!("Создан сертификат HTTPS для домашней сети"));
        Ok((cert.pem(), key.serialize_pem()))
    }

    /// Replace the root (and the server certificate it signed) with a new one limited to home-network names.
    /// Phones must install the new root once; the old one stops working for W1ssLock.
    pub fn new_root(&self) -> Result<(), String> {
        for f in ["ca.pem", "ca-key.pem", "ca.json", "cert.pem", "key.pem", "cert.json"] {
            let p = self.dir.join(f);
            if p.exists() {
                std::fs::remove_file(&p).map_err(|e| e.to_string())?;
            }
        }
        self.ensure_cert()?;
        log(tr!("Создан новый корневой сертификат — установите его на телефоне заново"));
        Ok(())
    }

    /// Whether the root is limited to home-network names (roots made before this existed are not)
    /// No root yet counts as limited: the first one will be.
    pub fn root_constrained(&self) -> bool {
        match std::fs::read_to_string(self.dir.join("ca.json")) {
            Ok(t) => serde_json::from_str::<Value>(&t).ok().is_some_and(|m| m.b("constrained")),
            Err(_) => true,
        }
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
        // a new root carries the Name Constraints extension (OID 2.5.29.30), and its private keys are 0600
        let der = b64decode(&ca1.lines().filter(|l| !l.starts_with("-----")).collect::<String>());
        assert!(der.windows(3).any(|w| w == [0x55, 0x1d, 0x1e]), "root is limited to home-network names");
        assert!(t.root_constrained());
        let old_ca_fp = t.ca_fingerprint();
        t.new_root().unwrap();
        assert_ne!(t.ca_fingerprint(), old_ca_fp, "a new root replaces the old one");
        assert!(is_shared("100.100.1.2".parse().unwrap()) && !is_shared("100.1.2.3".parse().unwrap()));
        #[cfg(unix)]
        for f in ["ca-key.pem", "key.pem"] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join("tls").join(f)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
